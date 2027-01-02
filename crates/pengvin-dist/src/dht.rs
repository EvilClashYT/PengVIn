use crate::{git::StoreLock, paths, peers};
use futures_util::StreamExt;
use std::collections::HashSet;
use std::fs;
use std::net::{SocketAddr, SocketAddrV4};
use std::path::Path;
use std::time::Duration;
use tokio::task::JoinSet;
use tokio::time::{Instant, sleep_until, timeout};

use anyhow::{Context, Result, bail, ensure};
use mainline::{DEFAULT_BOOTSTRAP_NODES, Dht, PutOutcome};

use crate::manifest::{DHT_SALT, ReleaseManifest, SignedRecord};

const MAX_CACHED_NODES: usize = 128;

#[derive(Clone)]
pub struct DhtConfig {
    pub cache_path: Option<std::path::PathBuf>,
    /// When non-empty, replaces public Mainline DHT bootstrap nodes (for local/testnet runs).
    pub bootstrap_override: Vec<String>,
    pub lookup_timeout: Duration,
}

impl Default for DhtConfig {
    fn default() -> Self {
        Self {
            cache_path: Some(crate::paths::dht_cache_path()),
            bootstrap_override: Vec::new(),
            lookup_timeout: Duration::from_secs(18),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Sources {
    pub contacts: Vec<SocketAddr>,
    pub public: bool,
    pub network: Option<mainline::async_dht::AsyncDht>,
}

impl Sources {
    pub(crate) fn new(public: bool, loopback: bool, contacts: Vec<SocketAddr>) -> Result<Self> {
        ensure!(
            !loopback || contacts.iter().all(|a| a.ip().is_loopback()),
            "Use local peers only."
        );
        Ok(Self {
            contacts,
            public,
            network: None,
        })
    }
}

#[derive(Clone)]
pub struct ResolvedRelease {
    pub record: SignedRecord,
    pub manifest: ReleaseManifest,
    pub confirmed_live: bool,
    pub peers: Vec<peers::Peer>,
    pub discovery: Option<mainline::async_dht::AsyncDht>,
}

fn load_cached_nodes(path: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    text.lines()
        .map(str::trim)
        .filter(|line| line.parse::<SocketAddrV4>().is_ok())
        .take(MAX_CACHED_NODES)
        .map(str::to_owned)
        .collect()
}

fn save_cached_nodes(path: &Path, nodes: &[String]) {
    let valid: Vec<&str> = nodes
        .iter()
        .map(String::as_str)
        .filter(|line| line.parse::<SocketAddrV4>().is_ok())
        .take(MAX_CACHED_NODES)
        .collect();
    if valid.is_empty() {
        return;
    }
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    if fs::write(&tmp, format!("{}\n", valid.join("\n"))).is_ok() {
        let _ = fs::rename(&tmp, path);
    }
}

pub(crate) fn open_dht(config: &DhtConfig) -> Result<mainline::async_dht::AsyncDht> {
    let mut builder = Dht::builder();
    if !config.bootstrap_override.is_empty() {
        builder.bootstrap(&config.bootstrap_override);
    } else {
        let mut nodes: Vec<String> = DEFAULT_BOOTSTRAP_NODES
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        if let Some(cache_path) = &config.cache_path {
            nodes.extend(load_cached_nodes(cache_path));
        }
        builder.bootstrap(&nodes);
    }
    let dht = builder
        .build()
        .context("starting ephemeral Mainline DHT client")?;
    Ok(dht.as_async())
}

pub fn known(key: &[u8; 32]) -> Result<Option<SignedRecord>> {
    let mut newest = None;
    for file in [paths::latest_record_path(), paths::discovered_record_path()] {
        if let Ok(record) = SignedRecord::load(&file)
            && record.verify(key).is_ok()
        {
            if let Some(previous) = &newest
                && !record.compare(previous)?.is_gt()
            {
                continue;
            }
            newest = Some(record);
        }
    }
    Ok(newest)
}

pub fn remember(record: &SignedRecord) -> Result<()> {
    let _lock = StoreLock::acquire(&paths::dist_dir().join("discovery.lock"))?;
    if let Some(previous) = known(&record.key)? {
        match record.compare(&previous)? {
            std::cmp::Ordering::Less => bail!("Only an older version is available."),
            std::cmp::Ordering::Equal => return Ok(()),
            std::cmp::Ordering::Greater => {}
        }
    }
    record.save(&paths::discovered_record_path())
}

pub async fn resolve_release(
    key: &[u8; 32],
    cached: Option<&SignedRecord>,
    config: &DhtConfig,
) -> Result<ResolvedRelease> {
    discover(key, cached, config, &Sources::default(), false, |_| Ok(())).await
}

async fn ipv6_contacts(topic: librqbit::dht::Id20) -> Vec<SocketAddr> {
    let Ok(network) = librqbit::dht::DhtState::new().await else {
        return Vec::new();
    };
    let _stop = network.cancellation_token().clone().drop_guard();
    let mut results = network.get_peers(topic, None);
    let mut addresses = Vec::new();
    let mut end = Instant::now() + Duration::from_secs(5);
    while let Ok(Some(addr)) = tokio::time::timeout_at(end, results.next()).await {
        if addr.is_ipv6() && peers::public(addr) && !addresses.contains(&addr) {
            if addresses.is_empty() {
                end = end.min(Instant::now() + Duration::from_millis(100));
            }
            addresses.push(addr);
            if addresses.len() == 8 {
                break;
            }
        }
    }
    addresses
}

pub async fn discover(
    key: &[u8; 32],
    cached: Option<&SignedRecord>,
    config: &DhtConfig,
    sources: &Sources,
    quick: bool,
    mut notify: impl FnMut(&ResolvedRelease) -> Result<()>,
) -> Result<ResolvedRelease> {
    let mut deadline = Instant::now() + config.lookup_timeout;
    let mut jobs = JoinSet::new();
    let mut opening = JoinSet::new();
    if let Some(network) = sources.network.clone() {
        opening.spawn(async move { Some(network) });
    } else if config.cache_path.is_some() || !config.bootstrap_override.is_empty() {
        let config = config.clone();
        opening.spawn(async move {
            tokio::task::spawn_blocking(move || open_dht(&config))
                .await
                .ok()
                .and_then(Result::ok)
        });
    }
    let mut candidates = sources.contacts.clone();
    let mut lookups = JoinSet::new();
    let ipv6_at = Instant::now() + Duration::from_millis(700);
    let mut fallback = sources.public;
    if sources.public {
        candidates.extend(peers::Cache::Announcements.recent().into_iter().take(6));
        lookups.spawn(peers::official(true));
    }
    let mut queried = HashSet::new();
    let mut discovery = None;
    let mut announcements: Option<mainline::async_dht::GetStream<mainline::MutableItem>> = None;
    let mut contacts: Option<mainline::async_dht::GetStream<Vec<SocketAddrV4>>> = None;
    let mut best: Option<ResolvedRelease> = None;
    let cached = cached.filter(|item| item.verify(key).is_ok());
    loop {
        for addr in candidates.drain(..) {
            let limit = if addr.is_ipv6() { 32 } else { 24 };
            if queried.len() < limit && queried.insert(addr) {
                jobs.spawn(async move {
                    peers::query(addr)
                        .await
                        .ok()
                        .map(|(peer, r)| (Some(peer), r))
                });
            }
        }
        let active = !jobs.is_empty()
            || !lookups.is_empty()
            || (fallback && best.is_none())
            || !opening.is_empty()
            || announcements.is_some()
            || contacts.is_some();
        if !active || Instant::now() >= deadline {
            break;
        }
        let incoming = tokio::select! {
            _ = sleep_until(deadline) => break,
            Some(result) = opening.join_next(), if !opening.is_empty() => {
                if let Ok(Some(dht)) = result {
                    announcements = Some(dht.get_mutable(key, Some(DHT_SALT), None));
                    if sources.public || !config.bootstrap_override.is_empty() {
                        contacts = Some(dht.get_peers(peers::topic(key)));
                    }
                    discovery = Some(dht);
                }
                continue;
            }
            _ = sleep_until(ipv6_at), if fallback && best.is_none() => {
                fallback = false;
                lookups.spawn(ipv6_contacts(peers::dual_topic(key)));
                continue;
            }
            Some(result) = lookups.join_next(), if !lookups.is_empty() => {
                if let Ok(addrs) = result { candidates.extend(addrs); }
                continue;
            }
            item = async { announcements.as_mut().unwrap().next().await }, if announcements.is_some() => {
                let Some(item) = item else { announcements = None; continue; };
                Some((None, SignedRecord::from_mutable_item(&item)))
            }
            batch = async { contacts.as_mut().unwrap().next().await }, if contacts.is_some() => {
                let Some(batch) = batch else { contacts = None; continue; };
                candidates.extend(batch.into_iter().map(SocketAddr::V4).filter(|addr| {
                    if sources.public { peers::public(*addr) } else { addr.ip().is_loopback() }
                }));
                continue;
            }
            Some(result) = jobs.join_next(), if !jobs.is_empty() => result.ok().flatten(),
        };
        let Some((peer, record)) = incoming else {
            continue;
        };
        if let Some(previous) = &best
            && previous.record == record
            && peer.is_none()
        {
            continue;
        }
        let Ok(manifest) = record.verify(key) else {
            continue;
        };
        if let Some(local) = cached
            && record.compare(local)?.is_lt()
        {
            continue;
        }
        if let Some(previous) = &mut best {
            match record.compare(&previous.record)? {
                std::cmp::Ordering::Less => continue,
                std::cmp::Ordering::Equal => {
                    if let Some(peer) = peer {
                        previous.peers.push(peer);
                    }
                    continue;
                }
                std::cmp::Ordering::Greater => {}
            }
        }
        let found = ResolvedRelease {
            record,
            manifest,
            confirmed_live: true,
            peers: peer.into_iter().collect(),
            discovery: discovery.clone(),
        };
        notify(&found)?;
        if quick && best.is_none() {
            deadline = deadline.min(Instant::now() + Duration::from_millis(350));
        }
        best = Some(found);
    }
    if let Some(net) = &discovery
        && let Some(path) = &config.cache_path
        && let Ok(nodes) = timeout(Duration::from_millis(75), net.to_bootstrap()).await
    {
        save_cached_nodes(path, &nodes);
    }
    if let Some(mut best) = best {
        best.discovery = discovery;
        if sources.public && !best.peers.is_empty() {
            let _ =
                peers::Cache::Announcements.remember(best.peers.iter().map(|peer| peer.address));
        }
        return Ok(best);
    }
    if let Some(cached) = cached {
        return Ok(ResolvedRelease {
            record: cached.clone(),
            manifest: cached.verify(key)?,
            confirmed_live: false,
            peers: vec![],
            discovery,
        });
    }
    bail!("Could not check for updates. Check your connection and try again.")
}

pub async fn announce(
    dht: &mainline::async_dht::AsyncDht,
    record: &SignedRecord,
    config: &DhtConfig,
    torrents: &[(mainline::Id, u16)],
) -> Result<PutOutcome> {
    let _ = timeout(Duration::from_secs(12), dht.bootstrapped()).await;
    let share = async {
        for &(id, port) in torrents {
            timeout(Duration::from_secs(15), dht.announce_peer(id, Some(port)))
                .await
                .context("timed out announcing a download")?
                .context("could not announce a download")?;
        }
        anyhow::Ok(())
    };
    let post = async {
        timeout(
            Duration::from_secs(20),
            dht.put_mutable(record.to_mutable_item(), None),
        )
        .await
        .context("timed out publishing BEP-44 record to Mainline DHT")?
        .map_err(|err| anyhow::anyhow!("publishing BEP-44 record to Mainline DHT failed: {err}"))
    };
    let (shared, result) = tokio::join!(share, post);
    if let Some(cache_path) = &config.cache_path {
        save_cached_nodes(cache_path, &dht.to_bootstrap().await);
    }
    shared?;
    result
}

pub async fn publish_record(
    record: &SignedRecord,
    config: &DhtConfig,
    torrents: &[(mainline::Id, u16)],
) -> Result<PutOutcome> {
    announce(&open_dht(config)?, record, config, torrents).await
}
