//! What surrounds a run: the desktop, the screens, and programs that keep asking the graphics card about itself.
//! Nothing here quotes the system freely, as players share the log: names come from the lists below, a screen's
//! model from its maker, and everything else is a number.

mod health;
mod system;

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::io::{PipeReader, PipeWriter, Write as _};
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use pengvin_linux::drm::screens::{Adapter, HubPath, Picture, Route, Screen, connected, pictures, screens};
use rustix::fs::inotify::{self, CreateFlags, WatchFlags};

use super::desktop;

const DESKTOPS: [(&str, &str); 24] = [
    ("gnome", "GNOME"),
    ("kde", "KDE Plasma"),
    ("xfce", "Xfce"),
    ("x-cinnamon", "Cinnamon"),
    ("cinnamon", "Cinnamon"),
    ("mate", "MATE"),
    ("lxqt", "LXQt"),
    ("lxde", "LXDE"),
    ("cosmic", "COSMIC"),
    ("budgie", "Budgie"),
    ("pantheon", "Pantheon"),
    ("deepin", "Deepin"),
    ("unity", "Unity"),
    ("enlightenment", "Enlightenment"),
    ("hyprland", "Hyprland"),
    ("sway", "Sway"),
    ("niri", "niri"),
    ("river", "river"),
    ("labwc", "labwc"),
    ("wayfire", "Wayfire"),
    ("i3", "i3"),
    ("bspwm", "bspwm"),
    ("awesome", "awesome"),
    ("gamescope", "gamescope"),
];

/// Programs by the name the kernel has for them, which ends after 15 characters.
const COMPOSITORS: [(&str, &str); 28] = [
    ("gnome-shell", "GNOME Shell"),
    ("kwin_wayland", "KWin"),
    ("kwin_wayland_wr", "KWin"),
    ("kwin_x11", "KWin"),
    ("Hyprland", "Hyprland"),
    ("sway", "Sway"),
    ("niri", "niri"),
    ("cosmic-comp", "COSMIC"),
    ("gamescope", "gamescope"),
    ("gamescope-wl", "gamescope"),
    ("river", "river"),
    ("labwc", "labwc"),
    ("wayfire", "Wayfire"),
    ("weston", "Weston"),
    ("mutter", "Mutter"),
    ("gala", "Gala"),
    ("cinnamon", "Muffin"),
    ("budgie-wm", "Budgie"),
    ("enlightenment", "Enlightenment"),
    ("xfwm4", "Xfwm"),
    ("marco", "Marco"),
    ("picom", "picom"),
    ("compiz", "Compiz"),
    ("openbox", "Openbox"),
    ("i3", "i3"),
    ("bspwm", "bspwm"),
    ("awesome", "awesome"),
    ("deepin-kwin_x11", "KWin"),
];

/// Programs that read the card, its sensors or a screen's controls again and again while they are open.
const MONITORS: [(&str, &str); 32] = [
    ("nvidia-smi", "nvidia-smi"),
    ("nvidia-settings", "nvidia-settings"),
    ("nvtop", "nvtop"),
    ("nvitop", "nvitop"),
    ("gpustat", "gpustat"),
    ("btop", "btop"),
    ("amdgpu_top", "amdgpu_top"),
    ("radeontop", "radeontop"),
    ("intel_gpu_top", "intel_gpu_top"),
    ("missioncenter", "Mission Center"),
    ("missioncenter-m", "Mission Center"),
    ("resources", "Resources"),
    ("gnome-system-mo", "GNOME System Monitor"),
    ("plasma-systemmo", "Plasma System Monitor"),
    ("ksystemstats", "KDE's sensor service"),
    ("conky", "Conky"),
    ("glances", "Glances"),
    ("psensor", "Psensor"),
    ("coolercontrol", "CoolerControl"),
    ("coolercontrold", "CoolerControl"),
    ("OpenLinkHub", "OpenLinkHub"),
    ("lianli-daemon", "lianli-daemon"),
    ("lact", "LACT"),
    ("corectrl", "CoreCtrl"),
    ("gwe", "GreenWithEnvy"),
    ("radeon-profile", "radeon-profile"),
    ("liquidctl", "liquidctl"),
    ("openrgb", "OpenRGB"),
    ("ddcutil", "ddcutil"),
    ("dcgm-exporter", "dcgm-exporter"),
    ("telegraf", "Telegraf"),
    ("netdata", "Netdata"),
];

/// Programs that answer once and end, so only their starts show that something asks on a timer.
const ASKED: [&str; 7] = ["nvidia-smi", "nvidia-settings", "rocm-smi", "amd-smi", "ddcutil", "xrandr", "sensors"];

/// Programs that start such a tool for what they show, besides `MONITORS`.
const STARTERS: [(&str, &str); 24] = [
    ("waybar", "Waybar"),
    ("polybar", "Polybar"),
    ("eww", "Eww"),
    ("ags", "AGS"),
    ("quickshell", "Quickshell"),
    ("qs", "Quickshell"),
    ("i3status", "i3status"),
    ("i3status-rs", "i3status-rust"),
    ("i3blocks", "i3blocks"),
    ("tint2", "tint2"),
    ("xfce4-panel", "the Xfce panel"),
    ("mate-panel", "the MATE panel"),
    ("lxqt-panel", "the LXQt panel"),
    ("plasmashell", "KDE's panel or a widget"),
    ("gnome-shell", "GNOME Shell or an extension"),
    ("cinnamon", "Cinnamon or an applet"),
    ("steam", "Steam"),
    ("sunshine", "Sunshine"),
    ("fancontrol", "fancontrol"),
    ("cron", "cron"),
    ("crond", "cron"),
    ("containerd-shim", "a container"),
    ("conmon", "a container"),
    ("systemd", "a system or user service"),
];

/// What only passes the start on.
const BETWEEN: [&str; 12] = ["sh", "bash", "dash", "zsh", "fish", "env", "timeout", "watch", "sudo", "nice", "python", "python3"];

/// HDR and VRR often go on only for the title, so they are read while it is on the screen.
const PICTURES_AFTER: Duration = Duration::from_secs(60);

pub struct Surroundings {
    title: PathBuf,
    desktop: String,
    compositor: Option<&'static str>,
    plug: system::Plug,
    recorders: BTreeSet<&'static str>,
    power: String,
    memory: Option<health::Memory>,
    screens: Vec<Screen>,
    docks: String,
    monitors: BTreeSet<&'static str>,
    watch: Option<Watch>,
}

impl Surroundings {
    /// Reads everything once, before the title starts. While it runs, a start of a program in `ASKED` is noticed, and
    /// the screens' HDR and VRR are read once.
    pub fn note(title: &Path) -> Self {
        let Running { monitors, recorders, compositors } = running();
        let (desktop, compositor) = desktop(&compositors);
        Self {
            title: title.to_owned(),
            desktop,
            compositor,
            plug: system::Plug::now(),
            recorders,
            power: health::power(),
            screens: screens(),
            docks: docks(),
            monitors,
            watch: Watch::start(),
            memory: health::Memory::now(),
        }
    }

    /// The lines for the kernel log, once the title has ended.
    pub fn told(mut self) -> String {
        let memory = health::told_memory(self.memory, health::Memory::now());
        let now = running();
        self.monitors.extend(now.monitors);
        self.recorders.extend(now.recorders);
        let Heard { pictures, changes, asked } = self.watch.take().map_or_else(Heard::nothing, Watch::stop);
        let secrets = crate::identity::identity_secrets();
        let model = |name: &str| {
            crate::identity::without_identity(name, &secrets).replace(crate::identity::WITHHELD, "[withheld]")
        };
        // The title has ended, so what takes longer no longer keeps anybody waiting for it.
        let mut said = format!("{}\n{}\n", self.desktop, system::version(self.compositor));
        let id = crate::identity::pc_id().unwrap_or_else(|| "not known".to_owned());
        let _ = writeln!(said, "this PC's ID, the same in each of its logs: {id}");
        for line in shown(&self.screens, model) {
            let _ = writeln!(said, "{line}");
        }
        for line in shown_pictures(pictures.as_deref()) {
            let _ = writeln!(said, "{line}");
        }
        let _ = writeln!(said, "{changes}\n{}\n{}\n{}", self.docks, system::told_plug(self.plug, system::Plug::now()), self.power);
        let _ = writeln!(said, "{}\n{memory}\n{}", system::options(), system::drive(&self.title));
        let _ = writeln!(said, "{}", system::recorders(self.recorders));
        let open: Vec<&str> = self.monitors.into_iter().collect();
        let open = if open.is_empty() { "none known".to_owned() } else { open.join(", ") };
        let _ = writeln!(said, "monitoring programs open: {open}");
        for line in asked {
            let _ = writeln!(said, "{line}");
        }
        said.lines().map(|line| format!("pengvin: {line}\n")).collect()
    }
}

fn listed(list: &[(&str, &'static str)], name: &str) -> Option<&'static str> {
    // NixOS starts `name` through a wrapper that makes it `.name-wrapped`.
    let plain = name.strip_prefix('.').map(|name| name.rfind("-w").map_or(name, |at| &name[..at]));
    [Some(name), plain].into_iter().flatten().find_map(|name| list.iter().find(|(known, _)| *known == name).map(|(_, told)| *told))
}

struct Running {
    monitors: BTreeSet<&'static str>,
    recorders: BTreeSet<&'static str>,
    compositors: BTreeSet<&'static str>,
}

/// The listed programs that are open, by the kernel's short names. Command lines are never read.
fn running() -> Running {
    let user = rustix::process::geteuid().as_raw();
    let mut found = Running { monitors: BTreeSet::new(), recorders: BTreeSet::new(), compositors: BTreeSet::new() };
    for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        if !entry.file_name().as_encoded_bytes().first().is_some_and(u8::is_ascii_digit) {
            continue;
        }
        let Ok(name) = std::fs::read_to_string(entry.path().join("comm")) else { continue };
        let name = name.trim_end();
        found.monitors.extend(listed(&MONITORS, name));
        found.recorders.extend(listed(&system::RECORDERS, name));
        // Another user's session can be open too.
        if let Some(compositor) = listed(&COMPOSITORS, name)
            && entry.metadata().is_ok_and(|info| info.uid() == user)
        {
            found.compositors.insert(compositor);
        }
    }
    found
}

/// The line about the desktop, and the compositor it names.
fn desktop(compositors: &BTreeSet<&'static str>) -> (String, Option<&'static str>) {
    let var = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
    let wayland = var("WAYLAND_DISPLAY").is_some();
    let owner = desktop::compositor()
        .and_then(|pid| std::fs::read_to_string(format!("/proc/{pid}/comm")).ok())
        .and_then(|name| listed(&COMPOSITORS, name.trim_end()));
    let compositor = owner.or_else(|| compositors.first().copied().filter(|_| !wayland));
    let told = told_desktop(var("XDG_CURRENT_DESKTOP").as_deref(), var("XDG_SESSION_TYPE").as_deref(), wayland, var("DISPLAY").is_some(), compositor);
    (told, compositor)
}

fn told_desktop(named: Option<&str>, session: Option<&str>, wayland: bool, x11: bool, compositor: Option<&str>) -> String {
    let session = match session {
        Some("wayland") => "Wayland",
        Some("x11") => "X11",
        _ if wayland => "Wayland",
        _ if x11 => "X11",
        Some("tty") => "none, a text console",
        _ => "none",
    };
    let desktop = match named {
        Some(named) => named.split(':').find_map(|part| listed(&DESKTOPS, &part.to_ascii_lowercase())).unwrap_or("another one"),
        None => "not named",
    };
    format!("desktop: {desktop}; compositor: {}; session: {session}", compositor.unwrap_or("not known"))
}

fn shown(screens: &[Screen], model: impl Fn(&str) -> String) -> Vec<String> {
    if screens.is_empty() {
        return vec!["screens: none that Linux lists".into()];
    }
    screens.iter().map(|screen| {
        let mut said = format!("screen {}: ", screen.connector);
        match &screen.model {
            Some(about) => {
                let name = about.name.as_deref().map_or_else(|| "no name".to_owned(), &model);
                let _ = write!(said, "{name} (maker {}, model number {:04x})", about.maker, about.product);
            }
            None => said.push_str("model not known"),
        }
        match screen.mode {
            Some(mode) => {
                let rate = f64::from(mode.refresh_mhz) / 1000.0;
                let clock = f64::from(mode.clock_khz) / 1000.0;
                let _ = write!(said, "; {}x{} at {rate:.2} Hz, pixel clock {clock:.1} MHz", mode.width, mode.height);
            }
            None => said.push_str("; off, or its mode is not known"),
        }
        said.push_str(match screen.vrr_capable {
            Some(true) => "; VRR possible",
            Some(false) => "; no VRR",
            None => "; VRR not known",
        });
        let _ = write!(said, "; {}", connection(screen, screens));
        said.push_str(match screen.vendor {
            Some(0x1002) => "; on the AMD card",
            Some(0x10de) => "; on the NVIDIA card",
            Some(0x8086) => "; on the Intel card",
            _ => "",
        });
        said
    }).collect()
}

fn connection(screen: &Screen, all: &[Screen]) -> String {
    let kind = screen.connector.rsplit_once('-').map_or("", |(kind, _)| kind);
    let mut said = match kind {
        "DP" => "DisplayPort",
        "eDP" => "built-in panel (eDP)",
        "HDMI-A" | "HDMI-B" => "HDMI",
        kind => kind,
    }.to_owned();
    if screen.usb_c {
        said.push_str(" over USB-C");
    }
    match &screen.route {
        Route::Hub(path) => said.push_str(&hub(path, all)),
        Route::DisplayLink => said.push_str(", through a DisplayLink dock or adapter"),
        Route::Direct if kind == "DP" => said.push_str(", no DisplayPort hub or daisy chain"),
        Route::Unknown if kind == "DP" => said.push_str(", hub or daisy chain not known"),
        Route::Direct | Route::Unknown => {}
    }
    if kind == "DP" {
        said.push_str(match screen.adapter {
            Some(Adapter::None) => ", no adapter",
            Some(Adapter::Vga) => ", adapter to VGA",
            Some(Adapter::Dvi) => ", adapter to DVI",
            Some(Adapter::Hdmi) => ", adapter to HDMI",
            Some(Adapter::Wireless) => ", adapter to wireless",
            None => ", adapter not known",
        });
    }
    if kind.starts_with("HDMI") && let Some(model) = &screen.model {
        if let Some(mhz) = model.hdmi_mhz {
            let _ = write!(said, ", screen takes up to {mhz} MHz");
        }
        match model.hdmi_gbit {
            Some(gbit) => { let _ = write!(said, ", and {gbit} Gbit/s over HDMI 2.1's link"); }
            None => said.push_str(", screen names no HDMI 2.1 link"),
        }
    }
    if kind != "eDP" {
        said.push_str(", version and speed in use not shown by Linux");
    }
    said
}

fn hub(path: &HubPath, all: &[Screen]) -> String {
    let others = || all.iter().filter_map(|other| match &other.route {
        Route::Hub(route) if route != path => Some((other, route)),
        _ => None,
    });
    let mut said = match others().find(|(_, route)| path.chained_behind(route)) {
        Some((first, _)) => format!(", daisy-chained behind the screen on {}", first.connector),
        None if others().any(|(_, route)| route.chained_behind(path)) => ", first in a daisy chain".to_owned(),
        None => ", through a DisplayPort hub, dock or daisy chain".to_owned(),
    };
    let sharing = 1 + others().filter(|(_, route)| route.same_socket(path)).count();
    let _ = write!(said, " ({} hub{} on the way, {sharing} screen{} on this socket)",
        path.hubs(), if path.hubs() == 1 { "" } else { "s" }, if sharing == 1 { "" } else { "s" });
    said
}

fn shown_pictures(pictures: Option<&[Picture]>) -> Vec<String> {
    let Some(pictures) = pictures else {
        return vec!["HDR, VRR and color depth: not known, as they are only read a minute after the start".into()];
    };
    if pictures.is_empty() {
        return vec!["HDR, VRR and color depth: not shown by Linux".into()];
    }
    let switch = |on: Option<bool>| match on {
        Some(true) => "on",
        Some(false) => "off",
        None => "not known",
    };
    pictures.iter().map(|picture| format!(
        "picture on {} a minute after the start: {}; HDR {}; VRR {}; color depth {}{}",
        picture.connector,
        picture.mode.map_or_else(|| "mode not known".to_owned(), |mode| {
            format!("{}x{} at {:.2} Hz", mode.width, mode.height, f64::from(mode.refresh_mhz) / 1000.0)
        }),
        switch(picture.hdr), switch(picture.vrr),
        picture.bits.map_or_else(|| "not known".to_owned(), |bits| format!("{bits} bits")),
        picture.most_bits.map_or_else(String::new, |bits| format!(", at most {bits} bits on the cable")),
    )).collect()
}

fn docks() -> String {
    let names = |folder: &str| -> Option<Vec<String>> {
        Some(std::fs::read_dir(folder).ok()?.flatten().filter_map(|entry| entry.file_name().into_string().ok()).collect())
    };
    told_docks(names("/sys/bus/thunderbolt/devices").as_deref(), names("/sys/class/typec").as_deref())
}

fn told_docks(thunderbolt: Option<&[String]>, usb_c: Option<&[String]>) -> String {
    // The computer's own part is `0-0`; what is plugged in has its route there, as in `0-1`.
    let plugged = |name: &str| name.split_once('-').is_some_and(|(domain, route)| {
        domain.bytes().all(|b| b.is_ascii_digit()) && route.bytes().all(|b| b.is_ascii_hexdigit()) && route.bytes().any(|b| b != b'0')
    });
    let count = |names: Option<&[String]>, fits: &dyn Fn(&str) -> bool| {
        names.map_or_else(|| "not shown by Linux".to_owned(), |names| names.iter().filter(|name| fits(name)).count().to_string())
    };
    format!(
        "Thunderbolt or USB4 devices: {}; USB-C devices: {}; whether a dock powers a screen: not shown by Linux",
        count(thunderbolt, &plugged),
        count(usb_c, &|name| name.ends_with("-partner")),
    )
}

/// Openings of one program's file. Their number and the last few gaps are kept, so a long run takes no more memory.
#[derive(Default)]
struct Openings {
    count: u64,
    last: Option<Duration>,
    gaps: [f32; 32],
    kept: usize,
}

impl Openings {
    fn add(&mut self, at: Duration) {
        if let Some(last) = self.last {
            let gap = at.saturating_sub(last);
            // One start can open the file more than once.
            if gap < Duration::from_millis(100) {
                return;
            }
            self.gaps[self.kept % self.gaps.len()] = gap.as_secs_f32();
            self.kept += 1;
        }
        self.count += 1;
        self.last = Some(at);
    }

    /// The seconds between openings, when they come steadily.
    fn every(&self) -> Option<f32> {
        let mut gaps = self.gaps;
        let gaps = &mut gaps[..self.kept.min(self.gaps.len())];
        if gaps.len() < 4 {
            return None;
        }
        gaps.sort_by(f32::total_cmp);
        let usual = gaps[gaps.len() / 2];
        let steady = gaps.iter().filter(|&&gap| (gap - usual).abs() <= (usual * 0.25).max(0.3)).count();
        (steady * 4 >= gaps.len() * 3).then_some(usual)
    }
}

/// The program that started the newest process called `tool`, through any scripts between.
fn starter(tool: &str) -> Option<&'static str> {
    // The kernel's newest process ID is the last word here, and a tool just started is close to it.
    let newest: u32 = std::fs::read_to_string("/proc/loadavg").ok()?.split_whitespace().last()?.parse().ok()?;
    let found = (newest.saturating_sub(48).max(2)..=newest).rev().find(|&pid| process(pid).is_some_and(|(name, _)| name == tool))?;
    let mut parent = process(found)?.1;
    for _ in 0..8 {
        let (name, above) = process(parent)?;
        if !BETWEEN.contains(&name.as_str()) {
            return Some(listed(&STARTERS, &name).or_else(|| listed(&MONITORS, &name)).unwrap_or("a program not on PengVIn's list"));
        }
        parent = above;
    }
    None
}

/// A process's short name and its parent, from `<pid> (<name>) <state> <parent> ...`.
fn process(pid: u32) -> Option<(String, u32)> {
    told_process(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

fn told_process(stat: &str) -> Option<(String, u32)> {
    let (start, rest) = stat.rsplit_once(") ")?;
    let (_, name) = start.split_once(" (")?;
    Some((name.to_owned(), rest.split_whitespace().nth(1)?.parse().ok()?))
}

/// Screens that were plugged in or pulled while the title ran. Only the first ones are kept one by one.
struct Changes {
    there: Vec<(u32, String)>,
    kept: Vec<String>,
    more: u32,
    /// How often a card said that something about its screens changed, as a loose cable also makes it do.
    signals: u32,
}

impl Changes {
    fn new(there: Vec<(u32, String)>) -> Self {
        Self { there, kept: Vec::new(), more: 0, signals: 0 }
    }

    fn heard(&mut self, at: Duration, now: Vec<(u32, String)>) {
        self.signals += 1;
        let differ = |from: &[(u32, String)], to: &[(u32, String)]| from.iter().filter(|screen| !to.contains(screen)).map(|(_, name)| name.clone()).collect::<Vec<_>>();
        let gone = differ(&self.there, &now).into_iter().map(|name| (name, "gone"));
        let new = differ(&now, &self.there).into_iter().map(|name| (name, "there"));
        for (name, what) in gone.chain(new) {
            if self.kept.len() < 12 {
                self.kept.push(format!("{name} {what} after {} s", at.as_secs()));
            } else {
                self.more += 1;
            }
        }
        self.there = now;
    }

    fn told(&self) -> String {
        let mut said = match self.kept.as_slice() {
            [] => "screens plugged in or lost while the title ran: none noticed".to_owned(),
            kept => format!("screens plugged in or lost while the title ran: {}", kept.join(", ")),
        };
        if self.more > 0 {
            let _ = write!(said, ", and {} more", self.more);
        }
        let _ = write!(said, "; signals from the cards about screens: {}", self.signals);
        said
    }
}

/// The kernel's own messages about devices, which every program may hear.
fn device_messages() -> Option<OwnedFd> {
    // SAFETY: the call takes no pointers.
    let fd = unsafe { libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK, libc::NETLINK_KOBJECT_UEVENT) };
    if fd < 0 {
        return None;
    }
    // SAFETY: `fd` was just opened, and nothing else has it.
    let socket = unsafe { OwnedFd::from_raw_fd(fd) };
    // SAFETY: an address of zeros is a valid one.
    let mut address: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
    address.nl_family = libc::AF_NETLINK as _;
    address.nl_groups = 1;
    // SAFETY: `address` is a `sockaddr_nl` of the length given, and outlives the call.
    let bound = unsafe { libc::bind(fd, (&raw const address).cast(), size_of::<libc::sockaddr_nl>() as _) };
    (bound == 0).then_some(socket)
}

/// Whether one of the waiting messages is a card's about its screens. None is kept.
fn screens_changed(socket: &OwnedFd) -> bool {
    let mut message = [0u8; 8192];
    let mut changed = false;
    // A flood of messages must not hold the thread.
    for _ in 0..256 {
        // SAFETY: `message` holds as many bytes as the call is told.
        let read = unsafe { libc::recv(socket.as_raw_fd(), message.as_mut_ptr().cast(), message.len(), 0) };
        match usize::try_from(read) {
            Ok(read) if read > 0 => changed |= about_screens(&message[..read]),
            // Too many came at once, and some are lost: a look at the screens costs little.
            _ if std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOBUFS) => changed = true,
            _ => break,
        }
    }
    changed
}

fn about_screens(message: &[u8]) -> bool {
    let has = |wanted: &[u8]| message.split(|&byte| byte == 0).any(|field| field == wanted);
    has(b"SUBSYSTEM=drm") && has(b"HOTPLUG=1")
}

/// What `Watch` says at the end.
struct Heard {
    pictures: Option<Vec<Picture>>,
    changes: String,
    asked: Vec<String>,
}

impl Heard {
    fn nothing() -> Self {
        Self { pictures: None, changes: "screens plugged in or lost while the title ran: not known".into(), asked: vec!["repeated checks: not known".into()] }
    }
}

/// What the thread of `Watch` noticed.
struct Noticed {
    changes: Option<Changes>,
    openings: Vec<Openings>,
    starters: Vec<BTreeSet<&'static str>>,
    pictures: Option<Vec<Picture>>,
}

/// Lets the kernel tell when a program in `ASKED` is opened. Nothing is polled: the thread sleeps until then, and wakes
/// once more for the screens.
struct Watch {
    thread: Option<(JoinHandle<()>, Receiver<Noticed>)>,
    stop: PipeWriter,
    watched: Vec<&'static str>,
}

impl Watch {
    fn start() -> Option<Self> {
        Self::of(&std::env::var_os("PATH").unwrap_or_default(), PICTURES_AFTER, pictures)
    }

    fn of(folders: &OsStr, pictures_after: Duration, pictures: fn() -> Vec<Picture>) -> Option<Self> {
        let events = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK).ok();
        let mut watches = Vec::new();
        let mut watched = Vec::new();
        for (tool, name) in ASKED.iter().enumerate() {
            for folder in std::env::split_paths(folders).filter(|folder| folder.is_absolute()) {
                let (Some(events), Ok(program)) = (&events, folder.join(name).canonicalize()) else { continue };
                if let Ok(watch) = inotify::add_watch(events, &program, WatchFlags::OPEN)
                    && !watches.iter().any(|&(known, _)| known == watch)
                {
                    watches.push((watch, tool));
                    if watched.last() != Some(name) {
                        watched.push(*name);
                    }
                }
            }
        }
        let devices = device_messages();
        let (stopped, stop) = std::io::pipe().ok()?;
        let (tell, told) = mpsc::channel();
        let thread = std::thread::Builder::new().name("card checks".into()).spawn(move || {
            let _ = tell.send(notice(events.as_ref(), devices.as_ref(), &watches, &stopped, pictures_after, pictures));
        }).ok()?;
        Some(Self { thread: Some((thread, told)), stop, watched })
    }

    fn stop(mut self) -> Heard {
        let Some(noticed) = self.end() else { return Heard::nothing() };
        let changes = noticed.changes.map_or_else(|| Heard::nothing().changes, |changes| changes.told());
        if self.watched.is_empty() {
            let asked = vec!["repeated checks: not known, or none of the known programs is installed".into()];
            return Heard { pictures: noticed.pictures, changes, asked };
        }
        let mut said: Vec<String> = ASKED.iter().zip(&noticed.openings).zip(&noticed.starters).filter(|((_, openings), _)| openings.count > 0)
            .map(|((name, openings), starters)| {
                let times = if openings.count == 1 { "once".to_owned() } else { format!("{} times", openings.count) };
                let by = if starters.is_empty() {
                    "by an unknown program".to_owned()
                } else {
                    format!("by {}", starters.iter().copied().collect::<Vec<_>>().join(" and "))
                };
                match openings.every() {
                    Some(seconds) => format!("repeated checks: {name} was opened {times} while the title ran, ON A TIMER, about every {seconds:.1} s, {by}: may cause stutters"),
                    None => format!("repeated checks: {name} was opened {times} while the title ran, not on a timer, {by}"),
                }
            }).collect();
        if said.is_empty() {
            said.push(format!("repeated checks: none, of {}", self.watched.join(", ")));
        }
        Heard { pictures: noticed.pictures, changes, asked: said }
    }

    fn end(&mut self) -> Option<Noticed> {
        let (thread, told) = self.thread.take()?;
        // A byte rather than only closing the pipe: a child that is just starting can still hold a copy of this end.
        self.stop.write_all(&[0]).ok()?;
        // A driver that hangs can hold the thread in the kernel, and the launcher must not wait for that.
        let noticed = told.recv_timeout(Duration::from_secs(2)).ok()?;
        thread.join().ok()?;
        Some(noticed)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.end();
    }
}

fn notice(
    events: Option<&OwnedFd>,
    devices: Option<&OwnedFd>,
    watches: &[(i32, usize)],
    stopped: &PipeReader,
    pictures_after: Duration,
    pictures: fn() -> Vec<Picture>,
) -> Noticed {
    /// Enough to find the program behind a timer, without looking at every start of a long run.
    const LOOKS: u32 = 8;
    let started = Instant::now();
    let mut noticed = Noticed {
        openings: ASKED.iter().map(|_| Openings::default()).collect(),
        starters: vec![BTreeSet::new(); ASKED.len()],
        pictures: None,
        changes: devices.map(|_| Changes::new(connected())),
    };
    let mut looks = [0; ASKED.len()];
    let mut buffer = [MaybeUninit::uninit(); 4096];
    let waited = |fd: i32| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    let stops_within = |time: i32| {
        let mut fds = [waited(stopped.as_raw_fd())];
        // SAFETY: `fds` holds one entry, and the file outlives the call.
        unsafe { libc::poll(fds.as_mut_ptr(), 1, time) > 0 }
    };
    loop {
        let left = match noticed.pictures {
            Some(_) => -1,
            None => i32::try_from(pictures_after.saturating_sub(started.elapsed()).as_millis()).unwrap_or(i32::MAX),
        };
        // `poll` passes over an entry of -1.
        let of = |file: Option<&OwnedFd>| waited(file.map_or(-1, AsRawFd::as_raw_fd));
        let mut fds = [waited(stopped.as_raw_fd()), of(events), of(devices)];
        // SAFETY: `fds` holds three entries, and the files outlive the call.
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), 3, left) };
        if fds[0].revents != 0 || (ready < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted) {
            return noticed;
        }
        if noticed.pictures.is_none() && started.elapsed() >= pictures_after {
            noticed.pictures = Some(pictures());
        }
        if ready <= 0 {
            continue;
        }
        let now = started.elapsed();
        if let (Some(devices), Some(changes)) = (devices.filter(|_| fds[2].revents != 0), &mut noticed.changes)
            && screens_changed(devices)
        {
            changes.heard(now, connected());
        }
        let Some(events) = events.filter(|_| fds[1].revents != 0) else {
            // However many messages come, this wakes at most 20 times a second.
            if stops_within(50) {
                return noticed;
            }
            continue;
        };
        let mut opened = BTreeSet::new();
        let mut reader = inotify::Reader::new(events, &mut buffer);
        while let Ok(event) = reader.next() {
            if event.events().contains(inotify::ReadFlags::OPEN)
                && let Some(&(_, tool)) = watches.iter().find(|(watch, _)| *watch == event.wd())
            {
                noticed.openings[tool].add(now);
                opened.insert(tool);
            }
        }
        for tool in opened {
            if looks[tool] == LOOKS {
                continue;
            }
            looks[tool] += 1;
            // The process takes the tool's name just after it opens the file.
            for _ in 0..3 {
                if let Some(by) = starter(ASKED[tool]) {
                    noticed.starters[tool].insert(by);
                    break;
                }
                if stops_within(1) {
                    return noticed;
                }
            }
        }
        // However often something opens them, this wakes at most 20 times a second.
        if stops_within(50) {
            return noticed;
        }
    }
}
