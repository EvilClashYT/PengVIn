use std::collections::HashSet;
use std::fs;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use futures_util::StreamExt;
use librqbit::dht::{Dht, DhtBuilder, DhtConfig, DhtPersistenceConfig, PersistentDht};
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, ManagedTorrent, PeerConnectionOptions,
    Session,
};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::timeout;

use crate::manifest::{BundleRef, LAUNCHER_IMAGE, ReleaseManifest, hex_encode, sha256_file};
use crate::peers::{self, Cache};
use crate::swarm::{self, SwarmConfig, TransferProgress};

pub struct Downloader<'a> {
    config: &'a SwarmConfig,
    session: Arc<Session>,
    network: Option<Dht>,
    staging: &'a Path,
    bundles: &'a Path,
}

impl Drop for Downloader<'_> {
    fn drop(&mut self) {
        if let Some(network) = &self.network {
            network.cancellation_token().cancel();
        }
        self.session.cancellation_token().cancel();
    }
}

async fn read_only_dht(config: &SwarmConfig) -> Option<Dht> {
    if config.loopback_only && config.bootstrap_override.is_empty() {
        return None;
    }
    let bootstrap =
        (!config.bootstrap_override.is_empty()).then(|| config.bootstrap_override.clone());
    if let Some(path) = &config.cache_path {
        let persisted = DhtPersistenceConfig {
            config_filename: Some(path.clone()),
            dump_interval: Some(Duration::from_secs(30)),
        };
        if let Ok(dht) =
            PersistentDht::create(persisted, None, false, bootstrap.clone(), None, None).await
        {
            return Some(dht);
        }
    }
    for addr in ["[::]:0", "0.0.0.0:0"] {
        let cfg = DhtConfig {
            bootstrap_addrs: bootstrap.clone(),
            listen_addr: addr.parse().ok(),
            ..Default::default()
        };
        if let Ok(dht) = DhtBuilder::with_config(cfg).await {
            return Some(dht);
        }
    }
    None
}

pub fn clean_staging(root: &Path, manifest: &ReleaseManifest) -> Result<()> {
    fs::create_dir_all(root)?;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            if !manifest
                .files()
                .any(|file| entry.file_name() == file.sha256.as_str())
            {
                fs::remove_dir_all(entry.path())?;
            }
        } else {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

fn verified_metadata(data: &[u8], file: &BundleRef) -> Option<Vec<u8>> {
    if data.len() > peers::MAX_META {
        return None;
    }
    let Ok(meta) = librqbit::torrent_from_bytes(data) else {
        return None;
    };
    let info = meta.info.data;
    let valid = hex_encode(&meta.info_hash.0) == file.ih
        && info.length == Some(file.bytes)
        && info.files.is_none()
        && info.symlink_path.is_none()
        && info.attr.as_ref().is_none_or(|a| a.as_ref() == b"x")
        && info
            .name
            .as_ref()
            .is_some_and(|n| n.as_ref() == file.name.as_bytes());
    valid.then(|| swarm::metainfo(meta.info.raw_bytes.as_ref()))
}

fn successful(handle: &ManagedTorrent) -> Vec<SocketAddr> {
    let Some(live) = handle.live() else {
        return vec![];
    };
    let stats = live
        .per_peer_stats_snapshot(serde_json::from_str(r#"{"state":"all"}"#).unwrap_or_default());
    let mut ranked = stats
        .peers
        .iter()
        .filter_map(|(addr, state)| {
            let checked = state.counters.downloaded_and_checked_pieces;
            (checked != 0).then_some((checked, addr.parse::<SocketAddr>().ok()?))
        })
        .collect::<Vec<_>>();
    ranked.sort_unstable_by(|a, b| b.cmp(a));
    ranked.into_iter().map(|(_, addr)| addr).collect()
}

const PEER_LIMIT: usize = 40;
const POOL_LIMIT: usize = 512;

struct Pool {
    tasks: JoinSet<()>,
    incoming: mpsc::Receiver<Vec<SocketAddr>>,
    seen: HashSet<SocketAddr>,
    addresses: Vec<SocketAddr>,
    per_family: [usize; 2],
    local: bool,
}

impl Pool {
    async fn new(client: &Downloader<'_>, file: &BundleRef) -> Result<Self> {
        let config = client.config;
        let (send, incoming) = mpsc::channel(32);
        let mut pool = Self {
            tasks: JoinSet::new(),
            incoming,
            seen: HashSet::new(),
            addresses: vec![],
            per_family: [0; 2],
            local: config.loopback_only,
        };
        if (config.sources.public
            || !config.sources.contacts.is_empty()
            || !config.responders.is_empty())
            && let Ok(listener) =
                tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await
            && let Ok(addr) = listener.local_addr()
        {
            let config = config.clone();
            let hash = crate::manifest::hex_decode_exact(&file.ih)?;
            pool.add(addr);
            pool.tasks.spawn(async move {
                let _ = crate::rendezvous::download(listener, config, hash).await;
            });
        }
        for peer in config
            .initial_peers
            .iter()
            .copied()
            .chain(config.responders.iter().map(|p| p.torrent))
        {
            if !pool.local || peer.ip().is_loopback() {
                pool.add(peer);
            }
        }
        if config.sources.public {
            for addr in Cache::Downloads.recent().into_iter().take(12) {
                pool.add(addr);
            }
            let tx = send.clone();
            pool.tasks.spawn(async move {
                let _ = tx.send(peers::official(false).await).await;
            });
        }
        if let Some(dht) = &config.discovery {
            let mut stream = dht.get_peers(file.ih.parse()?);
            let tx = send.clone();
            pool.tasks.spawn(async move {
                while let Some(batch) = stream.next().await {
                    if tx
                        .send(batch.into_iter().map(SocketAddr::V4).collect())
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            });
        }
        if let Some(dht) = &client.network {
            let mut stream = dht.get_peers(file.ih.parse()?, None);
            pool.tasks.spawn(async move {
                while let Some(peer) = stream.next().await {
                    if send.send(vec![peer]).await.is_err() {
                        break;
                    }
                }
            });
        }
        Ok(pool)
    }

    fn add(&mut self, addr: SocketAddr) {
        let addr = SocketAddr::new(addr.ip().to_canonical(), addr.port());
        let count = &mut self.per_family[usize::from(addr.is_ipv6())];
        if self.addresses.len() >= POOL_LIMIT
            || *count >= POOL_LIMIT - PEER_LIMIT
            || !self.seen.insert(addr)
        {
            return;
        }
        *count += 1;
        self.addresses.push(addr);
    }

    fn refresh(&mut self) {
        while let Ok(batch) = self.incoming.try_recv() {
            for addr in batch {
                if if self.local {
                    addr.ip().is_loopback()
                } else {
                    peers::public(addr)
                } {
                    self.add(addr);
                }
            }
        }
    }
}

fn options(addrs: &[SocketAddr]) -> AddTorrentOptions {
    AddTorrentOptions {
        overwrite: true,
        disable_trackers: true,
        initial_peers: Some(peers::alternate(addrs).collect()),
        peer_limit: Some(PEER_LIMIT),
        peer_opts: Some(PeerConnectionOptions {
            connect_timeout: Some(Duration::from_secs(4)),
            ..Default::default()
        }),
        ..Default::default()
    }
}

async fn magnet(session: Arc<Session>, link: String, peers: Vec<SocketAddr>) -> Option<Vec<u8>> {
    let opts = AddTorrentOptions {
        list_only: true,
        ..options(&peers)
    };
    let result = timeout(
        Duration::from_secs(8),
        session.add_torrent(AddTorrent::from_url(&link), Some(opts)),
    )
    .await
    .ok()?
    .ok()?;
    match result {
        AddTorrentResponse::ListOnly(info) => Some(info.torrent_bytes.to_vec()),
        _ => None,
    }
}

impl<'a> Downloader<'a> {
    pub async fn new(
        config: &'a SwarmConfig,
        staging: &'a Path,
        bundles: &'a Path,
    ) -> Result<Self> {
        fs::create_dir_all(bundles)?;
        let session = swarm::open_session(staging.into(), config, false).await?;
        let network = timeout(Duration::from_secs(1), read_only_dht(config))
            .await
            .ok()
            .flatten();
        Ok(Self {
            config,
            staging,
            bundles,
            session,
            network,
        })
    }

    pub async fn stop(self) {
        self.session.stop().await;
    }

    pub async fn download(
        &self,
        manifest: &ReleaseManifest,
        file: &BundleRef,
        mut report: impl FnMut(TransferProgress),
    ) -> Result<PathBuf> {
        if let Some(ready) = swarm::cached_bundle_if_valid(file, self.bundles) {
            report(progress(file, file.bytes));
            return Ok(ready);
        }
        let stage = self.staging.join(&file.sha256);
        fs::create_dir_all(&stage)?;
        let downloaded = stage.join(&file.name);
        if let Ok(meta) = downloaded.symlink_metadata() {
            ensure!(meta.is_file(), "invalid staged file");
        }
        report(progress(file, 0));
        let transfer = self.torrent(manifest, file, &stage, &mut report);
        let (torrent, good) = timeout(self.config.download_timeout, transfer)
            .await
            .context("download timed out")??;
        ensure!(
            downloaded.symlink_metadata()?.is_file() && verified_metadata(&torrent, file).is_some(),
            "invalid release file"
        );
        ensure!(
            sha256_file(&downloaded)? == (file.sha256.clone(), file.bytes),
            "download failed verification"
        );
        if file.name == LAUNCHER_IMAGE {
            fs::set_permissions(&downloaded, fs::Permissions::from_mode(0o755))?;
        }
        let final_path = self.bundles.join(&file.name);
        fs::rename(downloaded, &final_path)?;
        let temp = stage.join("verified.torrent");
        fs::write(&temp, &torrent)?;
        fs::rename(temp, swarm::torrent_sidecar_path(&final_path))?;
        if self.config.sources.public && !good.is_empty() {
            let _ = Cache::Downloads.remember(good);
        }
        let _ = fs::remove_dir_all(stage);
        report(progress(file, file.bytes));
        Ok(final_path)
    }

    async fn metadata(
        &self,
        manifest: &ReleaseManifest,
        file: &BundleRef,
        stage: &Path,
        pool: &mut Pool,
    ) -> Result<Vec<u8>> {
        let local = stage.join("metadata.torrent");
        if let Some(bytes) = manifest
            .inline_torrent(file)
            .and_then(|data| verified_metadata(&data, file))
        {
            return Ok(bytes);
        }
        if let Ok(bytes) = fs::read(&local)
            && let Some(bytes) = verified_metadata(&bytes, file)
        {
            return Ok(bytes);
        }
        let mut active = JoinSet::new();
        for peer in self.config.responders.iter().take(6) {
            let addr = peer.address;
            let hash = file.ih.clone();
            active.spawn(async move { peers::metainfo(addr, &hash).await.ok() });
        }
        let mut next = 0;
        let start = Instant::now();
        let mut tick = tokio::time::interval(Duration::from_millis(60));
        loop {
            tokio::select! {
                Some(response) = active.join_next(), if !active.is_empty() => {
                    if let Ok(Some(data)) = response && let Some(data) = verified_metadata(&data, file) {
                        fs::write(&local, &data)?;
                        return Ok(data);
                    }
                }
                _ = tick.tick() => {
                    pool.refresh();
                    if active.len() < 8 && next < pool.addresses.len() {
                        let end = (next + 24).min(pool.addresses.len());
                        active.spawn(magnet(self.session.clone(), file.magnet(), pool.addresses[next..end].to_vec()));
                        next = end;
                    }
                    if next > 0 && active.is_empty() && next == pool.addresses.len() && start.elapsed() >= Duration::from_secs(4) { next = 0; }
                }
            }
        }
    }

    async fn torrent(
        &self,
        manifest: &ReleaseManifest,
        file: &BundleRef,
        stage: &Path,
        report: &mut impl FnMut(TransferProgress),
    ) -> Result<(Vec<u8>, Vec<SocketAddr>)> {
        let mut pool = Pool::new(self, file).await?;
        let meta = timeout(
            self.config.stall_timeout,
            self.metadata(manifest, file, stage, &mut pool),
        )
        .await
        .context("No one shared the release metadata.")??;
        let mut last_progress = Instant::now();
        let mut last_bytes = 0;
        let mut tick = tokio::time::interval(Duration::from_millis(125));
        let mut rotated = 0;
        loop {
            pool.refresh();
            let assigned = pool.addresses.len();
            let mut addresses = pool.addresses.clone();
            if rotated < assigned {
                addresses.rotate_left(rotated);
            }
            let opts = AddTorrentOptions {
                output_folder: Some(stage.to_str().context("invalid staging path")?.to_owned()),
                ..options(&addresses)
            };
            let handle = self
                .session
                .add_torrent(AddTorrent::from_bytes(meta.clone()), Some(opts))
                .await?
                .into_handle()
                .context("missing transfer")?;
            let attempt = Instant::now();
            loop {
                tick.tick().await;
                pool.refresh();
                let stats = handle.stats();
                if matches!(
                    stats.state,
                    librqbit::TorrentStatsState::Initializing { .. }
                ) {
                    continue;
                }
                if let Some(error) = stats.error {
                    bail!("Could not download {}: {error}", file.name);
                }
                let (download_mbps, live_peers) = stats.live.as_ref().map_or((0.0, 0), |s| {
                    (s.download_speed.mbps, s.snapshot.peer_stats.live)
                });
                if stats.progress_bytes >= last_bytes && stats.progress_bytes < file.bytes {
                    report(TransferProgress {
                        download_mbps,
                        live_peers,
                        ..progress(file, stats.progress_bytes)
                    });
                }
                if stats.finished {
                    let good = successful(&handle);
                    self.session.delete(handle.id().into(), false).await?;
                    return Ok((meta, good));
                }
                if stats.progress_bytes > last_bytes {
                    last_bytes = stats.progress_bytes;
                    last_progress = Instant::now();
                }
                if last_progress.elapsed() >= self.config.stall_timeout {
                    bail!("No one shared {} in time. Try again later.", file.name);
                }
                let interval = if assigned == 0 {
                    Duration::ZERO
                } else if live_peers == 0 {
                    Duration::from_millis(1200)
                } else {
                    Duration::from_secs(8)
                };
                if pool.addresses.len() > assigned
                    && attempt.elapsed() >= interval
                    && last_progress.elapsed() >= interval
                {
                    self.session.delete(handle.id().into(), false).await?;
                    rotated = assigned;
                    break;
                }
            }
        }
    }
}

fn progress(file: &BundleRef, bytes: u64) -> TransferProgress {
    TransferProgress {
        downloaded_bytes: bytes,
        total_bytes: file.bytes,
        download_mbps: 0.0,
        live_peers: 0,
    }
}
