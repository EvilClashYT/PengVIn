use std::collections::VecDeque;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use futures_util::{StreamExt, stream::FuturesUnordered};
use librqbit_utp::{SocketOpts, UtpSocketUdp, UtpStream};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt, copy_bidirectional_with_sizes};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::{Instant, timeout};

use crate::manifest::{SignedRecord, hex_decode_exact};
use crate::{peers, swarm::SwarmConfig};

type Hash = [u8; 20];
const VERSION: &[u8; 8] = b"PVMATCH1";
const SETUP: Duration = Duration::from_secs(5);
const HEARTBEAT: Duration = Duration::from_secs(15);
const CAPACITY: usize = 64;

#[derive(Serialize, Deserialize)]
enum Request {
    Share(Vec<Hash>),
    Find(Hash),
}

#[derive(Serialize, Deserialize)]
struct Introduction {
    hash: Hash,
    addr: SocketAddr,
    ticket: [u8; 16],
}

async fn send(stream: &mut UtpStream, value: impl Serialize) -> Result<()> {
    let data = serde_json::to_vec(&value)?;
    stream.write_u16(data.len().try_into()?).await?;
    stream.write_all(&data).await?;
    Ok(())
}

async fn receive<T: DeserializeOwned>(stream: &mut UtpStream) -> Result<T> {
    let len = usize::from(stream.read_u16().await?);
    ensure!(len <= 512, "oversized introduction");
    let mut data = [0; 512];
    stream.read_exact(&mut data[..len]).await?;
    Ok(serde_json::from_slice(&data[..len])?)
}

fn allowed(addr: SocketAddr, local: bool) -> bool {
    if local {
        addr.ip().is_loopback() && addr.port() >= 1024
    } else {
        peers::public(addr)
    }
}

fn options() -> SocketOpts {
    SocketOpts {
        max_live_vsocks: NonZeroUsize::new(CAPACITY + 32),
        vsock_rx_bufsize_bytes: NonZeroUsize::new(128 * 1024),
        vsock_tx_bufsize_bytes_initial: NonZeroUsize::new(64 * 1024),
        disable_nagle: true,
        vsock_tx_bufsize_bytes_max: NonZeroUsize::new(256 * 1024),
        remote_inactivity_timeout: Some(HEARTBEAT * 3),
        dont_wait_for_lastack: true,
        ..Default::default()
    }
}

struct Offer {
    hashes: Vec<Hash>,
    addr: SocketAddr,
    calls: mpsc::Sender<Introduction>,
}

#[derive(Default)]
struct Directory(Mutex<VecDeque<Offer>>);

impl Directory {
    fn register(
        &self,
        addr: SocketAddr,
        hashes: Vec<Hash>,
    ) -> Result<mpsc::Receiver<Introduction>> {
        let mut offers = self.0.lock().unwrap();
        offers.retain(|o| !o.calls.is_closed() && o.addr != addr);
        ensure!(
            offers.len() < CAPACITY
                && offers.iter().filter(|o| o.addr.ip() == addr.ip()).count() < 4,
            "directory full"
        );
        let (calls, incoming) = mpsc::channel(2);
        offers.push_back(Offer {
            hashes,
            addr,
            calls,
        });
        Ok(incoming)
    }

    fn pair(&self, hash: Hash, addr: SocketAddr) -> Result<Option<Introduction>> {
        let mut ticket = [0; 16];
        getrandom::fill(&mut ticket).map_err(|err| anyhow::anyhow!("connection ticket: {err}"))?;
        let mut offers = self.0.lock().unwrap();
        for _ in 0..offers.len() {
            let offer = offers.pop_front().unwrap();
            if offer.calls.is_closed() {
                continue;
            }
            let peer = offer.addr;
            let matched = addr != peer
                && addr.is_ipv4() == peer.is_ipv4()
                && offer.hashes.contains(&hash)
                && offer
                    .calls
                    .try_send(Introduction { hash, addr, ticket })
                    .is_ok();
            offers.push_back(offer);
            if matched {
                return Ok(Some(Introduction {
                    hash,
                    addr: peer,
                    ticket,
                }));
            }
        }
        Ok(None)
    }
}

async fn introduce(
    mut stream: UtpStream,
    directory: Arc<Directory>,
    release: Arc<Vec<Hash>>,
) -> Result<()> {
    let addr = stream.remote_addr();
    let request: Request = timeout(SETUP, async {
        let mut version = [0; 8];
        stream.read_exact(&mut version).await?;
        ensure!(&version == VERSION, "unknown introduction");
        receive(&mut stream).await
    })
    .await??;
    match request {
        Request::Find(hash) => {
            let pair = directory.pair(hash, addr)?;
            timeout(SETUP, async {
                send(&mut stream, pair).await?;
                stream.shutdown().await?;
                anyhow::Ok(())
            })
            .await??;
        }
        Request::Share(hashes) => {
            ensure!(
                (1..=3).contains(&hashes.len()) && hashes.iter().all(|h| release.contains(h)),
                "unknown release"
            );
            let mut incoming = directory.register(addr, hashes)?;
            loop {
                let next = tokio::select! {
                    _ = stream.read_u8() => break,
                    call = timeout(HEARTBEAT, incoming.recv()) => match call {
                        Ok(None) => break,
                        Ok(Some(call)) => Some(call),
                        Err(_) => None,
                    }
                };
                timeout(SETUP, send(&mut stream, next)).await??;
            }
        }
    }
    Ok(())
}

async fn request(
    socket: &Arc<UtpSocketUdp>,
    addr: SocketAddr,
    request: Request,
) -> Result<UtpStream> {
    let mut stream = socket.connect(addr).await?;
    stream.write_all(VERSION).await?;
    send(&mut stream, request).await?;
    Ok(stream)
}

async fn handshake(reader: &mut (impl AsyncRead + Unpin), hash: Hash) -> Result<[u8; 68]> {
    let mut hello = [0; 68];
    reader.read_exact(&mut hello).await?;
    ensure!(
        &hello[..20] == b"\x13BitTorrent protocol" && hello[28..48] == hash,
        "wrong torrent"
    );
    Ok(hello)
}

async fn call(socket: Arc<UtpSocketUdp>, pair: Introduction, port: u16) -> Result<()> {
    let (mut peer, mut torrent) = timeout(SETUP, async {
        let mut peer = loop {
            if let Ok(result) = timeout(Duration::from_millis(650), socket.connect(pair.addr)).await
            {
                break result?;
            }
        };
        peer.write_all(&pair.ticket).await?;
        let hello = handshake(&mut peer, pair.hash).await?;
        let mut torrent = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
        torrent.set_nodelay(true)?;
        torrent.write_all(&hello).await?;
        anyhow::Ok((peer, torrent))
    })
    .await??;
    copy_bidirectional_with_sizes(&mut peer, &mut torrent, 8192, 64 * 1024).await?;
    Ok(())
}

async fn offer(
    socket: Arc<UtpSocketUdp>,
    contact: SocketAddr,
    hashes: Vec<Hash>,
    port: u16,
    local: bool,
) {
    let mut retries = tokio::time::interval(Duration::from_secs(45));
    retries.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut calls = JoinSet::new();
    let mut recent = VecDeque::new();
    loop {
        retries.tick().await;
        let Ok(Ok(mut stream)) = timeout(
            SETUP,
            request(&socket, contact, Request::Share(hashes.clone())),
        )
        .await
        else {
            continue;
        };
        while let Ok(Ok(next)) =
            timeout(HEARTBEAT * 3, receive::<Option<Introduction>>(&mut stream)).await
        {
            while calls.try_join_next().is_some() {}
            recent.retain(|time: &Instant| time.elapsed() < Duration::from_secs(10));
            if let Some(pair) = next
                && recent.len() < 12
                && calls.len() < 4
                && hashes.contains(&pair.hash)
                && allowed(pair.addr, local)
            {
                recent.push_back(Instant::now());
                calls.spawn(call(socket.clone(), pair, port));
            }
        }
    }
}

async fn contacts(config: &SwarmConfig) -> Vec<SocketAddr> {
    let mut peers = config.sources.contacts.clone();
    peers.extend(config.responders.iter().map(|p| p.address));
    if config.sources.public && !config.loopback_only {
        peers.extend(peers::official(true).await);
        peers.extend(peers::Cache::Announcements.recent());
    }
    let mut selected = Vec::new();
    for peer in peers::alternate(&peers) {
        if allowed(peer, config.loopback_only) && !selected.contains(&peer) {
            selected.push(peer);
            if selected.len() == 4 {
                break;
            }
        }
    }
    selected
}

pub async fn seed(
    bind: SocketAddr,
    port: u16,
    config: SwarmConfig,
    record: SignedRecord,
    hashes: Vec<Hash>,
    network: Option<librqbit::dht::Dht>,
) -> Result<()> {
    let opts = options();
    let _stop = opts.cancellation_token.clone().drop_guard();
    let socket = UtpSocketUdp::new_udp_with_opts(bind, opts, Default::default()).await?;
    let directory = Arc::new(Directory::default());
    let release = Arc::new(
        record
            .verify(&record.key)?
            .files()
            .map(|f| hex_decode_exact(&f.ih))
            .collect::<Result<Vec<_>>>()?,
    );
    let register = async {
        let mut offers = JoinSet::new();
        let mut known = contacts(&config).await;
        for &addr in &known {
            if addr != bind {
                offers.spawn(offer(
                    socket.clone(),
                    addr,
                    hashes.clone(),
                    port,
                    config.loopback_only,
                ));
            }
        }
        if config.sources.public
            && let Some(dht) = network
        {
            let mut stream = dht.get_peers(peers::dual_topic(&record.key), Some(bind.port()));
            let mut next_check = Instant::now();
            while let Some(addr) = stream.next().await {
                if known.len() >= 6
                    || Instant::now() < next_check
                    || !peers::public(addr)
                    || known.contains(&addr)
                {
                    continue;
                }
                next_check = Instant::now() + Duration::from_secs(5);
                if let Ok((_, remote)) = peers::query(addr).await
                    && remote == record
                {
                    known.push(addr);
                    offers.spawn(offer(socket.clone(), addr, hashes.clone(), port, false));
                }
            }
        }
        std::future::pending::<()>().await;
    };
    let listen = async {
        let mut active = JoinSet::new();
        loop {
            while active.try_join_next().is_some() {}
            if active.len() >= CAPACITY + 16 {
                active.join_next().await;
            }
            let stream = socket.accept().await?;
            if allowed(stream.remote_addr(), config.loopback_only) {
                active.spawn(introduce(stream, directory.clone(), release.clone()));
            }
        }
    };
    tokio::select! {
        result = listen => result,
        _ = register => Ok(()),
    }
}

async fn connect(
    contact: SocketAddr,
    hash: Hash,
    local: bool,
) -> Result<(UtpStream, tokio_util::sync::DropGuard)> {
    let bind = match (local, contact.is_ipv4()) {
        (true, true) => (Ipv4Addr::LOCALHOST, 0).into(),
        (true, false) => (Ipv6Addr::LOCALHOST, 0).into(),
        (false, true) => (Ipv4Addr::UNSPECIFIED, 0).into(),
        (false, false) => (Ipv6Addr::UNSPECIFIED, 0).into(),
    };
    let mut opts = options();
    opts.max_live_vsocks = NonZeroUsize::new(6);
    opts.vsock_rx_bufsize_bytes = NonZeroUsize::new(512 * 1024);
    let guard = opts.cancellation_token.clone().drop_guard();
    let socket = UtpSocketUdp::new_udp_with_opts(bind, opts, Default::default()).await?;
    let mut stream = request(&socket, contact, Request::Find(hash)).await?;
    let pair = receive::<Option<Introduction>>(&mut stream)
        .await?
        .context("no peer available")?;
    ensure!(
        pair.hash == hash && allowed(pair.addr, local),
        "invalid introduction"
    );
    let accept = async {
        loop {
            let mut peer = socket.accept().await?;
            let from = peer.remote_addr();
            if from.ip() == pair.addr.ip() && allowed(from, local) {
                let mut ticket = [0; 16];
                peer.read_exact(&mut ticket).await?;
                ensure!(ticket == pair.ticket, "wrong connection ticket");
                return anyhow::Ok(peer);
            }
        }
    };
    tokio::pin!(accept);
    let peer = tokio::select! {
        result = &mut accept => result?,
        _ = socket.connect(pair.addr) => accept.await?,
    };
    Ok((peer, guard))
}

pub async fn download(listener: TcpListener, config: SwarmConfig, hash: Hash) -> Result<()> {
    let contacts = contacts(&config).await;
    loop {
        let (mut torrent, _) = listener.accept().await?;
        let Ok(Ok(hello)) = timeout(SETUP, handshake(&mut torrent, hash)).await else {
            continue;
        };
        torrent.set_nodelay(true)?;
        let mut attempts = contacts
            .iter()
            .map(|&addr| connect(addr, hash, config.loopback_only))
            .collect::<FuturesUnordered<_>>();
        let Ok(Some((mut peer, _guard))) = timeout(
            SETUP,
            attempts
                .by_ref()
                .filter_map(|res| std::future::ready(res.ok()))
                .next(),
        )
        .await
        else {
            continue;
        };
        drop(attempts);
        if peer.write_all(&hello).await.is_ok() {
            let _ = copy_bidirectional_with_sizes(&mut torrent, &mut peer, 8192, 64 * 1024).await;
        }
    }
}
