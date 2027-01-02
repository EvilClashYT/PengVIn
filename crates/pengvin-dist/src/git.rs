//! Local bare Git store management, one-time migration from legacy Radicle/checkout stores,
//! bundle verification, and atomic ref promotion.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail, ensure};

use crate::manifest::{
    Channel, INSTALLER_STABLE_BASE, ReleaseManifest, STABLE_BASE, UNSTABLE_BASE,
};
use crate::paths;

pub struct StoreLock {
    _file: fs::File,
}

impl StoreLock {
    pub fn acquire(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .with_context(|| format!("opening lock {}", path.display()))?;
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
        ensure!(
            rc == 0,
            "failed to acquire lock {}: {}",
            path.display(),
            std::io::Error::last_os_error()
        );
        Ok(Self { _file: file })
    }
}

fn git_cmd(repo: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1");
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_COMMON_DIR",
        "GIT_NAMESPACE",
    ] {
        cmd.env_remove(key);
    }
    cmd.arg("-C").arg(repo).stdin(Stdio::null());
    cmd
}

pub fn git_output(repo: &Path, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8_lossy(&git_bytes(repo, args)?).into_owned())
}

pub(crate) fn git_bytes(repo: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let out = git_cmd(repo)
        .args(args)
        .output()
        .with_context(|| format!("running git {:?}", args))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        bail!("git {:?} failed: {stderr}", args);
    }
    Ok(out.stdout)
}

pub fn git_status(repo: &Path, args: &[&str]) -> bool {
    git_cmd(repo)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

pub fn ensure_bare_store(store: &Path) -> Result<()> {
    if store.join("objects").is_dir() {
        return Ok(());
    }
    if let Some(parent) = store.parent() {
        fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    }
    let out = Command::new("git")
        .args(["init", "-q", "--bare", "--initial-branch=main", "--template="])
        .arg(store)
        .stdin(Stdio::null())
        .output()
        .context("initializing bare git mirror")?;
    ensure!(
        out.status.success(),
        "git init failed for {}: {}",
        store.display(),
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(())
}

/// Copies existing objects locally from legacy `~/.radicle/storage`, `$data/mirrors/radicle`,
/// or `$data/src` into `$store` once so migrating installs avoid downloading `base.bundle`.
/// Resulting `$store` is 100% self-contained (no alternates), so deleting `~/.radicle` later is safe.
pub fn migrate_local_objects(store: &Path) -> Result<()> {
    if has_commit(store, STABLE_BASE) {
        return Ok(());
    }
    let candidates = [
        paths::radicle_mirror(),
        paths::radicle_store(),
        paths::src_dir(),
    ];
    for candidate in candidates {
        let has_objects =
            candidate.join("objects").is_dir() || candidate.join(".git/objects").is_dir();
        if !has_objects {
            continue;
        }
        let Some(candidate_str) = candidate.to_str() else {
            continue;
        };
        ensure_bare_store(store)?;
        let _ = git_cmd(store)
            .args([
                "-c",
                "fetch.fsckObjects=true",
                "fetch",
                "-q",
                "--no-tags",
                "--no-write-fetch-head",
                candidate_str,
                "+refs/heads/*:refs/pengvin-seed/heads/*",
                "+refs/pengvin/*:refs/pengvin-seed/pengvin/*",
                "+refs/namespaces/z6MkkqggdCL9gzKmDcrEYVjT4NW5TbB8E6jmkrnW34sj9oih/refs/heads/*:refs/pengvin-seed/radicle/*",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if has_commit(store, STABLE_BASE) {
            break;
        }
    }
    Ok(())
}

pub fn has_commit(store: &Path, oid: &str) -> bool {
    store.join("objects").is_dir()
        && git_status(store, &["cat-file", "-e", &format!("{oid}^{{commit}}")])
}

pub fn is_ancestor(store: &Path, ancestor: &str, descendant: &str) -> bool {
    git_status(store, &["merge-base", "--is-ancestor", ancestor, descendant])
}

pub fn rev_parse_branch(store: &Path, branch: &str) -> Option<String> {
    let out = git_output(store, &["rev-parse", "--verify", "-q", &format!("refs/heads/{branch}^{{commit}}")]).ok()?;
    let oid = out.trim().to_owned();
    (oid.len() == 40).then_some(oid)
}

/// Returns true if `store` already contains the signed release commit(s) and passes ancestry floors.
pub fn store_has_manifest(store: &Path, manifest: &ReleaseManifest, installer: bool) -> bool {
    let stable_floor = if installer { INSTALLER_STABLE_BASE } else { STABLE_BASE };
    if rev_parse_branch(store, "main").as_deref() != Some(manifest.m.as_str()) {
        return false;
    }
    if !is_ancestor(store, stable_floor, &manifest.m) {
        return false;
    }
    if let Some(u) = &manifest.u {
        if rev_parse_branch(store, "unstable").as_deref() != Some(u.as_str()) {
            return false;
        }
        if !is_ancestor(store, UNSTABLE_BASE, u) {
            return false;
        }
    }
    true
}

/// Checks whether a delta bundle can be verified directly against `store` without needing `base`.
pub fn bundle_verifies_against_store(store: &Path, bundle: &Path) -> bool {
    let Some(bundle_str) = bundle.to_str() else {
        return false;
    };
    git_status(store, &["bundle", "verify", bundle_str])
}

/// Applies one or more verified `.bundle` files (in order: `base` if needed, then `delta`)
/// into a staging ref prefix, verifies exact commit SHAs, ancestry floors, and monotonic
/// progression against existing local branches, and promotes atomically via `git update-ref --stdin`.
pub fn apply_bundles_and_verify(
    store: &Path,
    bundles: &[PathBuf],
    manifest: &ReleaseManifest,
    installer: bool,
) -> Result<()> {
    ensure_bare_store(store)?;
    let stage = format!("refs/pengvin-stage-{}", std::process::id());
    clear_prefix(store, &stage);

    let res = (|| -> Result<()> {
        for bundle in bundles {
            let bundle_str = bundle.to_str().context("non-UTF-8 bundle path")?;
            let out = git_cmd(store)
                .args([
                    "-c",
                    "fetch.fsckObjects=true",
                    "fetch",
                    "-q",
                    "--no-tags",
                    "--no-write-fetch-head",
                    "--no-recurse-submodules",
                    bundle_str,
                    &format!("+refs/heads/*:{stage}/*"),
                ])
                .output()
                .with_context(|| format!("unbundling {}", bundle.display()))?;
            ensure!(
                out.status.success(),
                "git fetch from bundle {} failed: {}",
                bundle.display(),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }

        // Verify main commit matches the signed manifest and descends from stable floor.
        // In a delta bundle where only `unstable` moved, `stage/main` may be absent if `manifest.m`
        // is already present in `store`; when `stage/main` IS present it must match exactly.
        if let Ok(staged_main) = git_output(
            store,
            &["rev-parse", "--verify", "-q", &format!("{stage}/main^{{commit}}")],
        ) {
            let staged_main = staged_main.trim();
            ensure!(
                staged_main == manifest.m,
                "bundle main commit {staged_main} does not match signed commit {}",
                manifest.m
            );
        }
        ensure!(
            has_commit(store, &manifest.m),
            "bundle did not provide signed main commit {}",
            manifest.m
        );
        let stable_floor = if installer { INSTALLER_STABLE_BASE } else { STABLE_BASE };
        ensure!(
            is_ancestor(store, stable_floor, &manifest.m),
            "signed main commit {} does not descend from required stable base {stable_floor}",
            manifest.m
        );
        if let Some(prev_main) = rev_parse_branch(store, "main") {
            ensure!(
                prev_main == manifest.m || is_ancestor(store, &prev_main, &manifest.m),
                "release main {} does not follow previously verified main {prev_main}",
                manifest.m
            );
        }

        // Verify unstable when advertised in the signed manifest.
        let promoted_unstable = if let Some(expected_u) = &manifest.u {
            if let Ok(staged_u) = git_output(
                store,
                &["rev-parse", "--verify", "-q", &format!("{stage}/unstable^{{commit}}")],
            ) {
                let staged_u = staged_u.trim();
                ensure!(
                    staged_u == *expected_u,
                    "bundle unstable commit {staged_u} does not match signed commit {expected_u}"
                );
            }
            ensure!(
                has_commit(store, expected_u),
                "bundle did not provide signed unstable commit {expected_u}"
            );
            ensure!(
                is_ancestor(store, UNSTABLE_BASE, expected_u),
                "signed unstable commit {expected_u} does not descend from required unstable base {UNSTABLE_BASE}"
            );
            if let Some(prev_u) = rev_parse_branch(store, "unstable") {
                ensure!(
                    prev_u == *expected_u || is_ancestor(store, &prev_u, expected_u),
                    "release unstable {expected_u} does not follow previously verified unstable {prev_u}"
                );
            }
            Some(expected_u.as_str())
        } else {
            None
        };

        // Atomic ref promotion + cleanup of staging and migration seed refs.
        let mut stdin_cmds = String::new();
        stdin_cmds.push_str(&format!("update refs/heads/main {}\n", manifest.m));
        if let Some(u) = promoted_unstable {
            stdin_cmds.push_str(&format!("update refs/heads/unstable {u}\n"));
        } else if rev_parse_branch(store, "unstable").is_some() {
            stdin_cmds.push_str("delete refs/heads/unstable\n");
        }
        for prefix in [&stage, "refs/pengvin-seed"] {
            if let Ok(refs) = git_output(store, &["for-each-ref", "--format=delete %(refname)", prefix]) {
                stdin_cmds.push_str(&refs);
            }
        }

        update_refs(store, &stdin_cmds)
    })();

    if res.is_err() {
        clear_prefix(store, &stage);
    }
    res
}

pub(crate) fn update_refs(store: &Path, stdin_cmds: &str) -> Result<()> {
    let mut child = git_cmd(store)
        .args(["update-ref", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("running git update-ref --stdin")?;
    if let Some(mut pipe) = child.stdin.take() {
        pipe.write_all(stdin_cmds.as_bytes())?;
    }
    let out = child.wait_with_output()?;
    ensure!(
        out.status.success(),
        "atomic ref promotion failed: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(())
}

fn clear_prefix(store: &Path, prefix: &str) {
    let Ok(refs) = git_output(store, &["for-each-ref", "--format=delete %(refname)", prefix]) else {
        return;
    };
    if refs.is_empty() {
        return;
    }
    if let Ok(mut child) = git_cmd(store)
        .args(["update-ref", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        if let Some(mut pipe) = child.stdin.take() {
            let _ = pipe.write_all(refs.as_bytes());
        }
        let _ = child.wait();
    }
}

/// Removes cached `.bundle` and `.bundle.torrent` files no longer referenced by `manifest`.
pub fn prune_old_bundles(bundles_dir: &Path, manifest: &ReleaseManifest) {
    let Ok(entries) = fs::read_dir(bundles_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let data = name.strip_suffix(".torrent").unwrap_or(name);
        if manifest.files().any(|file| file.name == data) {
            continue;
        }
        if data.ends_with(".bundle") || data == crate::manifest::LAUNCHER_IMAGE {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Resolves the verified commit for `channel` inside `store` against `manifest`.
pub fn verified_channel_commit(
    store: &Path,
    manifest: &ReleaseManifest,
    channel: Channel,
    installer: bool,
) -> Result<String> {
    let Some(commit) = manifest.commit_for(channel) else {
        bail!("no {} release is present in the signed manifest", channel.branch_name());
    };
    let floor = match channel {
        Channel::Main if installer => INSTALLER_STABLE_BASE,
        Channel::Main => STABLE_BASE,
        Channel::Unstable => UNSTABLE_BASE,
    };
    ensure!(
        has_commit(store, commit) && is_ancestor(store, floor, commit),
        "verified {} commit {commit} is not present in {}",
        channel.branch_name(),
        store.display()
    );
    Ok(commit.to_owned())
}
