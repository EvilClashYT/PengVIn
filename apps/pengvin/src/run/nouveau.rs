//! What stands between an NVIDIA card and NVK sharing the title's memory with it.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use pengvin_core::config::en;
use pengvin_gpu::vk::cuda::{Architecture, chip_of_device};

use super::Reporter;
use super::desktop;
use super::driver::{Gpu, NVIDIA};
use crate::setup::firmware::{self, Firmware};
use crate::setup::nouveau::{Module as Built, NEWER_FIRMWARE_PROFILE, TRUSTED, newer_firmware_version, running, version};
use crate::setup::tool;

/// The kernel side of an NVIDIA card, as NVK sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Module {
    /// The patched Nouveau module drives the card.
    Patched,
    /// A Nouveau module patched by another PengVIn version drives the card.
    Older,
    /// The standard Nouveau module drives the card.
    Standard,
    /// Another kernel driver drives the card, named as the kernel names it.
    Other(String),
    /// No kernel driver drives the card.
    Unbound,
    /// Nouveau drives the card, but its render node did not answer.
    Unreadable,
}

impl Module {
    /// The Nouveau module in a report, a log or a record.
    pub fn name(&self) -> Option<&'static str> {
        match self {
            Self::Patched => Some("current"),
            Self::Older => Some("older"),
            Self::Standard => Some("standard"),
            _ => None,
        }
    }

    /// One sentence on what this means for running the title on NVK.
    pub fn advice(&self) -> String {
        match self {
            Self::Patched => "NVK can share the title's memory with this card.".to_owned(),
            Self::Older => "NVK can share the title's memory with this card, but its Nouveau module is from another PengVIn version.".to_owned(),
            Self::Standard => "NVK needs the patched Nouveau module to share the title's memory.".to_owned(),
            Self::Other(name) if name == "nvidia" => "The card runs NVIDIA's own driver: NVK runs beside it as an experiment, without the Nouveau module.".to_owned(),
            Self::Other(name) => format!("The card runs the {name} kernel driver: NVK needs the Nouveau module."),
            Self::Unbound => "No kernel driver runs the card: NVK needs the Nouveau module.".to_owned(),
            Self::Unreadable => "The card runs Nouveau, but PengVIn could not ask which module it is.".to_owned(),
        }
    }
}

/// The kernel side of an NVIDIA card.
pub fn of(gpu: &Gpu) -> Module {
    module(&gpu.sysfs, Path::new("/dev/dri"))
}

/// Whether the Nouveau module in the kernel is made of this build's patches, whoever built it.
pub fn current() -> bool {
    let loaded = std::fs::read_to_string("/sys/module/nouveau/version").unwrap_or_default();
    let loaded = loaded.trim();
    // A profile of `build-nouveau.sh` follows the version after a dash. The one for the newer firmware has to match too.
    let (patches, profile) = loaded.split_once('-').unwrap_or((loaded, ""));
    if profile.starts_with(NEWER_FIRMWARE_PROFILE) { loaded == newer_firmware_version() } else { patches == version() }
}

fn module(sysfs: &Path, dev: &Path) -> Module {
    let Ok(link) = sysfs.join("driver").read_link() else {
        return Module::Unbound;
    };
    let name = link.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    if name != "nouveau" {
        return Module::Other(name);
    }
    if current() {
        return Module::Patched;
    }
    let Some(file) = render_node(sysfs, dev) else {
        return Module::Unreadable;
    };
    match pengvin_linux::drm::nouveau_place_version(file.as_raw_fd()) {
        Ok(_) => Module::Older,
        Err(libc::EINVAL) => Module::Standard,
        Err(_) => Module::Unreadable,
    }
}

/// An open file of the card, for requests to its kernel driver.
pub fn card(gpu: &Gpu) -> Option<File> {
    render_node(&gpu.sysfs, Path::new("/dev/dri"))
}

fn render_node(sysfs: &Path, dev: &Path) -> Option<File> {
    let mut entries = std::fs::read_dir(sysfs.join("drm")).ok()?.flatten().map(|entry| entry.file_name());
    let node = entries.find(|name| name.to_string_lossy().starts_with("renderD"))?;
    OpenOptions::new().read(true).write(true).open(dev.join(node)).ok()
}

pub fn lost_work(gpu: &Gpu) -> bool {
    gpu.vendor == NVIDIA
        && card(gpu)
            .and_then(|card| pengvin_linux::drm::nouveau_lost_channels(card.as_raw_fd()))
            .is_some_and(|channels| channels > 0)
}

/// The kernel driver a card runs, or should run, as the switch names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Driver {
    Nvidia,
    /// The Nouveau module of the running kernel.
    Nouveau,
    /// A Nouveau module from a file, such as the patched one.
    File,
    Unbound,
}

impl Driver {
    fn name(self) -> &'static str {
        match self {
            Self::Nvidia => "nvidia",
            Self::Nouveau => "nouveau",
            Self::File => "file",
            Self::Unbound => "none",
        }
    }

    fn rollback(self) -> Self {
        match self {
            Self::File => Self::Nouveau,
            driver => driver,
        }
    }

    /// The driver a card is on, if the switch may move it: a card that another driver holds, such as `vfio-pci`, or
    /// an unbound card reserved with `driver_override` in sysfs, is left alone.
    fn of(module: &Module) -> Option<Self> {
        match module {
            Module::Patched | Module::Older => Some(Self::File),
            Module::Standard | Module::Unreadable => Some(Self::Nouveau),
            Module::Other(name) if name == "nvidia" => Some(Self::Nvidia),
            Module::Other(_) => None,
            Module::Unbound => Some(Self::Unbound),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
enum Choice {
    /// Put the NVIDIA cards on Nouveau, which NVK runs on.
    Nouveau,
    /// Put the NVIDIA cards back on NVIDIA's own driver.
    Nvidia,
    /// Keep the switch to Nouveau just made, as confirming it on the screen does.
    Keep,
}

#[derive(clap::Args)]
pub struct Args {
    #[arg(value_enum)]
    to: Choice,
    /// Load this Nouveau module instead of the standard one, such as the patched one that
    /// patches/nvidia/build-nouveau.sh builds.
    #[arg(long, value_name = "FILE")]
    module: Option<PathBuf>,
    #[arg(long, conflicts_with = "module", help = "Load PengVIn's own Nouveau module, which NVK needs. Run `pengvin setup nouveau` first")]
    patched: bool,
    #[command(flatten)]
    layers: super::Layers,
    /// Show the steps, and change nothing.
    #[arg(long)]
    dry_run: bool,
}

/// Why the cards cannot be switched.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Refusal {
    NoCard,
    Already(Driver),
    NoDesktopNvk,
    NvkLacks(String),
    NoNvkManifest,
    Leftover(&'static str),
    NoFirmware(MissingFirmware),
    Missing(Vec<&'static str>),
    OtherKernel { file: String, kernel: String },
    Unsigned,
    FromFile,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoCard => f.write_str("There is no NVIDIA card to switch."),
            Self::Already(Driver::Nvidia) => f.write_str("Every NVIDIA card already runs NVIDIA's driver."),
            Self::Already(_) => f.write_str("Every NVIDIA card already runs Nouveau."),
            Self::NoDesktopNvk => match tool::desktop_nvk_command() {
                Some(command) => write!(f, "The desktop needs your distribution’s NVK driver first: {command}"),
                None => f.write_str(en(
                    "The desktop needs your distribution’s NVK driver first: install vulkan-nouveau, or mesa-vulkan-drivers.",
                )),
            },
            Self::NvkLacks(library) => {
                write!(f, "The desktop can’t load your distribution’s NVK driver without {library}: update the whole system first.")
            }
            Self::NoNvkManifest => f.write_str(en(
                "The desktop can’t find your distribution’s NVK driver: its nouveau_icd file is missing from /usr/share/vulkan/icd.d.",
            )),
            Self::Leftover(name) => write!(f, "{name} keeps the desktop off your distribution’s NVK driver: remove it, then log in again."),
            Self::NoFirmware(missing) => {
                let package = tool::nvidia_firmware_package();
                let folder = &missing.folder;
                if missing.empty {
                    write!(f, "Remove the empty firmware folder {folder} and reinstall {package}.")
                } else if let Some(path) = missing.blocked_path() {
                    write!(f, "{} must point to a directory before you reinstall {package}.", path.display())
                } else {
                    write!(f, "Install {package} to restore the missing graphics firmware in {folder}.")
                }
            }
            Self::Unsigned => f.write_str(en(
                "Secure Boot needs a key enrolled on this PC to sign PengVIn’s module. Without one, turn it off in the BIOS.",
            )),
            Self::FromFile => f.write_str(en("With Secure Boot on, switch the driver in the launcher.")),
            Self::Missing(modules) => write!(
                f,
                "The running kernel has no {} module, as after a kernel update: restart the computer first.",
                modules.join(", ")
            ),
            Self::OtherKernel { file, kernel } => {
                write!(f, "The module was built for kernel {file}, and this one is {kernel}: build it again.")
            }
        }
    }
}

/// What a switch needs from the machine, read before anyone is logged out.
struct Machine {
    desktop_nvk: bool,
    /// A library that keeps every NVK of the desktop from loading.
    nvk_lacks: Option<String>,
    nvk_library: bool,
    /// A variable in the desktop's session that keeps NVK from it.
    leftover: Option<&'static str>,
    firmware: Vec<MissingFirmware>,
    /// Kernel modules of the running kernel that are not installed.
    missing: Vec<&'static str>,
    /// The kernel the `--module` file was built for, and the running one.
    kernels: Option<(String, String)>,
    /// The kernel only loads signed modules.
    signed_only: bool,
    signing_key: bool,
    from_file: bool,
}

const LOADED: &str = "/run/pengvin-driver-nouveau.ko";
const ACTIVE: &str = "/run/pengvin-driver-active.ko";
const LABEL: &str = "{ chcon -t modules_object_t /run/pengvin-driver-nouveau.ko 2>/dev/null || true; }";
const BUILDING: &str = "building";
const UNBUILT: &str = en("The kernel module did not build. The log is /var/lib/pengvin/nouveau/build.log.");
const SIGNING_KEYS: [(&str, &str); 3] = [
    ("/var/lib/dkms/mok.key", "/var/lib/dkms/mok.pub"),
    ("/var/lib/shim-signed/mok/MOK.priv", "/var/lib/shim-signed/mok/MOK.der"),
    ("/etc/pki/akmods/private/private_key.priv", "/etc/pki/akmods/certs/public_key.der"),
];

fn has_signing_key(host: &Path) -> bool {
    SIGNING_KEYS.iter().any(|(_, certificate)| {
        host.join(certificate.trim_start_matches('/')).try_exists().unwrap_or(true)
    })
}

fn pick_key() -> String {
    let keys = SIGNING_KEYS.map(|(key, certificate)| format!("{key}:{certificate}")).join(" ");
    let unsigned = quoted(&Refusal::Unsigned.to_string());
    format!(
        r#"hash=$(sed -n 's/^CONFIG_MODULE_SIG_HASH="\(.*\)"$/\1/p' "$build/.config" 2>/dev/null)
sign() {{ "$build/scripts/sign-file" "${{hash:-sha256}}" "${{1%:*}}" "${{1#*:}}" {LOADED} 2>/dev/null; }}
trusted() {{
    head -c 64 /dev/zero > {LOADED} && sign "$1" && {LABEL} || return 1
    LC_ALL=C insmod {LOADED} 2>&1 | grep -q 'Invalid module format'
}}
key=
for pair in {keys}; do
    if trusted "$pair"; then key=$pair; break; fi
done
[ -n "$key" ] || refuse {unsigned}
place() {{ cp "$module" {LOADED} && sign "$key"; }}
"#
    )
}

fn build(built: &Built, signed: bool) -> String {
    let module = quoted(&built.trusted());
    let profile = quoted(built.profile());
    let place = if signed { pick_key() } else { format!("place() {{ cp \"$module\" {LOADED}; }}\n") };
    let unbuilt = quoted(UNBUILT);
    let root_path = tool::ROOT_PATH;
    format!(
        r#"set -u
umask 022
export PATH={root_path}
module={module}
kernel=$(uname -r)
build=/lib/modules/$kernel/build
refuse() {{ rm -rf {LOADED} ${{work:+"$work"}}; echo "$1" >&2; exit 1; }}
{place}usable() {{
    [ -f "$1" ] &&
        [ "$(modinfo -F name "$1")" = nouveau ] &&
        [ "$(modinfo -F vermagic "$1" | cut -d' ' -f1)" = "$kernel" ] &&
        [ "$module" = "{TRUSTED}/$kernel-$(modinfo -F version "$1").ko" ]
}}
if ! usable "$module" 2>/dev/null; then
    echo {BUILDING}
    mkdir -p {TRUSTED} && work=$(mktemp -d) || refuse {unbuilt}
    {{
        tar -xf - --no-same-owner -C "$work" &&
            bash "$work/patches/build-nouveau.sh" "$work/linux" "$work/nouveau.ko" "$build" "$(nproc)" {profile} </dev/null &&
            usable "$work/nouveau.ko" && cp "$work/nouveau.ko" "$module.new" &&
            sync "$module.new" && mv "$module.new" "$module"
    }} > {TRUSTED}/build.log 2>&1 || refuse {unbuilt}
    active=$(cat /sys/module/nouveau/version 2>/dev/null || :)
    for old in {TRUSTED}/*.ko; do
        [ "$old" = "$module" ] || [ "$old" = "{TRUSTED}/$kernel-$active.ko" ] || rm -f "$old"
    done
    rm -rf "$work"
fi
place || refuse {unbuilt}
exec "$@"
"#
    )
}

pub fn signed_only() -> bool {
    let read = |path: &str| std::fs::read_to_string(path).unwrap_or_default();
    let locked = read("/sys/kernel/security/lockdown");
    read("/sys/module/module/parameters/sig_enforce").trim() == "Y" || !locked.is_empty() && !locked.contains("[none]")
}

/// Unloading a driver takes it from every card it runs, so all the NVIDIA cards it may move switch together.
fn refusal(cards: &[Driver], to: Driver, machine: &Machine) -> Option<Refusal> {
    let already = |card: &Driver| match to {
        Driver::Nouveau => matches!(card, Driver::Nouveau | Driver::File),
        // A file may be a newer build of the module the cards run, so it is always loaded again.
        Driver::File => false,
        _ => *card == to,
    };
    // The switch goes back to the driver each card had, so those have to be there too.
    let mut needed: Vec<&'static str> = Vec::new();
    for driver in cards.iter().copied().map(Driver::rollback).chain([to]) {
        let modules: &[&str] = match driver {
            Driver::Nvidia => &["nvidia_drm", "nvidia_uvm"],
            Driver::Nouveau => &["nouveau"],
            Driver::File | Driver::Unbound => &[],
        };
        needed.extend(modules.iter().filter(|module| machine.missing.contains(module)));
    }
    needed.sort_unstable();
    needed.dedup();
    if cards.is_empty() {
        Some(Refusal::NoCard)
    } else if cards.iter().all(already) {
        Some(Refusal::Already(to))
    } else if !needed.is_empty() {
        Some(Refusal::Missing(needed))
    } else if let Some((file, kernel)) = machine.kernels.as_ref().filter(|(file, kernel)| file != kernel) {
        Some(Refusal::OtherKernel { file: file.clone(), kernel: kernel.clone() })
    } else if to == Driver::File && machine.signed_only && machine.from_file {
        Some(Refusal::FromFile)
    } else if to == Driver::File && machine.signed_only && !machine.signing_key {
        Some(Refusal::Unsigned)
    } else if to != Driver::Nvidia && !machine.desktop_nvk {
        // On recent cards Mesa's OpenGL for Nouveau runs on NVK, so without it the desktop starts with a dark screen.
        Some(if let Some(library) = &machine.nvk_lacks {
            Refusal::NvkLacks(library.clone())
        } else if machine.nvk_library {
            Refusal::NoNvkManifest
        } else {
            Refusal::NoDesktopNvk
        })
    } else if let Some(name) = machine.leftover.filter(|_| to != Driver::Nvidia) {
        Some(Refusal::Leftover(name))
    } else {
        let missing = machine.firmware.iter().find(|missing| !missing.fallback && to != Driver::Nvidia)?;
        Some(Refusal::NoFirmware(missing.clone()))
    }
}

fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// Where the Vulkan loader finds the system's drivers, which the desktop uses.
const SYSTEM_ICD_DIRS: [&str; 3] = ["/etc/vulkan/icd.d", "/usr/local/share/vulkan/icd.d", "/usr/share/vulkan/icd.d"];

/// Where a library named without its folder is, 32-bit ones included.
const LIBRARY_DIRS: [&str; 6] =
    ["/usr/lib64", "/usr/lib/x86_64-linux-gnu", "/usr/lib", "/usr/local/lib", "/usr/lib32", "/usr/lib/i386-linux-gnu"];

fn within(host: &Path, path: &Path) -> PathBuf {
    host.join(path.strip_prefix("/").unwrap_or(path))
}

fn system_manifests(host: &Path) -> impl Iterator<Item = PathBuf> {
    SYSTEM_ICD_DIRS.iter().flat_map(move |dir| manifests(&within(host, Path::new(dir))))
}

/// The manifests of the system's NVK for the desktop, not of PengVIn's own build.
fn desktop_nvk(host: &Path) -> Vec<PathBuf> {
    system_manifests(host).filter(|manifest| loads_nvk(host, manifest)).collect()
}

/// The library that the system's NVK lacks, where none loads.
fn nvk_lacks(host: &Path) -> Option<String> {
    system_manifests(host).filter_map(|manifest| nvk_library(host, &manifest)).find_map(|library| lacks(host, &library))
}

/// Some systems have the library without its manifest, as Bazzite's image for NVIDIA cards does.
fn has_nvk_library(host: &Path) -> bool {
    LIBRARY_DIRS.iter().any(|dir| is_64_bit(&within(host, Path::new(dir)).join("libvulkan_nouveau.so")))
}

fn manifests(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path()).collect()
}

/// Whether a Vulkan manifest names an NVK that the desktop can load. Without one it would draw on the processor.
fn loads_nvk(host: &Path, manifest: &Path) -> bool {
    nvk_library(host, manifest).is_some_and(|library| lacks(host, &library).is_none())
}

/// The 64-bit NVK that a Vulkan manifest names. The desktop cannot load a 32-bit one.
fn nvk_library(host: &Path, manifest: &Path) -> Option<PathBuf> {
    if manifest.extension().is_none_or(|ext| ext != "json") || !manifest.is_file() {
        return None;
    }
    let data = serde_json::from_slice::<serde_json::Value>(&std::fs::read(manifest).ok()?).ok()?;
    let icd = &data["ICD"];
    if icd["library_arch"].as_str().is_some_and(|arch| arch != "64") {
        return None;
    }
    let library = Path::new(icd["library_path"].as_str()?);
    if !library.file_name().is_some_and(|name| name.to_string_lossy().starts_with("libvulkan_nouveau.so")) {
        return None;
    }
    let found = |path: PathBuf| is_64_bit(&path).then_some(path);
    if library.is_absolute() {
        return found(within(host, library));
    }
    if library.components().count() > 1 {
        return found(manifest.parent()?.join(library));
    }
    // The loader takes the one in its cache, whatever else lies in the folders.
    let cache = tool::on_host("ldconfig").arg("-p").output().map(|cache| cache.stdout).unwrap_or_default();
    let cached = String::from_utf8_lossy(&cache).lines().find_map(|line| {
        let (entry, file) = line.split_once(" => ")?;
        if entry.split_whitespace().next().map(Path::new) == Some(library) { found(within(host, Path::new(file))) } else { None }
    });
    cached.or_else(|| LIBRARY_DIRS.iter().find_map(|dir| found(within(host, Path::new(dir)).join(library))))
}

/// The first library that `library` needs and the host lacks, `None` also where `ldd` cannot say. The loader prints the
/// list without starting anything in them, and `ldd` succeeds even with some missing.
fn lacks(host: &Path, library: &Path) -> Option<String> {
    let library = Path::new("/").join(library.strip_prefix(host).ok()?);
    // The launcher may have library folders of its own, which the desktop doesn't. The same goes for an `ldd` from Nix
    // or Conda, so this names the system's.
    let ldd = ["-u", "LD_LIBRARY_PATH", "-u", "LD_PRELOAD", "timeout", "-s", "KILL", "2", "/usr/bin/ldd"];
    let out = tool::on_host("env").args(ldd).arg(library).output().ok()?;
    String::from_utf8_lossy(&out.stdout).lines().find_map(|line| Some(line.trim().strip_suffix(" => not found")?.to_owned()))
}

fn is_64_bit(library: &Path) -> bool {
    let mut head = [0; 5];
    library.is_file() && File::open(library).and_then(|mut file| file.read_exact(&mut head)).is_ok() && head == *b"\x7fELF\x02"
}

/// The variable, often left over from NVIDIA's driver, that keeps a session from every NVK in `nvk`. An empty list of
/// files leaves the Vulkan loader and glvnd without any.
fn leftover(host: &Path, nvk: &[PathBuf], session: &HashMap<String, String>) -> Option<&'static str> {
    let set = |name: &'static str| Some((name, session.get(name)?.as_str()));
    let listed = |value: &str| -> Vec<PathBuf> {
        value.split(':').filter(|path| !path.is_empty()).map(|path| within(host, Path::new(path))).collect()
    };
    // The loader ignores the older name where both are set.
    let files = set("VK_DRIVER_FILES").or_else(|| set("VK_ICD_FILENAMES"));
    let chosen: Vec<PathBuf> = match files {
        Some((_, value)) => listed(value)
            .into_iter()
            .flat_map(|path| if path.is_dir() { manifests(&path) } else { vec![path] })
            .filter(|manifest| loads_nvk(host, manifest))
            .collect(),
        None => nvk.to_vec(),
    };
    if let Some((name, _)) = files.filter(|_| chosen.is_empty()) {
        return Some(name);
    }
    let every = |globs: &str, matches: bool| {
        chosen.iter().filter_map(|manifest| manifest.file_name()).all(|name| {
            let name = name.to_string_lossy();
            globs.split(',').any(|glob| matches_glob(glob, &name)) == matches
        })
    };
    // A driver both selected and disabled is loaded.
    if let Some((name, globs)) = set("VK_LOADER_DRIVERS_SELECT").filter(|(_, globs)| !globs.is_empty()) {
        if every(globs, false) {
            return Some(name);
        }
    } else if let Some((name, _)) = set("VK_LOADER_DRIVERS_DISABLE").filter(|(_, globs)| every(globs, true)) {
        return Some(name);
    }
    let mesa = |file: &PathBuf| std::fs::read_to_string(file).is_ok_and(|vendor| vendor.contains("libEGL_mesa"));
    let (name, _) = set("__EGL_VENDOR_LIBRARY_FILENAMES").filter(|(_, files)| !listed(files).iter().any(mesa))?;
    Some(name)
}

/// The Vulkan loader's globs: a star at either end, and no difference between capitals and small letters.
fn matches_glob(glob: &str, name: &str) -> bool {
    let (glob, name) = (glob.to_lowercase(), name.to_lowercase());
    match (glob.strip_prefix('*'), glob.strip_suffix('*')) {
        (Some(_), Some(_)) => name.contains(glob.trim_matches('*')),
        (Some(end), None) => name.ends_with(end),
        (None, Some(start)) => name.starts_with(start),
        (None, None) => name == glob,
    }
}

/// The variables of the desktop's session: its compositor's, where they can be read, as the launcher may have some of
/// its own.
fn session() -> HashMap<String, String> {
    desktop::compositor()
        .and_then(|pid| std::fs::read(format!("/proc/{pid}/environ")).ok())
        .map(|environ| {
            String::from_utf8_lossy(&environ)
                .split('\0')
                .filter_map(|entry| entry.split_once('='))
                .map(|(name, value)| (name.to_owned(), value.to_owned()))
                .collect()
        })
        .unwrap_or_else(own)
}

fn own() -> HashMap<String, String> {
    std::env::vars_os().map(|(name, value)| (name.to_string_lossy().into_owned(), value.to_string_lossy().into_owned())).collect()
}

/// Whether a screen is connected to the card. On a laptop whose own graphics have the screens, the desktop does not
/// need the card.
fn has_screen(gpu: &Gpu) -> bool {
    let folders = |dir: &Path| std::fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path()).collect::<Vec<_>>();
    folders(&gpu.sysfs.join("drm"))
        .iter()
        .flat_map(|card| folders(card))
        .any(|connector| std::fs::read_to_string(connector.join("status")).is_ok_and(|status| status.trim() == "connected"))
}

pub enum Advice {
    /// A text, which may name the library or the variable beside it.
    Text(&'static str, String),
    /// The command that installs the desktop's NVK.
    Install(&'static str),
}

/// What to tell the player when the processor draws the launcher, and so the desktop, with Nouveau loaded.
pub fn drawn_by_processor() -> Option<Advice> {
    if !Path::new("/sys/module/nouveau").exists() {
        return None;
    }
    let host = tool::host();
    let nvk = desktop_nvk(&host);
    let (text, name) = if nvk.is_empty() {
        if let Some(library) = nvk_lacks(&host) {
            (en("Your desktop can’t use your graphics card without {name}: update the whole system."), library)
        } else if has_nvk_library(&host) {
            (en("Your desktop can’t use your graphics card: NVK’s nouveau_icd file is missing from /usr/share/vulkan/icd.d."), String::new())
        } else if let Some(command) = tool::desktop_nvk_command() {
            return Some(Advice::Install(command));
        } else {
            (en("Your desktop can’t use your graphics card: install vulkan-nouveau, or mesa-vulkan-drivers."), String::new())
        }
    } else if let Some(name) = leftover(&host, &nvk, &own()) {
        (en("Your desktop can’t use your graphics card: remove {name}, then log in again."), name.to_owned())
    } else {
        (en("Your desktop can’t use your graphics card, so the processor draws it slowly."), String::new())
    };
    Some(Advice::Text(text, name))
}

enum Gsp {
    // setup::nouveau::SOURCES pins kernels with 570.144 support. build() creates this module after preflight.
    Patched,
    Module(String),
}

impl Gsp {
    fn supports(&self, chip: &str, version: &str) -> bool {
        match self {
            Self::Patched => true,
            Self::Module(files) => {
                let name = format!("nvidia/{chip}/gsp/gsp-{version}.bin");
                files.lines().any(|file| file == name)
            }
        }
    }
}

/// The GSP firmware of a card, which the system lacks.
#[derive(Debug, Clone, PartialEq, Eq)]
struct MissingFirmware {
    chip: Option<&'static str>,
    /// Where the firmware should be.
    folder: String,
    /// The folder is there with nothing in it. Some packages leave one where the link to another chip's folder should be.
    empty: bool,
    fallback: bool,
}

// Without GSP, Nouveau can still bind the card and register a framebuffer even when gm200_gr_nofw
// returns -ENODEV. Check the files used by gm200_gr_load / ga102_gr_load and their ACR and SEC2 loaders.
fn legacy_firmware(card: Architecture, found: impl Fn(&str) -> bool) -> bool {
    let extra: &[&str] = match card {
        Architecture::Turing => &[
            "acr/bl", "acr/unload_bl", "gr/fecs_inst", "gr/fecs_data", "gr/gpccs_inst", "gr/gpccs_data",
            "gr/sw_nonctx", "gr/sw_ctx", "gr/sw_bundle_init", "gr/sw_method_init",
        ],
        Architecture::Ampere => &["gr/NET_img", "sec2/hs_bl_sig"],
        Architecture::Ada | Architecture::Blackwell => return false,
    };
    let common = [
        "acr/ucode_ahesasc", "acr/ucode_asb", "acr/ucode_unload", "gr/fecs_bl", "gr/fecs_sig",
        "gr/gpccs_bl", "gr/gpccs_sig", "sec2/sig", "sec2/image", "sec2/desc",
    ];
    common.iter().chain(extra).all(|file| found(file))
}

impl MissingFirmware {
    fn blocked_path(&self) -> Option<PathBuf> {
        let host = tool::host();
        let gsp = Path::new(&self.folder).join("gsp");
        gsp.ancestors().find(|dir| within(&host, dir).metadata().is_ok_and(|meta| !meta.is_dir())).map(Path::to_owned)
    }

    fn of(host: &Path, kernel: &str, device: u32, gsp: &Gsp) -> Option<Self> {
        let booter = &["gsp", "bootloader", "booter_load", "booter_unload"][..];
        let both = &[firmware::STANDARD, "535.113.01"][..];
        let card = Architecture::of_device(device)?;
        let (family, files, versions) = match card {
            Architecture::Turing => (["tu102", "tu104", "tu106", "tu116", "tu117"], booter, both),
            Architecture::Ampere => (["ga102", "ga103", "ga104", "ga106", "ga107"], booter, both),
            Architecture::Ada => (["ad102", "ad103", "ad104", "ad106", "ad107"], booter, both),
            Architecture::Blackwell => {
                (["gb202", "gb203", "gb205", "gb206", "gb207"], &["gsp", "bootloader", "fmc"][..], &[firmware::STANDARD][..])
            }
        };
        let base = host.join("lib/firmware");
        let updates = base.join("updates");
        let folders = [updates.join(kernel), updates, base.join(kernel), base];
        let found = |chip: &str, file: &str| {
            // Linux _request_firmware tries compressed files only if the last search path returned ENOENT.
            for suffix in ["", ".zst", ".xz"] {
                let name = format!("nvidia/{chip}/{file}.bin{suffix}");
                for (i, dir) in folders.iter().enumerate() {
                    match dir.join(&name).metadata() {
                        Ok(meta) if meta.is_file() && meta.len() > 0 => return true,
                        _ if i + 1 < folders.len() => continue,
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => break,
                        _ => return false,
                    }
                }
            }
            false
        };
        // Nouveau only opens the folder of the card's own chip. For a chip not known here, any of the family will do.
        let chip = chip_of_device(device);
        let chips = chip.as_ref().map_or(family.as_slice(), std::slice::from_ref);
        if chips.iter().any(|chip| {
            versions.iter().any(|version| {
                gsp.supports(chip, version) && files.iter().all(|file| found(chip, &format!("gsp/{file}-{version}")))
            })
        }) {
            return None;
        }
        let fallback = chips.iter().any(|chip| legacy_firmware(card, |file| found(chip, file)));
        let folder = chip.map_or_else(|| "lib/firmware/nvidia".to_owned(), |chip| format!("lib/firmware/nvidia/{chip}"));
        Some(Self {
            chip,
            empty: chip.is_some() && std::fs::read_dir(host.join(&folder)).is_ok_and(|mut files| files.next().is_none()),
            folder: format!("/{folder}"),
            fallback,
        })
    }

    fn all(cards: &[(&Gpu, Driver)], kernel: &str, gsp: &Gsp) -> Vec<Self> {
        // A system with a firmware folder of its own keeps its files where only its kernel has to find them.
        if std::fs::read_to_string(FIRMWARE_PATH).is_ok_and(|path| !path.trim().is_empty()) {
            return Vec::new();
        }
        cards.iter().filter_map(|(gpu, _)| Self::of(&tool::host(), kernel, gpu.device_id()?, gsp)).collect()
    }
}

/// The firmware folder that a card misses and runs much slower on Nouveau without.
pub fn slower_without(gpus: &[Gpu]) -> Option<String> {
    let missing = MissingFirmware::all(&movable(gpus), &running(), &Gsp::Patched);
    missing.into_iter().find(|missing| missing.fallback).map(|missing| missing.folder)
}

/// Whether a switch can move a card back to NVIDIA's driver, which the running kernel has to have.
pub fn way_back(gpus: &[Gpu]) -> bool {
    movable(gpus).iter().any(|(_, driver)| *driver != Driver::Nvidia) && ["nvidia_drm", "nvidia_uvm"].into_iter().all(module_present)
}

/// The kernel a module was built for, from its vermagic.
pub fn built_for(module: &str) -> Option<String> {
    module_field(module, "vermagic")?.split_whitespace().next().map(str::to_owned)
}

fn module_field(module: &str, field: &str) -> Option<String> {
    let out = tool::on_host("modinfo").args(["-F", field, module]).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The target module of a `modprobe.d` `install` command such as Debian's
/// `modprobe nvidia-modeset ; modprobe -i nvidia-current-drm $CMDLINE_OPTS`.
fn install_target(command: &str) -> Option<&str> {
    let mut target = None;
    for part in command.split([';', '&', '|']) {
        let mut words = part.split_whitespace();
        let Some(program) = words.next() else {
            continue;
        };
        if program != "modprobe" && !program.ends_with("/modprobe") {
            continue;
        }
        let mut ignore_install = false;
        for word in words {
            if word == "--ignore-install"
                || (word.starts_with('-')
                    && !word.starts_with("--")
                    && word.as_bytes().contains(&b'i'))
            {
                ignore_install = true;
            } else if word.starts_with('-') || word.starts_with('$') {
                continue;
            } else if ignore_install {
                let name = word.trim_matches(['"', '\'']);
                if !name.is_empty() {
                    target = Some(name);
                    break;
                }
            }
        }
    }
    target
}

/// Whether `module` is installed for the running kernel. `modinfo` ignores `modprobe.d` rules, so
/// when it does not find `module` directly (as on Debian, where DKMS installs `nvidia-current-*`,
/// `nvidia-current-open-*`, or `nvidia-tesla-*-*` behind `install` rules), ask `modprobe` what it
/// would load and check that module with `modinfo`.
fn module_present(module: &str) -> bool {
    if built_for(module).is_some() {
        return true;
    }
    let Ok(out) = tool::on_host("modprobe")
        .args(["--show-depends", module])
        .output()
    else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut target = None;
    for line in text.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("install ") {
            target = install_target(rest);
        } else if let Some(rest) = line.strip_prefix("insmod ") {
            target = rest.split_whitespace().next();
        }
    }
    target.is_some_and(|name| built_for(name).is_some())
}

/// The system service the switch runs as.
const UNIT: &str = "pengvin-driver";
/// Where `pengvin driver keep` leaves its answer for the switch that waits for it.
const KEEP: &str = "/run/pengvin-driver-keep";
/// Where a switch that was kept says so.
const KEPT: &str = "/run/pengvin-driver-kept";
/// Where `pengvin driver nvidia` asks a waiting switch to go back at once.
const BACK: &str = "/run/pengvin-driver-back";
const UNDONE: &str = "/run/pengvin-driver-undone";
const HIDDEN: &str = "/run/pengvin-driver-hidden";
/// The text logins the switch masks, one unit a line.
const GETTYS: &str = "/run/pengvin-driver-gettys";
/// What the service runs when it ends. A file, because systemd 252 writes `\;` for each `;` of a command when it
/// reloads.
const AFTER: &str = "/run/pengvin-driver-after";
const FIRMWARE: &str = "/run/pengvin-firmware";
/// The folder the kernel looks for firmware in first.
const FIRMWARE_PATH: &str = "/sys/module/firmware_class/parameters/path";
/// How long the desktop has to stay open after login. One that cannot start can take some seconds to end.
const STAY_SECONDS: u32 = 15;
/// Shell functions: the sessions there are, and one property of one.
const SESSIONS: &str = r#"sessions() { timeout 5 loginctl list-sessions --no-legend 2>/dev/null | while read -r id _; do echo "$id"; done | tr '\n' ' '; }
about() { timeout 5 loginctl show-session "$1" -p "$2" --value 2>/dev/null; }"#;
/// The service that restarts the PC when a switch to Nouveau is not confirmed, and the script it runs.
const WATCH_UNIT: &str = "pengvin-driver-watch";
const WATCH: &str = "/run/pengvin-driver-watch.sh";
/// When that service restarts the PC, in seconds since the start. The switch moves it on while all goes well.
const DUE: &str = "/run/pengvin-driver-due";
/// What the question on the desktop was answered with.
const ANSWER: &str = "/run/pengvin-driver-answer";
/// How long the switch may take, and going back to the old driver after it failed.
const SWITCH_SECONDS: u32 = 120;
/// How long the question whether to keep the driver waits for an answer.
const ANSWER_SECONDS: u32 = 60;
/// How long the login screen waits for a login.
const LOGIN_SECONDS: u32 = 90;
/// How long Enter alone does not go back once the text console asks: a monitor can still be waking up, and the press may
/// have been meant for something before it.
const ENTER_SECONDS: u32 = 5;

/// Whether packages are being installed. Cut off, that can leave a system that does not start any more. Some package
/// managers block the shutdown as root. When logind does not answer in time, its last answer counts. pacman only has a
/// lock file, which can be left over, so it counts while a program holds it open. That search gets a second, as
/// `WATCHER` can run this twice before it feeds the watchdog again. A search that works ends with 0 or 1. When it runs
/// out of time or cannot start, as while glibc is replaced, an installation can be running, so it counts as one.
const INSTALLS: &str = r#"installing="" answered=""
installs() {
    if blocks=$(timeout 2 busctl call org.freedesktop.login1 /org/freedesktop/login1 org.freedesktop.login1.Manager ListInhibitors 2>/dev/null); then
        printf '%s\n' "$blocks" | grep -qE '"([^"]*:)?shutdown(:[^"]*)?" "[^"]*" "[^"]*" "block" 0 '
        case $? in 0) answered=1 installing=1 ;; 1) answered=1 installing="" ;; esac
    fi
    [ -z "$installing" ] || return 0
    lock=$(timeout -s KILL 1 sh -c 'exec find /proc/[0-9]*/fd -lname "*/pacman*/db.lck" -print -quit' 2>/dev/null)
    case $? in 0|1) ;; *) return 0 ;; esac
    [ -n "$lock" ]
}
"#;

/// Restarts the PC once the time in the file `$1` is over, whatever the switch, the screen or the desktop do. Without
/// that file the switch is settled. The restart is forced when the normal one does not get through in 30 seconds, as
/// with a driver that hangs. A hardware watchdog does the same when the whole kernel stops, where the PC has one that
/// can be stopped again and nothing else uses it. Runs after `INSTALLS`.
const WATCHER: &str = r#"set -u
due=$1
dog=""
for d in /sys/class/watchdog/watchdog[0-9]*; do
    [ "$(cat "$d/state" 2>/dev/null)" = inactive ] && [ "$(cat "$d/nowayout" 2>/dev/null)" = 0 ] || continue
    [ "$(cat "$d/timeout" 2>/dev/null || echo 0)" -ge 10 ] || continue
    if command exec 9> "/dev/${d##*/}"; then dog=1; break; fi
done 2>/dev/null
feed() { [ -z "$dog" ] || printf "$1" >&9; }
trap 'feed V; exit 0' TERM INT
# The switch only starts once this file shows that the time can be read.
read -r until < "$due" && read -r up rest < /proc/uptime && : > "$due.on"
while [ -e "$due" ]; do
    # The switch itself ends at that time. This only steps in later, when it hangs, so it cannot restart a PC that is just
    # being kept.
    read -r until < "$due" && read -r up rest < /proc/uptime && [ "${up%%.*}" -ge $((until + 10)) ] && break
    feed .
    sleep 1
done
if [ ! -e "$due" ]; then feed V; exit 0; fi
# As long as logind has not answered once, an installation can be running.
tries=10
while installs; [ -z "$answered" ] && [ $tries -gt 0 ]; do
    tries=$((tries - 1))
    feed .
    sleep 1
done
read -r up rest < /proc/uptime
until=$((${up%%.*} + 600))
told=""
while installs && read -r up rest < /proc/uptime && [ "${up%%.*}" -lt "$until" ]; do
    [ -n "$told" ] || echo "pengvin driver: the restart waits for a package installation"
    told=1
    feed .
    sleep 1
done
# The second signal comes at the end of the shutdown, which waits for this script.
stops=0
trap 'stops=$((stops + 1)); [ $stops -lt 2 ] || exit 0' TERM
trap '' INT
echo "pengvin driver: the PC restarts with the driver it starts with"
# Not waited for: the request itself can hang, and the watchdog has to be fed.
systemctl --no-block reboot &
for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30; do feed .; sleep 1; done
for key in s u b; do echo $key > /proc/sysrq-trigger; sleep 1; done
"#;

/// A PCI slot name as sysfs writes it, such as `0000:01:00.0`, safe to put in a shell script as it is.
fn slot_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
}

/// The switch, run as root by a system service so it outlives the desktop it stops. `around` stops the desktop,
/// closes what still uses the cards, such as a desktop that runs as a user service and outlives the display manager,
/// and always starts the desktop again. When the cards do not reach the new driver, each goes back to the one it had.
/// A card that NVIDIA's driver refuses, such as one too old for it, goes back to Nouveau.
///
/// A screen capture that shared the picture of the kernel's text console, as a stream does when the desktop closes,
/// leaves a hold on Nouveau's module that lasts until the card is taken from it, also after that program has ended. A
/// module that is held does not unload, so `release` takes the cards from Nouveau first, once no program has one open.
/// If any module does not unload, `give_back` binds exactly those cards to Nouveau again. A probe would also hand
/// Nouveau the cards of NVIDIA's driver, which is unloaded by then.
///
/// A program can hold a fence of a driver as `anon_inode:sync_file`, also one that draws nothing and inherited it. It
/// keeps no module loaded, and the kernel crashes when the program ends after the module is gone. The link does not
/// tell whose fence it is, so only `radicle-node` is stopped for one, and nothing is without a login screen, where a
/// desktop on another card stays open. No module is unloaded while a fence is left. The files are read from `task`,
/// because `/proc/<pid>/fd` is empty once a program's main thread has ended. Programs that end during the search make
/// `find` fail, so `/dev/null` at the end of its list shows that it worked.
///
/// Any card's open file, a shared buffer and a sync object can hold such a fence as well, for example the file of the
/// processor's own graphics once a frame was shown there. So these count as fences too. With a login screen, `uses`
/// also has the programs and services that hold one closed, except in `machine.slice`, where a virtual machine could
/// lose data. Once no program has such a file, one that is opened later is new and holds no old fence. `fresh` then
/// keeps the patterns for them from matching, so a container that starts again by itself does not stop the switch. After
/// a failed switch they count again if a card has a driver, whose fence a program could have got meanwhile. A program
/// that just ended can still be closing its files for a second.
///
/// Nouveau is the last to unload, so when a module does not, the cards' own Nouveau is still there. `restore` then first
/// only loads what is missing. Unloading Nouveau as well would replace a module PengVIn built with the system's, which a
/// small RTX 50 card may not start on.
///
/// Other programs can load NVIDIA's driver at any moment. Such a load can block the unloading of that driver or make
/// loading it fail, so on the way back to it Nouveau is unloaded first, and going back is tried a few times.
///
/// systemd offers a text login on an empty console once it shows, and that of a closed desktop is empty. The text login
/// then owns the console, and the login manager cannot open the next desktop there. So `reserve` masks it, and
/// [`unmask`] ends that.
///
/// A switch to Nouveau then has to be confirmed twice, because only somebody who sees the screen can do that: on the text
/// console before the login screen starts, and in a window on every monitor (`driver-confirm`) after the login. "Go back" is marked first,
/// so pressing Enter at a dark screen goes back after a few seconds. Without an answer in `ANSWER_SECONDS`, or a login in `LOGIN_SECONDS`,
/// `WATCHER` restarts the PC, which loads the driver it always starts with. It runs before anything is switched, so it
/// also does that when the switch itself hangs. `pengvin driver keep` confirms from anywhere, and `pengvin driver nvidia`
/// goes back without a restart. A PC without a keyboard is only asked on the desktop, and one without a login screen only
/// on the console. `program` is this program for the window, or empty where it has none. Without the window,
/// keeping the driver needs a console answer and a desktop that stays open for `STAY_SECONDS`.
/// A switch to NVIDIA's driver, which every restart loads anyway, does not ask. `cards` pairs each card with the driver it
/// goes back to. `root` is empty on a real machine.
///
/// As in nvkm_firmware_get, a card needs the files under its own chip name. Keep the last working set separate
/// from the incoming one until the login is confirmed so load_back can restore it even without the user's cache.
///
/// Whether a small RTX 50 card started is noted in `firmware`'s record, as the person who asked for the switch. One
/// failure on a kernel it has started on does not count. Once the newer firmware is wanted, the kernel finds it in a
/// copy under `/run` exposed only while the module loads or while `give_back` rebinds the cards.
/// Nouveau reads the firmware each time it takes a card. The files are read as that person, so a link leads to
/// nothing they cannot read, and only so far, so a file without an end holds nothing up. A card that is stuck from an
/// earlier failure is reset first. If that does not work, a failure says nothing about the firmware, so it is not noted.
/// Neither is what a card does after `give_back`, which binds it to the module it had.
///
/// NVIDIA's driver can leave something in a card that keeps its monitors dark on Nouveau, which reports no error. A
/// sleep clears it, and so does a reset between the two drivers. RTX 40 cards show it with one monitor already, older
/// ones only with three, so `leftovers` picks the cards by that. An RTX 50 card may not come back from a reset until
/// its power is cut, so it is never picked, nor is a card that is not known here. Laptops are left out as well, because
/// no reset was tried on one. Some name their case type wrong, so `portable` also takes a battery that is not a
/// mouse's, or the firmware's power profile, as a sign, and RTX 40 laptop chips are never picked, whatever they are
/// built into. The reset through the port above the card also hits the card's other functions, such as its sound, whose
/// drivers are not told. So `reset` detaches them first, and `attach` gives them back once the card runs again.
/// Detaching waits until programs close the device, so it is not waited for without end: the kernel then refuses to
/// reset the port, and the card's own reset is tried. With a drive on the card's USB-C port, there is no reset.
/// Without a driver, the port can fall asleep, and the kernel does not wake it to reset it, but waits a minute for the
/// card behind it. So `reset` also keeps the card awake, and with it the port, until `attach` allows its sleep again.
fn script(
    root: &str,
    cards: &[(&str, Driver)],
    to: Driver,
    module: Option<&Path>,
    firmware: Option<&Firmware>,
    display_manager: bool,
    program: &str,
) -> String {
    let manual = module.filter(|file| *file != Path::new(LOADED)).map_or_else(String::new, |file| quoted(&file.to_string_lossy()));
    let cards = cards.iter().map(|(slot, driver)| format!("{slot}={}", driver.rollback().name())).collect::<Vec<_>>().join(" ");
    let path = |path: PathBuf| quoted(&path.to_string_lossy());
    let ours = module == Some(Path::new(LOADED));
    let record = firmware.filter(|_| ours).map_or_else(String::new, |firmware| path(firmware.record()));
    let newer = u8::from(ours && firmware.is_some_and(Firmware::wanted));
    let folder = firmware.map_or_else(String::new, |firmware| path(firmware.folder()));
    let names = firmware::FILES.map(|(name, _)| name).join(" ");
    let sums = firmware::FILES.map(|(name, sha256)| format!("{sha256}  {name}")).join("\n");
    let (standard, newest) = (firmware::STANDARD, firmware::NEWER);
    // SAFETY: neither call takes an argument or can fail.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    let player = format!("--reuid {uid} --regid {gid} --clear-groups");
    let root = quoted(root);
    let signed = u8::from(signed_only());
    let waits = u8::from(to != Driver::Nvidia);
    let to = to.name();
    let dm = u8::from(display_manager);
    let icds = SYSTEM_ICD_DIRS.join(" ");
    let after = unmask();
    let program = quoted(program);
    format!(
        r#"set -u
root={root}
cards="{cards}"
keep="$root{KEEP}"
kept="$root{KEPT}"
back="$root{BACK}"
undone="$root{UNDONE}"
hidden="$root{HIDDEN}"
gettys="$root{GETTYS}"
record={record}
folder={folder}
firmware="$root{FIRMWARE}"
firmware_path="$root{FIRMWARE_PATH}"
stock_dir="$root/run/pengvin-driver-stock"
restore_dir=""
incoming_dir=""
previous=""
manual={manual}
incoming="$root{LOADED}"
newer={newer}
saved="$root/run/pengvin-driver-previous.ko"
due="$root{DUE}"
watch="$root{WATCH}"
answer="$root{ANSWER}"
staged=""
log() {{ echo "pengvin driver: $*"; }}
slots() {{ for c in $cards; do echo "$c" | sed 's/=.*//'; done; }}
had() {{ for c in $cards; do echo "$c" | sed 's/.*=//'; done; }}
driver() {{ l=$(readlink "$root/sys/bus/pci/devices/$1/driver" 2>/dev/null) && basename "$l"; }}
now() {{ for s in $(slots); do echo "$s $(driver "$s" || echo none)"; done | tr '\n' ' '; }}
claim() {{ for c in $cards; do case ${{1:-$(echo "$c" | sed 's/.*=//')}} in nouveau|file) d=nouveau ;; *) d= ;; esac; echo "$d" > "$root/sys/bus/pci/devices/$(echo "$c" | sed 's/=.*//')/driver_override"; done; }}
bound() {{ for s in $(slots); do [ -n "$(driver "$s")" ] || return 1; done; }}
wait_bound() {{ for _ in $(seq 25); do bound && return 0; sleep 0.4; done; return 1; }}
on() {{ for s in $(slots); do [ "$(driver "$s")" = "$1" ] || return 1; done; }}
any_on() {{ for s in $(slots); do [ "$(driver "$s")" = "$1" ] && return 0; done; return 1; }}
loaded() {{ [ -e "$root/sys/module/$1" ]; }}
consoles() {{ for v in "$root"/sys/class/vtconsole/vtcon*; do grep -q 'frame buffer' "$v/name" 2>/dev/null && echo "$1" > "$v/bind"; done; }}
settle() {{ for m in nvidia_drm nouveau; do for _ in $(seq 25); do [ "$(cat "$root/sys/module/$m/refcnt" 2>/dev/null || echo 0)" = 0 ] && break; sleep 0.4; done; done; }}
nodes() {{ for s in $(slots); do for n in "$root/sys/bus/pci/devices/$s/drm/"card* "$root/sys/bus/pci/devices/$s/drm/"renderD*; do [ -e "$n" ] && echo "/dev/dri/$(basename "$n")"; done; done; }}
fresh=""
uses() {{
    shares=""
    list=fd
    for fd in "$1"/fd/*; do [ -L "$fd" ] || list='task/*/fd'; break; done
    for fd in "$1"/$list/*; do
        t=$(readlink "$fd" 2>/dev/null) || continue
        case $t in /dev/nvidia*) return 0 ;; /dev/dri/*|/dmabuf:*|anon_inode:syncobj_file) shares={dm} ;; esac
        for x in $2; do [ "$t" = "$x" ] && return 0; done
    done
    [ "$shares$fresh" = 1 ] && grep -qE '^0::/(user|system)\.slice/' "$1/cgroup" 2>/dev/null
}}
holders() {{ n=$(nodes); for p in "$root"/proc/[0-9]*; do case $(cat "$p/comm" 2>/dev/null) in systemd|systemd-logind) continue ;; esac; [ "$(basename "$p")" = $$ ] || ! uses "$p" "$n" || basename "$p"; done; }}
stopped_sys=""
stop_owners() {{
    for p in $1; do
        cg=$(sed -n 's/^0:://p' "$root/proc/$p/cgroup" 2>/dev/null) || continue
        case $cg in
            /system.slice/*.service)
                unit=${{cg##*/}}
                case $unit in {UNIT}.service|display-manager.service|nvidia-persistenced.service|nvidia-powerd.service) continue ;; esac
                case " $stopped_sys " in *" $unit "*) continue ;; esac
                log "stopping service $unit"
                systemctl stop "$unit" 2>/dev/null && stopped_sys="$stopped_sys $unit"
                ;;
            /user.slice/user-*.slice/user@*.service/*.service)
                uid=${{cg#/user.slice/user-}}
                uid=${{uid%%.slice/*}}
                unit=${{cg##*/}}
                log "stopping user $uid service $unit"
                systemctl --machine="${{uid}}@.host" --user stop "$unit" 2>/dev/null
                ;;
        esac
    done
}}
close() {{
    pids=$(holders)
    [ -n "$pids" ] || return 0
    stop_owners "$pids"
    pids=$(holders)
    [ -n "$pids" ] || return 0
    log "closing what still uses the cards: $(for p in $pids; do cat "$root/proc/$p/comm" 2>/dev/null; done | tr '\n' ' ')"
    env kill $pids 2>/dev/null
    for _ in $(seq 25); do [ -n "$(holders)" ] || return 0; sleep 0.4; done
    env kill -9 $(holders) 2>/dev/null
}}
probe() {{ for s in $(slots); do [ -n "$(driver "$s")" ] || echo "$s" > "$root/sys/bus/pci/drivers_probe" 2>/dev/null; done; }}
# The player's own options for Nouveau, which insmod doesn't read: modprobe -c lists those of modprobe.d and of the
# kernel's command line. modeset=0 and 2 stay out: setups for NVIDIA's driver set them to keep Nouveau off the screen.
nouveau_options() {{
    modprobe -c 2>/dev/null | awk '$1 == "options" && $2 == "nouveau" {{ for (i = 3; i <= NF; i++) print $i }}' | grep -Ev '^modeset=[02]$' | tr '\n' ' '
}}
# A Nouveau that refuses one of those options still loads, without them.
insmod_nouveau() {{
    opts=$(nouveau_options)
    opts=${{opts% }}
    if [ -n "$opts" ]; then
        if (set -f; insmod "$1" $opts); then log "Nouveau runs with the options $opts"; return 0; fi
        log "Nouveau refused the options $opts, so it runs without them"
    fi
    insmod "$1"
}}
load_module() {{
    for needed in $(modinfo -F depends "$1" | tr , ' '); do modprobe "$needed" || return 1; done
    insmod_nouveau "$1"
}}
load_file() {{
    chcon -t modules_object_t "$incoming" 2>/dev/null
    load_module "$incoming" && mv -f "$incoming" "$root{ACTIVE}"
}}
# Linux's own Nouveau is loaded from its file too: Ubuntu's package of NVIDIA's driver keeps modprobe from loading it by name.
load() {{ case $1 in nvidia) modprobe nvidia_drm && modprobe nvidia_uvm ;; nouveau) loaded nouveau || load_module "$(modinfo -n nouveau)" || loaded nouveau ;; file) load_file ;; none) true ;; esac && probe; }}
fenced() {{
    links=$(cd "$root/proc" && find [0-9]*/task/[0-9]*/fd /dev/null -lname anon_inode:sync_file -o -lname "${{fresh}}anon_inode:syncobj_file" -o -lname "$fresh/dev/dri/*" -o -lname "$fresh/dmabuf:*" -o -path /dev/null 2>/dev/null)
    case $links in *"/dev/null") echo "$links" | sed '$d; s,/.*,,' | sort -u ;; *) return 1 ;; esac
}}
stop_fenced() {{
    for p in $(fenced); do
        [ "$(cat "$root/proc/$p/comm" 2>/dev/null)" = radicle-node ] || continue
        log "stopping radicle-node"
        env kill "$p" 2>/dev/null
    done
}}
patience=25
blockers=""
unfenced() {{
    for _ in $(seq "$patience"); do
        pids=$(fenced) || break
        [ -n "$pids" ] || return 0
        sleep 0.4
    done
    if [ -n "$pids" ]; then
        blockers=$(for p in $pids; do cat "$root/proc/$p/comm" 2>/dev/null; done | sort -u)
        because="the kernel can crash when these programs end: $(printf '%s\n' "$blockers" | tr '\n' ' ')"
    else
        because="find cannot tell which programs hold a graphics fence"
    fi
    [ "$patience" = 1 ] || log "no driver is unloaded, because $because"
    patience=1
    return 1
}}
# How the switch ended, for the launcher. Below "restart" it finds the programs that stopped the switch, one on each line.
tell() {{ {{ echo "$1"; [ "$1" != restart ] || [ -z "$blockers" ] || printf '%s\n' "$blockers"; }} > "$undone"; }}
released=""
widened=""
release() {{ [ -n "$(holders)" ] || for s in $(slots); do [ "$(driver "$s")" != nouveau ] || {{ echo "$s" > "$root/sys/bus/pci/devices/$s/driver/unbind" && released="$released $s"; }}; done; }}
give_back() {{
    loaded nouveau || released=""
    [ -n "$released" ] || return 0
    record=""
    offer "$active_dir" || log "the current firmware could not be offered"
    for s in $released; do echo "$s" > "$root/sys/bus/pci/drivers/nouveau/bind"; done
    released=""
    withdraw
}}
drop() {{
    release
    if ! unfenced; then
        [ "$reason" != failed ] || reason=restart
        give_back
        return 1
    fi
    for m in nvidia_drm nvidia_modeset nvidia_uvm nvidia nouveau; do
        if loaded "$m" && ! rmmod "$m"; then give_back; return 1; fi
    done
    released=""
}}
turing() {{ [ "$(cat "$1/vendor")" = 0x10de ] && case $(cat "$1/device") in 0x1e??|0x1f??|0x218?|0x219?|0x21[a-f]?) true ;; *) false ;; esac; }}
# An RTX 20 or GTX 16 card lists no window above 256 MB, but the sizes it lists come from straps in its registers,
# which it reads again when asked. These ask for the smallest window that covers the card's memory, as its register
# 0x100ce0 gives it; with no arguments it prints the old straps first, and nothing when that register reads nothing.
straps='import mmap, os, struct, sys
m = mmap.mmap(os.open(sys.argv[1], os.O_RDWR | os.O_SYNC), 1 << 21)
a, b, r = (struct.unpack_from("<I", m, o)[0] for o in (0x101000, 0x10100C, 0x100CE0))
mb = (r >> 4 & 0x3F) << (r & 0xF)
if len(sys.argv) > 2:
    x, y = map(int, sys.argv[2:4])
elif 0 < mb <= 1 << 15:
    sel = max(3, (mb - 1).bit_length() - 6)
    one, two = (sel, 0) if sel < 3 else (2, sel - 2)
    x, y = a & ~(3 << 14) | one << 14 | 1 << 31, b & ~(7 << 20) | two << 20 | 1 << 31
    print(a, b)
else:
    sys.exit(1)
struct.pack_into("<I", m, 0x101000, x)
struct.pack_into("<I", m, 0x10100C, y)'
# Whether a device hangs on the card's own USB controller, or a function's state can't be read: removing the
# controller would unplug it in the middle of whatever it does. Anything unclear counts as plugged. `reset` takes the
# controller from its driver, so it looks before that and notes the card in `occupied`.
plugged() {{
    case " $occupied " in *" ${{1##*/}} "*) return 0 ;; esac
    for f in "${{1%.*}}".[1-7]; do
        [ -e "$f" ] || continue
        case " $detached " in *" ${{f##*/}} "*) [ -n "$(driver "${{f##*/}}")" ] || continue ;; esac
        class=$(cat "$f/class" 2>/dev/null) || return 0
        case $class in 0x[0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]) ;; *) return 0 ;; esac
        case $class in 0x0c03*) ;; *) continue ;; esac
        ls -d "$f"/usb[0-9]*/ > /dev/null 2>&1 || return 0
        for d in "$f"/usb[0-9]*/[0-9]*-[0-9]*; do
            case ${{d##*/}} in *:*) ;; *) [ ! -e "$d" ] || return 0 ;; esac
        done
    done
    return 1
}}
# Linux may cut the power of a card that has no driver, and a Turing card then forgets its straps. So the cards stay on
# while they are widened, until the new driver has them, and while that is undone. `doze` allows it again.
awake=""
stay_awake() {{
    for s in $(slots); do
        card="$root/sys/bus/pci/devices/$s"
        [ "$(cat "$card/power/control" 2>/dev/null)" = auto ] && echo on > "$card/power/control" && awake="$awake $card"
    done
    return 0
}}
doze() {{ for c in $awake; do echo auto > "$c/power/control"; done; awake=""; }}
# How many MB of a card the processor reaches, as Linux has it.
window() {{ sed -n 2p "$1/resource" | {{ read -r from to _; echo $((($to - $from + 1) >> 20)); }}; }}
widen() {{
    stay_awake
    removed=""
    for s in $(slots); do
        card="$root/sys/bus/pci/devices/$s"
        sizes=$(cat "$card/resource1_resize" 2>/dev/null) || continue
        old_straps=""
        # A card that was off forgot its straps, while Linux still counts on the wide window: what is written behind
        # the first 256 MB is lost. Linux goes back to 256 MB first, so both agree whatever happens below.
        if [ $((0x$sizes >> 9)) = 0 ] && [ "$(window "$card")" -gt 256 ] && turing "$card"; then
            log "$s forgot its wide window while it was off"
            if ! echo 8 2>/dev/null > "$card/resource1_resize"; then
                log "the window of $s could not go back to 256 MB"
                continue
            fi
        fi
        if [ $((0x$sizes >> 9)) = 0 ] && turing "$card"; then
            if ! command -v python3 > /dev/null; then
                log "the window of $s stays at 256 MB: widening it needs python3"
            elif plugged "$card"; then
                log "the window of $s stays at 256 MB: unplug what is on the card's USB-C port to widen it"
            elif old_straps=$(python3 -I -c "$straps" "$card/resource0" 2>/dev/null); then
                # The card's sound, USB and USB-C functions hold addresses in the same bridge window, which can't move
                # while they do: they leave the bus and come back with the rescan below.
                for f in "${{card%.*}}".[1-7]; do [ -e "$f" ] && echo 1 > "$f/remove" && removed=1; done
                sizes=$(cat "$card/resource1_resize")
            else
                old_straps=""
                log "the window of $s stays at 256 MB: its straps could not be written"
            fi
        fi
        old=$(window "$card")
        new=$old
        for n in $(seq 31 -1 0); do
            [ $((1 << n)) -gt "$old" ] || break
            [ $((0x$sizes >> n & 1)) = 1 ] || continue
            if echo $n 2>/dev/null > "$card/resource1_resize"; then new=$((1 << n)); break; fi
        done
        if [ "$new" != "$old" ]; then
            log "the processor reaches $new MB of $s, up from $old MB"
            bit=0
            while [ $((1 << bit)) -lt "$old" ]; do bit=$((bit + 1)); done
            widened="$widened $s/$bit/$(echo $old_straps | tr ' ' ,)"
        fi
        if [ -n "$old_straps" ] && [ "$new" = "$old" ]; then
            python3 -I -c "$straps" "$card/resource0" $old_straps > /dev/null 2>&1
            log "the window of $s stays at 256 MB: turn on Above 4G Decoding in the BIOS"
        fi
    done
    [ -z "$removed" ] || echo 1 > "$root/sys/bus/pci/rescan"
    return 0
}}
# A switch that fails after widening puts each window and its straps back, with no driver on the card, before the
# driver it had comes back.
unwiden() {{
    [ -n "$widened" ] || return 0
    stay_awake
    left=""
    removed=""
    for w in $widened; do
        s=${{w%%/*}}; rest=${{w#*/}}; bit=${{rest%%/*}}; old_straps=${{rest#*/}}
        card="$root/sys/bus/pci/devices/$s"
        if [ -n "$(driver "$s")" ]; then left="$left $w"; continue; fi
        # Only a window widened through its straps took the other functions off the bus, and only that one needs them
        # off again: a device plugged in since stays, and so does the wide window.
        if [ -n "$old_straps" ]; then
            if plugged "$card"; then
                log "the window of $s stays wide: something is on the card's USB-C port"
                continue
            fi
            for f in "${{card%.*}}".[1-7]; do [ -e "$f" ] && echo 1 > "$f/remove" && removed=1; done
            python3 -I -c "$straps" "$card/resource0" $(echo "$old_straps" | tr , ' ') > /dev/null 2>&1 ||
                log "the straps of $s could not be put back"
        fi
        if echo "$bit" 2>/dev/null > "$card/resource1_resize"; then
            log "the window of $s is back at $((1 << bit)) MB"
        else
            log "the window of $s could not go back to $((1 << bit)) MB"
        fi
    done
    widened=$left
    doze
    [ -z "$removed" ] || echo 1 > "$root/sys/bus/pci/rescan"
    return 0
}}
reach() {{
    wait_bound
    if [ "$1" = nvidia ] && ! bound; then
        for s in $(slots); do [ -n "$(driver "$s")" ] || log "NVIDIA's driver did not take $s, so it goes back to Nouveau"; done
        load_back
        wait_bound
    fi
    case $1 in nvidia) bound && any_on nvidia ;; *) on nouveau ;; esac
}}
detached=""
detach() {{
    [ -n "$(driver "$1")" ] || return 0
    detached="$detached $1"
    (echo "$1" > "$root/sys/bus/pci/devices/$1/driver/unbind") 2>/dev/null &
    for _ in $(seq 13); do sleep 0.4; kill -0 $! 2>/dev/null || return 0; done
    log "$1 is still in use"
}}
attach() {{
    for f in $detached; do
        for n in 1 2 3; do
            [ $n = 1 ] || sleep 0.5
            echo "$f" > "$root/sys/bus/pci/drivers_probe"
            [ -z "$(driver "$f")" ] || continue 2
        done
        log "$f did not get its driver back, so the card's sound or USB-C port may be missing until the next start"
    done
    for c in $awake; do echo auto > "$c/power/control"; done
    detached=""
    awake=""
    occupied=""
}} 2>/dev/null
awake=""
occupied=""
reset() {{
    card=$(readlink -f "$root/sys/bus/pci/devices/$1")
    [ -d "$card" ] || return 1
    if [ -n "$(find "${{card%.?}}".? -type d -name block 2>/dev/null)" ]; then
        log "a drive is on the USB-C port of $1, and a reset would cut it off"
        return 1
    fi
    if plugged "$card"; then occupied="$occupied $1"; fi
    if [ "$(cat "$card/power/control")" = auto ] && echo on > "$card/power/control"; then awake="$awake $card"; fi 2>/dev/null
    port="${{card%/*}}/reset_subordinate"
    for f in "${{card%/*}}"/*:??:??.?; do
        case $f in "$card") ;; "${{card%.?}}".?) detach "${{f##*/}}" ;; *) port="" ;; esac
    done
    for way in "$port" "$card/reset"; do
        [ -e "$way" ] && echo 1 > "$way" && return 0
    done 2>/dev/null
    return 1
}}
revive() {{
    for s in $(slots); do
        [ -z "$(driver "$s")" ] || continue
        log "no driver could start $s, so the card is reset"
        reset "$s" && continue
        log "$s could not be reset"
        unreset=1
    done
}}
# Without modeset, NVIDIA's driver lists no connectors. Then the card counts as one with a monitor.
monitors() {{
    set -- "$root/sys/bus/pci/devices/$1/drm/"card*/card*-*/status
    if [ -e "$1" ]; then cat "$@" 2>/dev/null | grep -cx connected; else echo 1; fi
}}
portable() {{
    case $(cat "$root/sys/class/dmi/id/chassis_type") in 8|9|10|11|14|30|31|32) return 0 ;; esac
    case $(cat "$root/sys/firmware/acpi/pm_profile") in 2|8) return 0 ;; esac
    for b in "$root"/sys/class/power_supply/*; do
        [ "$(cat "$b/type")" = Battery ] && [ "$(cat "$b/scope")" != Device ] && return 0
    done
    return 1
}} 2>/dev/null
leftovers() {{
    ! portable || return 0
    for s in $(slots); do
        [ "$(driver "$s")" = nvidia ] || continue
        case $(cat "$root/sys/bus/pci/devices/$s/device") in
            0x2717|0x2730|0x2757|0x2770|0x27a0|0x27b[ab]|0x27e0|0x27f[ab]|0x282[02]|0x2838|0x2860|0x2878|0x28a?|0x28b[89ab]|0x28e?|0x28f8) continue ;;
            0x2[678]??) least=1 ;;
            0x1[ef]??|0x2[0-5]??) least=3 ;;
            *) continue ;;
        esac
        [ "$(monitors "$s")" -lt "$least" ] || echo "$s"
    done 2>/dev/null
}}
refresh() {{
    for s in $1; do
        if reset "$s"; then log "$s was reset, so its monitors do not stay dark"; else log "$s could not be reset, so a monitor may stay dark"; fi
    done
    [ -z "$1" ] || sleep 3
}}
# Whether NVIDIA's driver could still take one of the cards that had it.
wanted() {{ for c in $cards; do case $c in *=nvidia) [ "$(driver "${{c%=*}}")" = nouveau ] || return 0 ;; esac; done; return 1; }}
returned() {{
    for c in $cards; do case $c in *=none) ;; *) [ "$(driver "${{c%=*}}")" = "${{c#*=}}" ] || return 1 ;; esac; done
    [ -z "$previous" ] || [ "$(cat "$root/sys/module/nouveau/version" 2>/dev/null)" = "$previous" ] || return 1
    ! any_on nvidia || {{ loaded nvidia_drm && loaded nvidia_uvm; }}
}}
verified() {{
    [ "$(readlink "$firmware/nvidia/gb207")" = gb206 ] &&
        (cd "$firmware/nvidia/gb206/gsp" && echo "{sums}" | sha256sum -c --status)
}}
stage() {{
    [ -z "$staged" ] || return 0
    if verified; then staged=1; return 0; fi
    [ -n "$folder" ] || return 1
    rm -rf "$firmware"
    mkdir -m 700 "$firmware" && mkdir -p "$firmware/nvidia/gb206/gsp" && ln -s gb206 "$firmware/nvidia/gb207" || return 1
    for f in {names}; do timeout 30 setpriv {player} head -c 100M "$folder/$f" > "$firmware/nvidia/gb206/gsp/$f" || return 1; done
    verified || return 1
    chcon -R --reference="$root/lib/firmware" "$firmware" 2>/dev/null
    staged=1
}}
stage_stock() {{
    rm -rf "$stock_dir.new"
    mkdir -m 700 "$stock_dir.new" || return 1
    for item in $stock; do
        digest=${{item##*:}}
        target="$stock_dir.new/nvidia/${{item%:*}}"
        mkdir -p "${{target%/*}}" || return 1
        if [ ! -f "$stock_dir.new/$digest" ]; then
            timeout 30 setpriv {player} head -c 100M "$folder/linux-firmware/$digest" > "$stock_dir.new/$digest" || return 1
        fi
        ln "$stock_dir.new/$digest" "$target" || return 1
        echo "$digest  nvidia/${{item%:*}}" >> "$stock_dir.new/sums" || return 1
    done
    (cd "$stock_dir.new" && sha256sum -c --status sums) || return 1
    if [ "$newer" = 1 ]; then
        for chip in gb206 gb207; do
            dest="$stock_dir.new/nvidia/$chip/gsp"
            mkdir -p "$dest" || return 1
            for f in {names}; do ln -s "$firmware/nvidia/gb206/gsp/$f" "$dest/$f" || return 1; done
        done
    fi
    chcon -R --reference="$root/lib/firmware" "$stock_dir.new" 2>/dev/null
    incoming_dir="$stock_dir.new"
}}
offer() {{
    [ -n "$1" ] || return 0
    location=$(cat "$firmware_path") || return 1
    case $location in
        "$1") return 0 ;;
        "") printf %s "$1" > "$firmware_path" ;;
        *) log "this system has its own firmware folder"; return 1 ;;
    esac
}}
withdraw() {{
    case $(cat "$firmware_path" 2>/dev/null) in
        "$firmware"|"$stock_dir"|"$stock_dir.new") printf '\0' > "$firmware_path" ;;
    esac
}}
remember() {{
    any_on nouveau || return 0
    if [ -d "$stock_dir" ]; then
        (cd "$stock_dir" && sha256sum -c --status sums) || return 1
        restore_dir="$stock_dir"
        offer "$restore_dir" || return 1
        withdraw
    fi
    running=$(cat "$root/sys/module/nouveau/version" 2>/dev/null)
    case "$running" in *-{NEWER_FIRMWARE_PROFILE}-*) ;; *) return 0 ;; esac
    case "$running" in *[!a-zA-Z0-9_-]*) return 1 ;; esac
    kernel=$(uname -r)
    source=$(cat "$root/sys/module/nouveau/srcversion" 2>/dev/null)
    for candidate in "$root{ACTIVE}" "$root{TRUSTED}/$kernel-$running.ko"; do
        [ -f "$candidate" ] || continue
        rm -f "$saved"
        cp "$candidate" "$saved" || return 1
        [ "$(modinfo -F version "$saved")" = "$running" ] || continue
        [ "$(modinfo -F vermagic "$saved" | cut -d' ' -f1)" = "$kernel" ] || continue
        [ -z "$source" ] || [ "$(modinfo -F srcversion "$saved")" = "$source" ] || continue
        [ {signed} = 0 ] || [ -n "$(modinfo -F signer "$saved")" ] || continue
        chcon -t modules_object_t "$saved" 2>/dev/null
        previous=$running
        stage || return 1
        restore_dir=${{restore_dir:-$firmware}}
        offer "$restore_dir" || return 1
        withdraw
        return 0
    done
    return 1
}}
load_back() {{
    # After a failed drop, give_back and finish still need the loaded module's firmware (#323).
    loaded nouveau || active_dir="$restore_dir"
    offer "$active_dir" || return 1
    if [ -z "$previous" ]; then
        load nouveau
        loaded_back=$?
        [ -z "$active_dir" ] || wait_bound
        withdraw
        return "$loaded_back"
    fi
    if ! loaded nouveau; then
        load_module "$saved"
    fi
    if [ "$(cat "$root/sys/module/nouveau/version" 2>/dev/null)" = "$previous" ]; then
        probe
        wait_bound
        ln -f "$saved" "$root{ACTIVE}"
    fi
    withdraw
}}
stuck() {{ for s in $(slots); do dmesg | grep -q "nouveau $s: gsp: .*init failed" && ! timeout 10 nvidia-smi -i "$s" > /dev/null 2>&1 && return 0; done; return 1; }}
said() {{ dmesg | sed -n "/$mark\$/,\$p" | grep "nouveau $1: " | grep -q "$2"; }}
write() {{ setpriv {player} sh -c 'echo "$1" > "$2.new" && sync "$2.new" && mv "$2.new" "$2"' sh "$1" "$record"; }}
note() {{
    [ -n "$record" ] || return 0
    noted=$(cat "$record" 2>/dev/null)
    for s in $(slots); do
        said "$s" 'NVIDIA GB20[67] ' || continue
        if [ {newer} = 1 ]; then
            [ "$1" = started ] || ! said "$s" 'gsp: .*init failed' || write {newest}
        elif [ "$noted" != {standard} ] && [ "$noted" != {newest} ]; then
            if [ "$1" = started ]; then
                write "started $(uname -r)"
            elif [ "$noted" != "started $(uname -r)" ] && [ -z "$(cat "$firmware_path")" ] && said "$s" 'gsp:msg fn:4097 .*res:0x65'; then
                write {standard}
            fi
        fi
    done
}}
restore() {{
    claim ""
    for n in 1 2 3 4 5; do
        if [ -n "$intact" ]; then
            intact=""
        else
            if had | grep -qx nvidia && loaded nouveau && unfenced; then rmmod nouveau; fi
            drop || [ $n != 5 ] || log "a driver did not unload: $(holders | tr '\n' ' ')"
            unwiden
        fi
        wanted && load nvidia
        had | grep -qx nouveau && load_back
        [ $n != 1 ] || wait_bound
        returned && break
        sleep 0.4
    done
    if [ -n "$previous" ] && ! bound; then
        for c in $cards; do
            case $c in *=nouveau) ;; *) continue ;; esac
            slot=${{c%=*}}
            [ -z "$(driver "$slot")" ] || continue
            log "the previous Nouveau module could not start $slot, trying NVIDIA's driver"
            override="$root/sys/bus/pci/devices/$slot/driver_override"
            echo nvidia > "$override" || continue
            if modprobe nvidia_drm && modprobe nvidia_uvm && [ -z "$(driver "$slot")" ]; then
                echo "$slot" > "$root/sys/bus/pci/drivers_probe" 2>/dev/null
            fi
            echo > "$override"
        done
        wait_bound
    fi
    bound || log "a card still has no driver after recovery"
    if ! returned && {{ [ -z "$previous" ] || ! bound || any_on nouveau; }}; then
        echo stuck > "$undone"
    elif [ -n "$reason" ] && {{ any_on nvidia || [ "$reason" = restart ]; }}; then
        tell "$reason"
    elif ! returned; then
        echo replaced > "$undone"
    fi
    log "the NVIDIA cards run: $(now)"
    returned
}}
move() {{
    claim "$1"
    intact=1
    stale=$([ "$1" = nvidia ] || leftovers)
    if drop && intact="" && {{ [ -z "$stuck" ] || revive; }} && {{ [ "$1" = nvidia ] || {{ refresh "$stale"; widen; }}; }} &&
        offer "$incoming_dir" && active_dir="$incoming_dir" && load "$1" && reach "$1"; then
        widened=""
        doze
        withdraw
        log "the NVIDIA cards run $(driver "$(slots | head -n 1)")"
        note started
        return 0
    fi
    withdraw
    log "the switch failed with the cards on: $(now), so each goes back to the driver it had"
    if [ -n "$unreset" ]; then reason=restart; else note failed; fi
    if any_on nvidia || any_on nouveau; then fresh=""; fi
    close
    [ -n "$fresh" ] || ! unfenced || fresh=-
    doze
    revive
    restore
    return 1
}}
hide() {{
    for icds in {icds}; do for d in "$root$icds" "$root${{icds%icd.d}}implicit_layer.d"; do
        files=$(grep -ls libGLX_nvidia "$d"/*.json) || continue
        mkdir -p "$hidden$d/new" "$hidden$d/work"
        chcon --reference="$d" "$hidden$d/new" 2>/dev/null
        if mount -t overlay pengvin-driver -o "lowerdir=$d,upperdir=$hidden$d/new,workdir=$hidden$d/work" "$d"; then
            rm -f $files
        else
            rm -rf "$hidden$d"
            for f in $files; do mount --bind /dev/null "$f"; done
        fi
        log "hiding NVIDIA's Vulkan from the desktop: $(echo $files)"
    done; done
}}
show() {{
    for icds in {icds}; do for d in "$root$icds" "$root${{icds%icd.d}}implicit_layer.d"; do
        for f in "$d"/*.json; do [ -c "$f" ] && umount -l "$f"; done
        [ -d "$hidden$d" ] && umount -l "$d" 2>/dev/null
    done; done
    rm -rf "$hidden"
}}
{SESSIONS}
reserve() {{
    [ -s "$root{AFTER}" ] || return 0
    for id in $(sessions); do
        case $(about "$id" Type) in wayland|x11) ;; *) continue ;; esac
        vt=$(about "$id" VTNr)
        [ "${{vt:-0}}" != 0 ] && ! systemctl is-active -q "getty@tty$vt.service" || continue
        for unit in "getty@tty$vt.service" "autovt@tty$vt.service"; do
            # The player's own mask stays. systemd calls both names masked when only one is, and still starts the other.
            [ ! -e "$root/run/systemd/system/$unit" ] && [ ! -L "$root/run/systemd/system/$unit" ] || continue
            echo "$unit" >> "$gettys" || continue
            systemctl mask --runtime -q "$unit"
        done
    done
}}
services="nvidia-persistenced nvidia-powerd"
# NVIDIA's persistence daemon can lock itself up when it is asked to stop. systemd would wait 90 seconds before it kills it.
stop_service() {{
    timeout 10 systemctl stop "$1" 2>/dev/null
    [ $? = 124 ] || return 0
    log "$1 does not stop, so it is killed"
    systemctl kill -s KILL "$1" 2>/dev/null
    systemctl stop "$1" 2>/dev/null
}}
# KDE's loading screen waits for a new ksmserver, and the old one outlives its desktop when a service needs
# graphical-session.target. This prints the inode and path of its cgroup if it is the only one and logind says that its
# user is $1. A new ksmserver gets a new cgroup.
ksmserver() {{
    state=$1
    set -- "$root"/sys/fs/cgroup/user.slice/user-*.slice/user@*.service/session.slice/plasma-ksmserver.service
    [ $# = 1 ] && [ -d "$1" ] || return 1
    user=${{1#*/user@}}
    said=$(timeout -s KILL 2 loginctl show-user "${{user%%.service/*}}" -p State 2>/dev/null) || return 1
    echo "$said" | grep -qxE "State=($state)" && stat -c '%i %n' "$1"
}}
around() {{
    stopped_sys=""
    [ {dm} = 0 ] || reserve
    for unit in $services; do stop_service "$unit"; done
    kde=""
    [ {dm} = 0 ] || kde=$(ksmserver 'active|online')
    [ {dm} = 0 ] || systemctl stop display-manager
    fresh=""
    close
    # A stop would hold up the next login while the old ksmserver still closes. From inside its folder, the kill cannot
    # reach a new one.
    if [ -n "$kde" ] && [ "$(ksmserver 'lingering|closing')" = "$kde" ]; then
        (cd "${{kde#* }}" && [ "$(stat -c %i .)" = "${{kde%% *}}" ] && echo 1 > cgroup.kill) 2>/dev/null
    fi
    [ {dm} = 0 ] || stop_fenced
    if unfenced; then
        fresh=-
        sleep 1
        consoles 0
        release
        settle
        "$@"
        result=$?
        attach
        consoles 1
    else
        result=1
        [ "$1" = move ] && tell restart || tell stuck
    fi
    if any_on nvidia; then show; else hide; fi
    if any_on nvidia; then for unit in $services; do systemctl is-enabled -q "$unit" 2>/dev/null && systemctl start "$unit"; done; fi
    for unit in $stopped_sys; do systemctl start "$unit" 2>/dev/null; done
    if [ "$1" = move ] && [ $result = 0 ] && [ {waits} = 1 ]; then confirm || restart "the driver was not kept on the console"; fi
    if [ {dm} = 1 ] && ! systemctl start display-manager && [ {waits} = 1 ]; then restart "the login screen did not start"; fi
    return $result
}}
uptime() {{ read -r up _ < "$root/proc/uptime"; echo "${{up%%.*}}"; }}
allow() {{ echo $(($(uptime) + $1)) > "$due.new" && mv -f "$due.new" "$due"; }}
guard() {{
    systemctl stop {WATCH_UNIT} 2>/dev/null
    allow {SWITCH_SECONDS} && (umask 077; cat > "$watch") <<'WATCH' || return 1
{INSTALLS}{WATCHER}WATCH
    rm -f "$due.on"
    # It is not part of the normal shutdown, which would wait for it. The limit leaves it time for the forced restart, as
    # some systems end a service that is asked to stop after 10 seconds.
    systemd-run --unit={WATCH_UNIT} --collect --quiet -p DefaultDependencies=no -p Conflicts=shutdown.target -p TimeoutStopSec=60 /bin/sh "$watch" "$due" || return 1
    for _ in $(seq 50); do [ -e "$due.on" ] && return 0; sleep 0.1; done
    return 1
}}
restarting=""
restart() {{
    log "$1, so the PC restarts"
    restarting=1
    # At once, without the 10 seconds the watcher leaves a switch to end by itself.
    allow -10
    exit 1
}}
kept() {{ log "kept: $1"; : > "$kept"; exit 0; }}
confirmed=""
# Asks on the text console. Only an answer in time keeps the driver.
confirm() {{
    # Only a keyboard has both Enter and the letter A, bits 28 and 30. A laptop's extra keys have at most Enter.
    # Nobody types on the made-up one of a streaming program.
    sed '/^S: .*\/devices\/virtual\/input\//,/^$/d' "$root/proc/bus/input/devices" 2>/dev/null |
        grep -qE '^B: KEY=(.* )?[0-9a-f]*[57df][0-9a-f]{{7}}$' || return 0
    allow $(({ANSWER_SECONDS} + 10))
    from=$(cat "$root/sys/class/tty/tty0/active" 2>/dev/null)
    if chvt 8 2>/dev/null; then sleep 0.3; fi
    tty="$root/dev/$(cat "$root/sys/class/tty/tty0/active" 2>/dev/null)"
    # Kept open: a console that nobody holds goes back to line input after every command.
    # Only for writing: open for reading, it would become this script's terminal.
    {{ command exec 8> "$tty"; }} 2>/dev/null
    modes=$(stty -g < "$tty" 2>/dev/null) || {{ exec 8>&-; chvt "${{from#tty}}" 2>/dev/null; return 0; }}
    stty raw -echo min 0 time 10 < "$tty"
    dd if="$tty" of=/dev/null bs=256 count=1 iflag=nonblock 2>/dev/null
    esc=$(printf '\033')
    tab=$(printf '\t')
    enter=$(printf '\r')
    choice=back
    said=""
    chosen=""
    end=$(($(uptime) + {ANSWER_SECONDS}))
    while left=$((end - $(uptime))) && [ "$left" -gt 0 ]; do
        # This file settles the whole switch, so it stays for the loop after the login screen's start.
        if [ -e "$keep" ]; then choice=keep; said=1; break; fi
        if [ -e "$back" ]; then rm -f "$back"; choice=back; break; fi
        case $choice in
            keep) buttons="$esc[7m  Keep  $esc[0m      Go back  " ;;
            *) buttons="  Keep      $esc[7m  Go back  $esc[0m" ;;
        esac
        printf '%s' "$esc[H$esc[2J$esc[0m" > "$tty"
        printf '\r\n  %s\r\n' "Confirm driver switch" "Your PC restarts with its old driver in $left seconds." "" "$buttons" "" "Choose with the arrow keys, then press Enter." > "$tty"
        key=$(dd if="$tty" bs=8 count=1 2>/dev/null; echo .)
        case ${{key%.}} in
            "$esc[D"|"$esc[A") choice=keep chosen=1 ;;
            "$esc[C"|"$esc[B") choice=back chosen=1 ;;
            "$tab") chosen=1; [ $choice = keep ] && choice=back || choice=keep ;;
            "$enter") if [ -n "$chosen" ] || [ "$left" -le $(({ANSWER_SECONDS} - {ENTER_SECONDS})) ]; then said=1; break; fi ;;
        esac
    done
    [ -n "$said" ] || choice=back
    printf '%s' "$esc[H$esc[2J" > "$tty"
    [ $choice = keep ] || printf '\r\n  Restarting.\r\n' > "$tty"
    stty "$modes" < "$tty"
    exec 8>&-
    # Stays here to go back: the desktop's console is empty by now, and would show nothing until the PC restarts.
    [ $choice = keep ] || return 1
    chvt "${{from#tty}}" 2>/dev/null
    confirmed=1
    allow {LOGIN_SECONDS}
}}
# Asks in a window on the desktop of the user $1, in the environment of a program that runs there.
asking=""
ask_desktop() {{
    # One that opens again only has what is left.
    left={ANSWER_SECONDS}
    [ -z "$shown" ] || left=$(($(cat "$due") - $(uptime) - 5))
    [ "$left" -gt 0 ] || return 1
    of=$(find "$root/proc" -maxdepth 2 -path '*/[0-9]*/environ' -uid "$1" -exec grep -lzE '^(WAYLAND_DISPLAY|DISPLAY)=.' {{}} + 2>/dev/null |
        while read -r e; do grep -qz '^SSH_CONNECTION=' "$e" 2>/dev/null || echo "$e"; done | sort -V | tail -n 1)
    [ -n "$of" ] || return 1
    grep -zE '^(HOME|USER|LANG|LANGUAGE|LC_[A-Z]*|XDG_[A-Z_]*|WAYLAND_DISPLAY|DISPLAY|XAUTHORITY|DBUS_SESSION_BUS_ADDRESS)=' "$of" 2>/dev/null |
        setpriv --reuid "$1" --regid "$(id -g "$1")" --init-groups xargs -0 sh -c 'program=$1; left=$2; shift 2; exec env -i PATH=/usr/bin:/bin SLINT_BACKEND=winit-software "$@" "$program" driver-confirm "$left"' sh "$program" "$left" > "$answer" 2>/dev/null &
    asking=$!
}}
# Whether a splash or a lock screen covers the desktop, where nobody sees the question. Most desktops tell logind, and
# Light Locker switches to another screen. Xfce, MATE and older Cinnamon only answer on the user's bus. The rest goes by
# name, as their files in /proc can belong to root. The window itself finds out about any other one.
covered() {{
    ! loginctl show-session "$session" -p LockedHint -p Active 2>/dev/null | grep -qxE 'LockedHint=yes|Active=no' || return 0
    for desktop in xfce mate cinnamon; do
        case $(setpriv --reuid "$user" --regid "$(id -g "$user")" --init-groups env -i PATH=/usr/bin:/bin XDG_RUNTIME_DIR="/run/user/$user" \
            busctl --user --auto-start=no --timeout=1 call org.$desktop.ScreenSaver /org/$desktop/ScreenSaver org.$desktop.ScreenSaver GetActive 2>/dev/null) in
            "b true") return 0 ;;
        esac
    done
    find "$root/proc" -maxdepth 2 -path '*/[0-9]*/comm' -exec grep -lxE '(ksplashqml|kscreenlocker|swaylock|hyprlock|gtklock|waylock|i3lock).*' {{}} + 2>/dev/null | grep -q .
}}
rm -f "$keep" "$kept" "$back" "$undone"
cat > "$root{AFTER}" << 'END'
{after}END
finish() {{
    doze
    withdraw
    if ! any_on nouveau && ! loaded nouveau; then
        rm -rf "$stock_dir"
    elif [ "$active_dir" = "$stock_dir.new" ]; then
        rm -rf "$stock_dir"
        mv "$stock_dir.new" "$stock_dir" || log "could not save the firmware for recovery"
    elif [ "$active_dir" != "$stock_dir" ]; then
        rm -rf "$stock_dir"
    fi
    rm -rf "$stock_dir.new"
    [ -z "$asking" ] || kill "$asking" 2>/dev/null
    [ -n "$restarting" ] || rm -f "$due"
    rm -f "$watch" "$answer" "$due.on" "$keep"
    rm -f "$saved"
    [ -z "$manual" ] || rm -f "$incoming"
    case $(cat "$root/sys/module/nouveau/version" 2>/dev/null) in
        *-{NEWER_FIRMWARE_PROFILE}-*) [ -n "$staged" ] || verified || rm -rf "$firmware" ;;
        *) rm -rf "$firmware" ;;
    esac
}}
active_dir="$stock_dir"
trap finish EXIT
if ! remember; then
    log "cannot restore the running Nouveau module and its firmware, so nothing changed"
    echo restore > "$undone"
    exit 1
fi
active_dir="$restore_dir"
before=$(sessions)
reason=failed
unreset=
stuck=
[ -n "$record" ] && stuck && stuck=1
# The picked module can't be read or doesn't fit the running kernel.
unusable() {{
    log "the picked module cannot be used, so nothing changed"
    echo module > "$undone"
    exit 1
}}
if [ -n "$manual" ]; then
    rm -f "$incoming" || exit 1
    (umask 077; timeout 30 setpriv {player} cat "$manual" > "$incoming") || unusable
    [ "$(modinfo -F name "$incoming")" = nouveau ] || unusable
    [ "$(modinfo -F vermagic "$incoming" | cut -d' ' -f1)" = "$(uname -r)" ] || unusable
    case $(modinfo -F version "$incoming") in *-{NEWER_FIRMWARE_PROFILE}-*) newer=1 ;; esac
fi
prepare_firmware() {{
    if [ "$newer" = 1 ]; then
        stage || return 1
        incoming_dir="$firmware"
    fi
    [ -z "$stock" ] || stage_stock || return 1
    offer "$incoming_dir" || return 1
    withdraw
}}
if ! prepare_firmware; then
    log "the graphics firmware could not be prepared, so nothing changed"
    echo firmware > "$undone"
    exit 1
fi
# The switch closes the terminal or the store that installs them.
{INSTALLS}if installs; then
    log "packages are being installed, so nothing changed"
    echo install > "$undone"
    exit 1
fi
mark="pengvin driver: switch $$"
[ -z "$record" ] || echo "$mark" > "$root/dev/kmsg"
if [ {waits} = 1 ] && ! guard; then
    log "nothing could watch over the switch, so nothing changed"
    tell restart
    exit 1
fi
if ! around move {to}; then
    [ {waits} = 0 ] || returned || restart "the cards have no working driver"
    exit 1
fi
[ {waits} = 1 ] || exit 0
[ {dm} = 1 ] || [ -z "$confirmed" ] || kept "confirmed on the console"
allow {LOGIN_SECONDS}
user=""
stable=""
shown=""
opened=""
failed=0
while [ "$(uptime)" -lt "$(cat "$due")" ]; do
    sleep 1
    if [ -e "$keep" ]; then rm -f "$keep"; kept "asked for"; fi
    if [ -e "$back" ]; then rm -f "$back"; break; fi
    if [ -z "$user" ]; then
        for id in $(sessions); do
            case " $before " in *" $id "*) continue ;; esac
            [ "$(about "$id" Class)" = user ] || continue
            [ "$(about "$id" Remote)" = no ] || continue
            case $(about "$id" Type) in wayland|x11) ;; *) continue ;; esac
            case $(about "$id" State) in active|online) ;; *) continue ;; esac
            # Only the person who asked for the switch is asked, as the window is their program. Root's is anyone's.
            who=$(about "$id" User) || continue
            case {uid} in 0|"$who") user=$who ;; *) continue ;; esac
            session=$id
            program={program}
            # Steam's gaming mode has no place for the window.
            case $(about "$id" Desktop) in *gamescope*|*steam*) program="" ;; esac
        done
        [ -n "$user" ] || continue
        if ! setpriv --reuid "$user" --regid "$(id -g "$user")" --init-groups test -x "$program"; then program=""; fi
        log "someone logged in to the desktop"
        [ -n "$stable" ] || allow {LOGIN_SECONDS}
        stable=$(($(uptime) + {STAY_SECONDS}))
    fi
    if [ -z "$program" ]; then
        [ -n "$confirmed" ] && [ "$(uptime)" -ge "$stable" ] || continue
        case $(about "$session" State) in
            active|online) kept "confirmed on the console, and the desktop stayed open" ;;
            *) user=""; failed=0 ;;
        esac
        continue
    fi
    # The countdown only starts where it can be seen. At a screen that stays dark, nobody unlocks it, and the time runs out.
    if [ -z "$asking" ]; then
        if ! covered && ask_desktop "$user" && [ -z "$opened" ]; then opened=1; allow {LOGIN_SECONDS}; fi
        continue
    fi
    # Looked at before its answer is read, as it can answer and end in between.
    open=1
    kill -0 "$asking" 2>/dev/null || open=""
    case $(cat "$answer" 2>/dev/null) in
        *keep*) kept "confirmed on the desktop" ;;
        *back*) restart "the driver was not kept on the desktop" ;;
        shown*) [ -n "$shown" ] || {{ shown=1; allow $(({ANSWER_SECONDS} + 5)); }} ;;
    esac
    if covered; then
        # The window is a child of this one. It would go on counting, so the next one gets an answer file of its own.
        kill $(cat "$root/proc/$asking/task/$asking/children" 2>/dev/null) "$asking" 2>/dev/null
        rm -f "$answer"
        asking="" shown="" opened=""
        allow {LOGIN_SECONDS}
        continue
    fi
    if [ -z "$open" ]; then
        asking=""
        [ -n "$shown" ] || failed=$((failed + 1))
        if [ $failed -ge 5 ] && [ -n "$confirmed" ]; then program=""; fi
    fi
done
if [ "$(uptime)" -ge "$(cat "$due")" ]; then
    if [ -n "$user" ]; then restart "nobody answered on the desktop"; else restart "nobody logged in within {LOGIN_SECONDS} seconds"; fi
fi
allow {SWITCH_SECONDS}
log "going back as asked, so each card goes back to the driver it had"
reason=
around restore || returned || restart "the old driver did not come back"
log "went back as asked"
"#
    )
}

/// Lets systemd offer the text logins again that the switch masked. It runs when the switch's service ends, also when
/// it was killed. The text login starts together with the login manager, so this waits until that shows something.
fn unmask() -> String {
    format!(
        r#"rm -f {AFTER}
[ -e {GETTYS} ] || exit 0
{SESSIONS}
# The time since the start, because the clock can be set back.
now() {{ read -r up _ < /proc/uptime; echo "${{up%.*}}"; }}
end=$(($(now) + 30))
waiting() {{ [ "$(now)" -lt $end ]; }}
shown() {{
    waiting || return 1
    for id in $(sessions); do
        waiting || return 1
        case $(about "$id" Type) in wayland|x11) ;; *) continue ;; esac
        waiting || return 1
        vt=$(about "$id" VTNr)
        waiting || return 1
        [ "${{vt:-0}}" = 0 ] || [ "$(about "$id" State)" = closing ] || return 0
    done
    return 1
}}
remove_links() {{ while read -r unit; do rm -f "/run/systemd/system/$unit"; done < {GETTYS}; }}
while waiting; do
    # A soft reboot keeps /run. systemd is ending itself then, so the links go without it.
    if [ "$(systemctl is-system-running)" = stopping ]; then
        remove_links
        rm -f {GETTYS}
        exit 0
    fi
    sleep 1
    shown && break
done
sleep 2
xargs -r systemctl unmask --runtime -q < {GETTYS} || {{ remove_links; systemctl daemon-reload; }}
rm -f {GETTYS}
"#
    )
}

/// What `go_back` ends with if the switch was kept before it heard the request.
const ALREADY_KEPT: i32 = 113;
/// And if the switch neither heard it nor ended within 20 seconds, as when `loginctl` hangs.
const UNHEARD: i32 = 114;

/// Asks the waiting switch to go back, and waits until it has heard that or ended: it can be kept at any moment, such as
/// while the password is typed.
fn go_back() -> String {
    format!(
        r#"touch {BACK} || exit 1
for _ in $(seq 100); do
    sleep 0.2
    [ -e {BACK} ] && [ ! -e {UNDONE} ] || exit 0
    systemctl is-active -q {UNIT} && continue
    # Not kept while the time still runs: the PC restarts with its old driver. The watcher ends a moment after a kept
    # switch, and a killed one can leave the file behind.
    [ -e {DUE} ] && systemctl is-active -q {WATCH_UNIT} || exit {ALREADY_KEPT}
    exit 0
done
exit {UNHEARD}
"#
    )
}

/// What `stay` ends with if the switch was not kept: its time ran out first, or it went back.
const NOT_KEPT: i32 = 115;

/// Keeps the waiting switch, and waits until it has ended and nothing restarts the PC any more: the time can run out at
/// any moment, such as while the password is typed.
fn stay() -> String {
    format!(
        r#"touch {KEEP} || exit 1
for _ in $(seq 100); do
    sleep 0.2
    systemctl is-active -q {UNIT} && continue
    [ -e {KEPT} ] || exit {NOT_KEPT}
    # The watcher looks once a second whether it is still needed. One that goes on already restarts the PC.
    for _ in $(seq 25); do
        systemctl is-active -q {WATCH_UNIT} || exit 0
        sleep 0.2
    done
    exit {NOT_KEPT}
done
exit {UNHEARD}
"#
    )
}

/// A switch that nothing seen on this computer rules out.
struct Prepared {
    build: Option<(String, Vec<u8>)>,
    script: String,
    had: Vec<Driver>,
    display_manager: bool,
    stock: Vec<MissingFirmware>,
    slower: bool,
}

impl Prepared {
    // Only the confirmed switch fetches files. A dry run prints the same plan without populating the cache.
    fn supply(&mut self, firmware: Option<&Firmware>, reporter: Option<&Reporter>) -> Result<(), String> {
        let mut plan = Vec::new();
        if !self.stock.is_empty() && let Some(reporter) = reporter {
            reporter.installing(en("Preparing graphics firmware…"));
        }
        for missing in &self.stock {
            let Some(chip) = missing.chip else { continue };
            let Some(files) = firmware::standard(chip) else { continue };
            if let (Some(firmware), Some(reporter)) = (firmware, reporter)
                && let Err(error) = firmware.supply(files, reporter)
            {
                if missing.fallback {
                    reporter.note(&format!("Using slower graphics firmware for {chip} ({error})."));
                    continue;
                }
                return Err(format!("{} ({error})", Refusal::NoFirmware(missing.clone())));
            }
            for file in files {
                plan.push(format!("{chip}/gsp/{}-{}.bin:{}", file.name, firmware::STANDARD, file.sha256));
            }
        }
        self.script.insert_str(0, &format!("stock='{}'\n", plan.join(" ")));
        Ok(())
    }

    fn command(&self) -> Vec<&str> {
        let mut command = match &self.build {
            Some((build, _)) => vec!["/bin/sh", "-c", build, "sh"],
            None => Vec::new(),
        };
        command.extend(["systemd-run", "--unit=pengvin-driver", "--collect", "--quiet"]);
        // Without a description, systemd takes the script as one, and loses `ExecStopPost` over its lines when it reloads.
        command.push("--description=PengVIn driver switch");
        // Some systems give a service only 10 seconds to end, and `unmask` can take more than 30.
        command.extend(["--property=TimeoutStopSec=60", "--property=ExecStopPost=-/bin/sh /run/pengvin-driver-after"]);
        command.extend(["/bin/sh", "-c", &self.script]);
        command
    }
}

/// Whether sysfs has a `driver_override` reserving this PCI device for another driver (for example `vfio-pci`
/// for a VM). Linux prints `(null)` when no override is set; `nouveau` and `nvidia` stay switchable so an
/// interrupted switch can still recover.
fn reserved_override(sysfs: &Path) -> bool {
    std::fs::read_to_string(sysfs.join("driver_override")).ok().is_some_and(|text| {
        let name = text.trim();
        !name.is_empty() && !matches!(name, "(null)" | "nouveau" | "nvidia")
    })
}

/// The NVIDIA cards a switch moves, with the driver each is on.
fn movable(gpus: &[Gpu]) -> Vec<(&Gpu, Driver)> {
    gpus.iter()
        .filter(|gpu| gpu.vendor == NVIDIA)
        .filter_map(|gpu| {
            let module = module_of(gpu);
            if module == Module::Unbound && reserved_override(&gpu.sysfs) {
                return None;
            }
            Some((gpu, Driver::of(&module)?))
        })
        .collect()
}

/// Why a switch can't start, and the command that installs what it lacks, where PengVIn knows one.
struct Stop {
    why: String,
    install: Option<&'static str>,
}

impl From<String> for Stop {
    fn from(why: String) -> Self {
        Self { why, install: None }
    }
}

fn prepare(to: Driver, module: Option<&Path>, built: Option<&Built>, firmware: Option<&Firmware>) -> Result<Prepared, Stop> {
    let service = tool::on_host("systemctl").args(["is-active", UNIT]).stderr(Stdio::null()).output();
    if service.is_ok_and(|output| output.stdout.starts_with(b"deactivating")) {
        return Err("The last switch is still finishing. Try again in a few seconds.".to_owned().into());
    }
    // The service runs in /, so a relative path would name another file there.
    let module = match module.map(|file| (file, std::fs::canonicalize(file))) {
        Some((_, Ok(file))) if file.is_file() => Some(file),
        Some((file, _)) => return Err(format!("There is no Nouveau module at {}.", file.display()).into()),
        None => None,
    };
    let gpus = super::driver::gpus();
    let cards = movable(&gpus);
    let slots: Vec<String> = cards
        .iter()
        .filter_map(|(gpu, _)| gpu.sysfs.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .collect();
    if slots.len() != cards.len() || !slots.iter().all(|slot| slot_name(slot)) {
        return Err("An NVIDIA card has a PCI address PengVIn cannot read.".to_owned().into());
    }
    let had: Vec<Driver> = cards.iter().map(|(_, driver)| *driver).collect();
    let kernel = running();
    let mut absent = Vec::new();
    let mut stock = Vec::new();
    if to != Driver::Nvidia {
        let gsp = if built.is_some() {
            Gsp::Patched
        } else {
            let target = module.as_deref().unwrap_or(Path::new("nouveau"));
            Gsp::Module(module_field(&target.to_string_lossy(), "firmware").unwrap_or_default())
        };
        absent = MissingFirmware::all(&cards, &kernel, &gsp);
        let newer = built.is_some_and(|built| built.firmware.wanted())
            || module.as_ref().and_then(|path| module_field(&path.to_string_lossy(), "version"))
                .is_some_and(|version| version.contains(&format!("-{NEWER_FIRMWARE_PROFILE}-")));
        if newer {
            // nvkm_device_r580 in gb206-r580.patch requests the newer files only for these two chips.
            absent.retain(|missing| !matches!(missing.chip, Some("gb206" | "gb207")));
        }
        if firmware.is_some() {
            (stock, absent) = absent.into_iter().partition(|missing| {
                missing.chip.is_some_and(|chip| gsp.supports(chip, firmware::STANDARD) && firmware::standard(chip).is_some())
            });
            stock.sort_by_key(|missing| missing.chip);
            stock.dedup_by_key(|missing| missing.chip);
        }
    }
    let host = tool::host();
    let nvk = if to == Driver::Nvidia { Vec::new() } else { desktop_nvk(&host) };
    let leftover = if to == Driver::Nvidia { None } else { leftover(&host, &nvk, &session()) };
    // A desktop that draws on another card can keep to that card's driver.
    let on_nvidia = || desktop::card_vendor().map_or_else(|| cards.iter().any(|(gpu, _)| has_screen(gpu)), |vendor| vendor == NVIDIA);
    let machine = Machine {
        desktop_nvk: !nvk.is_empty(),
        nvk_lacks: if to != Driver::Nvidia && nvk.is_empty() { nvk_lacks(&host) } else { None },
        nvk_library: to != Driver::Nvidia && nvk.is_empty() && has_nvk_library(&host),
        leftover: leftover.filter(|_| on_nvidia()),
        missing: ["nvidia_drm", "nvidia_uvm", "nouveau"].into_iter().filter(|name| !module_present(name)).collect(),
        firmware: absent,
        kernels: module.as_ref().map(|file| (built_for(&file.to_string_lossy()).unwrap_or_default(), kernel)),
        signed_only: signed_only(),
        signing_key: has_signing_key(&host),
        from_file: built.is_none(),
    };
    if let Some(refusal) = refusal(&had, to, &machine) {
        let install = if refusal == Refusal::NoDesktopNvk { tool::desktop_nvk_command() } else { None };
        return Err(Stop { why: refusal.to_string(), install });
    }
    let back: Vec<_> = slots.iter().map(String::as_str).zip(had.iter().copied()).collect();
    let display_manager = tool::on_host("systemctl")
        .args(["cat", "display-manager.service"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    let build = match built {
        Some(built) => Some((build(built, machine.signed_only), built.sources()?)),
        None => None,
    };
    let module = if build.is_some() { Some(Path::new(LOADED)) } else { module.as_deref() };
    // systemd fills in `${...}` in a service's command itself, unless each dollar sign is doubled.
    let program = std::env::current_exe().ok().filter(|_| cfg!(feature = "launcher"));
    let program = program.map_or_else(String::new, |program| program.to_string_lossy().into_owned());
    let script = script("", &back, to, module, firmware, display_manager, &program).replace('$', "$$");
    Ok(Prepared { build, script, had, display_manager, stock, slower: !machine.firmware.is_empty() })
}

pub enum Asked {
    Done,
    Dismissed,
    Failed(String),
    /// What to say with its `{command}`, and the command to type instead.
    Console(&'static str, String),
    /// The desktop has no NVK, which this command installs.
    Install(&'static str),
}

/// Asks for the administrator's password in a window, then moves the cards to the Nouveau module in `module`, or back
/// to NVIDIA's driver without one. The desktop ends a moment later.
pub fn ask(module: Option<&Built>, firmware: Option<&Firmware>, reporter: &Reporter, building: impl FnOnce()) -> Asked {
    let waiting = pending();
    if waiting && module.is_some() {
        return Asked::Failed(en("A switch is still waiting for you to log in.").to_owned());
    }
    let mut command = tool::on_host("pkexec");
    if waiting {
        command.args(["/bin/sh", "-c", &go_back()]);
        return as_root(command);
    }
    let to = if module.is_some() { Driver::File } else { Driver::Nvidia };
    let mut prepared = match prepare(to, None, module, firmware) {
        Ok(prepared) if !prepared.display_manager => {
            let target = if module.is_some() { "nouveau --patched" } else { "nvidia" };
            return Asked::Console(
                en("This PC has no login screen to come back to. Use “{command}” from a console."),
                format!("{} driver {target}", pengvin_core::paths::program()),
            );
        }
        Ok(prepared) => prepared,
        Err(Stop { install: Some(command), .. }) => return Asked::Install(command),
        Err(stop) => return Asked::Failed(stop.why),
    };
    if let Err(why) = prepared.supply(firmware, Some(reporter)) {
        return Asked::Failed(why);
    }
    command.args(prepared.command());
    match prepared.build {
        Some((_, sources)) => build_as_root(command, sources, building),
        None => as_root(command),
    }
}

/// Keeps the switch that is waiting, for a desktop that came back without a login screen.
pub fn keep() -> Asked {
    let mut command = tool::on_host("pkexec");
    command.args(["/bin/sh", "-c", &stay()]);
    as_root(command)
}

/// Why pkexec gave no administrator rights, where it says so. It returns 127 for every reason but a closed window.
fn refused(said: &str) -> Option<&'static str> {
    if said.contains("Not authorized") {
        Some(en("The password was wrong, or this account can’t act as administrator."))
    } else if said.contains("authentication agent") {
        Some(en("This desktop didn’t ask for your password."))
    } else {
        None
    }
}

fn as_root(mut command: Command) -> Asked {
    match command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn() {
        Ok(child) => finished(child),
        Err(error) => Asked::Failed(error.to_string()),
    }
}

fn hand(child: &mut Child, sources: Vec<u8>) {
    if let Some(mut stdin) = child.stdin.take() {
        std::thread::spawn(move || {
            let _ = std::io::Write::write_all(&mut stdin, &sources);
        });
    }
}

fn build_as_root(mut command: Command, sources: Vec<u8>, building: impl FnOnce()) -> Asked {
    use std::io::{BufRead, BufReader};
    let mut child = match command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() {
        Ok(child) => child,
        Err(error) => return Asked::Failed(error.to_string()),
    };
    hand(&mut child, sources);
    let mut line = String::new();
    if let Some(stdout) = child.stdout.take()
        && BufReader::new(stdout).read_line(&mut line).is_ok()
        && line.trim() == BUILDING
    {
        building();
    }
    finished(child)
}

fn finished(child: Child) -> Asked {
    const DISMISSED: i32 = 126;
    let output = match child.wait_with_output() {
        Ok(output) => output,
        Err(error) => return Asked::Failed(error.to_string()),
    };
    match output.status.code() {
        Some(0) => Asked::Done,
        Some(DISMISSED) => Asked::Dismissed,
        Some(ALREADY_KEPT) => Asked::Failed(en("The driver was already kept. Switch once more to go back.").to_owned()),
        Some(NOT_KEPT) => Asked::Failed(en("Your answer came too late, so the driver was not kept.").to_owned()),
        Some(UNHEARD) => Asked::Failed(en("The switch hasn’t answered yet. Your request is still waiting.").to_owned()),
        _ => {
            let said = String::from_utf8_lossy(&output.stderr);
            tracing::warn!(status = %output.status, said = %said.trim(), "the driver switch did not start");
            Asked::Failed(refused(&said).or(said.lines().next()).unwrap_or(en("The switch did not start.")).to_owned())
        }
    }
}

fn sudo_with(args: &[&str], input: Vec<u8>) -> bool {
    let child = tool::on_host("sudo").args(args).stdin(Stdio::piped()).stdout(Stdio::null()).spawn();
    child.is_ok_and(|mut child| {
        hand(&mut child, input);
        child.wait().is_ok_and(|status| status.success())
    })
}

fn sudo(args: &[&str]) -> bool {
    tool::on_host("sudo").args(args).status().is_ok_and(|status| status.success())
}

/// When the switch script last said how a switch ended, which it does as it gives up without changing anything.
pub fn undone_at() -> Option<std::time::SystemTime> {
    std::fs::metadata(tool::host().join(UNDONE.trim_start_matches('/'))).and_then(|file| file.modified()).ok()
}

/// How the last switch ended, if it was not kept, and the programs that stopped it, for the text's `{programs}`.
/// `switching`: the launcher offers the switch again.
pub fn undone(switching: bool) -> Option<(&'static str, String)> {
    // The kernel cuts a program's name after 15 bytes, which can be in the middle of a character.
    let told = std::fs::read(tool::host().join(UNDONE.trim_start_matches('/'))).ok()?;
    let told = String::from_utf8_lossy(&told);
    let mut lines = told.lines().map(str::trim);
    let how = lines.next()?;
    let programs: Vec<String> =
        lines.map(|name| name.chars().filter(|sign| !sign.is_control()).collect()).filter(|name: &String| !name.is_empty()).collect();
    let text = match how {
        "stuck" => Some(en("The previous driver didn’t come back. Restart your PC.")),
        "replaced" => Some(en("Your previous driver didn’t start, so NVIDIA’s is running.")),
        "restart" if !programs.is_empty() => Some(en("Close {programs} or restart, then switch the driver.")),
        "restart" => Some(en("Restart your PC, then switch the driver.")),
        "install" => Some(en("Wait until all packages are installed, then switch the driver.")),
        _ if !switching => None,
        "restore" => Some(en("PengVIn couldn’t save the current driver for recovery, so nothing changed.")),
        "firmware" => Some(en("PengVIn couldn’t use the graphics firmware, so nothing changed.")),
        "module" => Some(en("PengVIn couldn’t use the picked driver module, so nothing changed.")),
        "failed" => Some(en("The switch failed, so NVIDIA’s driver came back.")),
        _ => None,
    }?;
    // The launcher shows this in one line, so it only names two.
    let more = if programs.len() > 2 { ", …" } else { "" };
    Some((text, programs[..programs.len().min(2)].join(", ") + more))
}

const SWITCH_LINES: usize = 300;
const BUILD_LINES: usize = 60;

pub fn build_log(why: &str) -> String {
    if why != UNBUILT {
        return String::new();
    }
    let log = tool::host().join(TRUSTED.trim_start_matches('/')).join("build.log");
    let text = std::fs::read(log).map(|text| String::from_utf8_lossy(&text).into_owned()).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(BUILD_LINES)..].join("\n") + "\n"
}

pub struct Switched {
    pub at: u64,
    pub log: String,
}

struct Said {
    at: u64,
    boot: String,
    run: String,
    text: String,
}

fn journal(args: &[&str]) -> Vec<Said> {
    let output = tool::on_host("journalctl")
        .args(["--no-pager", "--quiet", "--output=json"])
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let Ok(output) = output else { return Vec::new() };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let entry: serde_json::Value = serde_json::from_str(line).ok()?;
            let field = |name: &str| entry[name].as_str().map(str::to_owned);
            Some(Said {
                at: field("__REALTIME_TIMESTAMP")?.parse().ok()?,
                boot: field("_BOOT_ID")?,
                run: field("INVOCATION_ID").or_else(|| field("_SYSTEMD_INVOCATION_ID")).unwrap_or_default(),
                text: field("MESSAGE")?.lines().next()?.chars().take(300).collect(),
            })
        })
        .collect()
}

/// Older versions only logged "asked to go back", not whether it worked.
fn settled(text: &str) -> bool {
    text.strip_prefix("pengvin driver: ").is_some_and(|text| {
        text.starts_with("kept")
            || text == "went back as asked"
            || text.starts_with("the driver was not kept on")
            || text.starts_with("asked to go back")
            || text == "the NVIDIA cards run nvidia"
    })
}

pub fn machine() -> String {
    let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    let mut text = format!("Linux: {}\n", kernel.trim());
    let cards = std::fs::read_dir(tool::host().join("proc/driver/nvidia/gpus")).into_iter().flatten().flatten();
    for card in cards {
        let about = std::fs::read_to_string(card.path().join("information")).unwrap_or_default();
        for line in about.lines() {
            if let Some((name, value)) = line.split_once(':')
                && matches!(name.trim(), "Model" | "Video BIOS" | "GPU Firmware")
            {
                text += &format!("{}: {}\n", name.trim(), value.trim());
            }
        }
    }
    text
}

pub fn failed_switch() -> Option<Switched> {
    if pending() {
        return None;
    }
    let mut said = journal(&["--since=-7d", "--unit", UNIT]);
    let last = said.last()?;
    let (boot, run) = (last.boot.clone(), last.run.clone());
    said.retain(|line| line.boot == boot && line.run == run);
    if said.iter().any(|line| settled(&line.text)) {
        return None;
    }
    let (from, to) = (said.first()?.at, said.last()?.at);
    let (since, until) = (format!("--since=@{}", from / 1_000_000), format!("--until=@{}", to / 1_000_000 + 60));
    let kernel = journal(&["--dmesg", &format!("--boot={boot}"), &since, &until]);
    said.retain(|line| !line.text.contains("/bin/sh"));
    said.extend(kernel.into_iter().filter_map(|mut line| {
        let text = line.text.to_lowercase();
        ["nouveau", "nvidia", "nvrm", "gsp"].iter().any(|name| text.contains(name)).then(|| {
            line.text.insert_str(0, "kernel: ");
            line
        })
    }));
    said.sort_by_key(|line| line.at);
    let mut log = machine() + "\n";
    for line in said.iter().take(SWITCH_LINES) {
        log += &format!("{:7.1} s  {}\n", line.at.saturating_sub(from) as f64 / 1e6, line.text);
    }
    Some(Switched { at: from / 1_000_000, log })
}

/// Whether a switch to Nouveau waits to be kept.
pub fn pending() -> bool {
    tool::on_host("systemctl").args(["is-active", "-q", UNIT]).status().is_ok_and(|status| status.success())
}

/// Switches the NVIDIA cards between NVIDIA's driver and Nouveau without a reboot: the desktop is stopped and
/// started again, so the person logs in again on the same screen.
pub fn switch(args: Args) -> std::process::ExitCode {
    use std::io::Write;
    let answer = match args.to {
        Choice::Keep => Some(KEEP),
        Choice::Nvidia => Some(BACK),
        Choice::Nouveau => None,
    };
    if let Some(answer) = answer.filter(|_| args.dry_run && pending()) {
        println!("touch {answer}");
        return std::process::ExitCode::SUCCESS;
    }
    let to = match (args.to, &args.module) {
        (Choice::Keep, _) => {
            if !pending() {
                eprintln!("No switch is waiting to be kept.");
                return std::process::ExitCode::from(2);
            }
            let asked = tool::on_host("sudo").args(["/bin/sh", "-c", &stay()]).status();
            match asked.ok().and_then(|status| status.code()) {
                Some(0) => return std::process::ExitCode::SUCCESS,
                Some(NOT_KEPT) => eprintln!("Your answer came too late, so the driver was not kept."),
                Some(UNHEARD) => eprintln!("The switch has not answered yet. Your answer is still waiting."),
                _ => eprintln!("The switch could not be kept: confirm it on the screen, or the PC restarts."),
            }
            return std::process::ExitCode::from(10);
        }
        (Choice::Nvidia, _) if pending() => {
            let asked = tool::on_host("sudo").args(["/bin/sh", "-c", &go_back()]).status();
            return match asked.ok().and_then(|status| status.code()) {
                Some(0) => {
                    println!("The cards go back to the driver they had. Log in again once the login screen shows.");
                    std::process::ExitCode::SUCCESS
                }
                Some(ALREADY_KEPT) => {
                    let pengvin = pengvin_core::paths::program();
                    eprintln!("The driver was already kept. Run `{pengvin} driver nvidia` again to go back.");
                    std::process::ExitCode::from(2)
                }
                Some(UNHEARD) => {
                    eprintln!("The switch has not answered yet. The request to go back is still waiting.");
                    std::process::ExitCode::from(10)
                }
                _ => {
                    eprintln!("The waiting switch could not be asked to go back.");
                    std::process::ExitCode::from(10)
                }
            };
        }
        (_, _) if pending() => {
            let pengvin = pengvin_core::paths::program();
            eprintln!("A switch is still waiting: keep it with `{pengvin} driver keep`, or undo it with `{pengvin} driver nvidia`.");
            return std::process::ExitCode::from(2);
        }
        (Choice::Nvidia, _) => Driver::Nvidia,
        (Choice::Nouveau, Some(_)) => Driver::File,
        (Choice::Nouveau, None) if args.patched => Driver::File,
        (Choice::Nouveau, None) => Driver::Nouveau,
    };
    let resolved = args.layers.asked(Vec::new()).and_then(|asked| asked.resolve());
    let firmware = resolved.as_ref().ok().map(|resolved| Firmware::of(&resolved.settings));
    let built = match resolved {
        _ if !args.patched || to != Driver::File => None,
        Ok(resolved) => Some(Built::of(&resolved.settings)),
        Err(failure) => {
            eprintln!("{failure}");
            return std::process::ExitCode::from(failure.code());
        }
    };
    if built.as_ref().is_some_and(|built| !built.current()) {
        eprintln!("PengVIn's Nouveau module is not set up for this kernel: run `{} setup nouveau` first.", pengvin_core::paths::program());
        return std::process::ExitCode::from(12);
    }
    let mut prepared = match prepare(to, args.module.as_deref(), built.as_ref(), firmware.as_ref()) {
        Ok(prepared) => prepared,
        Err(stop) => {
            eprintln!("{}", stop.why);
            return std::process::ExitCode::from(2);
        }
    };
    if prepared.slower {
        eprintln!("Nouveau will use slower graphics firmware for this switch.");
    }
    if !prepared.stock.is_empty() {
        eprintln!("PengVIn will get missing graphics firmware for this switch.");
    }
    if args.dry_run {
        prepared.supply(firmware.as_ref(), None).expect("a dry run downloads nothing");
        print!("{}", prepared.script);
        return std::process::ExitCode::SUCCESS;
    }
    if prepared.had.contains(&Driver::File) {
        eprintln!("If the switch fails, PengVIn restores Nouveau.");
    }
    let pengvin = pengvin_core::paths::program();
    let question = match (to, prepared.display_manager) {
        (Driver::Nvidia, true) => {
            "Programs using a graphics card close, and you are logged out, while the cards switch. Continue? [y/N] ".to_owned()
        }
        (Driver::Nvidia, false) => "Programs using the NVIDIA cards close, including a desktop started from a console, while the cards \
             switch. Close programs on another graphics card first, or nothing changes. Continue? [y/N] "
            .to_owned(),
        (_, true) => {
            "Programs using a graphics card close, and you are logged out, while the cards switch. Confirm the switch on \
             the screen, log in, and confirm it once more: without an answer the PC restarts with its old driver. \
             Continue? [y/N] "
                .to_owned()
        }
        (_, false) => format!(
            "Programs using the NVIDIA cards close, including a desktop started from a console, while the cards \
             switch. Close programs on another graphics card first, or nothing changes. Confirm the switch on the \
             screen, or run `{pengvin} driver keep`: without an answer the PC restarts with its old driver. Continue? [y/N] "
        ),
    };
    print!("{question}");
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    if std::io::stdin().read_line(&mut answer).is_err() || !answer.trim().eq_ignore_ascii_case("y") {
        return std::process::ExitCode::SUCCESS;
    }
    if let Err(why) = prepared.supply(firmware.as_ref(), Some(&Reporter::new(false))) {
        eprintln!("{why}");
        return std::process::ExitCode::from(20);
    }
    let switched = match &prepared.build {
        Some((_, sources)) => {
            println!("The first switch on a kernel builds the module, which takes a few minutes.");
            sudo_with(&prepared.command(), sources.clone())
        }
        None => sudo(&prepared.command()),
    };
    if switched {
        println!("Switching. `journalctl -u {UNIT}` shows how it went.");
        std::process::ExitCode::SUCCESS
    } else {
        eprintln!("The switch did not start.");
        std::process::ExitCode::from(10)
    }
}

fn module_of(gpu: &Gpu) -> Module {
    module(&gpu.sysfs, Path::new("/dev/dri"))
}
