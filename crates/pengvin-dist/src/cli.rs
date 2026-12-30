//! Unified CLI shared by `pengvin dist`, `pengvin-installer dist`, and standalone `pengvin-dist`.

use std::net::SocketAddr;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};

use crate::dht::{self, DhtConfig};
use crate::git::{self, StoreLock};
use crate::manifest::{
    Channel, MAINTAINER_PUBLIC_KEY, ReleaseManifest, SignedRecord, hex_decode_exact,
};
use crate::paths;
use crate::publish::{self, PublishOptions};
use crate::swarm::{self, DEFAULT_UPLOAD_CAP_BYTES_PER_SEC, SwarmConfig};

#[derive(Debug, Args)]
pub struct Cli {
    #[command(subcommand)]
    pub command: DistCommand,
}

#[derive(Debug, Subcommand)]
pub enum DistCommand {
    #[command(about = "Download the latest release.")]
    Sync {
        #[arg(long, help = "Show installation progress.")]
        progress: bool,
        #[arg(long, help = "Check compatibility with the installer.")]
        installer: bool,
        #[arg(long, help = "Hide download progress.")]
        quiet: bool,
        /// Optional path to a signed BEP-44 record JSON (skips live DHT lookup; still verified).
        #[arg(long, hide = true)]
        record: Option<PathBuf>,
        /// Override the expected 64-hex Ed25519 maintainer public key (testing only).
        #[arg(long, hide = true)]
        pubkey: Option<String>,
        /// Override Mainline DHT bootstrap node(s) (`ip:port`, testing only).
        #[arg(long, hide = true)]
        bootstrap: Vec<String>,
        /// Add initial BitTorrent peer(s) (`ip:port`, testing only).
        #[arg(long, hide = true)]
        peer: Vec<SocketAddr>,
        /// Bind BitTorrent session to loopback only (testing only).
        #[arg(long, hide = true)]
        loopback: bool,
        /// Override per-bundle stall / metadata discovery timeout in seconds (testing only).
        #[arg(long, hide = true)]
        stall_timeout_secs: Option<u64>,
        #[arg(long, help = "Download all files for sharing, including the launcher.")]
        all: bool,
    },
    #[command(about = "Check the downloaded files and print the build ID.")]
    Verify {
        #[arg(long, help = "Check Nightly instead of Stable.")]
        unstable: bool,
        #[arg(long, help = "Check compatibility with the installer.")]
        installer: bool,
        /// Override the expected 64-hex Ed25519 maintainer public key (testing only).
        #[arg(long, hide = true)]
        pubkey: Option<String>,
    },
    #[command(about = "Share downloaded releases.")]
    Seed {
        #[arg(
            long,
            value_name = "DIR",
            help = "Share a complete release from this folder."
        )]
        from: Option<PathBuf>,
        /// Maximum upload rate in KiB/s (0 = unlimited).
        #[arg(long, default_value_t = DEFAULT_UPLOAD_CAP_BYTES_PER_SEC / 1024)]
        max_upload_kib: u32,
        #[arg(long, help = "Stop sharing when this process exits.")]
        watch_pid: Option<u32>,
        #[arg(long, default_value_t = 15, help = "Minutes between announcements.")]
        republish_mins: u64,
        /// Request UPnP port forwarding on the local router while seeding.
        #[arg(long)]
        upnp: bool,
        /// Override the expected 64-hex Ed25519 maintainer public key (testing only).
        #[arg(long, hide = true)]
        pubkey: Option<String>,
        /// Override Mainline DHT bootstrap node(s) (`ip:port`, testing only).
        #[arg(long, hide = true)]
        bootstrap: Vec<String>,
        /// Explicit listen port (testing only).
        #[arg(long, hide = true)]
        listen_port: Option<u16>,
        /// Bind loopback only (testing only).
        #[arg(long, hide = true)]
        loopback: bool,
    },
    #[command(about = "Show the latest release and download links.")]
    Inspect {
        #[arg(
            long = "launcher",
            alias = "installer",
            help = "Print only the launcher magnet."
        )]
        installer: bool,
        #[arg(
            long,
            value_name = "FILE",
            help = "Check a saved release without going online."
        )]
        record: Option<PathBuf>,
        /// Lookup timeout in seconds.
        #[arg(long, default_value_t = 18)]
        timeout_secs: u64,
        /// Override the expected 64-hex Ed25519 maintainer public key (testing only).
        #[arg(long, hide = true)]
        pubkey: Option<String>,
        /// Override Mainline DHT bootstrap node(s) (`ip:port`, testing only).
        #[arg(long, hide = true)]
        bootstrap: Vec<String>,
    },
    #[command(about = "Prepare a release.")]
    Publish {
        #[arg(long, default_value = ".", help = "Source repository.")]
        repo: PathBuf,
        #[arg(
            long = "launcher",
            alias = "installer",
            value_name = "APPIMAGE",
            help = "Required for the first release or to replace the launcher."
        )]
        installer: Option<PathBuf>,
        #[arg(long, help = "Path to the signing key.")]
        key: PathBuf,
        #[arg(long, default_value = "dist-release", help = "Output directory.")]
        out: PathBuf,
        #[arg(long, help = "Release number.")]
        seq: Option<i64>,
        #[arg(long, default_value = "main", help = "Stable branch.")]
        main_ref: String,
        #[arg(long, help = "Nightly branch.")]
        unstable_ref: Option<String>,
        #[arg(long, help = "Base release for an incremental update.")]
        base_bundle: Option<PathBuf>,
        #[arg(long = "base-commit", help = "Commits included in the base release.")]
        base_commits: Vec<String>,
        #[arg(long, help = "Announce the release now.")]
        dht: bool,
        #[arg(long, help = "Share the release until you press Ctrl+C.")]
        seed: bool,
        /// Maximum upload rate in KiB/s while seeding (0 = unlimited).
        #[arg(long, default_value_t = 0)]
        max_upload_kib: u32,
        /// Request UPnP port forwarding on the local router while seeding.
        #[arg(long)]
        upnp: bool,
        /// Allow signing with a key other than the pinned maintainer key (for testing).
        #[arg(long, hide = true)]
        allow_custom_key: bool,
        /// Override Mainline DHT bootstrap node(s) (`ip:port`, testing only).
        #[arg(long, hide = true)]
        bootstrap: Vec<String>,
        /// Explicit listen port while seeding (testing only).
        #[arg(long, hide = true)]
        listen_port: Option<u16>,
        /// Bind loopback only while seeding (testing only).
        #[arg(long, hide = true)]
        loopback: bool,
    },
}

fn parse_expected_key(pubkey: Option<&str>) -> Result<[u8; 32]> {
    match pubkey {
        Some(hex) => hex_decode_exact(hex).context("decoding --pubkey hex"),
        None => Ok(MAINTAINER_PUBLIC_KEY),
    }
}

fn emit_progress(enabled: bool, event: &str) {
    if enabled {
        println!("::pengvin::{event}");
    }
}

fn format_mib(bytes: u64) -> String {
    format!("{:.2} MiB", bytes as f64 / (1024.0 * 1024.0))
}

/// Runs a `DistCommand` on a multi-threaded Tokio runtime.
pub fn run(cli: Cli) -> Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(2)
        .build()
        .context("starting async runtime for pengvin-dist")?;
    rt.block_on(run_async(cli))
}

async fn run_async(cli: Cli) -> Result<()> {
    match cli.command {
        DistCommand::Sync {
            progress,
            installer,
            quiet,
            record,
            pubkey,
            bootstrap,
            peer,
            loopback,
            stall_timeout_secs,
            all,
        } => {
            if loopback && bootstrap.is_empty() && record.is_none() {
                bail!("Provide a local release or DHT node.");
            }
            let expected_key = parse_expected_key(pubkey.as_deref())?;
            let store = paths::store_dir();
            let bundles_dir = paths::bundles_dir();
            let staging_dir = paths::staging_dir();
            let record_path = paths::latest_record_path();
            let _lock = StoreLock::acquire(&paths::store_lock_path())?;
            swarm::clean_staging_dir(&staging_dir);

            // Migrate any pre-existing local Radicle/checkout objects once before downloading.
            git::migrate_local_objects(&store)?;

            let cached = SignedRecord::load(&record_path).ok();
            let dht_config = DhtConfig {
                cache_path: bootstrap.is_empty().then(paths::dht_cache_path),
                bootstrap_override: bootstrap.clone(),
                ..Default::default()
            };

            emit_progress(progress, "sync");
            let resolved = if let Some(rec_file) = record {
                let rec = SignedRecord::load(&rec_file)?;
                let manifest = rec.verify(&expected_key)?;
                if let Some(prev) = &cached
                    && let Ok(_) = prev.verify(&expected_key)
                {
                    if rec.seq < prev.seq {
                        bail!(
                            "refusing older release record seq {} < {}",
                            rec.seq,
                            prev.seq
                        );
                    }
                    if rec.seq == prev.seq && rec.value != prev.value {
                        bail!("conflicting release record payload for seq {}", rec.seq);
                    }
                }
                dht::ResolvedRelease {
                    record: rec,
                    manifest,
                    confirmed_live: true,
                    discovery: None,
                }
            } else {
                dht::resolve_release(&expected_key, cached.as_ref(), &dht_config).await?
            };

            if !resolved.confirmed_live {
                if installer && !all && git::store_has_manifest(&store, &resolved.manifest, true) {
                    emit_progress(progress, "cached");
                    return Ok(());
                }
                bail!("Could not check for updates. Check your connection and try again.");
            }

            let manifest = &resolved.manifest;
            if !all
                && git::has_commit(&store, &manifest.m)
                && manifest
                    .u
                    .as_ref()
                    .is_none_or(|u| git::has_commit(&store, u))
            {
                if !git::store_has_manifest(&store, manifest, installer) {
                    git::apply_bundles_and_verify(&store, &[], manifest, installer)?;
                }
                resolved.record.save(&record_path)?;
                git::prune_old_bundles(&bundles_dir, manifest);
                return Ok(());
            }
            emit_progress(progress, "download");
            let mut swarm_config = SwarmConfig {
                cache_path: (!loopback && bootstrap.is_empty()).then(paths::rqbit_dht_cache_path),
                bootstrap_override: bootstrap,
                initial_peers: peer,
                discovery: resolved.discovery,
                loopback_only: loopback,
                enable_upnp: false,
                ..Default::default()
            };
            if let Some(secs) = stall_timeout_secs {
                swarm_config.stall_timeout = Duration::from_secs(secs.max(1));
            }
            let session = swarm::download_session(staging_dir.clone(), &swarm_config).await?;
            let result = download_and_apply(
                &session,
                &store,
                manifest,
                &bundles_dir,
                &staging_dir,
                &swarm_config,
                installer,
                all,
                progress,
                quiet,
            )
            .await;
            session.stop().await;
            result?;

            resolved.record.save(&record_path)?;
            git::prune_old_bundles(&bundles_dir, manifest);
            Ok(())
        }
        DistCommand::Verify {
            unstable,
            installer,
            pubkey,
        } => {
            let expected_key = parse_expected_key(pubkey.as_deref())?;
            let record_path = paths::latest_record_path();
            let store = paths::store_dir();
            if !record_path.is_file() || !store.join("objects").is_dir() {
                bail!("Check for updates to download PengVIn.");
            }
            let record = SignedRecord::load(&record_path)?;
            let manifest = record.verify(&expected_key)?;
            let channel = if unstable {
                Channel::Unstable
            } else {
                Channel::Main
            };
            let commit = git::verified_channel_commit(&store, &manifest, channel, installer)?;
            println!("{commit}");
            Ok(())
        }
        DistCommand::Seed {
            from,
            max_upload_kib,
            watch_pid,
            republish_mins,
            upnp,
            pubkey,
            bootstrap,
            listen_port,
            loopback,
        } => {
            swarm::die_with_parent(watch_pid);
            let expected_key = parse_expected_key(pubkey.as_deref())?;
            let (record_path, bundles_dir) = match &from {
                Some(dir) => (dir.join("latest.bep44.json"), dir.clone()),
                None => (paths::latest_record_path(), paths::bundles_dir()),
            };
            if from.is_none() && !record_path.is_file() {
                return Ok(());
            }
            let record = SignedRecord::load(&record_path)?;
            let manifest = record.verify(&expected_key)?;
            let mut to_seed = Vec::new();
            for file in manifest.files() {
                if let Some(path) = swarm::cached_bundle_if_valid(file, &bundles_dir) {
                    to_seed.push((path, file.ih.clone()));
                } else if from.is_some() {
                    bail!("Missing or invalid file: {}", file.name);
                }
            }
            if to_seed.is_empty() {
                return Ok(());
            }
            let upload_bps = NonZeroU32::new(max_upload_kib.saturating_mul(1024));
            let swarm_config = SwarmConfig {
                cache_path: (!loopback && bootstrap.is_empty()).then(paths::rqbit_dht_cache_path),
                upload_limit_bps: upload_bps,
                bootstrap_override: bootstrap.clone(),
                listen_port,
                loopback_only: loopback,
                enable_upnp: upnp && !loopback,
                ..Default::default()
            };
            let dht_config = DhtConfig {
                cache_path: (!loopback && bootstrap.is_empty()).then(paths::dht_cache_path),
                bootstrap_override: bootstrap,
                ..Default::default()
            };
            let dht_record =
                (!loopback || !dht_config.bootstrap_override.is_empty()).then_some(&record);
            swarm::run_ephemeral_seeder(
                &to_seed,
                dht_record,
                &swarm_config,
                &dht_config,
                watch_pid,
                Duration::from_secs(republish_mins.max(5) * 60),
            )
            .await
        }
        DistCommand::Inspect {
            installer,
            record,
            timeout_secs,
            pubkey,
            bootstrap,
        } => {
            let expected_key = parse_expected_key(pubkey.as_deref())?;
            let (seq, manifest) = if let Some(path) = record {
                let signed = SignedRecord::load(&path)?;
                (signed.seq, signed.verify(&expected_key)?)
            } else {
                let dht_config = DhtConfig {
                    cache_path: bootstrap.is_empty().then(paths::dht_cache_path),
                    bootstrap_override: bootstrap,
                    lookup_timeout: Duration::from_secs(timeout_secs.max(3)),
                };
                let resolved = dht::resolve_release(&expected_key, None, &dht_config).await?;
                (resolved.record.seq, resolved.manifest)
            };
            if installer {
                let file = manifest.i.context("This release has no launcher.")?;
                println!("{}", file.magnet());
                return Ok(());
            }
            println!("seq:      {seq}");
            println!("main:     {}", manifest.m);
            if let Some(u) = &manifest.u {
                println!("unstable: {u}");
            }
            for file in manifest.files() {
                println!("{}: {}", file.name, file.magnet());
            }
            Ok(())
        }
        DistCommand::Publish {
            repo,
            installer,
            key,
            out,
            seq,
            main_ref,
            unstable_ref,
            base_bundle,
            base_commits,
            dht,
            seed,
            max_upload_kib,
            upnp,
            allow_custom_key,
            bootstrap,
            listen_port,
            loopback,
        } => {
            if loopback && bootstrap.is_empty() && (dht || seq.is_none()) {
                bail!(
                    "Provide a local discovery node or specify the release number without --dht."
                );
            }
            let dht_config = DhtConfig {
                cache_path: (!loopback && bootstrap.is_empty()).then(paths::dht_cache_path),
                bootstrap_override: bootstrap.clone(),
                ..Default::default()
            };
            let swarm_config = SwarmConfig {
                cache_path: (!loopback && bootstrap.is_empty()).then(paths::rqbit_dht_cache_path),
                upload_limit_bps: NonZeroU32::new(max_upload_kib.saturating_mul(1024)),
                bootstrap_override: bootstrap,
                listen_port,
                loopback_only: loopback,
                enable_upnp: upnp && !loopback,
                ..Default::default()
            };
            publish::publish(PublishOptions {
                repo,
                key_file: key,
                installer,
                allow_custom_key,
                seq,
                main_ref,
                unstable_ref,
                base_bundle,
                base_commits,
                out_dir: out,
                publish_dht: dht,
                seed,
                dht_config,
                swarm_config,
            })
            .await?;
            Ok(())
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn download_and_apply(
    session: &std::sync::Arc<librqbit::Session>,
    store: &std::path::Path,
    manifest: &ReleaseManifest,
    bundles_dir: &std::path::Path,
    staging_dir: &std::path::Path,
    swarm_config: &SwarmConfig,
    installer: bool,
    all: bool,
    progress: bool,
    quiet: bool,
) -> Result<()> {
    let report = |p: swarm::TransferProgress| {
        if quiet {
            return;
        }
        let pct = if p.total_bytes > 0 {
            ((p.downloaded_bytes as f64 / p.total_bytes as f64) * 100.0).clamp(0.0, 100.0) as u32
        } else {
            0
        };
        let speed = if p.download_mbps > 0.005 {
            format!("{:.2} MiB/s", p.download_mbps)
        } else if p.live_peers == 0 && pct < 100 {
            "Connecting…".to_owned()
        } else {
            "0 MiB/s".to_owned()
        };
        if progress {
            eprintln!(
                "Receiving objects: {pct:3}%, {} | {speed}",
                format_mib(p.downloaded_bytes)
            );
        } else {
            eprintln!(
                "Downloading PengVIn: {pct}% ({} / {}, {speed})",
                format_mib(p.downloaded_bytes),
                format_mib(p.total_bytes)
            );
        }
    };

    let mut bundles = Vec::new();
    let download = |file| {
        swarm::download_bundle(
            session,
            file,
            bundles_dir,
            staging_dir,
            swarm_config,
            report,
        )
    };
    if all && let Some(file) = &manifest.i {
        download(file).await?;
    }
    if let Some(delta) = &manifest.d {
        let update = download(delta).await?;
        if all || !git::bundle_verifies_against_store(store, &update) {
            bundles.push(download(&manifest.b).await?);
        }
        bundles.push(update);
    } else {
        bundles.push(download(&manifest.b).await?);
    }
    git::apply_bundles_and_verify(store, &bundles, manifest, installer)
}
