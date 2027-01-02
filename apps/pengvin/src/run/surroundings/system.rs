//! The PC around the title: its plug, its desktop's version, the kernel's options and the title's drive.
//! As in the rest of the log, words come from fixed lists, and anything else is only said to be there.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Whether the PC has a battery, and whether it is plugged in where Linux shows that.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plug {
    battery: bool,
    plugged: Option<bool>,
}

impl Plug {
    pub fn now() -> Self {
        Self::of(Path::new("/sys/class/power_supply"))
    }

    fn of(supplies: &Path) -> Self {
        let mut found = Self { battery: false, plugged: None };
        for supply in std::fs::read_dir(supplies).into_iter().flatten().flatten().map(|entry| entry.path()) {
            let read = |file: &str| std::fs::read_to_string(supply.join(file)).unwrap_or_default();
            match read("type").trim() {
                // A mouse's or a controller's battery has the scope `Device`.
                "Battery" => found.battery |= read("scope").trim() != "Device",
                "Mains" => found.plugged = Some(found.plugged == Some(true) || read("online").trim() == "1"),
                _ => {}
            }
        }
        found
    }
}

pub fn told_plug(before: Plug, after: Plug) -> String {
    if !before.battery && !after.battery {
        return "battery: none".into();
    }
    let said = |plug: Plug| match plug.plugged {
        Some(true) => "plugged in",
        Some(false) => "on battery",
        None => "not known",
    };
    format!("battery: yes; {} before the title, {} after it", said(before), said(after))
}

/// Compositors that print their version and end, without opening anything.
const TELL_VERSION: [(&str, &str); 12] = [
    ("GNOME Shell", "gnome-shell"),
    ("Mutter", "mutter"),
    ("Sway", "sway"),
    ("niri", "niri"),
    ("Hyprland", "Hyprland"),
    ("labwc", "labwc"),
    ("Weston", "weston"),
    ("Wayfire", "wayfire"),
    ("Xfwm", "xfwm4"),
    ("Openbox", "openbox"),
    ("i3", "i3"),
    ("Muffin", "cinnamon"),
];

/// The version of the compositor that runs, which GNOME, KDE and Cinnamon share with the desktop.
pub fn version(compositor: Option<&str>) -> String {
    let found = compositor.and_then(|compositor| {
        if compositor == "KWin" {
            return ["wayland-sessions/plasma.desktop", "wayland-sessions/plasmawayland.desktop", "xsessions/plasmax11.desktop", "xsessions/plasma.desktop"]
                .iter()
                .filter_map(|file| std::fs::read_to_string(Path::new("/usr/share").join(file)).ok())
                .find_map(|file| number(file.lines().find_map(|line| line.strip_prefix("X-KDE-PluginInfo-Version="))?));
        }
        let (_, program) = TELL_VERSION.iter().find(|(name, _)| *name == compositor)?;
        number(&printed(program)?)
    });
    format!("version of the desktop's compositor: {}", found.as_deref().unwrap_or("not known"))
}

/// What a program prints for `--version`, unless it takes longer than a second.
fn printed(program: &str) -> Option<String> {
    let mut child = Command::new(program)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < Duration::from_secs(1) => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    String::from_utf8(child.wait_with_output().ok()?.stdout).ok()
}

/// The first version number, such as 49.2, without anything a build adds to it.
fn number(text: &str) -> Option<String> {
    text.split_whitespace().find_map(|word| {
        let word = word.trim_start_matches('v');
        let end = word.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(word.len());
        let number = word[..end].trim_end_matches('.');
        let mut parts = number.split('.');
        // Four parts would be an address, and no compositor's version has that many.
        (number.len() <= 16 && (2..=3).contains(&parts.clone().count()) && parts.all(|part| !part.is_empty()))
            .then(|| number.to_owned())
    })
}

/// Options whose value is a number or one of `WORDS`, and shown.
const OPTIONS: [&str; 46] = [
    "nvidia_drm.modeset", "nvidia_drm.fbdev", "nouveau.modeset", "nouveau.atomic", "nouveau.runpm", "nouveau.hdmi",
    "nouveau.config", "nouveau.noaccel", "amdgpu.dc", "amdgpu.dpm", "amdgpu.runpm", "amdgpu.aspm", "amdgpu.ppfeaturemask",
    "amdgpu.gpu_recovery", "amdgpu.sg_display", "amdgpu.dcdebugmask", "amdgpu.freesync_video", "amdgpu.lockup_timeout",
    "amdgpu.mes", "radeon.modeset", "i915.enable_psr", "i915.enable_guc", "i915.enable_fbc", "i915.enable_dc", "i915.force_probe",
    "xe.force_probe", "xe.enable_psr", "drm.edid_firmware", "drm_kms_helper.poll", "nomodeset", "pcie_aspm", "pcie_port_pm", "pci", "iommu",
    "amd_iommu", "intel_iommu", "amd_pstate", "intel_pstate", "mitigations", "split_lock_detect", "preempt", "threadirqs",
    "clocksource", "tsc", "transparent_hugepage", "zswap.enabled",
];

const WORDS: [&str; 33] = [
    "on", "off", "auto", "force", "pt", "soft", "active", "passive", "guided", "disable", "performance", "powersave", "powersupersave",
    "default", "none", "full", "voluntary", "lazy", "always", "madvise", "never", "reliable", "nowatchdog", "unstable", "hpet", "acpi_pm",
    "warn", "fatal", "y", "n", "realloc", "nommconf", "noaer",
];

/// What the graphics modules run with, also when it was set in a file instead of at the start.
const PARAMETERS: [(&str, &str); 8] = [
    ("nvidia_drm", "modeset"), ("nvidia_drm", "fbdev"), ("nouveau", "atomic"), ("nouveau", "runpm"), ("nouveau", "hdmi"),
    ("amdgpu", "dc"), ("amdgpu", "runpm"), ("amdgpu", "ppfeaturemask"),
];

pub fn options() -> String {
    let line = std::fs::read_to_string("/proc/cmdline").unwrap_or_default();
    let loaded: Vec<_> = PARAMETERS.iter().filter_map(|(module, name)| {
        let value = std::fs::read_to_string(format!("/sys/module/{module}/parameters/{name}")).ok()?;
        Some(format!("{module}.{name}={}", plain(value.trim())))
    }).collect();
    let listed = |found: Vec<String>, none: &str| if found.is_empty() { none.to_owned() } else { found.join(" ") };
    format!("kernel options for graphics and power: {}; loaded with: {}", listed(told_options(&line), "none known"), listed(loaded, "not shown by Linux"))
}

fn told_options(line: &str) -> Vec<String> {
    line.split_whitespace().filter_map(|option| {
        let (name, value) = option.split_once('=').map_or((option, None), |(name, value)| (name, Some(value)));
        let name = name.replace('-', "_");
        let known = OPTIONS.iter().find(|known| **known == name)?;
        Some(value.map_or_else(|| (*known).to_owned(), |value| format!("{known}={}", plain(value))))
    }).collect()
}

/// A value made of short numbers and `WORDS`, or only that there is one.
fn plain(value: &str) -> &str {
    let fits = |part: &str| {
        let digits = part.strip_prefix('-').unwrap_or(part);
        let hex = digits.strip_prefix("0x").is_some_and(|hex| !hex.is_empty() && hex.len() <= 8 && hex.bytes().all(|b| b.is_ascii_hexdigit()));
        let number = !digits.is_empty() && digits.len() <= 10 && digits.bytes().all(|b| b.is_ascii_digit());
        hex || number || WORDS.contains(&part.to_ascii_lowercase().as_str())
    };
    if value.split(',').all(fits) { value } else { "[set]" }
}

const FILE_SYSTEMS: [(&str, &str); 18] = [
    ("ext4", "ext4"), ("ext3", "ext3"), ("btrfs", "Btrfs"), ("xfs", "XFS"), ("f2fs", "F2FS"), ("zfs", "ZFS"), ("bcachefs", "bcachefs"),
    ("ntfs3", "NTFS"), ("ntfs", "NTFS"), ("fuseblk", "NTFS or another through FUSE"), ("exfat", "exFAT"), ("vfat", "FAT"), ("nfs", "a network folder"),
    ("nfs4", "a network folder"), ("cifs", "a network folder"), ("smb3", "a network folder"), ("overlay", "an overlay"), ("tmpfs", "RAM"),
];

/// The kind of drive and file system that hold the title, without a path or a name.
pub fn drive(title: &Path) -> String {
    let mounts = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    let found = title.canonicalize().ok().and_then(|title| mounted(&mounts, &title));
    let Some((kind, source)) = found else { return "the title's drive: not known".into() };
    let system = FILE_SYSTEMS.iter().find(|(name, _)| *name == kind).map_or_else(
        || if kind.starts_with("fuse.") { "one through FUSE" } else { "another one" },
        |(_, told)| *told,
    );
    let device = source.strip_prefix("/dev/").and_then(|_| {
        // `/dev/mapper/...` is a link to the device's own name.
        let device = Path::new(&source).canonicalize().ok()?;
        kind_of(Path::new("/sys/class/block"), device.file_name()?.to_str()?)
    });
    format!("the title's drive: {}; file system: {system}", device.as_deref().unwrap_or("not known"))
}

/// The file system and source of the mount that holds `path`.
fn mounted(mounts: &str, path: &Path) -> Option<(String, String)> {
    let mut best: Option<(usize, (String, String))> = None;
    for line in mounts.lines() {
        let Some((mount, about)) = line.split_once(" - ") else { continue };
        let (Some(folder), mut about) = (mount.split(' ').nth(4), about.split(' ')) else { continue };
        let folder = PathBuf::from(unescaped(folder));
        let depth = folder.components().count();
        // Of two mounts on one folder, the later one is on top.
        if path.starts_with(&folder) && best.as_ref().is_none_or(|(deepest, _)| depth >= *deepest)
            && let (Some(kind), Some(source)) = (about.next(), about.next())
        {
            best = Some((depth, (kind.to_owned(), unescaped(source))));
        }
    }
    best.map(|(_, found)| found)
}

/// The kernel writes spaces and the like as `\040`.
fn unescaped(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&first, after)) = rest.split_first() {
        let code = after.get(..3).filter(|_| first == b'\\').and_then(|code| u8::from_str_radix(std::str::from_utf8(code).ok()?, 8).ok());
        bytes.push(code.unwrap_or(first));
        rest = if code.is_some() { &after[3..] } else { after };
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn kind_of(blocks: &Path, name: &str) -> Option<String> {
    let mut device = blocks.join(name).canonicalize().ok()?;
    let mut mapped = false;
    // Encryption and volume managers stack devices on others.
    for _ in 0..4 {
        let Some(below) = std::fs::read_dir(device.join("slaves")).into_iter().flatten().flatten().next() else { break };
        device = below.path().canonicalize().ok()?;
        mapped = true;
    }
    if device.join("partition").exists() {
        device = device.parent()?.to_owned();
    }
    let name = device.file_name()?.to_str()?;
    let turns = std::fs::read_to_string(device.join("queue/rotational")).ok().map(|turns| turns.trim() == "1");
    let kind = match (name, turns) {
        (name, _) if name.starts_with("nvme") => "NVMe SSD",
        (name, _) if name.starts_with("mmcblk") => "SD card or eMMC",
        (_, Some(true)) => "hard disk",
        (_, Some(false)) => "SSD",
        (_, None) => return None,
    };
    let usb = device.components().any(|part| part.as_os_str().to_string_lossy().starts_with("usb"));
    Some(format!("{kind}{}{}", if usb { " over USB" } else { "" }, if mapped { ", through a mapped or encrypted volume" } else { "" }))
}

/// Recorders and streaming programs, by the kernel's short names.
pub const RECORDERS: [(&str, &str); 10] = [
    ("obs", "OBS Studio"),
    ("gpu-screen-reco", "GPU Screen Recorder"),
    ("sunshine", "Sunshine"),
    ("wf-recorder", "wf-recorder"),
    ("wl-screenrec", "wl-screenrec"),
    ("kooha", "Kooha"),
    ("simplescreenrec", "SimpleScreenRecorder"),
    ("replay-sorcery", "ReplaySorcery"),
    ("spectacle", "Spectacle"),
    ("steamlink", "Steam Link"),
];

/// Overlays that load into every program that asks for them, by the variable that does.
const OVERLAYS: [(&str, &str); 4] = [
    ("MANGOHUD", "MangoHud"), ("ENABLE_VKBASALT", "vkBasalt"), ("OBS_VKCAPTURE", "OBS's capture"), ("DISABLE_MANGOHUD", "MangoHud kept off"),
];

pub fn recorders(open: BTreeSet<&'static str>) -> String {
    let asked = OVERLAYS.iter().filter(|(name, _)| std::env::var_os(name).is_some_and(|value| !value.is_empty() && value != "0")).map(|(_, told)| *told);
    let list = |found: Vec<&str>| if found.is_empty() { "none known".to_owned() } else { found.join(", ") };
    format!("recorders open: {}; overlays asked for: {}", list(open.into_iter().collect()), list(asked.collect()))
}
