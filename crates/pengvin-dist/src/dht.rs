//! Ephemeral Mainline DHT (BEP-44) lookup, routing-table caching, and auto-republish.

use std::fs;
use std::net::SocketAddrV4;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use mainline::{DEFAULT_BOOTSTRAP_NODES, Dht, PutOutcome};
use tracing::warn;

use crate::manifest::{DHT_SALT, ReleaseManifest, SignedRecord};

const MAX_CACHED_NODES: usize = 128;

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

pub struct ResolvedRelease {
    pub record: SignedRecord,
    pub manifest: ReleaseManifest,
    /// True if a live DHT node answered with this (or a newer) release, false if offline/stale.
    pub confirmed_live: bool,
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

fn open_dht(config: &DhtConfig) -> Result<mainline::async_dht::AsyncDht> {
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

/// Queries Mainline DHT for the most recent BEP-44 release record signed by `expected_key`,
/// enforces strict Ed25519 verification + monotonic `seq` anti-downgrade against `cached`,
/// and republishes the winning record to keep the DHT's 2-hour TTL alive without a central server.
pub async fn resolve_release(
    expected_key: &[u8; 32],
    cached: Option<&SignedRecord>,
    config: &DhtConfig,
) -> Result<ResolvedRelease> {
    let dht = open_dht(config)?;

    let live_item = tokio::time::timeout(
        config.lookup_timeout,
        dht.get_mutable_most_recent(expected_key, Some(DHT_SALT)),
    )
    .await
    .ok()
    .flatten();

    if let Some(cache_path) = &config.cache_path {
        let routing = dht.to_bootstrap().await;
        save_cached_nodes(cache_path, &routing);
    }

    let cached_verified = cached.and_then(|rec| match rec.verify(expected_key) {
        Ok(manifest) => Some((rec.clone(), manifest)),
        Err(err) => {
            warn!("ignoring invalid cached BEP-44 record: {err:#}");
            None
        }
    });

    let live_verified = match live_item {
        Some(item) => {
            let rec = SignedRecord::from_mutable_item(&item);
            match rec.verify(expected_key) {
                Ok(manifest) => Some((rec, manifest)),
                Err(err) => {
                    warn!("ignoring invalid BEP-44 record from DHT: {err:#}");
                    None
                }
            }
        }
        None => None,
    };

    let (record, manifest, confirmed_live) = match (live_verified, cached_verified) {
        (Some((live, _)), Some((cached, _)))
            if live.seq == cached.seq && live.value != cached.value =>
        {
            bail!("conflicting release payload for seq {}", live.seq);
        }
        (Some((live, _)), Some((cached, manifest))) if live.seq < cached.seq => {
            (cached, manifest, false)
        }
        (Some((live, manifest)), _) => (live, manifest, true),
        (None, Some((cached, manifest))) => (cached, manifest, false),
        (None, None) => bail!("Could not check for updates. Check your connection and try again."),
    };
    let _ = tokio::time::timeout(
        Duration::from_secs(5),
        dht.put_mutable(record.to_mutable_item(), None),
    )
    .await;
    Ok(ResolvedRelease {
        record,
        manifest,
        confirmed_live,
        discovery: Some(dht),
    })
}

/// Publishes (or republishes) an already-signed BEP-44 record onto Mainline DHT.
pub async fn publish_record(
    record: &SignedRecord,
    config: &DhtConfig,
    torrents: &[(mainline::Id, u16)],
) -> Result<PutOutcome> {
    let dht = open_dht(config)?;
    let _ = tokio::time::timeout(Duration::from_secs(12), dht.bootstrapped()).await;
    for &(id, port) in torrents {
        tokio::time::timeout(Duration::from_secs(15), dht.announce_peer(id, Some(port)))
            .await
            .context("timed out announcing a download")?
            .context("could not announce a download")?;
    }
    let outcome = tokio::time::timeout(
        Duration::from_secs(20),
        dht.put_mutable(record.to_mutable_item(), None),
    )
    .await
    .context("timed out publishing BEP-44 record to Mainline DHT")?
    .map_err(|err| anyhow::anyhow!("publishing BEP-44 record to Mainline DHT failed: {err}"))?;
    if let Some(cache_path) = &config.cache_path {
        let routing = dht.to_bootstrap().await;
        save_cached_nodes(cache_path, &routing);
    }
    Ok(outcome)
}
