use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail, ensure};
use ed25519_dalek::{Signature, VerifyingKey};

use crate::git::{self, StoreLock, git_bytes, git_output};
use crate::manifest::{Channel, MAINTAINER_PUBLIC_KEY, STABLE_BASE, UNSTABLE_BASE, is_lower_hex};
use crate::paths;

pub(crate) const RID: &str = "z2K8fticzSEZb5PF9YDFk2GHY3V3b";
const ROOT: &str = "d46a0e37432b76d7589eca41e84a4f349a6ab68d";
const DELEGATE: &str = "z6MkkqggdCL9gzKmDcrEYVjT4NW5TbB8E6jmkrnW34sj9oih";
const SIGNED: &str = "refs/pengvin/signed";

struct Release {
    main: String,
    unstable: String,
}

impl Release {
    fn commit(self, channel: Channel) -> String {
        match channel {
            Channel::Main => self.main,
            Channel::Unstable => self.unstable,
        }
    }
}

fn verified(store: &Path, tip: &str) -> Result<Release> {
    let refs = git_bytes(store, &["cat-file", "blob", &format!("{tip}:refs")])?;
    let signature = git_bytes(store, &["cat-file", "blob", &format!("{tip}:signature")])?;
    VerifyingKey::from_bytes(&MAINTAINER_PUBLIC_KEY)?
        .verify_strict(&refs, &Signature::from_slice(&signature)?)
        .context("Invalid Radicle release signature")?;
    let refs = std::str::from_utf8(&refs)?;
    let signed = |name: &str| -> Result<&str> {
        let mut values = refs.lines().filter_map(|line| {
            let (id, key) = line.split_once(' ')?;
            (key == name).then_some(id)
        });
        let id = values
            .next()
            .with_context(|| format!("Missing signed {name}"))?;
        ensure!(
            is_lower_hex(id, 40) && values.next().is_none(),
            "Invalid signed {name}"
        );
        Ok(id)
    };
    ensure!(signed("refs/rad/root")? == ROOT, "Wrong Radicle repository");
    let parent = git_output(store, &["rev-parse", "--verify", &format!("{tip}^")])?;
    ensure!(
        signed("refs/rad/sigrefs-parent")? == parent.trim(),
        "Invalid Radicle history"
    );
    let main = signed("refs/heads/main")?;
    let unstable = signed("refs/heads/unstable")?;
    ensure!(
        git::is_ancestor(store, STABLE_BASE, main)
            && git::is_ancestor(store, UNSTABLE_BASE, unstable),
        "Unverified Radicle release history"
    );
    Ok(Release {
        main: main.to_owned(),
        unstable: unstable.to_owned(),
    })
}

fn fetch(store: &Path, source: &str, channel: Channel) -> Result<String> {
    let prefix = format!("refs/namespaces/{DELEGATE}/refs");
    git_output(
        store,
        &[
            "-c",
            "credential.helper=",
            "-c",
            "fetch.fsckObjects=true",
            "-c",
            "http.followRedirects=false",
            "-c",
            "http.lowSpeedLimit=512",
            "-c",
            "http.lowSpeedTime=20",
            "fetch",
            "--quiet",
            "--atomic",
            "--no-tags",
            "--no-write-fetch-head",
            "--no-recurse-submodules",
            source,
            &format!("+{prefix}/rad/sigrefs:refs/incoming/signed"),
            &format!("+{prefix}/heads/main:refs/incoming/main"),
            &format!("+{prefix}/heads/unstable:refs/incoming/unstable"),
        ],
    )?;
    let tip = git_output(
        store,
        &["rev-parse", "--verify", "refs/incoming/signed^{commit}"],
    )?;
    let tip = tip.trim();
    let release = verified(store, tip)?;
    let mut updates = format!("update {SIGNED} {tip}\n");
    for (branch, commit) in [("main", &release.main), ("unstable", &release.unstable)] {
        let fetched = git_output(
            store,
            &["rev-parse", "--verify", &format!("refs/incoming/{branch}")],
        )?;
        ensure!(
            fetched.trim() == commit,
            "Radicle {branch} does not match the signed release"
        );
        if let Some(previous) = git::rev_parse_branch(store, branch) {
            ensure!(
                git::is_ancestor(store, &previous, commit),
                "Radicle supplied an older {branch} release"
            );
        }
        updates.push_str(&format!("update refs/heads/{branch} {commit}\n"));
    }
    if let Ok(previous) = git_output(store, &["rev-parse", "--verify", "-q", SIGNED]) {
        ensure!(
            git::is_ancestor(store, previous.trim(), tip),
            "Radicle supplied an older release"
        );
    }
    git::update_refs(store, &updates)?;
    Ok(release.commit(channel))
}

fn sync_node(store: &Path) -> bool {
    let Some(home) = store.parent().and_then(Path::parent) else {
        return false;
    };
    let rad = home.join("bin/rad");
    Command::new("timeout")
        .args(["--foreground", "-k", "2", "20"])
        .arg(if rad.is_file() {
            &rad
        } else {
            Path::new("rad")
        })
        .args([
            "sync",
            "--fetch",
            "--replicas",
            "1",
            "--max-replicas",
            "3",
            "--timeout",
            "8s",
            "--signed-refs-feature-level",
            "parent",
            &format!("rad:{RID}"),
        ])
        .stdin(Stdio::null())
        .output()
        .is_ok_and(|output| {
            output.status.success()
                && [&output.stdout, &output.stderr]
                    .into_iter()
                    .any(|bytes| String::from_utf8_lossy(bytes).contains("Target met"))
        })
}

pub(crate) fn revision(refresh: bool, unstable: bool) -> Result<String> {
    let channel = if unstable {
        Channel::Unstable
    } else {
        Channel::Main
    };
    let store = paths::radicle_mirror();
    let _lock = StoreLock::acquire(&store.with_extension("lock"))?;
    if !refresh {
        return Ok(verified(&store, SIGNED)?.commit(channel));
    }
    git::ensure_bare_store(&store)?;
    let node = paths::radicle_store();
    if node.is_dir()
        && let Some(path) = node.to_str()
        && sync_node(&node)
        && let Ok(commit) = fetch(&store, path, channel)
    {
        return Ok(commit);
    }
    if !git::has_commit(&store, STABLE_BASE)
        && let Some(src) = paths::src_dir().to_str()
    {
        git::git_status(
            &store,
            &[
                "fetch",
                "--no-tags",
                "--no-write-fetch-head",
                src,
                "+refs/pengvin/*:refs/local/*",
            ],
        );
    }
    let mut errors = Vec::new();
    for seed in ["pengvin.radicle.garden", "oak.radicle.garden"] {
        match fetch(&store, &format!("https://{seed}/{RID}.git"), channel) {
            Ok(commit) => return Ok(commit),
            Err(error) => errors.push(format!("{seed}: {error:#}")),
        }
    }
    bail!(
        "{}\nCould not verify a release from Radicle.",
        errors.join("\n")
    )
}
