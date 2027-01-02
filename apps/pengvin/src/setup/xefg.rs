//! The library XeFG needs on the matrix unit of an Arc B card besides the layer: dxil-spirv, built with a function that
//! translates the programs Intel's library hands over.

use super::sdk::{self, Download};
use super::tool::{self, tool};
use super::rr;
use crate::run::Reporter;
use crate::run::failure::{At, Failure};
use crate::settings::Settings;
use pengvin_core::config::en;
use pengvin_gpu::vk::dlssg::xefg::matrix::TRANSLATOR;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

const NEEDS: &[tool::Need] = &[
    tool("curl", "curl", "curl", "curl"),
    tool("tar", "tar", "tar", "tar"),
    tool("cmake", "cmake", "cmake", "cmake"),
    tool("ninja", "ninja", "ninja-build", "ninja-build"),
    tool("c++", "gcc", "gcc-c++", "g++"),
];

const SOURCES: [(&str, &str); 2] = [
    ("CMakeLists.txt", include_str!("xefg/CMakeLists.txt")),
    ("translate.cpp", include_str!("xefg/translate.cpp")),
];

const STAMP: &str = "source";
/// Beside the folder: the sources that could not be built, so a start does not try them again.
const FAILED: &str = "dxil.failed";

fn folder(settings: &Settings) -> PathBuf {
    settings.paths.xefg().join("dxil")
}

pub fn translator(settings: &Settings) -> PathBuf {
    folder(settings).join(TRANSLATOR)
}

pub fn downloads() -> Vec<Download> {
    rr::ARCHIVES.iter().map(rr::archive).collect()
}

fn source() -> String {
    let files = downloads();
    let parts: Vec<_> = SOURCES.iter().map(|(_, text)| text.as_bytes()).chain(files.iter().map(|file| file.sha256.as_bytes())).collect();
    tool::sha1(&parts)
}

pub fn installed(settings: &Settings) -> bool {
    translator(settings).is_file() && fs::read_to_string(folder(settings).join(STAMP)).is_ok_and(|stamp| stamp == source())
}

/// Whether the player has to ask setup to try again. Other sources are tried without that.
pub fn failed(settings: &Settings) -> bool {
    fs::read_to_string(settings.paths.xefg().join(FAILED)).is_ok_and(|stamp| stamp == source())
}

pub fn mark_failed(settings: &Settings) -> Result<(), Failure> {
    let mark = settings.paths.xefg().join(FAILED);
    fs::write(&mark, source()).at(mark.display())
}

pub fn plan(settings: &Settings) -> String {
    let folder = folder(settings);
    if installed(settings) {
        return format!("current in {}", folder.display());
    }
    let text = format!("would build dxil-spirv in {}", folder.display());
    match tool::missing(NEEDS) {
        Some(missing) => format!("{text}\n{missing}"),
        None => text,
    }
}

pub fn build(settings: &Settings, reporter: &Reporter) -> Result<(), Failure> {
    if installed(settings) {
        return Ok(());
    }
    tool::require("XeFG", NEEDS)?;
    let place = folder(settings);
    let parent = settings.paths.xefg();
    let temp = tempfile::tempdir_in(&parent).at(parent.display())?;
    let work = temp.path();
    let ready = work.join("ready");
    fs::create_dir(&ready).at(ready.display())?;
    let run = |command: &mut Command| tool::shows(command.current_dir(work), reporter).map_err(Failure::Build);

    reporter.installing_named(en("Downloading {name}…"), "Intel XeFG");
    for entry in rr::ARCHIVES {
        if crate::run::child::stopped() {
            return Err(Failure::Tool("Installation cancelled".into()));
        }
        let file = rr::archive(entry);
        let archive = work.join(&file.name);
        sdk::fetch(&file.url, file.sha256, &archive, reporter)?;
        fs::create_dir_all(work.join(entry.3)).at(entry.3)?;
        run(Command::new("tar").arg("xzf").arg(archive).args(["--strip-components=1", "-C", entry.3]))?;
    }

    reporter.installing(en("Installing…"));
    for (name, text) in SOURCES {
        fs::write(work.join(name), text).at(name)?;
    }
    run(Command::new("cmake").args(["-S", ".", "-B", "build", "-G", "Ninja", "-DCMAKE_BUILD_TYPE=Release", "-DDXIL_SPIRV_CLI=OFF"]))?;
    run(Command::new("cmake").args(["--build", "build", "--target", "pengvin_dxil", "-j", "4"]))?;
    fs::rename(work.join("build").join(TRANSLATOR), ready.join(TRANSLATOR)).at(TRANSLATOR)?;
    fs::rename(work.join("dxil-spirv/LICENSE.MIT"), ready.join("LICENSE.dxil-spirv")).at("LICENSE.MIT")?;
    fs::write(ready.join(STAMP), source()).at(STAMP)?;
    super::remove_path(&place)?;
    fs::rename(&ready, &place).at(place.display())?;
    super::remove_path(&parent.join(FAILED))
}
