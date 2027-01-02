//! The versions of each mod the built-in catalog listed before, read from the git history of its
//! `catalog.json`: each comes with a commit of the catalog that lists it, which it installs from.
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Seek, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

use super::{BuildLock, CATALOG_FILE, Cancelled, Catalog, CatalogMod, GTAHUB_BRANCH, GTAHUB_REPOSITORY, sources};
use super::{ensure_origin_remote, git_output};

/// How many versions before the listed one a mod keeps.
const KEPT: usize = 5;
/// The catalog's branch, as last fetched into the history's repository.
const HEAD: &str = "refs/pengvin/catalog";

/// A version of a mod the catalog listed before the one it lists now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PastVersion {
    pub version: String,
    /// The last commit of the catalog that lists it, with every fix it got under that version.
    pub commit: String,
    /// When the catalog began to list it, in seconds since 1970.
    pub listed: u64,
}

/// The past versions of each mod by its id, the newest first.
pub type History = HashMap<String, Vec<PastVersion>>;

/// A commit that changed the catalog.
#[derive(Debug, PartialEq, Eq)]
struct Change {
    /// The last commit before the next change.
    until: String,
    at: u64,
    blob: String,
}

/// What a past catalog says of its mods, without the fields this has no use for.
#[derive(Deserialize)]
struct Listing {
    /// Each a [`Listed`], read on its own so that one that cannot be leaves out no other.
    #[serde(default)]
    mods: Vec<serde_json::Value>,
    #[serde(default)]
    linked: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct Listed {
    #[serde(default)]
    id: String,
    #[serde(default)]
    version: String,
}

/// The past versions of the mods in GTAHub's catalog as of its `commit`. The first call downloads
/// the history of the catalog, without any mod's files; later ones only what is new since.
pub fn fetch(commit: &str, cancel: &AtomicBool) -> Result<History> {
    ensure!(super::is_commit_sha(commit), "invalid catalog commit {commit:?}");
    let repo = &super::browser_cache_dir().join("history");
    let _lock = BuildLock::acquire(repo)?;
    let attempt = || {
        let changes = sync(repo, commit, cancel)?;
        read(repo, &changes, cancel)
    };
    match attempt() {
        Err(why) if sources::looks_like_local_corruption(&why) => {
            fs::remove_dir_all(repo.join(".git")).with_context(|| repo.display().to_string())?;
            attempt()
        }
        result => result,
    }
    .context("mod version history")
}

/// The catalog's entry for the mod `id` as it was at `past`, one of the versions [`fetch`] gave.
pub fn entry(past: &PastVersion, id: &str) -> Result<CatalogMod> {
    let repo = &super::browser_cache_dir().join("history");
    let _lock = BuildLock::acquire(repo)?;
    let catalog = git_output(repo, &["cat-file", "blob", &format!("{}:{CATALOG_FILE}", past.commit)])?;
    let item = Catalog::parse(&catalog)?.mods.into_iter().find(|item| item.id == id);
    item.filter(|item| item.version == past.version)
        .with_context(|| format!("The catalog's {id} {} cannot be read.", past.version))
}

/// Brings the catalog's changes up to `commit` into `repo`, and every catalog they made.
fn sync(repo: &Path, commit: &str, cancel: &AtomicBool) -> Result<Vec<Change>> {
    let fetch = |options: &[&str], wants: &[&str]| {
        let mut args = vec!["-c", "http.followRedirects=false"];
        args.extend(options);
        args.extend(["--no-tags", "--no-auto-gc", "--filter=blob:none", "origin"]);
        args.extend(wants);
        sources::fetch_streamed(repo, &args, false, cancel, &mut |_, _| {})
    };
    sources::prepare_checkout(repo)?;
    ensure_origin_remote(repo, &format!("https://{}/{GTAHUB_REPOSITORY}.git", sources::GTAHUB_HOST))?;
    if git_output(repo, &["rev-parse", "--verify", "--quiet", HEAD]).is_ok_and(|head| head.trim() == commit) {
        tracing::debug!(commit, "mod version history is current");
    } else {
        fetch(&["fetch", "--progress"], &[&format!("+refs/heads/{GTAHUB_BRANCH}:{HEAD}")])?;
    }
    let log = git_output(
        repo,
        &[
            "log", "--first-parent", "-m", "--raw", "--no-abbrev", "--no-renames", "--no-show-signature",
            "--format=%H %ct %P", commit, "--", CATALOG_FILE,
        ],
    )?;
    let changes = parse_log(&log, commit)?;

    // Asked for one at a time, as git does on its own, they would take a request each.
    let here = git_output(repo, &["cat-file", "--batch-all-objects", "--unordered", "--batch-check=%(objectname)"])?;
    let here: HashSet<&str> = here.lines().collect();
    let mut asked = HashSet::new();
    let missing: Vec<&str> =
        changes.iter().map(|change| change.blob.as_str()).filter(|blob| !here.contains(blob) && asked.insert(*blob)).collect();
    if !missing.is_empty() {
        fetch(&["-c", "fetch.negotiationAlgorithm=noop", "fetch", "--progress", "--no-write-fetch-head"], &missing)?;
    }
    Ok(changes)
}

/// The changes in a `git log --raw` of the catalog from `head`, the newest first. One that deleted
/// the catalog is none.
fn parse_log(log: &str, head: &str) -> Result<Vec<Change>> {
    let mut changes = Vec::new();
    let mut until = head.to_owned();
    let mut commit: Option<(u64, String)> = None;
    for line in log.lines().filter(|line| !line.is_empty()) {
        if let Some(raw) = line.strip_prefix(':') {
            let (at, before) = commit.take().context("unexpected git log")?;
            let blob = raw.split_whitespace().nth(3).context("unexpected git log")?.to_owned();
            let until = std::mem::replace(&mut until, before);
            if !blob.bytes().all(|digit| digit == b'0') {
                changes.push(Change { until, at, blob });
            }
        } else {
            let mut fields = line.split(' ').skip(1);
            let at = fields.next().and_then(|at| at.parse().ok()).context("unexpected git log")?;
            commit = Some((at, fields.next().unwrap_or_default().to_owned()));
        }
    }
    Ok(changes)
}

/// Reads the catalog of each of `changes`, one at a time, and gathers the versions they list.
fn read(repo: &Path, changes: &[Change], cancel: &AtomicBool) -> Result<History> {
    let mut wanted = tempfile::tempfile().context("creating a temporary file")?;
    for change in changes {
        writeln!(wanted, "{}", change.blob)?;
    }
    wanted.rewind()?;
    let mut git = Command::new("git");
    git.current_dir(repo).args(sources::guarded(&["cat-file", "--batch"])).stdin(wanted).stdout(Stdio::piped()).stderr(Stdio::null());
    sources::isolate_git_env(&mut git, repo.parent());
    let mut child = git.spawn().context("git")?;
    let gathered = child.stdout.take().context("git stdout").and_then(|out| gather(&mut BufReader::new(out), changes, cancel));
    // Its output is closed by now, so it ends even when not all of it was read.
    let _ = child.kill();
    child.wait().context("git")?;
    gathered
}

/// The history in `catalogs`, a `git cat-file --batch` of the catalog of each of `changes`.
fn gather(catalogs: &mut impl BufRead, changes: &[Change], cancel: &AtomicBool) -> Result<History> {
    let mut history = History::new();
    // The version of each mod in the catalog read before, which is the one after it, and whether
    // its entry in `history` is still being dated.
    let mut after: HashMap<String, (String, bool)> = HashMap::new();
    let mut listed_now: HashMap<String, String> = HashMap::new();
    let mut text = Vec::new();
    for (index, change) in changes.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(anyhow::Error::new(Cancelled));
        }
        let mut header = String::new();
        catalogs.read_line(&mut header)?;
        let size: usize = header
            .trim_end()
            .strip_prefix(&format!("{} blob ", change.blob))
            .and_then(|size| size.parse().ok())
            .with_context(|| format!("unable to read past catalog {}", change.blob))?;
        text.resize(size + 1, 0);
        catalogs.read_exact(&mut text)?;
        let listing: Listing = match serde_json::from_slice(&text[..size]) {
            Ok(listing) => listing,
            Err(why) => {
                tracing::warn!(blob = change.blob, %why, "past mod catalog left out");
                continue;
            }
        };
        for entry in listing.mods.into_iter().chain(listing.linked) {
            let Listed { id, version } = match serde_json::from_value(entry) {
                Ok(listed) => listed,
                Err(why) => {
                    tracing::warn!(blob = change.blob, %why, "past mod catalog entry left out");
                    continue;
                }
            };
            if index == 0 {
                listed_now.insert(id.clone(), version.clone());
            }
            let known = history.entry(id.clone()).or_default();
            let dating = match after.get(&id) {
                Some((same, dating)) if *same == version => *dating,
                _ => {
                    let new = !version.is_empty()
                        && known.len() < KEPT
                        && listed_now.get(&id) != Some(&version)
                        && known.iter().all(|past| past.version != version);
                    if new {
                        known.push(PastVersion { version: version.clone(), commit: change.until.clone(), listed: change.at });
                    }
                    new
                }
            };
            if dating && let Some(past) = known.last_mut() {
                past.listed = change.at;
            }
            after.insert(id, (version, dating));
        }
    }
    history.retain(|id, past| listed_now.contains_key(id) && !past.is_empty());
    Ok(history)
}
