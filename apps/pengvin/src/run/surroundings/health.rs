//! The power mode, and how short the RAM was while the title ran.

use std::collections::BTreeSet;

const PROFILES: [&str; 7] = ["low-power", "cool", "quiet", "balanced", "balanced-performance", "performance", "custom"];
const GOVERNORS: [&str; 6] = ["performance", "powersave", "schedutil", "ondemand", "conservative", "userspace"];
const PREFERENCES: [&str; 5] = ["default", "performance", "balance_performance", "balance_power", "power"];

/// The power mode in the kernel's own words.
pub fn power() -> String {
    let profile = std::fs::read_to_string("/sys/firmware/acpi/platform_profile").ok();
    let cores: Vec<_> = std::fs::read_dir("/sys/devices/system/cpu/cpufreq").into_iter().flatten().flatten().map(|entry| entry.path()).collect();
    let all = |file: &str| cores.iter().filter_map(|core| std::fs::read_to_string(core.join(file)).ok()).collect::<Vec<_>>();
    told_power(profile.as_deref(), &all("scaling_governor"), &all("energy_performance_preference"))
}

fn told_power(profile: Option<&str>, governors: &[String], preferences: &[String]) -> String {
    let known = |list: &[&'static str], word: &str| list.iter().copied().find(|known| *known == word.trim()).unwrap_or("another one");
    let each = |list: &[&'static str], words: &[String]| match words.iter().map(|word| known(list, word)).collect::<BTreeSet<_>>() {
        none if none.is_empty() => "not shown by Linux".to_owned(),
        said => said.into_iter().collect::<Vec<_>>().join(" and "),
    };
    format!(
        "power: profile {}; CPU governor {}; CPU preference {}",
        profile.map_or("not shown by Linux", |profile| known(&PROFILES, profile)),
        each(&GOVERNORS, governors),
        each(&PREFERENCES, preferences),
    )
}

/// Counters of the whole PC, read before the title and after it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Memory {
    total: u64,
    available: u64,
    swap: u64,
    swap_free: u64,
    /// Bytes read back from swap and written to it since the PC started.
    swapped: Option<[u64; 2]>,
    /// Microseconds since the PC started in which some, and in which all, working programs waited for RAM.
    waited: Option<[u64; 2]>,
}

impl Memory {
    pub fn now() -> Option<Self> {
        let read = |file: &str| std::fs::read_to_string(file).unwrap_or_default();
        Self::parse(&read("/proc/meminfo"), &read("/proc/vmstat"), &read("/proc/pressure/memory"), rustix::param::page_size() as u64)
    }

    fn parse(info: &str, counters: &str, pressure: &str, page: u64) -> Option<Self> {
        let number = |text: &str, name: &str| {
            text.lines().find_map(|line| line.strip_prefix(name)?.split_whitespace().next()?.parse::<u64>().ok())
        };
        let waited = |kind: &str| {
            let line = pressure.lines().find(|line| line.starts_with(kind))?;
            line.split_once("total=")?.1.trim().parse::<u64>().ok()
        };
        let pages = |name| Some(number(counters, name)?.saturating_mul(page));
        let bytes = |name| Some(number(info, name)?.saturating_mul(1024));
        Some(Self {
            total: bytes("MemTotal:")?,
            available: bytes("MemAvailable:")?,
            swap: bytes("SwapTotal:")?,
            swap_free: bytes("SwapFree:")?,
            swapped: pages("pswpin ").zip(pages("pswpout ")).map(<[u64; 2]>::from),
            waited: waited("some ").zip(waited("full ")).map(<[u64; 2]>::from),
        })
    }
}

/// `after` is read once the title has ended, so its free RAM has the title's back.
pub fn told_memory(before: Option<Memory>, after: Option<Memory>) -> String {
    let (Some(before), Some(after)) = (before, after) else { return "RAM: not known".into() };
    let gib = |bytes: u64| bytes as f64 / f64::from(1 << 30);
    let since = |before: Option<[u64; 2]>, after: Option<[u64; 2]>| {
        before.zip(after).map(|(before, after)| [0, 1].map(|at| after[at].saturating_sub(before[at])))
    };
    let used = |memory: Memory| gib(memory.swap.saturating_sub(memory.swap_free));
    let mut said = format!(
        "RAM: {:.1} of {:.1} GiB free before the title, {:.1} after it; swap in use {:.1} GiB before, {:.1} after",
        gib(before.available), gib(before.total), gib(after.available), used(before), used(after),
    );
    said += &match since(before.swapped, after.swapped) {
        Some([read, written]) => format!("; meanwhile {:.1} GiB read from swap, {:.1} GiB written to it", gib(read), gib(written)),
        None => "; swap traffic not shown by Linux".to_owned(),
    };
    said += &match since(before.waited, after.waited) {
        Some([some, full]) => format!("; programs waited for RAM for {:.1} s, all at once for {:.1} s", some as f64 / 1e6, full as f64 / 1e6),
        None => "; waits for RAM not shown by Linux".to_owned(),
    };
    said
}
