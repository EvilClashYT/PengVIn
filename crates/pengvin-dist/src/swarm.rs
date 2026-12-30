
use std::fs;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::num::NonZeroU32;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use futures_util::StreamExt;
use librqbit::dht::DhtPersistenceConfig;
use librqbit::limits::LimitsConfig;
use librqbit::spawn_utils::BlockingSpawner;
use librqbit::{
    AddTorrent, AddTorrentOptions, CreateTorrentOptions, DhtSessionConfig, ListenerMode,
    ListenerOptions, Session, SessionOptions, create_torrent,
};
use tracing::{info, warn};

use crate::dht::{self, DhtConfig};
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
    pub upload_limit_bps: Option<NonZeroU32>,
    /// Override Mainline DHT bootstrap nodes (for local/testnet runs).
    pub bootstrap_override: Vec<String>,
    /// Optional explicit initial peers (for LAN / test runs).
    pub initial_peers: Vec<SocketAddr>,
    pub discovery: Option<mainline::async_dht::AsyncDht>,
    /// Optional explicit listen port (0 = ephemeral random port).
    pub listen_port: Option<u16>,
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
            upload_limit_bps: NonZeroU32::new(DEFAULT_UPLOAD_CAP_BYTES_PER_SEC),
            bootstrap_override: Vec::new(),
            initial_peers: Vec::new(),
            discovery: None,
            listen_port: None,
            loopback_only: false,
            enable_upnp: false,
            stall_timeout: DEFAULT_STALL_TIMEOUT,
            download_timeout: DEFAULT_DOWNLOAD_TIMEOUT,
        }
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

pub async fn download_session(output_folder: PathBuf, config: &SwarmConfig) -> Result<Arc<Session>> {
    open_session(output_folder, config, false).await
}

async fn open_session(output_folder: PathBuf, config: &SwarmConfig, seed: bool) -> Result<Arc<Session>> {
    fs::create_dir_all(&output_folder)
        .with_context(|| format!("creating {}", output_folder.display()))?;

    let dht = if config.loopback_only && config.bootstrap_override.is_empty() {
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
        listen: Some(ListenerOptions {
            mode: if config.loopback_only {
                ListenerMode::TcpOnly
            } else {
                ListenerMode::TcpAndUtp
            },
            listen_addr,
            enable_upnp_port_forwarding: config.enable_upnp && !config.loopback_only,
            ipv4_only: config.loopback_only,
            ..Default::default()
        }),
        ratelimits: LimitsConfig {
            upload_bps: config.upload_limit_bps,
            download_bps: None,
        },
        ipv4_only: config.loopback_only,
        disable_local_service_discovery: config.loopback_only,
        client_name_and_version: Some(format!("PengVIn/{}", env!("CARGO_PKG_VERSION"))),
        ..Default::default()
    };

    Session::new_with_opts(output_folder, opts)
        .await
        .context("starting ephemeral BitTorrent session")
}

/// Removes leftover staging directories from earlier interrupted syncs.
/// Caller must hold `StoreLock`.
pub fn clean_staging_dir(staging_root: &Path) {
    let Ok(entries) = fs::read_dir(staging_root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let _ = fs::remove_dir_all(&path);
        } else {
            let _ = fs::remove_file(&path);
        }
    }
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

/// Downloads `bundle` over trackerless BitTorrent (Mainline DHT + PEX + ut_metadata), verifies
/// exact single-file structure, byte length, and SHA-256 against the signed manifest, and saves
/// both the `.bundle` and its `.torrent` metadata atomically into `bundles_dir`.
pub async fn download_bundle<F>(
    session: &Arc<Session>,
    bundle: &BundleRef,
    bundles_dir: &Path,
    staging_root: &Path,
    config: &SwarmConfig,
    mut on_progress: F,
) -> Result<PathBuf>
where
    F: FnMut(TransferProgress),
{
    if let Some(existing) = cached_bundle_if_valid(bundle, bundles_dir) {
        on_progress(TransferProgress {
            downloaded_bytes: bundle.bytes,
            total_bytes: bundle.bytes,
            download_mbps: 0.0,
            live_peers: 0,
        });
        return Ok(existing);
    }

    fs::create_dir_all(bundles_dir)
        .with_context(|| format!("creating {}", bundles_dir.display()))?;
    let stage = staging_root.join(format!("{}.{}", bundle.ih, std::process::id()));
    if stage.exists() {
        let _ = fs::remove_dir_all(&stage);
    }
    fs::create_dir_all(&stage).with_context(|| format!("creating {}", stage.display()))?;

    let mut peers = config.initial_peers.clone();
    if peers.is_empty()
        && let Some(network) = &config.discovery
    {
        let mut results = network.get_peers(bundle.ih.parse()?);
        let budget = config.stall_timeout.min(Duration::from_secs(3));
        if let Ok(Some(batch)) = tokio::time::timeout(budget, results.next()).await {
            peers.extend(
                batch
                    .into_iter()
                    .filter(|p| !config.loopback_only || p.ip().is_loopback())
                    .map(SocketAddr::V4),
            );
        }
    }
    let result = download_bundle_staged(
        session,
        bundle,
        bundles_dir,
        &stage,
        peers,
        config.stall_timeout,
        config.download_timeout,
        &mut on_progress,
    )
    .await;
    let _ = fs::remove_dir_all(&stage);
    result
}

#[allow(clippy::too_many_arguments)]
async fn download_bundle_staged<F>(
    session: &Arc<Session>,
    bundle: &BundleRef,
    bundles_dir: &Path,
    stage: &Path,
    initial_peers: Vec<SocketAddr>,
    stall_timeout: Duration,
    download_timeout: Duration,
    on_progress: &mut F,
) -> Result<PathBuf>
where
    F: FnMut(TransferProgress),
{
    let magnet = bundle.magnet();
    let opts = AddTorrentOptions {
        paused: false,
        overwrite: true,
        disable_trackers: true,
        output_folder: Some(stage.to_str().context("non-UTF-8 staging path")?.to_owned()),
        initial_peers: (!initial_peers.is_empty()).then_some(initial_peers),
        ..Default::default()
    };

    let started = Instant::now();
    on_progress(TransferProgress {
        downloaded_bytes: 0,
        total_bytes: bundle.bytes,
        download_mbps: 0.0,
        live_peers: 0,
    });

    // `librqbit::Session::add_torrent` awaits BEP-9 metadata resolution on magnets via an unbounded
    // DHT peer stream; bound it inside the stall/download budget so an unseeded release cannot hang
    // while holding `StoreLock`.
    let metadata_budget = stall_timeout.min(download_timeout);
    let added = match tokio::time::timeout(
        metadata_budget,
        session.add_torrent(AddTorrent::from_url(&magnet), Some(opts)),
    )
    .await
    {
        Ok(res) => res.with_context(|| format!("adding magnet for {}", bundle.name))?,
        Err(_elapsed) => {
            let expected_ih = bundle.ih.as_str();
            let orphan_id = session.with_torrents(|iter| {
                for (id, handle) in iter {
                    if hex_encode(&handle.info_hash().0) == expected_ih {
                        return Some(id);
                    }
                }
                None
            });
            if let Some(id) = orphan_id {
                let _ = session.delete(id.into(), false).await;
            }
            bail!(
                "No one shared {} within {}s. Try again later.",
                bundle.name,
                metadata_budget.as_secs()
            );
        }
    };
    let handle = added
        .into_handle()
        .context("unexpected list-only torrent response")?;
    let torrent_id = handle.id();

    let mut last_progress_at = Instant::now();
    let mut last_bytes = 0u64;

    let completed = loop {
        let stats = handle.stats();
        if let Some(err) = stats.error {
            let _ = session.delete(torrent_id.into(), false).await;
            bail!("Could not download {}: {err}", bundle.name);
        }
        let (speed_mbps, live_peers) = match &stats.live {
            Some(live) => (live.download_speed.mbps, live.snapshot.peer_stats.live),
            None => (0.0, 0),
        };
        let total = if stats.total_bytes > 0 {
            stats.total_bytes
        } else {
            bundle.bytes
        };
        on_progress(TransferProgress {
            downloaded_bytes: stats.progress_bytes,
            total_bytes: total,
            download_mbps: speed_mbps,
            live_peers,
        });

        if stats.finished {
            break Ok(());
        }
        if stats.progress_bytes > last_bytes {
            last_bytes = stats.progress_bytes;
            last_progress_at = Instant::now();
        }
        if started.elapsed() > download_timeout {
            break Err(anyhow::anyhow!(
                "The download of {} timed out. Try again.",
                bundle.name
            ));
        }
        if last_progress_at.elapsed() > stall_timeout {
            break Err(anyhow::anyhow!(
                "No one shared {} within {}s. Try again later.",
                bundle.name,
                stall_timeout.as_secs()
            ));
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    };

    if let Err(err) = completed {
        let _ = session.delete(torrent_id.into(), false).await;
        return Err(err);
    }

    // Validate torrent metadata: single regular file, safe relative path, exact byte length.
    let (rel_path, torrent_bytes) = handle.with_metadata(|meta| {
        ensure!(
            meta.file_infos.len() == 1,
            "expected single-file bundle torrent, found {} files",
            meta.file_infos.len()
        );
        let fi = &meta.file_infos[0];
        ensure!(
            !fi.attrs.symlink && !fi.attrs.padding,
            "bundle torrent file must be a regular file"
        );
        ensure!(
            fi.len == bundle.bytes,
            "torrent file length {} does not match signed length {}",
            fi.len,
            bundle.bytes
        );
        let rel = fi.relative_filename.clone();
        ensure!(
            rel.components().all(|c| matches!(c, Component::Normal(_))),
            "unsafe relative path in bundle torrent: {}",
            rel.display()
        );
        Ok((rel, meta.torrent_bytes.clone()))
    })??;

    let downloaded_path = stage.join(&rel_path);
    let _ = session.delete(torrent_id.into(), false).await;

    let file_meta = fs::symlink_metadata(&downloaded_path)
        .with_context(|| format!("checking downloaded bundle {}", downloaded_path.display()))?;
    ensure!(
        file_meta.file_type().is_file() && file_meta.len() == bundle.bytes,
        "downloaded bundle {} is not a regular file of {} bytes",
        downloaded_path.display(),
        bundle.bytes
    );

    let (actual_sha, actual_len) = sha256_file(&downloaded_path)?;
    ensure!(
        actual_len == bundle.bytes && actual_sha == bundle.sha256,
        "downloaded bundle {} failed SHA-256 verification (expected {}, got {})",
        bundle.name,
        bundle.sha256,
        actual_sha
    );

    let final_path = bundles_dir.join(&bundle.name);
    let tmp_final = bundles_dir.join(format!(".{}.new.{}", bundle.name, std::process::id()));
    if fs::rename(&downloaded_path, &tmp_final).is_err() {
        fs::copy(&downloaded_path, &tmp_final).with_context(|| {
            format!(
                "copying {} to {}",
                downloaded_path.display(),
                tmp_final.display()
            )
        })?;
    }
    if bundle.name == LAUNCHER_IMAGE {
        fs::set_permissions(&tmp_final, fs::Permissions::from_mode(0o755))?;
    }
    fs::rename(&tmp_final, &final_path)
        .with_context(|| format!("installing verified bundle at {}", final_path.display()))?;

    // Persist exact `.torrent` metainfo beside the bundle so re-seeding preserves the exact infohash.
    let torrent_path = torrent_sidecar_path(&final_path);
    let tmp_torrent = bundles_dir.join(format!(
        ".{}.torrent.new.{}",
        bundle.name,
        std::process::id()
    ));
    if fs::write(&tmp_torrent, &torrent_bytes).is_ok() {
        let _ = fs::rename(&tmp_torrent, &torrent_path);
    }

    Ok(final_path)
}

pub fn torrent_sidecar_path(bundle_path: &Path) -> PathBuf {
    let mut name = bundle_path.as_os_str().to_os_string();
    name.push(".torrent");
    PathBuf::from(name)
}

pub async fn serve_verified_bundle(
    session: &Arc<Session>,
    bundle_path: &Path,
    expected_ih: &str,
) -> Result<()> {
    let parent = bundle_path
        .parent()
        .context("bundle path has no parent directory")?;
    let sidecar = torrent_sidecar_path(bundle_path);
    let bytes = if let Ok(bytes) = fs::read(&sidecar)
        && let Ok(meta) = librqbit::torrent_from_bytes(&bytes)
        && hex_encode(&meta.info_hash.0) == expected_ih
    {
        bytes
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
            AddTorrent::from_bytes(bytes),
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
    Ok(())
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
) -> Result<()> {
    if bundles.is_empty() {
        return Ok(());
    }
    let output_dir = bundles[0]
        .0
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let session = open_session(output_dir, swarm_config, true).await?;
    let port = session
        .listen_addr()
        .context("could not listen for peers")?
        .port();
    let mut served = Vec::new();
    for (path, ih) in bundles {
        match serve_verified_bundle(&session, path, ih).await {
            Ok(()) => served.push((ih.parse()?, port)),
            Err(err) => warn!("skipping seed for {}: {err:#}", path.display()),
        }
    }
    if served.is_empty() {
        session.stop().await;
        bail!("No verified files are available to share.");
    }
    info!(count = served.len(), addr = ?session.listen_addr(), "seeding verified release bundles");

    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .context("installing SIGTERM handler")?;
    let mut sigint = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
        .context("installing SIGINT handler")?;
    let mut check_tick = tokio::time::interval(Duration::from_millis(500));
    let announce = async {
        let Some(rec) = record else {
            return std::future::pending::<()>().await;
        };
        let mut next = tokio::time::Instant::now();
        let mut announced = false;
        loop {
            tokio::time::sleep_until(next).await;
            let delay = match dht::publish_record(rec, dht_config, &served).await {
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
    tokio::pin!(announce);
    loop {
        tokio::select! {
            _ = sigterm.recv() => break,
            _ = sigint.recv() => break,
            _ = &mut announce => break,
            _ = check_tick.tick(), if watch_pid.is_some() => {
                if watch_pid.is_some_and(|pid| !pid_alive(pid)) {
                    break;
                }
            }
        }
    }

    session.stop().await;
    Ok(())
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
