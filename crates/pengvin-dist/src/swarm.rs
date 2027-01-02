use std::fs;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::peers;
use anyhow::{Context, Result, bail, ensure};
use librqbit::dht::DhtPersistenceConfig;
use librqbit::limits::LimitsConfig;
use librqbit::spawn_utils::BlockingSpawner;
use librqbit::{
    AddTorrent, AddTorrentOptions, CreateTorrentOptions, DhtSessionConfig, ListenerMode,
    ListenerOptions, Session, SessionOptions, create_torrent,
};
use tracing::{info, warn};

use crate::dht::{self, DhtConfig, Sources};
use crate::manifest::{BundleRef, LAUNCHER_IMAGE, SignedRecord, hex_encode, sha256_file};

/// Default upload cap while seeding (512 KiB/s ≈ 4 Mbps) so builds and launcher sessions never saturate home uplinks.
pub const DEFAULT_UPLOAD_CAP_BYTES_PER_SEC: u32 = 512 * 1024;
/// Maximum time without metadata or download progress before giving up on a bundle transfer.
pub const DEFAULT_STALL_TIMEOUT: Duration = Duration::from_secs(120);
/// Hard cap for any single bundle download (including magnet metadata discovery).
pub const DEFAULT_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Clone)]
pub struct SwarmConfig {
    pub cache_path: Option<PathBuf>,
    pub seed_progress: Option<fn(&SeedProgress)>,
    pub upload_limit_bps: Option<NonZeroU32>,
    /// Override Mainline DHT bootstrap nodes (for local/testnet runs).
    pub bootstrap_override: Vec<String>,
    /// Optional explicit initial peers (for LAN / test runs).
    pub initial_peers: Vec<SocketAddr>,
    pub discovery: Option<mainline::async_dht::AsyncDht>,
    pub sources: Sources,
    pub responders: Vec<peers::Peer>,
    /// Optional explicit listen port (0 = ephemeral random port).
    pub listen_port: Option<u16>,
    pub contact_port: Option<u16>,
    /// Bind loopback only (for isolated local tests).
    pub loopback_only: bool,
    /// Opt-in UPnP port forwarding (disabled by default so client sessions never modify router mappings).
    pub enable_upnp: bool,
    /// Maximum time waiting for metadata or transfer progress before aborting.
    pub stall_timeout: Duration,
    /// Hard upper bound for a single bundle transfer (metadata discovery + download).
    pub download_timeout: Duration,
}

impl Default for SwarmConfig {
    fn default() -> Self {
        Self {
            cache_path: Some(crate::paths::rqbit_dht_cache_path()),
            seed_progress: None,
            upload_limit_bps: NonZeroU32::new(DEFAULT_UPLOAD_CAP_BYTES_PER_SEC),
            bootstrap_override: Vec::new(),
            initial_peers: Vec::new(),
            discovery: None,
            sources: Sources::default(),
            responders: Vec::new(),
            listen_port: None,
            contact_port: None,
            loopback_only: false,
            enable_upnp: false,
            stall_timeout: DEFAULT_STALL_TIMEOUT,
            download_timeout: DEFAULT_DOWNLOAD_TIMEOUT,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SeedFile {
    pub name: String,
    pub size: u64,
    pub connections: u32,
    pub uploaded_bytes: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Discovery {
    #[default]
    Connecting,
    Announced,
    Retrying,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SeedProgress {
    pub release: i64,
    pub files: Vec<SeedFile>,
    pub checking: bool,
    pub connections: u32,
    pub bytes_per_second: u64,
    pub uploaded_bytes: u64,
    pub discovery: Discovery,
}

impl SeedProgress {
    fn snapshot(session: &Session, release: i64, discovery: Discovery) -> Self {
        let stats = session.stats_snapshot();
        let (files, checking) = session.with_torrents(|torrents| {
            let mut files = Vec::new();
            let mut checking = false;
            for (_, torrent) in torrents {
                let stats = torrent.stats();
                checking |= matches!(
                    stats.state,
                    librqbit::TorrentStatsState::Initializing { .. }
                );
                if stats.finished
                    && let Some(live) = stats.live
                {
                    files.push(SeedFile {
                        name: torrent.name().unwrap_or_default(),
                        size: stats.total_bytes,
                        connections: live.snapshot.peer_stats.live,
                        uploaded_bytes: stats.uploaded_bytes,
                    });
                }
            }
            files.sort_by(|a, b| a.name.cmp(&b.name));
            (files, checking)
        });
        Self {
            release,
            files,
            checking,
            connections: stats.peers.live,
            bytes_per_second: if stats.peers.live == 0 {
                0
            } else {
                stats.upload_speed.as_bytes()
            },
            uploaded_bytes: stats.counters.uploaded_bytes,
            discovery,
        }
    }
}

async fn upload_limits(session: &Session) -> std::io::Result<()> {
    use std::os::fd::AsFd;
    use tokio::io::AsyncReadExt;
    let stdin = std::io::stdin().as_fd().try_clone_to_owned()?;
    let mut limits = tokio::net::unix::pipe::Receiver::from_owned_fd(stdin)?;
    loop {
        let kib = limits.read_u32().await?;
        session
            .ratelimits
            .set_upload_bps(NonZeroU32::new(kib.saturating_mul(1024)));
    }
}

#[derive(Debug, Clone, Copy)]
pub struct TransferProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub download_mbps: f64,
    pub live_peers: u32,
}

/// Deterministic piece length chosen from bundle size so smaller deltas stream fast over P2P.
pub fn piece_length_for_size(bytes: u64) -> u32 {
    if bytes <= 16 << 20 {
        256 * 1024
    } else if bytes <= 64 << 20 {
        512 * 1024
    } else {
        1024 * 1024
    }
}

pub async fn create_bundle_torrent(bundle_path: &Path) -> Result<(Vec<u8>, String)> {
    let meta =
        fs::metadata(bundle_path).with_context(|| format!("stat {}", bundle_path.display()))?;
    ensure!(
        meta.is_file() && meta.len() > 0,
        "bundle {} is missing or empty",
        bundle_path.display()
    );
    let name = bundle_path
        .file_name()
        .and_then(|n| n.to_str())
        .context("bundle filename must be valid UTF-8")?;
    let piece_length = piece_length_for_size(meta.len());
    let spawner = BlockingSpawner::new(1);
    let mut result = create_torrent(
        bundle_path,
        CreateTorrentOptions {
            name: Some(name),
            trackers: Vec::new(),
            piece_length: Some(piece_length),
        },
        &spawner,
    )
    .await
    .context("creating torrent metainfo for bundle")?;
    if name == LAUNCHER_IMAGE {
        result.meta.info.data.attr = Some(b"x"[..].into());
    }
    let bytes = result.as_bytes()?;
    let ih = hex_encode(&librqbit::torrent_from_bytes(&bytes)?.info_hash.0);
    Ok((bytes.to_vec(), ih))
}

pub(crate) fn metainfo(info: &[u8]) -> Vec<u8> {
    [b"d4:info".as_slice(), info, b"e"].concat()
}

pub(crate) async fn open_session(
    output_folder: PathBuf,
    config: &SwarmConfig,
    seed: bool,
) -> Result<Arc<Session>> {
    if !config.loopback_only
        && let Ok(session) = start_session(output_folder.clone(), config, seed, false, true).await
    {
        return Ok(session);
    }
    if let Ok(session) = start_session(output_folder.clone(), config, seed, true, true).await {
        return Ok(session);
    }
    start_session(output_folder, config, seed, config.loopback_only, false).await
}

async fn start_session(
    output_folder: PathBuf,
    config: &SwarmConfig,
    seed: bool,
    ipv4_only: bool,
    udp: bool,
) -> Result<Arc<Session>> {
    fs::create_dir_all(&output_folder)
        .with_context(|| format!("creating {}", output_folder.display()))?;

    let dht = if !udp || !seed || (config.loopback_only && config.bootstrap_override.is_empty()) {
        None
    } else {
        let persistence = config.cache_path.as_ref().map(|path| {
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            DhtPersistenceConfig {
                dump_interval: Some(Duration::from_secs(30)),
                config_filename: Some(path.clone()),
            }
        });
        let bootstrap_addrs =
            (!config.bootstrap_override.is_empty()).then(|| config.bootstrap_override.clone());
        Some(DhtSessionConfig {
            bootstrap_addrs,
            port: None,
            persistence,
        })
    };

    let listen_addr: SocketAddr = if config.loopback_only {
        (Ipv4Addr::LOCALHOST, config.listen_port.unwrap_or(0)).into()
    } else {
        (Ipv6Addr::UNSPECIFIED, config.listen_port.unwrap_or(0)).into()
    };

    let opts = SessionOptions {
        dht,
        disable_upload: !seed,
        disable_trackers: true,
        fastresume: false,
        persistence: None,
        listen: (seed || udp).then_some(ListenerOptions {
            mode: if !seed {
                ListenerMode::UtpOnly
            } else if !udp || config.loopback_only {
                ListenerMode::TcpOnly
            } else {
                ListenerMode::TcpAndUtp
            },
            listen_addr,
            enable_upnp_port_forwarding: seed && config.enable_upnp && !config.loopback_only,
            ipv4_only,
            ..Default::default()
        }),
        ratelimits: LimitsConfig {
            upload_bps: config.upload_limit_bps,
            download_bps: None,
        },
        ipv4_only,
        disable_local_service_discovery: !seed || !udp || config.loopback_only,
        client_name_and_version: Some(format!("PengVIn/{}", env!("CARGO_PKG_VERSION"))),
        ..Default::default()
    };

    Session::new_with_opts(output_folder, opts)
        .await
        .context("starting ephemeral BitTorrent session")
}

/// Checks if `bundles_dir/<bundle.name>` already exists and matches `bundle.bytes` and `bundle.sha256`.
pub fn cached_bundle_if_valid(bundle: &BundleRef, bundles_dir: &Path) -> Option<PathBuf> {
    let path = bundles_dir.join(&bundle.name);
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.file_type().is_file() || meta.len() != bundle.bytes {
        return None;
    }
    let (sha, len) = sha256_file(&path).ok()?;
    (len == bundle.bytes && sha == bundle.sha256).then_some(path)
}

pub fn torrent_sidecar_path(bundle_path: &Path) -> PathBuf {
    let mut name = bundle_path.as_os_str().to_os_string();
    name.push(".torrent");
    PathBuf::from(name)
}

async fn serve_verified_bundle(
    session: &Arc<Session>,
    bundle_path: &Path,
    expected_ih: &str,
) -> Result<Vec<u8>> {
    let parent = bundle_path
        .parent()
        .context("bundle path has no parent directory")?;
    let sidecar = torrent_sidecar_path(bundle_path);
    let bytes = if let Ok(file) = fs::symlink_metadata(&sidecar)
        && file.is_file()
        && file.len() <= peers::MAX_META as u64
        && let Ok(bytes) = fs::read(&sidecar)
        && let Ok(meta) = librqbit::torrent_from_bytes(&bytes)
        && hex_encode(&meta.info_hash.0) == expected_ih
    {
        metainfo(meta.info.raw_bytes.as_ref())
    } else {
        let (bytes, ih) = create_bundle_torrent(bundle_path).await?;
        ensure!(
            ih == expected_ih,
            "torrent does not match the signed release: {}",
            bundle_path.display()
        );
        bytes
    };
    session
        .add_torrent(
            AddTorrent::from_bytes(bytes.clone()),
            Some(AddTorrentOptions {
                overwrite: true,
                disable_trackers: true,
                output_folder: Some(parent.to_str().context("non-UTF-8 bundle dir")?.to_owned()),
                ..Default::default()
            }),
        )
        .await
        .with_context(|| format!("serving {}", bundle_path.display()))?
        .into_handle()
        .context("unexpected list-only torrent")?;
    Ok(bytes)
}

/// Seeds the cached verified bundle(s) and periodically republishes the signed BEP-44 record
/// until `watch_pid` exits or `SIGTERM`/`SIGINT` arrives. Guaranteed ephemeral — exits cleanly.
pub async fn run_ephemeral_seeder(
    bundles: &[(PathBuf, String)],
    record: Option<&SignedRecord>,
    swarm_config: &SwarmConfig,
    dht_config: &DhtConfig,
    watch_pid: Option<u32>,
    republish_interval: Duration,
    changed: impl Future<Output = ()>,
) -> Result<bool> {
    if bundles.is_empty() {
        return Ok(false);
    }
    let output_dir = bundles[0]
        .0
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let session = open_session(output_dir, swarm_config, true).await?;
    let address = session
        .listen_addr()
        .context("could not listen for peers")?;
    let port = address.port();
    let mut served: Vec<(mainline::Id, u16)> = Vec::new();
    let mut metadata = Vec::new();
    for (path, ih) in bundles {
        match serve_verified_bundle(&session, path, ih).await {
            Ok(bytes) => {
                served.push((ih.parse()?, port));
                if bytes.len() <= peers::MAX_META {
                    metadata.push((crate::manifest::hex_decode_exact(ih)?, bytes));
                }
            }
            Err(err) => warn!("skipping seed for {}: {err:#}", path.display()),
        }
    }
    if served.is_empty() {
        session.stop().await;
        bail!("No verified files are available to share.");
    }
    info!(count = served.len(), addr = ?session.listen_addr(), "seeding verified release bundles");

    let mut contact = None;
    let mut matching = tokio::task::JoinSet::new();
    if let Some(rec) = record {
        let suggested = swarm_config.contact_port.unwrap_or_else(|| {
            swarm_config
                .listen_port
                .filter(|port| *port > 0)
                .and_then(|port| port.checked_add(1))
                .unwrap_or(0)
        });
        let mut bound = tokio::net::TcpListener::bind((address.ip(), suggested)).await;
        if bound.is_err() && suggested != 0 && swarm_config.contact_port.is_none() {
            bound = tokio::net::TcpListener::bind((address.ip(), 0)).await;
        }
        let listener = bound?;
        let bind = listener.local_addr()?;
        let config = swarm_config.clone();
        let hashes = served.iter().map(|(id, _)| *id.as_bytes()).collect();
        let record = rec.clone();
        let network = session.get_dht().cloned();
        matching.spawn(async move {
            if let Err(error) =
                crate::rendezvous::seed(bind, port, config, record, hashes, network).await
            {
                warn!(%error, "peer introductions unavailable");
            }
        });
        served.push((peers::topic(&rec.key), bind.port()));
        contact = Some(listener);
    }
    let answer = async {
        if let (Some(socket), Some(rec)) = (contact, record) {
            return peers::serve(socket, port, rec, metadata).await;
        }
        std::future::pending::<Result<()>>().await
    };
    tokio::pin!(answer);
    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .context("installing SIGTERM handler")?;
    let mut sigint = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
        .context("installing SIGINT handler")?;
    let mut check_tick = tokio::time::interval(Duration::from_millis(500));
    let (network_state, discovery) = tokio::sync::watch::channel(Discovery::Connecting);
    let announce = async {
        let Some(rec) = record else {
            return std::future::pending::<()>().await;
        };
        if swarm_config.loopback_only && dht_config.bootstrap_override.is_empty() {
            eprintln!("Sharing release {}.", rec.seq);
            return std::future::pending::<()>().await;
        }
        let mut network = None;
        let mut next = tokio::time::Instant::now();
        let mut announced = false;
        loop {
            tokio::time::sleep_until(next).await;
            if network.is_none() {
                network = dht::open_dht(dht_config).ok();
            }
            let posted = match &network {
                Some(dht) => dht::announce(dht, rec, dht_config, &served).await,
                None => Err(anyhow::anyhow!("DHT unavailable")),
            };
            network_state.send_replace(if posted.is_ok() {
                Discovery::Announced
            } else {
                Discovery::Retrying
            });
            let delay = match posted {
                Ok(_) => {
                    if !announced {
                        eprintln!("Sharing release {}.", rec.seq);
                    }
                    announced = true;
                    republish_interval
                }
                Err(error) => {
                    warn!(%error, "could not announce release");
                    eprintln!("Could not announce the release. Retrying in a minute.");
                    announced = false;
                    Duration::from_secs(60)
                }
            };
            next = tokio::time::Instant::now() + delay;
        }
    };
    tokio::pin!(announce, changed);
    let mut progress_tick = tokio::time::interval(Duration::from_secs(1));
    progress_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut last = None;
    let release = record.map_or(0, |rec| rec.seq);
    let limits = upload_limits(&session);
    tokio::pin!(limits);
    let mut listening = swarm_config.seed_progress.is_some() && watch_pid.is_some();
    let mut refresh = false;
    loop {
        tokio::select! {
            _ = &mut changed => { refresh = true; break; },
            _ = sigterm.recv() => break,
            _ = sigint.recv() => break,
            _ = &mut announce => break,
            result = &mut answer => { result?; break; },
            _ = &mut limits, if listening => listening = false,
            _ = progress_tick.tick(), if swarm_config.seed_progress.is_some() => {
                let progress = SeedProgress::snapshot(&session, release, *discovery.borrow());
                if let Some(report) = swarm_config.seed_progress && last.as_ref() != Some(&progress) {
                    report(&progress);
                    last = Some(progress);
                }
            }
            _ = check_tick.tick(), if watch_pid.is_some() => {
                if watch_pid.is_some_and(|pid| !pid_alive(pid)) {
                    break;
                }
            }
        }
    }

    session.stop().await;
    if let Some(report) = swarm_config.seed_progress {
        report(&SeedProgress::snapshot(
            &session,
            release,
            *discovery.borrow(),
        ));
    }
    Ok(refresh)
}

/// Requests `SIGTERM` from the kernel if the direct parent process dies (Linux `PR_SET_PDEATHSIG`).
pub fn die_with_parent(expected_parent: Option<u32>) {
    unsafe {
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
        if let Some(ppid) = expected_parent
            && libc::getppid() as u32 != ppid
        {
            libc::raise(libc::SIGTERM);
        }
    }
}

fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let res = unsafe { libc::kill(pid as libc::pid_t, 0) };
    if res == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}
