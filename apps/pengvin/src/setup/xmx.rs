//! What runs Intel's kernels on the matrix unit of an Arc B card, installed with the steps that need it: the xess-xmx layer
//! (MIT) and Intel's compiler, with which the layer compiles the kernels. Files the player has put into [`Paths::xmx`]
//! stay as they are.
//!
//! [`Paths::xmx`]: crate::settings::Paths::xmx

use super::sdk::{self, Download};
use super::tool::{self, tool};
use crate::run::Reporter;
use crate::run::failure::{At, Failure};
use crate::settings::Settings;
use pengvin_core::config::en;
use pengvin_gpu::vk::dlssg::xefg::DLL;
use pengvin_gpu::vk::xmx::Asked;
use std::fs;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::process::Command;

/// `layer` and `tools` come from the layer's release, the two others are `usr` of Intel's packages.
const PARTS: [&str; 4] = ["layer", "tools/cm-compile.sh", "igc/igc", "igc/neo"];

const NEEDS: &[tool::Need] = &[
    tool("curl", "curl", "curl", "curl"),
    tool("unzip", "unzip", "unzip", "unzip"),
    tool("tar", "tar", "tar", "tar"),
];

const LAYER: &str = "https://github.com/HHHHanasak1/xess-xmx-linux/releases/download/20261219/xess-xmx-linux-20261219.zip";
const LAYER_SHA: &str = "e450271fddb1181424d4a488d2e698586378e2d2373878818944bda06a8439de";

/// One of Intel's Debian packages of its compiler, and the folder that gets what it has in `usr`.
struct Package {
    url: &'static str,
    sha256: &'static str,
    folder: &'static str,
}

const COMPILER: [Package; 2] = [
    Package {
        url: "https://github.com/intel/intel-graphics-compiler/releases/download/v2.10.10/intel-igc-core-2_2.10.10%2B18926_amd64.deb",
        sha256: "ec3b8e6bb3d6371d3b9963c32ddb1d5315e6b0c3f4ae1d91a7515b5a8907ffe6",
        folder: "igc",
    },
    Package {
        url: "https://github.com/intel/compute-runtime/releases/download/25.44.36015.8/intel-ocloc_25.44.36015.8-0_amd64.deb",
        sha256: "53e86e8c6fbf874d0aa9b62d7e4309186c1733a003cd2d70518997fbb8174002",
        folder: "neo",
    },
];

const KEPT: [&str; 4] = ["layer", "tools", "LICENSE", "THIRD_PARTY.md"];

/// Only in a folder that setup has made.
const STAMP: &str = "source";

pub fn present(settings: &Settings) -> bool {
    let folder = settings.paths.xmx();
    PARTS.iter().all(|part| folder.join(part).exists())
}

fn download(url: &str, sha256: &'static str) -> Download {
    Download { name: url.rsplit('/').next().unwrap_or(url).replace("%2B", "+"), url: url.to_owned(), sha256 }
}

pub fn downloads() -> Vec<Download> {
    std::iter::once(download(LAYER, LAYER_SHA)).chain(COMPILER.iter().map(|package| download(package.url, package.sha256))).collect()
}

fn source() -> String {
    downloads().iter().map(|file| file.sha256).collect::<Vec<_>>().join("\n")
}

fn stamp(settings: &Settings) -> Option<String> {
    fs::read_to_string(settings.paths.xmx().join(STAMP)).ok()
}

/// Whether nothing is left to fetch. What the player has put there counts whatever its version.
pub fn current(settings: &Settings) -> bool {
    present(settings) && stamp(settings).is_none_or(|stamp| stamp == source())
}

/// Beside the folder: the files that could not be installed, so a start does not fetch them again.
fn mark(settings: &Settings) -> PathBuf {
    settings.paths.deps.join("xmx.failed")
}

/// Whether the player has to ask setup to try again. Other files are tried without that.
pub fn failed(settings: &Settings) -> bool {
    fs::read_to_string(mark(settings)).is_ok_and(|stamp| stamp == source())
}

pub fn mark_failed(settings: &Settings) -> Result<(), Failure> {
    let mark = mark(settings);
    fs::write(&mark, source()).at(mark.display())
}

/// Removes what setup has installed, and nothing of the player's.
pub fn remove(settings: &Settings) -> Result<(), Failure> {
    super::remove_path(&mark(settings))?;
    match stamp(settings) {
        Some(_) => super::remove_path(&settings.paths.xmx()),
        None => Ok(()),
    }
}

pub fn plan(settings: &Settings) -> String {
    let folder = settings.paths.xmx();
    if current(settings) {
        return format!("current in {}", folder.display());
    }
    let text = format!("would fetch the xess-xmx layer and Intel's kernel compiler into {}", folder.display());
    match tool::missing(NEEDS) {
        Some(missing) => format!("{text}\n{missing}"),
        None => text,
    }
}

pub fn install(settings: &Settings, reporter: &Reporter) -> Result<(), Failure> {
    if current(settings) {
        return Ok(());
    }
    tool::require("XMX", NEEDS)?;
    let place = settings.paths.xmx();
    let temp = tempfile::tempdir_in(&settings.paths.deps).at(&settings.paths.deps)?;
    let work = temp.path();
    let ready = work.join("ready");
    fs::create_dir_all(ready.join("igc")).at(ready.display())?;
    let run = |command: &mut Command| tool::shows(command.current_dir(work), reporter).map_err(Failure::Build);
    let fetch = |file: &Download| -> Result<_, Failure> {
        if crate::run::child::stopped() {
            return Err(Failure::Tool("Installation cancelled".into()));
        }
        let to = work.join(&file.name);
        sdk::fetch(&file.url, file.sha256, &to, reporter)?;
        Ok(to)
    };

    reporter.installing_named(en("Downloading {name}…"), "Intel XMX");
    run(Command::new("unzip").arg("-q").arg(fetch(&download(LAYER, LAYER_SHA))?).args(["-d", "package"]))?;
    for name in KEPT {
        fs::rename(work.join("package/xess-xmx-linux-20261219").join(name), ready.join(name)).at(name)?;
    }
    for &Package { url, sha256, folder } in &COMPILER {
        let package = fetch(&download(url, sha256))?;
        let files = files_of(&fs::read(&package).at(package.display())?)
            .ok_or_else(|| Failure::Fetch(format!("{} is damaged", package.display())))?;
        fs::write(work.join("files.tar"), files).at("files.tar")?;
        fs::create_dir(work.join(folder)).at(folder)?;
        run(Command::new("tar").args(["xf", "files.tar", "--no-same-owner", "-C", folder]))?;
        fs::rename(work.join(folder).join("usr"), ready.join("igc").join(folder)).at(folder)?;
    }
    if place.exists() && stamp(settings).is_none() {
        for part in PARTS.iter().filter(|part| !place.join(part).exists()) {
            let to = place.join(part);
            let folder = to.parent().unwrap_or(&place);
            fs::create_dir_all(folder).at(folder.display())?;
            fs::rename(ready.join(part), &to).at(to.display())?;
        }
    } else {
        fs::write(ready.join(STAMP), source()).at(STAMP)?;
        super::remove_path(&place)?;
        fs::rename(&ready, &place).at(place.display())?;
    }
    super::remove_path(&mark(settings))
}

pub fn asked(settings: &Settings) -> Asked {
    let folder = settings.paths.xmx();
    let mut files: Vec<_> = ["layer", "tools", "igc/igc/local/lib", "igc/neo/bin"]
        .iter()
        .filter_map(|part| std::fs::read_dir(folder.join(part)).ok())
        .flat_map(|files| files.flatten().map(|file| file.path()))
        .chain([
            settings.paths.xess().join("libxess.dll"),
            settings.paths.xefg().join(DLL),
        ])
        // Not when they were written: the layer's archive gives every file the same date.
        .map(|path| {
            (
                std::fs::metadata(&path)
                    .ok()
                    .map(|file| (file.ctime(), file.ctime_nsec(), file.len())),
                path,
            )
        })
        .collect();
    files.sort();
    Asked {
        folder: settings.paths.xmx_kernels(),
        parts: tool::sha1(&[format!("{files:?}").as_bytes()]),
    }
}

/// The archive with the files of a Debian package, which is an `ar` archive. Read here because `tar` may lack zstd.
fn files_of(package: &[u8]) -> Option<Vec<u8>> {
    let mut rest = package.strip_prefix(b"!<arch>\n")?;
    loop {
        let (head, body) = rest.split_at_checked(60)?;
        let size: usize = std::str::from_utf8(&head[48..58]).ok()?.trim().parse().ok()?;
        let member = body.get(..size)?;
        if head.starts_with(b"data.tar.zst") {
            let mut files = Vec::new();
            zstd::stream::read::Decoder::new(member).ok()?.read_to_end(&mut files).ok()?;
            return Some(files);
        }
        if head.starts_with(b"data.tar") {
            return Some(member.to_vec());
        }
        rest = body.get(size.next_multiple_of(2)..)?;
    }
}
