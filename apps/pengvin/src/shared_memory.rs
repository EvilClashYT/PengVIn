use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;
const LEAST_STREAM: u64 = 2 * GIB;
const LEAST_PINCHED: u64 = 3 * GIB / 2;
const CPU_CHUNKS_MOST: u64 = 2 * GIB;
const TIGHT_GTT: u64 = 12 * GIB;
const SLACK: u64 = 128 * MIB;
const REGROW: u64 = 32 * MIB;
const CALM_ROOM: u64 = 512 * MIB;
const CALM_FOR: Duration = Duration::from_secs(1);
// With only PSI to go by, wait a full avg10 window before trying one step per second.
const PROBE_AFTER: Duration = Duration::from_secs(10);
const NEED_FOR: Duration = Duration::from_secs(60);
const LOOK_EVERY: Duration = Duration::from_millis(100);
const LOOK_EVERY_SHORT: Duration = Duration::from_millis(25);
const LOOK_AT_LIMIT_EVERY: Duration = Duration::from_secs(1);
const OUT_OF_MEMORY_EXIT: i32 = 4;
const TELL_EVERY: Duration = Duration::from_secs(2);
/// The kernel's stall for memory, in hundredths of a percent of the last 10 s, from which it counts as short.
const STALL_SHORT: u32 = 100;

pengvin_core::switch!(RAM_GUARD = "dev.gpu.ram_guard", Nvk, Launch,
    "The title streams fewer models while the PC runs out of RAM.");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Machine {
    pub ram: u64,
    pub carve_out: u64,
    pub gtt: u64,
    pub integrated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Reading {
    pub available: u64,
    pub gtt_used: u64,
    /// Hundredths of a percent (`some avg10`), read only when the driver does not count its RAM side.
    pub stall: Option<u32>,
}

impl Reading {
    fn tighter_by(self, bytes: u64) -> Self {
        Self {
            available: self.available.saturating_sub(bytes),
            gtt_used: self.gtt_used.saturating_add(bytes),
            stall: self.stall,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stream {
    pub backed: u64,
    pub title_budget: u64,
    pub needed: u64,
}

impl Machine {
    pub(crate) fn tight_gtt(self) -> bool {
        self.integrated || tight_gtt(self.gtt)
    }

    pub(crate) fn stop_floor(self) -> u64 {
        (self.ram / 40).max(384 * MIB)
    }

    pub(crate) fn shrink_floor(self) -> u64 {
        self.stop_floor() + (self.ram / 16).max(768 * MIB)
    }

    fn gtt_margin(self) -> u64 {
        (self.gtt / 16).max(GIB).min(self.gtt / 4)
    }

    pub(crate) fn stream_budget(self, title: u64) -> u64 {
        if !self.integrated {
            return title;
        }
        let card_side = (self.carve_out + self.gtt).saturating_sub(self.gtt_margin());
        let ram_side = self.carve_out + self.ram - self.ram / 4;
        (card_side.min(ram_side) / 4).clamp(LEAST_STREAM.min(title), title)
    }

    /// `MemAvailable` leaves out what the card's driver gives back when asked. Without that driver's counts, RAM is
    /// short only once the kernel stalls for it, or at the stop floor.
    fn low_without_stalls(self, now: Reading) -> bool {
        self.gtt == 0 && now.available >= self.stop_floor() && now.stall.is_some_and(|stall| stall < STALL_SHORT)
    }

    fn ram_deficit(self, now: Reading) -> u64 {
        if self.low_without_stalls(now) { 0 } else { self.shrink_floor().saturating_sub(now.available) }
    }

    fn deficit(self, now: Reading) -> u64 {
        let ram = self.ram_deficit(now);
        let gtt = self.gtt_margin().saturating_sub(self.gtt.saturating_sub(now.gtt_used));
        ram.max(gtt)
    }

    fn pinched(self, now: Reading, before: bool) -> bool {
        let part = if before { 2 } else { 4 };
        let ram = now.available < self.stop_floor() + (self.shrink_floor() - self.stop_floor()) / part;
        (ram && !self.low_without_stalls(now))
            || self.gtt.saturating_sub(now.gtt_used) < self.gtt_margin() / part
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    Hold(Option<u64>),
    Stop,
}

#[derive(Debug)]
pub(crate) struct Guard {
    machine: Machine,
    target: Option<u64>,
    low_before: bool,
    pinched: bool,
    calm_since: Option<Instant>,
    probe_at: Option<Instant>,
    need: Option<(u64, Instant)>,
}

impl Guard {
    pub(crate) fn new(machine: Machine) -> Self {
        Self { machine, target: None, low_before: false, pinched: false, calm_since: None, probe_at: None, need: None }
    }

    pub(crate) fn step(&mut self, now: Reading, stream: Option<Stream>, at: Instant) -> Step {
        let low = self.machine.integrated && now.available < self.machine.stop_floor();
        if low && self.low_before {
            return Step::Stop;
        }
        self.low_before = low;
        let Some(stream) = stream else {
            self.probe_at = None;
            return Step::Hold(None);
        };
        if stream.needed != 0 {
            self.need = Some((stream.needed, at));
        }
        self.need = self.need.filter(|&(_, asked)| at.duration_since(asked) < NEED_FOR);
        let needed = self.need.map_or(0, |(bytes, _)| bytes);
        let most = self.machine.stream_budget(stream.title_budget).max(needed);
        self.pinched = self.machine.pinched(now, self.pinched);
        let target = self.target.get_or_insert(most);
        // Leaving the pinched state must not give NVIDIA 512 MiB back in a single step.
        let floor = if self.pinched { LEAST_PINCHED } else { LEAST_STREAM };
        let least = if self.machine.gtt == 0 { floor.min(*target) } else { floor }.min(most).max(needed);
        let deficit = self.machine.deficit(now);
        let room = now.tighter_by(CALM_ROOM);
        if deficit > 0 {
            self.calm_since = None;
            self.probe_at = None;
            let kept = stream.backed.saturating_sub(deficit + SLACK) / 5 * 4;
            *target = (*target).min(kept).max(least);
        } else if room.available >= self.machine.shrink_floor() && self.machine.deficit(room) == 0 {
            self.probe_at = None;
            let since = *self.calm_since.get_or_insert(at);
            if at.duration_since(since) >= CALM_FOR {
                *target = target.saturating_add(REGROW).min(most);
            }
        } else if self.machine.low_without_stalls(room) {
            // Nouveau can reclaim more than MemAvailable shows. Try slowly while RAM still looks low.
            self.calm_since = None;
            let next = self.probe_at.get_or_insert_with(|| at + PROBE_AFTER);
            if at >= *next {
                *target = target.saturating_add(REGROW).min(most);
                *next = at + CALM_FOR;
            }
        } else {
            self.calm_since = None;
            self.probe_at = None;
        }
        *target = (*target).clamp(least, most);
        Step::Hold(Some(*target))
    }

    fn short(&self, now: Reading) -> bool {
        self.machine.deficit(now) > 0
    }
}

/// The RAM the title was given for a card that shares it.
pub(crate) static SHARING_MIB: AtomicU64 = AtomicU64::new(0);

/// Gives that RAM back where the card has a copy of the title's memory after all. Once the device is made.
pub(crate) fn settle_limit() {
    let given = SHARING_MIB.swap(0, Ordering::Relaxed);
    if given != 0 && !pengvin_gpu::um::shared() {
        match pengvin_linux::mem::lower_limit(given * MIB) {
            Ok(()) => tracing::info!(given, "shared memory: the card has its own copy, so the title gets less RAM (MiB)"),
            Err(why) => tracing::warn!(%why, given, "shared memory: the title keeps the RAM meant for a card that shares it (MiB)"),
        }
    }
}

struct Shared {
    machine: Machine,
    /// Where the driver counts the card's memory, which only AMD's does.
    card: Option<PathBuf>,
}

static SHARED: OnceLock<Shared> = OnceLock::new();
static RAM_SHORT: AtomicBool = AtomicBool::new(false);
static GTT_SHORT: AtomicBool = AtomicBool::new(false);

pub(crate) fn machine() -> Option<Machine> {
    SHARED.get().map(|shared| shared.machine)
}

pub(crate) fn ram_short() -> bool {
    RAM_SHORT.load(Ordering::Relaxed)
}

pub(crate) fn gtt_short() -> bool {
    GTT_SHORT.load(Ordering::Relaxed)
}

pub(crate) fn meminfo_mib(field: &str) -> u64 {
    std::fs::read_to_string("/proc/meminfo")
        .unwrap_or_default()
        .lines()
        .find_map(|line| line.strip_prefix(field)?.strip_prefix(':'))
        .and_then(|rest| rest.split_whitespace().next()?.parse::<u64>().ok())
        .unwrap_or(0)
        / 1024
}

fn shares_ram(gpus: &[pengvin_core::gpu::Gpu], wanted: Option<pengvin_gpu::settings::Card>) -> bool {
    let mut candidates = gpus
        .iter()
        .filter(|gpu| wanted.is_none_or(|card| gpu.vendor == card.vendor && gpu.device_id() == Some(card.device)))
        .peekable();
    candidates.peek().is_some()
        && candidates.all(|gpu| {
            gpu.sysfs.file_name().and_then(|slot| slot.to_str()).and_then(pengvin_linux::drm::amdgpu_shares_ram_at_pci) == Some(true)
        })
}

pub(crate) fn tight_gtt(bytes: u64) -> bool {
    (1..=TIGHT_GTT).contains(&bytes)
}

fn tight_gtt_amd(gpus: &[pengvin_core::gpu::Gpu], wanted: Option<pengvin_gpu::settings::Card>) -> bool {
    gpus.iter()
        .filter(|gpu| {
            gpu.vendor == pengvin_core::gpu::AMD
                && wanted.is_none_or(|card| gpu.vendor == card.vendor && gpu.device_id() == Some(card.device))
        })
        .any(|gpu| sysfs_bytes(&gpu.sysfs, "mem_info_gtt_total").is_some_and(tight_gtt))
}

pub(crate) fn cpu_chunks_mib(
    gpus: &[pengvin_core::gpu::Gpu],
    wanted: Option<pengvin_gpu::settings::Card>,
    radv: bool,
    nouveau: bool,
    anv: bool,
) -> u64 {
    if shares_ram(gpus, wanted)
        || (radv && tight_gtt_amd(gpus, wanted))
        || (nouveau && tight_gtt(pengvin_linux::mem::ttm_ram_limit()))
        // The title's heaps are pages of its own there, no buffers of the driver.
        || anv
    {
        CPU_CHUNKS_MOST / MIB
    } else {
        0
    }
}

pub(crate) fn step_room_mib(gpus: &[pengvin_core::gpu::Gpu], wanted: Option<pengvin_gpu::settings::Card>, available_mib: u64) -> u64 {
    if shares_ram(gpus, wanted) { meminfo_mib("MemTotal") } else { available_mib }
}

fn sysfs_bytes(dir: &Path, name: &str) -> Option<u64> {
    std::fs::read_to_string(dir.join(name)).ok()?.trim().parse().ok()
}

fn card_dir(adapter: &pengvin_gpu::vk::context::Adapter) -> Option<PathBuf> {
    pengvin_core::gpu::gpus()
        .into_iter()
        .filter(|gpu| gpu.vendor == adapter.vendor && gpu.device_id() == Some(adapter.device))
        .map(|gpu| gpu.sysfs)
        .find(|dir| dir.join("mem_info_gtt_total").exists())
}

/// `some avg10` of the kernel's memory pressure, in hundredths of a percent.
fn parse_stall(text: &str) -> Option<u32> {
    let some = text.lines().find(|line| line.starts_with("some "))?;
    let percent: f32 = some.split_whitespace().find_map(|field| field.strip_prefix("avg10="))?.parse().ok()?;
    ((0.0..=100.0).contains(&percent)).then_some((percent * 100.0).round() as u32)
}

fn stall() -> Option<u32> {
    parse_stall(&std::fs::read_to_string("/proc/pressure/memory").ok()?)
}

fn read_now(card: Option<&Path>) -> Option<Reading> {
    let available = meminfo_mib("MemAvailable") * MIB;
    let (gtt_used, stall) = match card {
        Some(card) => (sysfs_bytes(card, "mem_info_gtt_used")?, None),
        None => (0, stall()),
    };
    (available != 0).then_some(Reading { available, gtt_used, stall })
}

pub(crate) fn start(adapter: &pengvin_gpu::vk::context::Adapter) {
    let card = card_dir(adapter);
    if card.is_none() && (adapter.integrated || adapter.vendor != pengvin_core::gpu::NVIDIA || !RAM_GUARD.on()) {
        if adapter.integrated {
            tracing::warn!(
                vendor = %format_args!("{:#06x}", adapter.vendor),
                device = %format_args!("{:#06x}", adapter.device),
                "shared memory: the integrated GPU's memory counts are not readable; the title is not held to the machine's memory"
            );
        }
        return;
    }
    let count = |name| card.as_deref().and_then(|card| sysfs_bytes(card, name)).unwrap_or(0);
    let machine = Machine {
        ram: meminfo_mib("MemTotal") * MIB,
        carve_out: count("mem_info_vram_total"),
        gtt: count("mem_info_gtt_total"),
        integrated: adapter.integrated,
    };
    if machine.ram == 0 || (card.is_some() && machine.gtt == 0) || read_now(card.as_deref()).is_none() {
        tracing::warn!(?machine, "shared memory: the machine's memory counts are not readable; the title is not held to them");
        return;
    }
    if SHARED.set(Shared { machine, card }).is_err() {
        return;
    }
    if machine.integrated {
        tracing::info!(
            ram_mib = machine.ram / MIB,
            carve_out_mib = machine.carve_out / MIB,
            gtt_mib = machine.gtt / MIB,
            shrink_below_mib = machine.shrink_floor() / MIB,
            stop_below_mib = machine.stop_floor() / MIB,
            "shared memory: the GPU uses the machine's RAM; the title's streaming shrinks when free RAM or the GPU's share runs low, and the title ends before the RAM runs out"
        );
    } else if machine.gtt == 0 {
        tracing::info!(
            ram_mib = machine.ram / MIB,
            shrink_below_mib = machine.shrink_floor() / MIB,
            critical_below_mib = machine.stop_floor() / MIB,
            "shared memory: on NVIDIA the title's streaming shrinks when free RAM runs low and the kernel stalls for it"
        );
    } else {
        tracing::info!(
            ram_mib = machine.ram / MIB,
            vram_mib = machine.carve_out / MIB,
            gtt_mib = machine.gtt / MIB,
            gtt_margin_mib = machine.gtt_margin() / MIB,
            shrink_below_mib = machine.shrink_floor() / MIB,
            tight_gtt = machine.tight_gtt(),
            "shared memory: the title's streaming shrinks when free RAM or the kernel's RAM side for the card runs low"
        );
    }
    let spawned = std::thread::Builder::new().name("pengvin-memory-guard".into()).spawn(guard);
    if let Err(why) = spawned {
        tracing::warn!(%why, "shared memory: the memory guard's thread could not start");
    }
}

fn guard() {
    let Some(shared) = SHARED.get() else { return };
    let mut guard = Guard::new(shared.machine);
    let mut told: Option<(bool, u64, Instant)> = None;
    let mut limit: Option<(u64, Instant)> = None;
    let mut held = false;
    let mut save = crate::stream_pager::startup::SaveWait::default();
    loop {
        let Some(now) = read_now(shared.card.as_deref()) else {
            guard.probe_at = None;
            std::thread::sleep(LOOK_EVERY);
            continue;
        };
        let stream = crate::stream_pager::startup::stream(&mut save);
        let short = guard.short(now);
        let at = Instant::now();
        if limit.is_none_or(|(_, looked)| at.duration_since(looked) >= LOOK_AT_LIMIT_EVERY) {
            limit = Some((pengvin_linux::mem::available() as u64, at));
        }
        let near_limit = limit.is_some_and(|(room, _)| room < shared.machine.stop_floor());
        let gtt_short = shared.machine.gtt.saturating_sub(now.gtt_used) < shared.machine.gtt_margin();
        RAM_SHORT.store(near_limit || shared.machine.ram_deficit(now) > 0, Ordering::Relaxed);
        GTT_SHORT.store(gtt_short, Ordering::Relaxed);
        match guard.step(now, stream, at) {
            Step::Stop => stop(shared.machine, now, stream),
            Step::Hold(Some(target)) => {
                let limited = stream.is_some_and(|s| target < s.title_budget);
                if held || limited || short {
                    crate::stream_pager::startup::hold_stream(target);
                    held = limited;
                }
                let tell = told.is_none_or(|(was_short, was_target, when)| {
                    let changed = short != was_short || (shared.machine.gtt == 0 && target != was_target);
                    (changed && at.duration_since(when) >= TELL_EVERY) || target < was_target / 4 * 3
                });
                if tell && (short || told.is_some()) {
                    tracing::warn!(
                        short,
                        stream_budget_mib = target / MIB,
                        backed_mib = stream.map_or(0, |s| s.backed / MIB),
                        available_mib = now.available / MIB,
                        gtt_used_mib = now.gtt_used / MIB,
                        gtt_mib = shared.machine.gtt / MIB,
                        stall = now.stall.map_or(-1.0, |stall| stall as f32 / 100.0),
                        "shared memory: {}",
                        if short {
                            "RAM or the GPU's share is short; the title's streaming is held lower"
                        } else if limited && shared.machine.gtt == 0 {
                            "the title's streaming budget is still limited"
                        } else {
                            "room again; the title's streaming may grow back"
                        }
                    );
                    told = Some((short, target, at));
                }
            }
            Step::Hold(None) => {}
        }
        std::thread::sleep(if short { LOOK_EVERY_SHORT } else { LOOK_EVERY });
    }
}

fn stop(machine: Machine, now: Reading, stream: Option<Stream>) -> ! {
    let title_anon_mib = std::fs::read_to_string("/proc/self/status")
        .unwrap_or_default()
        .lines()
        .find_map(|line| line.strip_prefix("RssAnon:")?.split_whitespace().next()?.parse::<u64>().ok())
        .map_or(-1, |kib| (kib >> 10) as i64);
    tracing::error!(
        available_mib = now.available / MIB,
        stop_below_mib = machine.stop_floor() / MIB,
        ram_mib = machine.ram / MIB,
        carve_out_mib = machine.carve_out / MIB,
        gtt_used_mib = now.gtt_used / MIB,
        gtt_mib = machine.gtt / MIB,
        title_anon_mib,
        stream_backed_mib = stream.map_or(-1, |s| (s.backed / MIB) as i64),
        code = OUT_OF_MEMORY_EXIT,
        "shared memory: the machine is about to run out of RAM; the title ends now, before the system does"
    );
    if let Some(channel) = crate::CHANNEL.get() {
        channel.send(&crate::run::channel::Message::OutOfMemory {
            available_mib: now.available / MIB,
            ram_mib: (machine.ram + machine.carve_out) / MIB,
        });
    }
    pengvin_linux::sys::exit_now(OUT_OF_MEMORY_EXIT)
}
