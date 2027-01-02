use std::path::{Path, PathBuf};
use pengvin_core::config::en;
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use pengvin_gpu::vk::dlssg::xefg;
use pengvin_hle::modules::fidelityfx::{DLL, FRAMEGEN_DLL};

use super::tool;
use crate::run::Reporter;
use crate::run::driver::FrameGenerationKernels;
use crate::run::failure::{At, Failure};
use crate::settings::Settings;

pub struct Download {
    pub name: String,
    pub url: String,
    pub sha256: &'static str,
}

static LOCAL: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

pub fn saved(settings: &Settings) -> PathBuf {
    settings.paths.deps.join("downloads")
}

pub(super) fn look_in(settings: &Settings) {
    let packaged = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.parent()?.join("share/pengvin/downloads")));
    *LOCAL.lock().unwrap_or_else(|e| e.into_inner()) =
        std::iter::once(saved(settings)).chain(packaged).collect();
}

fn local(digest: &str) -> Option<PathBuf> {
    let folders = LOCAL.lock().unwrap_or_else(|e| e.into_inner()).clone();
    folders.iter().find_map(|folder| find(folder, digest))
}

fn find(folder: &Path, digest: &str) -> Option<PathBuf> {
    let mut entries: Vec<_> = std::fs::read_dir(folder).ok()?.flatten().collect();
    entries.sort_by_key(|entry| entry.file_name());
    entries.into_iter().find_map(|entry| {
        let path = entry.path();
        if entry.file_type().ok()?.is_dir() {
            find(&path, digest)
        } else {
            verified(&path, digest).then_some(path)
        }
    })
}

pub(super) const FSR: &str = "https://raw.githubusercontent.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/7539ae8b6568ad29ed78a753404351daf3b5cca7/Kits/FidelityFX";
const CURL: [tool::Need; 1] = [tool::tool("curl", "curl", "curl", "curl")];

#[derive(Clone, Copy)]
struct Piece {
    name: &'static str,
    folder: &'static str,
    sha256: &'static str,
}

pub(super) const FSR_LICENSE: &str = "32357259b965d6a8001e9e508ba60eda6034027c5923a7d226ffbaff813c2bfb";

const AMD: [Piece; 3] = [
    Piece {
        name: DLL,
        folder: "signedbin",
        sha256: "4a7e895af6e0b615d40a84d59eb8c2b1054ad91cdd0c739567940270d51bdab7",
    },
    Piece {
        name: FRAMEGEN_DLL,
        folder: "signedbin",
        sha256: "d002dabff8c5e71eaa715fc99438cd4dc81230262a7897b16bc402efec3498b4",
    },
    Piece {
        name: "license.md",
        folder: "docs",
        sha256: FSR_LICENSE,
    },
];

const XESS: &str =
    "https://raw.githubusercontent.com/intel/xess/8fe81bdbbaf00b3c1b733fd0d830c333dc84e6f0";
const INTEL: [Piece; 3] = [
    Piece {
        name: "LICENSE.txt",
        folder: "",
        sha256: "784be42c39a4a4d03cf85d88e15e59d75828fca773ce45b8dbfffbd7eaf208df",
    },
    Piece {
        name: "third-party-programs.txt",
        folder: "",
        sha256: "e8d8899dbfc4de0e8ca25560be9358e03c1405d7c956d20a1838c3c709b9b51c",
    },
    Piece {
        name: pengvin_hle::modules::fidelityfx::xess::DLL,
        folder: "bin",
        sha256: "251659dd84a3e84de67c886a4186e01f3eca49b00641906fe38bb6b807e5d5b7",
    },
];

const PROGRAMS: &str =
    "https://github.com/dashdogy/MFG-Unlocker/releases/download/v1.7.3/MFGUnlocker-v1.7.3.zip";
const PROGRAMS_SHA: &str = "004a22747fd00aa0ea906b5d9a6f2f7ef35578631b7f3849da73cba811cd1222";
const NOTICES: &str = "https://raw.githubusercontent.com/dashdogy/MFG-Unlocker/v1.7.3";
const UNZIP: [tool::Need; 1] = [tool::tool("unzip", "unzip", "unzip", "unzip")];
const TAR: [tool::Need; 1] = [tool::tool("tar", "tar", "tar", "tar")];
const XEFG: [Piece; 6] = [
    INTEL[0],
    INTEL[1],
    Piece {
        name: xefg::DLL,
        folder: "bin",
        sha256: xefg::DLL_SHA,
    },
    Piece {
        name: "LICENSE",
        folder: NOTICES,
        sha256: "433da96087fd9b91afd44c6350ca92da53167c9636a0a71e428f71036d8c372f",
    },
    Piece {
        name: "NOTICE.md",
        folder: NOTICES,
        sha256: "5e62fd8b80e448996c61db08e8cfaa623b2152c39172056fede57556ecb6ec8f",
    },
    Piece {
        name: xefg::ARCHIVE,
        folder: "",
        sha256: xefg::ARCHIVE_SHA,
    },
];

fn vulkan_programs(folder: &Path, reporter: &Reporter) -> Result<(), Failure> {
    tool::require("XeFG", &UNZIP)?;
    let zip = folder.join("programs.zip");
    fetch(PROGRAMS, PROGRAMS_SHA, &zip, reporter)?;
    let out = Command::new("unzip")
        .arg("-p")
        .arg(&zip)
        .arg("MFGUnlocker.dll")
        .output()
        .at("unzip")?;
    let path = folder.join(xefg::ARCHIVE);
    if !out.status.success() {
        return Err(Failure::Fetch(
            "Could not extract the XeFG Vulkan shaders".into(),
        ));
    }
    let programs = xefg::extract(&out.stdout).map_err(Failure::Fetch)?;
    std::fs::write(&path, programs).at(path.display())?;
    if !verified(&path, xefg::ARCHIVE_SHA) {
        return Err(Failure::Fetch(
            "XeFG Vulkan shader checksum mismatch".into(),
        ));
    }
    Ok(())
}

pub fn verified(path: &Path, digest: &str) -> bool {
    use std::collections::HashMap;
    use std::os::unix::fs::MetadataExt;
    use std::sync::{LazyLock, Mutex};
    type Identity = (u64, u64, i64, i64, u64);
    static HASHES: LazyLock<Mutex<HashMap<PathBuf, (Identity, String)>>> =
        LazyLock::new(Default::default);
    let Ok(m) = path.metadata() else { return false };
    if !m.is_file() {
        return false;
    }
    let id = (m.dev(), m.ino(), m.ctime(), m.ctime_nsec(), m.len());
    let mut hashes = HASHES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((old, hash)) = hashes.get(path)
        && *old == id
    {
        return hash == digest;
    }
    let Ok(hash) = tool::sha256_of(path) else {
        return false;
    };
    let matches = hash == digest;
    hashes.retain(|path, _| path.exists());
    hashes.insert(path.to_owned(), (id, hash));
    matches
}

/// How many times in a row a download is tried again without getting any further.
const IDLE: u32 = 3;

fn stamp(path: &Path) -> Option<(u64, u64, i64, i64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let file = std::fs::metadata(path).ok()?;
    Some((file.dev(), file.ino(), file.ctime(), file.ctime_nsec(), file.len()))
}

fn wait(pause: Duration) -> bool {
    let deadline = Instant::now() + pause;
    while !crate::run::child::stopped() {
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            return true;
        };
        std::thread::sleep(left.min(Duration::from_millis(100)));
    }
    false
}

/// Runs a download to `path`, continuing from where it stopped whenever the connection breaks midway
/// and retrying up to `IDLE` times in a row when a run makes no progress.
/// curl's own `--retry` does not retry mid-transfer breaks, and `--retry-all-errors` starts the file
/// over from zero, `-C -` or not.
fn resumed(
    digest: &str,
    path: &Path,
    pause: Duration,
    mut run: impl FnMut(bool) -> Result<(), String>,
) -> Result<(), String> {
    let before = stamp(path);
    let size = || std::fs::metadata(path).map_or(0, |file| file.len());
    let mut continuing = false;
    let mut had = 0;
    let mut idle = 0;
    loop {
        let Err(error) = run(continuing) else {
            return Ok(());
        };
        if crate::run::child::stopped() {
            return Err(error);
        }
        let now = size();
        let progressed = if continuing {
            now > had
        } else if now > 0 && stamp(path) != before {
            continuing = true;
            true
        } else {
            false
        };
        if progressed {
            had = now;
            idle = 0;
        } else {
            if idle == 0 && continuing && tool::sha256_of(path).is_ok_and(|found| found == digest) {
                // It broke after the last byte, so there was nothing left to ask for.
                return Ok(());
            }
            idle += 1;
            if idle >= IDLE {
                return Err(error);
            }
        }
        if !wait(pause) {
            return Err(error);
        }
    }
}

pub fn fetch(url: &str, digest: &str, path: &Path, reporter: &Reporter) -> Result<(), Failure> {
    if let Some(found) = local(digest) {
        reporter.note(&format!("using {}", found.display()));
        std::fs::copy(&found, path).at(found.display())?;
        return Ok(());
    }
    tool::require("download", &CURL)?;
    let what = path.file_name().map_or_else(|| url.to_owned(), |name| name.to_string_lossy().into_owned());
    resumed(digest, path, Duration::from_secs(2), |continuing| {
        let mut curl = Command::new("curl");
        curl.args([
            "-q",
            "-fL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "30",
            // A terminal gets curl's bar; a window its meter, read for the step's ring; anything else stays quiet.
            if reporter.terminal() { "-#" } else if reporter.listens() { "-S" } else { "-sS" },
        ]);
        if continuing {
            curl.args(["-C", "-"]);
        }
        curl.arg("-o").arg(path).arg("--").arg(url);
        tool::downloaded(&mut curl, &what, reporter)
    })
    .map_err(|error| {
        let folder = LOCAL.lock().unwrap_or_else(|e| e.into_inner()).first().cloned();
        Failure::Fetch(match folder {
            Some(folder) => format!(
                "{error}\nTo set it up without internet, run pengvin setup --save on a connected computer and copy what it saves into {}.",
                folder.display()
            ),
            None => error,
        })
    })?;
    if tool::sha256_of(path).at(path.display())? != digest {
        return Err(Failure::Fetch(format!("SHA-256 mismatch for {url}")));
    }
    Ok(())
}

pub struct Sdk {
    dir: PathBuf,
    name: &'static str,
    url: &'static str,
    pieces: &'static [Piece],
}

impl Sdk {
    pub fn fsr4(settings: &Settings) -> Self {
        Self {
            dir: settings.paths.fsr4(),
            name: "AMD FSR",
            url: FSR,
            pieces: &AMD,
        }
    }

    pub fn xess(settings: &Settings) -> Self {
        Self {
            dir: settings.paths.xess(),
            name: "Intel XeSS",
            url: XESS,
            pieces: &INTEL,
        }
    }

    pub fn xefg(settings: &Settings) -> Self {
        Self {
            dir: settings.paths.xefg(),
            name: "Intel XeFG",
            url: XESS,
            pieces: &XEFG,
        }
    }

    fn source(&self, piece: &Piece) -> Download {
        if piece.name == xefg::ARCHIVE {
            return Download {
                name: PROGRAMS.rsplit('/').next().unwrap_or(PROGRAMS).to_owned(),
                url: PROGRAMS.to_owned(),
                sha256: PROGRAMS_SHA,
            };
        }
        let url = match piece.folder {
            NOTICES => format!("{NOTICES}/{}", piece.name),
            "" => format!("{}/{}", self.url, piece.name),
            folder => format!("{}/{folder}/{}", self.url, piece.name),
        };
        Download {
            name: piece.name.to_owned(),
            url,
            sha256: piece.sha256,
        }
    }

    pub fn downloads(&self) -> Vec<Download> {
        self.pieces.iter().map(|piece| self.source(piece)).collect()
    }

    fn lacking(&self) -> impl Iterator<Item = &'static Piece> + '_ {
        self.pieces
            .iter()
            .filter(|p| !verified(&self.dir.join(p.name), p.sha256))
    }

    pub fn installed(&self) -> bool {
        self.lacking().next().is_none()
    }

    pub fn plan(&self) -> String {
        let names: Vec<_> = self.lacking().map(|piece| piece.name).collect();
        if names.is_empty() {
            return format!("current in {}", self.dir.display());
        }
        let text = format!(
            "would fetch {} into {}",
            names.join(", "),
            self.dir.display()
        );
        match tool::missing(&CURL).or_else(|| {
            names
                .contains(&xefg::ARCHIVE)
                .then(|| tool::missing(&UNZIP))
                .flatten()
        }) {
            Some(missing) => format!("{text}\n{missing}"),
            None => text,
        }
    }

    pub fn run(&self, reporter: &Reporter) -> Result<(), Failure> {
        let missing: Vec<_> = self.lacking().collect();
        if missing.is_empty() {
            reporter.note(&format!("{}: current in {}", self.name, self.dir.display()));
            return Ok(());
        }
        std::fs::create_dir_all(&self.dir).at(self.dir.display())?;
        let staging = tempfile::tempdir_in(&self.dir).at(self.dir.display())?;
        reporter.installing_named(en("Downloading {name}…"), &self.name);
        for p in &missing {
            if p.name == xefg::ARCHIVE {
                reporter.note("XeFG: downloading Vulkan shaders");
                vulkan_programs(staging.path(), reporter)?;
                continue;
            }
            if p.folder != NOTICES {
                reporter.note(&format!("{}: downloading {}", self.name, p.name));
            }
            let source = self.source(p);
            fetch(
                &source.url,
                source.sha256,
                &staging.path().join(p.name),
                reporter,
            )?;
        }
        if crate::run::child::stopped() {
            return Err(Failure::Tool("Installation cancelled".into()));
        }
        for p in missing {
            let to = self.dir.join(p.name);
            std::fs::rename(staging.path().join(p.name), &to).at(to.display())?;
        }
        reporter.note(&format!(
            "{}: installed in {}",
            self.name,
            self.dir.display()
        ));
        Ok(())
    }
}

pub fn apex_installed(settings: &Settings) -> bool {
    use pengvin_gpu::vk::dlssg::apex;
    let dir = settings.paths.apex_nr();
    apex::has_models(&dir) && verified(&dir.join(apex::LIBRARY), apex::SHA)
}

/// The compiler for Apex NR's NVIDIA kernels, on the cards that run them through NVK.
fn apex_compiler(settings: &Settings) -> Option<PathBuf> {
    use pengvin_gpu::vk::dlssg::apex::cuda;
    let runs = matches!(super::dlssg_kernels(settings), FrameGenerationKernels::Compiled(card) if cuda::runs_on(card));
    runs.then(|| settings.paths.apex_package().join(cuda::COMPILER))
}

pub fn apex_lacks_compiler(settings: &Settings) -> bool {
    apex_compiler(settings).is_some_and(|compiler| !compiler.is_file())
}

const SDK_ARCHIVE: &str =
    "https://github.com/apex-compute/ANR/releases/download/v0.2.1/anr-sdk-linux-x64-0.2.1.tar.gz";
const SDK_SHA: &str = "172c19e4ca50c02a588783c381ad7aacb7828696e019aa63e429d75bcfc4dc89";

pub fn apex_downloads(settings: &Settings) -> Vec<Download> {
    let library = Download {
        name: SDK_ARCHIVE
            .rsplit('/')
            .next()
            .unwrap_or(SDK_ARCHIVE)
            .to_owned(),
        url: SDK_ARCHIVE.to_owned(),
        sha256: SDK_SHA,
    };
    std::iter::once(library).chain(apex_compiler(settings).map(|_| super::kernels::download())).collect()
}

pub fn apex(settings: &Settings, reporter: &Reporter) -> Result<(), Failure> {
    if !apex_installed(settings) {
        install_apex(settings, reporter)?;
    }
    if let Some(compiler) = apex_compiler(settings).filter(|compiler| !compiler.is_file())
        && let Err(failure) = super::kernels::keep_compiler(&compiler, reporter)
    {
        if crate::run::child::stopped() {
            return Err(failure);
        }
        tracing::warn!(reason = failure.message(), "Apex NR has no kernel compiler");
        reporter.note("NVIDIA's kernel compiler could not be installed, so Apex NR runs slower.");
    }
    Ok(())
}

fn install_apex(settings: &Settings, reporter: &Reporter) -> Result<(), Failure> {
    use pengvin_gpu::vk::dlssg::apex;
    let to = settings.paths.apex_package();
    if to.exists() {
        return Err(Failure::Config(format!(
            "Incomplete Apex NR installation. Move {} aside and run `{} setup apex-nr` again.",
            to.display(),
            pengvin_core::paths::program()
        )));
    }
    tool::require("Apex NR", &TAR)?;
    let parent = to.parent().unwrap();
    std::fs::create_dir_all(parent).at(parent.display())?;
    let staging = tempfile::tempdir_in(parent).at(parent.display())?;
    let archive = staging.path().join("sdk.tar.gz");
    let package = staging.path().join("package");
    std::fs::create_dir(&package).at(package.display())?;
    reporter.installing(en("Downloading Apex NR 0.2.1 from Apex Compute…"));
    fetch(SDK_ARCHIVE, SDK_SHA, &archive, reporter)?;
    tool::shows(
        Command::new("tar")
            .arg("-xzf")
            .arg(&archive)
            .arg("-C")
            .arg(&package),
        reporter,
    )
    .map_err(Failure::Fetch)?;
    let dir = package.join(apex::PROVIDER);
    if !apex::has_models(&dir) || !verified(&dir.join(apex::LIBRARY), apex::SHA) {
        return Err(Failure::Fetch("Apex NR provider verification failed".into()));
    }
    std::fs::rename(&package, &to).at(to.display())
}
