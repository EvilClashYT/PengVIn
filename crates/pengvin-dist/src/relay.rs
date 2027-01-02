use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use tracing::warn;

use crate::dht::{self, DhtConfig};
use crate::download::{self, Downloader};
use crate::git::StoreLock;
use crate::manifest::SignedRecord;
use crate::swarm::{self, SwarmConfig};

const HEAD: &str = "latest.bep44.json";

struct Snapshot {
    dir: PathBuf,
    record: SignedRecord,
    files: Vec<(PathBuf, String)>,
}

impl Snapshot {
    fn load(root: &Path, key: &[u8; 32]) -> Result<Option<Self>> {
        let link = root.join("current");
        let target = match fs::read_link(link) {
            Ok(target) => target,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        ensure!(
            target.components().count() == 1 && target.to_string_lossy().starts_with("release-"),
            "invalid release directory"
        );
        let dir = root.join(target);
        ensure!(
            dir.symlink_metadata()?.is_dir(),
            "invalid release directory"
        );
        let record = SignedRecord::load(&dir.join(HEAD))?;
        let manifest = record.verify(key)?;
        let mut files = Vec::new();
        for file in manifest.files() {
            let path = swarm::cached_bundle_if_valid(file, &dir)
                .context("incomplete release directory")?;
            files.push((path, file.ih.clone()));
        }
        Ok(Some(Self { dir, record, files }))
    }

    fn retire(self) {
        for (path, _) in self.files {
            let _ = fs::remove_file(swarm::torrent_sidecar_path(&path));
            let _ = fs::remove_file(path);
        }
        let _ = fs::remove_file(self.dir.join(HEAD));
        let _ = fs::remove_dir(self.dir);
    }
}

async fn refresh(
    root: &Path,
    key: &[u8; 32],
    config: &SwarmConfig,
    net: &DhtConfig,
    current: Option<&Snapshot>,
) -> Result<bool> {
    let cached = current.map(|s| &s.record);
    let release = dht::discover(key, cached, net, &config.sources, false, |_| Ok(())).await?;
    if !release.confirmed_live || cached == Some(&release.record) {
        return Ok(false);
    }
    let mut config = config.clone();
    config.discovery = release.discovery;
    config.responders = release.peers;
    config.listen_port = None;
    config.cache_path = None;
    let stage = root.join(".partial");
    download::clean_staging(&stage, &release.manifest)?;
    let dir = tempfile::Builder::new()
        .prefix("release-")
        .tempdir_in(root)?;
    let client = Downloader::new(&config, &stage, dir.path()).await?;
    for file in release.manifest.files() {
        let path = dir.path().join(&file.name);
        if let Some(prev) = current.and_then(|s| swarm::cached_bundle_if_valid(file, &s.dir)) {
            fs::hard_link(prev, &path)?;
        } else {
            client.download(&release.manifest, file, |_| {}).await?;
        }
        let (meta, hash) = swarm::create_bundle_torrent(&path).await?;
        ensure!(hash == file.ih, "torrent does not match the signed release");
        fs::write(swarm::torrent_sidecar_path(&path), meta)?;
    }
    client.stop().await;
    release.record.save(&dir.path().join(HEAD))?;
    let swap = tempfile::tempdir_in(root)?;
    let link = swap.path().join("current");
    symlink(
        dir.path()
            .file_name()
            .context("invalid release directory")?,
        &link,
    )?;
    fs::rename(link, root.join("current"))?;
    let _ = dir.keep();
    Ok(true)
}

pub async fn follow(
    root: &Path,
    key: &[u8; 32],
    config: &SwarmConfig,
    net: &DhtConfig,
    interval: Duration,
) -> Result<()> {
    let _guard = StoreLock::acquire(&root.join(".relay.lock"))?;
    let mut snapshot = Snapshot::load(root, key)?;
    if snapshot.is_none() {
        refresh(root, key, config, net, None).await?;
        snapshot = Snapshot::load(root, key)?;
    }
    let mut snapshot = snapshot.context("No verified release is available.")?;
    loop {
        let changed = async {
            let mut checks = tokio::time::interval(Duration::from_secs(300));
            checks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                checks.tick().await;
                match refresh(root, key, config, net, Some(&snapshot)).await {
                    Ok(true) => break,
                    Ok(false) => (),
                    Err(error) => warn!(%error, "keeping the last verified release"),
                }
            }
        };
        if !swarm::run_ephemeral_seeder(
            &snapshot.files,
            Some(&snapshot.record),
            config,
            net,
            None,
            interval,
            changed,
        )
        .await?
        {
            return Ok(());
        }
        let next = Snapshot::load(root, key)?.context("missing release")?;
        snapshot.retire();
        snapshot = next;
    }
}
