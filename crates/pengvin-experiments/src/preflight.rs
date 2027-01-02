use crate::{
    executor::{self, Build},
    model::{self, Experiment},
    sandbox,
    source::{self, Base},
    storage,
};
use anyhow::{Context, Result, ensure};
use pengvin_mesh::{Action, Home, Role};
use std::{
    collections::BTreeSet, fs, io::Read, os::unix::fs::PermissionsExt, path::Path, time::Duration,
};

const LIMIT: u64 = 512 << 20;

fn platform(compiler: &str) -> Result<String> {
    let cpu = fs::read_to_string("/proc/cpuinfo")?;
    let lines = cpu
        .lines()
        .take_while(|s| !s.is_empty())
        .filter(|s| {
            matches!(
                s.split(':').next().map(str::trim),
                Some("vendor_id" | "cpu family" | "model" | "stepping" | "flags")
            )
        })
        .collect::<Vec<_>>();
    ensure!(lines.len() >= 5, "CPU type unavailable");
    let libc =
        fs::read("/usr/lib/libc.so.6").or_else(|_| fs::read("/lib/x86_64-linux-gnu/libc.so.6"))?;
    Ok(model::digest(&serde_json::to_vec(&(
        "build-v1",
        compiler,
        lines,
        model::digest(&libc),
        fs::read_to_string("/etc/os-release")?,
    ))?))
}

pub(crate) struct Checked {
    compiler: String,
    builds: Vec<Build>,
}
impl Checked {
    pub fn share(&self, study: &str) -> Result<()> {
        let db = Home::project().open()?;
        let key = db.home.key()?;
        ensure!(
            db.permissions()?
                .allows(key.public(), pengvin_mesh::now(), Role::Execute),
            "Only approved publishers can share builds"
        );
        let platform = platform(&self.compiler)?;
        for build in &self.builds {
            let mut bytes = Vec::new();
            executor::regular(&build.binary, LIMIT)?
                .take(LIMIT + 1)
                .read_to_end(&mut bytes)?;
            ensure!(
                model::digest(&bytes) == build.hash,
                "The checked build changed"
            );
            let packed = zstd::bulk::compress(&bytes, 3)?;
            db.publish(
                &key,
                Action::Build {
                    study: study.into(),
                    source: build.revision.clone(),
                    platform: platform.clone(),
                    binary: build.hash.clone(),
                },
                Some(&packed),
            )?;
        }
        Ok(())
    }
}

pub fn receive(study: &str, source: &str, compiler: &str, output: &Path) -> Result<Option<Build>> {
    let home = Home::project();
    if !crate::Limits::read()?.shared_builds {
        return Ok(None);
    }
    let db = home.open()?;
    let owner = db.get(study)?;
    db.available(study)?;
    let acl = db.permissions()?;
    let local = platform(compiler)?;
    for (_, ev) in db.list("build")? {
        let Action::Build {
            study: id,
            source: tree,
            platform,
            binary,
        } = &ev.action
        else {
            continue;
        };
        if id != study
            || tree != source
            || *platform != local
            || owner.author != ev.author
            || !acl.trusted(&ev)
        {
            continue;
        }
        ev.verify(home.root)?;
        let Ok(data) = db.contents(&ev) else { continue };
        let bytes = zstd::bulk::decompress(&data, LIMIT as usize)?;
        ensure!(model::digest(&bytes) == *binary, "Incorrect build digest");
        storage::folder(output)?;
        let path = output.join("pengvin");
        fs::write(&path, bytes)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o500))?;
        fs::write(output.join("revision"), source)?;
        return Ok(Some(Build::read(output)?));
    }
    Ok(None)
}

pub async fn verify(
    exp: &Experiment,
    bases: &[Base],
    blobs: &Path,
    services: &crate::Services,
) -> Result<Checked> {
    exp.validate()?;
    let compiler = sandbox::compiler().await?;
    let root = storage::cache().join("checked");
    storage::folder(&root)?;
    let _locked = storage::lock(&storage::cache().join("preflight.lock"))?
        .context("Another publication is checking its builds")?;
    let mut builds = Vec::new();
    let mut seen = BTreeSet::new();
    let profile = exp.settings.mesa.as_ref().and_then(|p| {
        (services.profile)(None)
            .ok()
            .filter(|profile| p.supported(profile))
    });
    let mut protected = Vec::new();
    let (_signal, mut cancel) = tokio::sync::watch::channel(false);
    for (index, snapshot) in exp.plan.builds().iter().enumerate() {
        let tree = &snapshot.content;
        if !seen.insert(tree.clone()) {
            continue;
        }
        let key = model::digest(&serde_json::to_vec(&(&compiler, tree))?);
        let dest = root.join(&key);
        protected.push(key);
        let driver = exp
            .settings
            .mesa
            .as_ref()
            .zip(profile.as_ref())
            .filter(|(p, _)| p.cached(index).is_none());
        let cached = Build::read(&dest).ok().filter(|cached| {
            cached.revision == *tree
                && fs::read_to_string(dest.join("checksum")).is_ok_and(|s| s == cached.hash)
        });
        if driver.is_none()
            && let Some(cached) = cached
        {
            builds.push(cached);
            continue;
        }
        let (base, delta) = bases
            .iter()
            .filter_map(|b| {
                snapshot
                    .deltas
                    .iter()
                    .find(|d| d.base == b.id)
                    .map(|d| (b, d))
            })
            .min_by_key(|(_, d)| d.bytes)
            .context("Source snapshot unavailable")?;
        let dir = tempfile::tempdir_in(&root)?;
        let work = dir.path();
        source::unpack(
            work,
            base,
            delta,
            &fs::read(blobs.join(&delta.payload))?,
            exp.min_protocol,
        )?;
        crate::compiler::run(
            sandbox::extract(work, 4096)?,
            work,
            &mut cancel,
            Duration::from_secs(120),
            None::<fn(u64)>,
        )
        .await?;
        source::verify(&work.join("src"), tree)?;
        if let Some((plan, profile)) = driver {
            plan.build(index, profile, &work.join("src"), &mut cancel)
                .await
                .context("Driver failed before publication")?;
            if let Some(cached) = cached {
                builds.push(cached);
                continue;
            }
        }
        eprintln!("Checking build {} before publication", index + 1);
        crate::compiler::run(
            sandbox::compile(work, tree, 4096)?,
            work,
            &mut cancel,
            Duration::from_secs(1800),
            Some(|_| {}),
        )
        .await
        .with_context(|| format!("Build {} failed before publication", index + 1))?;
        let out = work.join("output");
        ensure!(out.symlink_metadata()?.is_dir(), "Invalid build directory");
        let build = Build::read(&out)?;
        ensure!(build.revision == *tree, "Incorrect build revision");
        let stage = tempfile::tempdir_in(&root)?;
        fs::copy(build.binary, stage.path().join("pengvin"))?;
        fs::write(stage.path().join("revision"), tree)?;
        fs::write(stage.path().join("checksum"), build.hash)?;
        if dest.exists() {
            fs::remove_dir_all(&dest)?;
        }
        fs::rename(stage.path(), &dest)?;
        builds.push(Build::read(&dest)?);
    }
    crate::cache::keep_latest(&root, &protected);
    Ok(Checked { compiler, builds })
}
