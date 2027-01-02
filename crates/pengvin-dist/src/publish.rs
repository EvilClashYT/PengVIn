use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result, ensure};

use crate::dht::{self, DhtConfig};
use crate::git::{git_output, is_ancestor};
use crate::manifest::{
    BundleRef, LAUNCHER_IMAGE, MAINTAINER_PUBLIC_KEY, MAX_INSTALLER_BYTES, ReleaseManifest,
    STABLE_BASE, SignedRecord, UNSTABLE_BASE, load_signing_key, sha256_file,
};
use crate::swarm::{self, SwarmConfig};

pub struct PublishOptions {
    pub repo: PathBuf,
    pub key_file: PathBuf,
    pub installer: Option<PathBuf>,
    pub allow_custom_key: bool,
    pub seq: Option<i64>,
    pub main_ref: String,
    pub unstable_ref: Option<String>,
    /// Existing base `.bundle` file when cutting a cumulative delta release.
    pub base_bundle: Option<PathBuf>,
    /// Base commit(s) already covered by `base_bundle` (excluded from the delta bundle).
    pub base_commits: Vec<String>,
    pub out_dir: PathBuf,
    pub publish_dht: bool,
    pub seed: bool,
    pub dht_config: DhtConfig,
    pub swarm_config: SwarmConfig,
}

fn resolve_commit(repo: &Path, rev: &str) -> Result<String> {
    let oid = git_output(
        repo,
        &["rev-parse", "--verify", &format!("{rev}^{{commit}}")],
    )
    .with_context(|| format!("resolving {rev} in {}", repo.display()))?
    .trim()
    .to_owned();
    ensure!(oid.len() == 40, "unexpected commit id for {rev}: {oid}");
    Ok(oid)
}

fn create_bundle_from_refs(
    repo: &Path,
    out_bundle: &Path,
    main_oid: &str,
    unstable_oid: Option<&str>,
    exclude_commits: &[String],
) -> Result<()> {
    let tmp = tempfile::tempdir().context("creating temporary bundle staging repo")?;
    let stage = tmp.path().join("stage.git");
    let init = Command::new("git")
        .args(["init", "-q", "--bare"])
        .arg(&stage)
        .status()
        .context("running git init")?;
    ensure!(init.success(), "git init failed");

    let objects_path = git_output(
        repo,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "objects",
        ],
    )
    .with_context(|| format!("finding git objects directory for {}", repo.display()))?;
    let objects_dir = PathBuf::from(objects_path.trim());
    ensure!(
        objects_dir.is_dir(),
        "{} is not a git repository",
        repo.display()
    );
    fs::write(
        stage.join("objects/info/alternates"),
        format!("{}\n", objects_dir.display()),
    )?;

    let mut update_cmds = format!("update refs/heads/main {main_oid}\n");
    if let Some(u) = unstable_oid {
        update_cmds.push_str(&format!("update refs/heads/unstable {u}\n"));
    }
    let mut child = Command::new("git")
        .arg("-C")
        .arg(&stage)
        .args(["update-ref", "--stdin"])
        .stdin(std::process::Stdio::piped())
        .spawn()?;
    if let Some(mut pipe) = child.stdin.take() {
        std::io::Write::write_all(&mut pipe, update_cmds.as_bytes())?;
    }
    ensure!(child.wait()?.success(), "staging bundle refs failed");

    let mut args: Vec<String> = vec![
        "bundle".into(),
        "create".into(),
        out_bundle
            .to_str()
            .context("non-UTF-8 output bundle path")?
            .into(),
        "refs/heads/main".into(),
    ];
    if unstable_oid.is_some() {
        args.push("refs/heads/unstable".into());
    }
    for base in exclude_commits {
        let base_oid = resolve_commit(repo, base)?;
        args.push(format!("^{base_oid}"));
    }

    let out = Command::new("git")
        .arg("-C")
        .arg(&stage)
        .args(&args)
        .output()
        .context("running git bundle create")?;
    ensure!(
        out.status.success(),
        "git bundle create failed: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(())
}

async fn launcher(input: Option<&Path>, output: &Path, public_key: &[u8; 32]) -> Result<BundleRef> {
    let path = output.join(LAUNCHER_IMAGE);
    let Some(input) = input else {
        let previous = SignedRecord::load(&output.join("latest.bep44.json"))
            .context("Pass --launcher for the first release in this directory.")?
            .verify(public_key)?;
        let file = previous
            .i
            .context("Pass --launcher for the first release.")?;
        ensure!(
            swarm::cached_bundle_if_valid(&file, output).is_some(),
            "The launcher is missing or differs from the signed release."
        );
        return Ok(file);
    };
    let meta = fs::metadata(input)?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_INSTALLER_BYTES,
        "invalid launcher size"
    );
    let image = fs::read(input)?;
    ensure!(
        image.starts_with(b"\x7fELF") && image.get(8..10) == Some(b"AI"),
        "expected an AppImage"
    );
    let tmp = tempfile::NamedTempFile::new_in(output)?;
    fs::write(tmp.path(), &image)?;
    tmp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o755))?;
    tmp.persist(&path)?;
    describe(&path).await
}

async fn describe(path: &Path) -> Result<BundleRef> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .context("invalid release filename")?;
    let (sha256, bytes) = sha256_file(path)?;
    let (torrent, ih) = swarm::create_bundle_torrent(path).await?;
    fs::write(swarm::torrent_sidecar_path(path), torrent)?;
    Ok(BundleRef {
        ih,
        sha256,
        bytes,
        name: name.to_owned(),
    })
}

pub async fn publish(opts: PublishOptions) -> Result<()> {
    let signing_key = load_signing_key(&opts.key_file)?;
    let pubkey = signing_key.verifying_key().to_bytes();
    if !opts.allow_custom_key {
        ensure!(
            pubkey == MAINTAINER_PUBLIC_KEY,
            "signing key public key does not match pinned maintainer key (pass --allow-custom-key for local testing)"
        );
    }

    let main_oid = resolve_commit(&opts.repo, &opts.main_ref)?;
    ensure!(
        is_ancestor(&opts.repo, STABLE_BASE, &main_oid),
        "refusing to publish: --main-ref ({main_oid}) does not descend from public stable base {STABLE_BASE}"
    );
    let unstable_oid = match &opts.unstable_ref {
        Some(r) => {
            let oid = resolve_commit(&opts.repo, r)?;
            ensure!(
                is_ancestor(&opts.repo, UNSTABLE_BASE, &oid),
                "refusing to publish: --unstable-ref ({oid}) does not descend from public unstable base {UNSTABLE_BASE}"
            );
            Some(oid)
        }
        None => None,
    };

    let seq = match opts.seq {
        Some(s) => s,
        None => {
            let resolved = dht::resolve_release(&pubkey, None, &opts.dht_config)
                .await
                .context(
                    "could not read current release seq from Mainline DHT; pass --seq explicitly (use --seq 1 for the first release)",
                )?;
            resolved
                .record
                .seq
                .checked_add(1)
                .context("release sequence exhausted")?
        }
    };
    ensure!(seq > 0, "release seq must be positive");

    fs::create_dir_all(&opts.out_dir)
        .with_context(|| format!("creating {}", opts.out_dir.display()))?;

    let out_dir = fs::canonicalize(&opts.out_dir)?;
    let (base, delta) = if let Some(existing) = &opts.base_bundle {
        ensure!(
            !opts.base_commits.is_empty(),
            "--base-commit is required with --base-bundle"
        );
        let name = existing
            .file_name()
            .and_then(|n| n.to_str())
            .context("invalid base filename")?;
        ensure!(name.ends_with(".bundle"), "expected a base bundle");
        let base = out_dir.join(name);
        if fs::canonicalize(existing)? != fs::canonicalize(&base).unwrap_or_default() {
            fs::copy(existing, &base)?;
        }
        let delta = out_dir.join(format!("pengvin-delta-{seq:04}.bundle"));
        ensure!(base != delta, "base and update filenames must differ");
        create_bundle_from_refs(
            &opts.repo,
            &delta,
            &main_oid,
            unstable_oid.as_deref(),
            &opts.base_commits,
        )?;
        (base, Some(describe(&delta).await?))
    } else {
        ensure!(
            opts.base_commits.is_empty(),
            "--base-commit requires --base-bundle"
        );
        let base = out_dir.join(format!("pengvin-base-{seq:04}.bundle"));
        create_bundle_from_refs(&opts.repo, &base, &main_oid, unstable_oid.as_deref(), &[])?;
        (base, None)
    };
    let image = launcher(opts.installer.as_deref(), &out_dir, &pubkey).await?;
    let mut manifest = ReleaseManifest {
        v: 1,
        m: main_oid,
        u: unstable_oid,
        b: describe(&base).await?,
        d: delta,
        i: Some(image),
        torrent: None,
        notes: None,
    };
    let update = manifest.d.as_ref().unwrap_or(&manifest.b);
    let torrent = fs::read(swarm::torrent_sidecar_path(&out_dir.join(&update.name)))?;
    use base64::Engine as _;
    let info = librqbit::torrent_from_bytes(&torrent)?.info.raw_bytes;
    manifest.torrent =
        Some(base64::engine::general_purpose::STANDARD.encode(swarm::metainfo(info.as_ref())));
    if manifest.to_compact_bytes().is_err() {
        manifest.torrent = None;
    }
    let message = |id: &str, format: &str| -> Result<String> {
        Ok(git_output(
            &opts.repo,
            &["show", "-s", "--no-show-signature", format, id, "--"],
        )?
        .trim()
        .to_owned())
    };
    for format in ["--format=%B", "--format=%s"] {
        manifest.notes = Some([
            message(&manifest.m, format)?,
            manifest
                .u
                .as_deref()
                .map(|id| message(id, format))
                .transpose()?
                .unwrap_or_default(),
        ]);
        if manifest.to_compact_bytes().is_ok() {
            break;
        }
        manifest.notes = None;
    }
    let record = SignedRecord::sign(&signing_key, seq, &manifest)?;
    record.verify(&pubkey)?;
    record.save(&out_dir.join("latest.bep44.json"))?;
    for file in manifest.files() {
        println!("{}: {}", file.name, file.magnet());
    }
    if opts.publish_dht && !opts.seed {
        dht::publish_record(&record, &opts.dht_config, &[]).await?;
    }
    if opts.seed {
        let files: Vec<_> = manifest
            .files()
            .map(|f| (out_dir.join(&f.name), f.ih.clone()))
            .collect();
        swarm::run_ephemeral_seeder(
            &files,
            opts.publish_dht.then_some(&record),
            &opts.swarm_config,
            &opts.dht_config,
            None,
            Duration::from_secs(15 * 60),
            std::future::pending(),
        )
        .await?;
    }
    Ok(())
}
