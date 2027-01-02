use std::fs;
use std::io::Write;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Result, ensure};
use mainline::{Id, MutableItem};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use tokio::time::timeout;

use crate::manifest::{SignedRecord, hex_decode_exact};
use crate::paths;

const PROTOCOL: &[u8; 8] = b"PVHEAD01";
const RECORD: [u8; 20] = [0; 20];
const MAX_AGE: u64 = 6 * 3600;
const SEED_PORT: u16 = 47883;
pub const MAX_RECORD: usize = 8192;
pub const MAX_META: usize = 32 * 1024;

pub fn topic(key: &[u8; 32]) -> Id {
    MutableItem::target_from_key(key, Some(b"pengvin-release-peers-v1"))
}

pub fn dual_topic(key: &[u8; 32]) -> librqbit::dht::Id20 {
    librqbit::dht::Id20::from_bytes(topic(key).as_bytes()).expect("20-byte peer topic")
}

pub fn public(addr: SocketAddr) -> bool {
    if addr.port() < 1024 {
        return false;
    }
    match addr.ip().to_canonical() {
        IpAddr::V4(ip) => {
            let [a, b, _, _] = ip.octets();
            a != 0
                && a < 224
                && !ip.is_loopback()
                && !ip.is_private()
                && !ip.is_link_local()
                && !ip.is_documentation()
                && !(a == 100 && (64..128).contains(&b))
                && !(a == 198 && (18..=19).contains(&b))
                && !(a == 192 && b == 0)
        }
        IpAddr::V6(ip) => {
            ip.segments()[0] & 0xe000 == 0x2000
                && !ip.octets().starts_with(&[0x20, 0x01, 0x0d, 0xb8])
        }
    }
}

pub fn alternate(addresses: &[SocketAddr]) -> impl Iterator<Item = SocketAddr> {
    let mut v6 = addresses.iter().copied().filter(SocketAddr::is_ipv6);
    let mut v4 = addresses.iter().copied().filter(SocketAddr::is_ipv4);
    std::iter::from_fn(move || {
        let pair = [v6.next(), v4.next()];
        (pair != [None, None]).then_some(pair)
    })
    .flatten()
    .flatten()
}

pub async fn official(metadata: bool) -> Vec<SocketAddr> {
    let port = SEED_PORT + u16::from(metadata);
    match timeout(
        Duration::from_secs(2),
        tokio::net::lookup_host(("pengvin.dev", port)),
    )
    .await
    {
        Ok(Ok(addrs)) => {
            let addresses: Vec<_> = addrs.filter(|a| public(*a)).collect();
            alternate(&addresses).take(4).collect()
        }
        _ => Vec::new(),
    }
}

#[derive(Clone, Copy)]
pub enum Cache {
    Announcements,
    Downloads,
}

impl Cache {
    fn file(self) -> PathBuf {
        paths::cache_home().join(match self {
            Self::Announcements => "release-peers",
            Self::Downloads => "bundle-peers",
        })
    }

    fn entries(self) -> Vec<(u64, SocketAddr)> {
        let now = now();
        fs::read_to_string(self.file())
            .unwrap_or_default()
            .lines()
            .take(24)
            .filter_map(|line| {
                let (t, addr) = line.split_once(' ')?;
                let (t, addr) = (t.parse().ok()?, addr.parse().ok()?);
                (now.checked_sub(t)? < MAX_AGE && public(addr)).then_some((t, addr))
            })
            .collect()
    }

    pub fn recent(self) -> Vec<SocketAddr> {
        let addresses: Vec<_> = self.entries().into_iter().map(|(_, addr)| addr).collect();
        alternate(&addresses).collect()
    }

    pub fn remember(self, sources: impl IntoIterator<Item = SocketAddr>) -> Result<()> {
        let now = now();
        let mut kept = Vec::new();
        let fresh = sources.into_iter().filter(|a| public(*a)).map(|a| (now, a));
        for (time, addr) in fresh.chain(self.entries()) {
            if !kept
                .iter()
                .any(|&(_, a): &(_, SocketAddr)| a.ip() == addr.ip())
            {
                kept.push((time, addr));
                if kept.len() == 24 {
                    break;
                }
            }
        }
        fs::create_dir_all(paths::cache_home())?;
        let mut tmp = tempfile::NamedTempFile::new_in(paths::cache_home())?;
        for (time, addr) in kept {
            writeln!(tmp, "{time} {addr}")?;
        }
        tmp.persist(self.file())?;
        Ok(())
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Clone, Debug)]
pub struct Peer {
    pub address: SocketAddr,
    pub torrent: SocketAddr,
}

async fn request(addr: SocketAddr, hash: [u8; 20], limit: usize) -> Result<(u16, Vec<u8>)> {
    timeout(Duration::from_secs(3), async {
        let mut stream = TcpStream::connect(addr).await?;
        stream.set_nodelay(true)?;
        let mut query = [0; 28];
        query[..8].copy_from_slice(PROTOCOL);
        query[8..].copy_from_slice(&hash);
        stream.write_all(&query).await?;
        let port = stream.read_u16().await?;
        let len = stream.read_u16().await? as usize;
        ensure!(
            port >= 1024 && len > 0 && len <= limit,
            "invalid peer reply"
        );
        let mut data = vec![0; len];
        stream.read_exact(&mut data).await?;
        Ok((port, data))
    })
    .await?
}

pub async fn query(address: SocketAddr) -> Result<(Peer, SignedRecord)> {
    let (port, bytes) = request(address, RECORD, MAX_RECORD).await?;
    let torrent = SocketAddr::new(address.ip(), port);
    Ok((Peer { address, torrent }, SignedRecord::decode(&bytes)?))
}

pub async fn metainfo(address: SocketAddr, hash: &str) -> Result<Vec<u8>> {
    Ok(request(address, hex_decode_exact(hash)?, MAX_META).await?.1)
}

pub async fn serve(
    listener: TcpListener,
    port: u16,
    record: &SignedRecord,
    mut items: Vec<([u8; 20], Vec<u8>)>,
) -> Result<()> {
    items.push((RECORD, record.encode()?));
    let items = Arc::new(items);
    let mut active = JoinSet::new();
    loop {
        tokio::select! {
            Some(_) = active.join_next(), if !active.is_empty() => {},
            incoming = listener.accept(), if active.len() < 16 => {
                let (mut stream, _) = incoming?;
                let items = items.clone();
                active.spawn(async move {
                    let _ = timeout(Duration::from_secs(3), async {
                        let mut query = [0;28];
                        stream.read_exact(&mut query).await?;
                        if &query[..8] == PROTOCOL && let Some((_, bytes)) = items.iter().find(|(id,_)| query[8..] == *id) {
                            let mut response = Vec::with_capacity(bytes.len()+4);
                            response.extend(port.to_be_bytes());
                            response.extend((bytes.len() as u16).to_be_bytes());
                            response.extend(bytes);
                            stream.write_all(&response).await?;
                        }
                        std::io::Result::Ok(())
                    }).await;
                });
            }
        }
    }
}
