//! The host's part of a VIrage track run, after VIrage's `virage/record.py`
//! (GPL-3.0): background load, the time limits,
//! `--title-settings` and the run's files.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use super::cli::Status;
use super::{EventKind, Evidence, LoadPhase, LoadSample, stats};
use crate::run::child::Stop;

/// VIrage's `record.py` defaults.
pub(crate) const MAX_BACKGROUND_CPU: f64 = 15.;
pub(crate) const MAX_BACKGROUND_GPU: f64 = 20.;
pub(crate) const IDLE_TIMEOUT: u32 = 30;
const SAMPLE_EVERY: Duration = Duration::from_secs(1);
const STALL: Duration = Duration::from_secs(12);
const PASS_TRANSITION: Duration = Duration::from_secs(90);

#[derive(Clone, Copy)]
pub(crate) struct Limits {
    pub cpu: f64,
    pub gpu: f64,
}

/// What the host gathers during a track's run.
#[derive(Default)]
pub(crate) struct Gathered {
    pub load: Vec<LoadSample>,
    pub title_settings_sha256: Option<String>,
    pub watch: Watch,
}

/// VIrage's time limits once the flight is under way: a pass ends within its time and 12 s,
/// the next starts within 90 s, and frames keep coming.
#[derive(Default)]
pub(crate) struct Watch {
    /// The running pass's deadline, or the next one's.
    deadline: Option<Instant>,
    flying: bool,
    /// When a present last reached the host. Without one ever, the host cannot tell a title that
    /// stopped presenting from presents that are not reported: the pass's deadline ends it.
    frame: Option<Instant>,
    /// The passes' flight times.
    pub seconds: Vec<u32>,
    pub stopped: Option<&'static str>,
}

impl Watch {
    pub(crate) fn heard(&mut self, kind: &EventKind, now: Instant) {
        use pengvin_core::virage::ScenarioKind;
        match kind {
            EventKind::Present { .. } => self.frame = Some(now),
            EventKind::Scenario { scenario } => match scenario.kind {
                ScenarioKind::Flight => {
                    self.flying = true;
                    self.frame = self.frame.map(|_| now);
                    let seconds = scenario.pass.checked_sub(1).and_then(|i| self.seconds.get(i as usize));
                    let flight = u64::from(seconds.copied().unwrap_or(0)) + 12;
                    self.deadline = Some(now + Duration::from_secs(flight));
                }
                ScenarioKind::Finish => {
                    self.flying = false;
                    self.deadline = Some(now + PASS_TRANSITION);
                }
                ScenarioKind::Session | ScenarioKind::Error => {
                    (self.flying, self.deadline) = (false, None);
                }
                _ => {}
            },
            _ => {}
        }
    }

    /// The `failure.code` of a limit that passed.
    pub(crate) fn check(&mut self, now: Instant) -> Option<&'static str> {
        let stalled = self.flying && self.frame.is_some_and(|at| now.duration_since(at) >= STALL);
        let late = self.deadline.is_some_and(|at| now >= at);
        if self.stopped.is_none() && (stalled || late) {
            self.stopped = Some(if stalled { "frames_stalled" } else { "scenario_timeout" });
        }
        self.stopped
    }
}

/// `failure.code` for a run the host ended or saw end; a flight's own error event says more.
pub(crate) fn host_failure(evidence: &Evidence, status: Status, stop: Option<Stop>) -> Option<&'static str> {
    use pengvin_core::virage::ScenarioKind;
    let mut said = false;
    let mut flew = false;
    let mut failed = false;
    for event in &evidence.events {
        if let EventKind::Scenario { scenario } = event.kind {
            said = true;
            flew |= scenario.kind == ScenarioKind::Flight;
            failed |= scenario.kind == ScenarioKind::Error;
        }
    }
    match status {
        Status::Completed => None,
        Status::Cancelled => Some("cancelled"),
        Status::HostBusy => Some("host_busy"),
        Status::PrecompileFailed => Some("tooling"),
        _ if failed => None,
        _ if stop == Some(Stop::StartupTimeout) => Some("startup_timeout"),
        Status::TitleFailed | Status::DeviceLost => Some("game_exited"),
        Status::TimedOut | Status::WarmupTimeout => Some(if flew { "scenario_timeout" } else { "startup_timeout" }),
        // The title ended the flight without a word: the direct start never installed.
        Status::FlightInterrupted | Status::NoGameplay if !said => Some("hook_not_loaded"),
        Status::NoPresentProgress | Status::IncompleteEvidence => Some("frame_data"),
        _ => Some("internal"),
    }
}

/// `/proc/<pid>/stat`: parent, start time, CPU ticks and name.
fn process_stat(text: &str) -> Option<(u32, u64, u64, &str)> {
    let (head, tail) = text.rsplit_once(')')?;
    let name = head.split_once('(')?.1;
    let fields: Vec<&str> = tail.split_whitespace().collect();
    let number = |i: usize| fields.get(i)?.parse::<u64>().ok();
    Some((number(1)? as u32, number(19)?, number(11)? + number(12)?, name))
}

/// The engine times of one DRM client, from its `fdinfo`.
fn engines(text: &str) -> Option<(String, Vec<(String, u64, u64)>)> {
    let value = |name: &str| text.lines().find_map(|l| l.strip_prefix(name).map(str::trim));
    let client = format!("{}/{}", value("drm-pdev:")?, value("drm-client-id:")?);
    let engines = text
        .lines()
        .filter_map(|line| {
            let (name, rest) = line.strip_prefix("drm-engine-")?.split_once(':')?;
            let ns = rest.trim().strip_suffix(" ns")?.parse().ok()?;
            let capacity = value(&format!("drm-engine-capacity-{name}:")).and_then(|c| c.parse().ok()).unwrap_or(1);
            Some((format!("{}/{name}", value("drm-pdev:")?), ns, capacity))
        })
        .collect();
    Some((client, engines))
}

/// Load from everything but this process and its children (the title among them).
#[derive(Default)]
pub(crate) struct Monitor {
    at: Option<Instant>,
    cpu: HashMap<(u32, u64), u64>,
    gpu: HashMap<(String, String), u64>,
}

impl Monitor {
    /// The load since the last call; `None` on the first.
    pub(crate) fn sample(&mut self, at_ns: u64, phase: LoadPhase, limits: Limits) -> std::io::Result<Option<LoadSample>> {
        let now = Instant::now();
        let mut processes = Vec::new();
        for entry in std::fs::read_dir("/proc")? {
            let entry = entry?;
            let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
            // A process may end while it is read.
            let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else { continue };
            if let Some((parent, start, ticks, name)) = process_stat(&stat) {
                processes.push((pid, parent, start, ticks, name.to_owned()));
            }
        }
        let mut ours = HashSet::from([std::process::id()]);
        loop {
            let before = ours.len();
            ours.extend(processes.iter().filter(|p| ours.contains(&p.1)).map(|p| p.0).collect::<Vec<_>>());
            if ours.len() == before {
                break;
            }
        }
        // SAFETY: a configuration query.
        let tick = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as f64;
        let elapsed = self.at.map(|at| now.duration_since(at).as_secs_f64().max(1e-3));
        let mut cpu = HashMap::new();
        let mut top_cpu = Vec::new();
        let mut engine_load = BTreeMap::<String, f64>::new();
        let mut top_gpu = Vec::new();
        let mut gpu = HashMap::new();
        let mut invalid = 0;
        for (pid, _, start, ticks, name) in processes {
            if ours.contains(&pid) {
                continue;
            }
            if let (Some(elapsed), Some(&before)) = (elapsed, self.cpu.get(&(pid, start))) {
                let percent = ticks.saturating_sub(before) as f64 / tick / elapsed * 100.;
                if percent > 0. {
                    top_cpu.push((name.clone(), percent));
                }
            }
            cpu.insert((pid, start), ticks);
            // Another user's descriptors are not readable without privileges.
            let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else { continue };
            let mut busiest = 0f64;
            for fd in fds.flatten() {
                if !std::fs::read_link(fd.path()).is_ok_and(|to| to.starts_with("/dev/dri")) {
                    continue;
                }
                let info = format!("/proc/{pid}/fdinfo/{}", fd.file_name().to_string_lossy());
                let Some((client, list)) = std::fs::read_to_string(info).ok().as_deref().and_then(engines) else {
                    continue;
                };
                for (engine, ns, capacity) in list {
                    let key = (client.clone(), engine);
                    // Descriptors of one client share its counters.
                    if gpu.contains_key(&key) {
                        continue;
                    }
                    if let (Some(elapsed), Some(&before)) = (elapsed, self.gpu.get(&key)) {
                        let percent = ns.saturating_sub(before) as f64 / (elapsed * 1e9) / capacity.max(1) as f64 * 100.;
                        if percent <= 100. {
                            *engine_load.entry(key.1.clone()).or_default() += percent;
                            busiest = busiest.max(percent);
                        } else {
                            invalid += 1;
                        }
                    }
                    gpu.insert(key, ns);
                }
            }
            if busiest > 0. {
                top_gpu.push((name, busiest));
            }
        }
        (self.at, self.cpu, self.gpu) = (Some(now), cpu, gpu);
        if elapsed.is_none() {
            return Ok(None);
        }
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
        let background_cpu_percent = top_cpu.iter().map(|p| p.1).sum::<f64>() / cores;
        let background_gpu = engine_load.values().copied().fold(0., f64::max);
        for top in [&mut top_cpu, &mut top_gpu] {
            top.sort_by(|a, b| b.1.total_cmp(&a.1));
            top.truncate(5);
        }
        Ok(Some(LoadSample {
            at_ns,
            phase,
            overloaded: background_cpu_percent > limits.cpu || background_gpu > limits.gpu,
            background_cpu_percent,
            background_gpu_busiest_engine_percent: background_gpu,
            invalid_gpu_counters: invalid,
            top_cpu,
            top_gpu,
        }))
    }
}

/// VIrage's wait before the launch: two quiet samples in a row within `timeout`.
pub(crate) fn wait_for_idle(
    monitor: &mut Monitor,
    gathered: &Mutex<Gathered>,
    limits: Limits,
    timeout: Duration,
    now_ns: impl Fn() -> u64,
) -> Result<(), String> {
    let mut deadline = None;
    let mut quiet = 0;
    while !crate::run::child::stopped() && deadline.is_none_or(|deadline| Instant::now() < deadline) {
        let sample = monitor
            .sample(now_ns(), LoadPhase::Preflight, limits)
            .map_err(|e| format!("reading the background load: {e}"))?;
        if let Some(sample) = sample {
            // The first sample's time does not count as waiting.
            deadline.get_or_insert_with(|| Instant::now() + timeout);
            quiet = if sample.overloaded { 0 } else { quiet + 1 };
            gathered.lock().unwrap_or_else(|e| e.into_inner()).load.push(sample);
            if quiet >= 2 {
                return Ok(());
            }
        }
        std::thread::sleep(SAMPLE_EVERY);
    }
    Err(format!(
        "background CPU/GPU load stayed above {}% / {}%",
        limits.cpu, limits.gpu
    ))
}

/// Samples the load until dropped.
pub(crate) struct Sampling {
    stop: std::sync::mpsc::Sender<()>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Sampling {
    pub(crate) fn start(
        mut monitor: Monitor,
        gathered: Arc<Mutex<Gathered>>,
        limits: Limits,
        origin_ns: u64,
        now_ns: fn() -> u64,
    ) -> Self {
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        let thread = std::thread::spawn(move || {
            while stopped.recv_timeout(SAMPLE_EVERY) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                let at_ns = now_ns().saturating_sub(origin_ns);
                let phase = if gathered.lock().unwrap_or_else(|e| e.into_inner()).watch.flying {
                    LoadPhase::Capture
                } else {
                    LoadPhase::Startup
                };
                match monitor.sample(at_ns, phase, limits) {
                    Ok(Some(sample)) => gathered.lock().unwrap_or_else(|e| e.into_inner()).load.push(sample),
                    Ok(None) => {}
                    Err(error) => tracing::warn!("background load: {error}"),
                }
            }
        });
        Self { stop, thread: Some(thread) }
    }
}

impl Drop for Sampling {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn files(root: &Path, under: &Path, found: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(under)? {
        let path = entry?.path();
        if path.is_dir() {
            files(root, &path, found)?;
        } else {
            found.push(path.strip_prefix(root).map_err(std::io::Error::other)?.to_owned());
        }
    }
    Ok(())
}

/// Python's `json.dumps` of a list of pairs of strings.
fn pairs(entries: &[(String, String)]) -> String {
    let quoted = |s: &str| serde_json::Value::from(s).to_string();
    let entries: Vec<String> = entries.iter().map(|(a, b)| format!("[{}, {}]", quoted(a), quoted(b))).collect();
    format!("[{}]", entries.join(", "))
}

/// `record.py`'s `title_settings_sha256` of what was copied.
pub(crate) fn title_settings_sha256(copied: &[(String, PathBuf)]) -> std::io::Result<String> {
    let mut digests = Vec::new();
    for (name, copy) in copied {
        let digest = if copy.is_dir() {
            let mut found = Vec::new();
            files(copy, copy, &mut found)?;
            found.sort();
            let entries = found
                .iter()
                .map(|file| Ok((file.to_string_lossy().into_owned(), hex(&std::fs::read(copy.join(file))?))))
                .collect::<std::io::Result<Vec<_>>>()?;
            hex(pairs(&entries).as_bytes())
        } else {
            hex(&std::fs::read(copy)?)
        };
        digests.push((name.clone(), digest));
    }
    Ok(hex(pairs(&digests).as_bytes()))
}

/// VIrage's run files, in `directory`. Times are nanoseconds on the run's clock.
pub(crate) fn write_files(directory: &Path, evidence: &Evidence) -> std::io::Result<()> {
    let Some(track) = &evidence.track else { return Ok(()) };
    std::fs::create_dir_all(directory.join("metrics"))?;
    let create = |name: &str| std::fs::File::create(directory.join(name)).map(std::io::BufWriter::new);
    let mut scenario = create("scenario.jsonl")?;
    let mut presents = create("presents.csv")?;
    writeln!(presents, "qpc_ticks,qpc_hz,swap_chain")?;
    let mut metrics = create("metrics/virage.jsonl")?;
    let mut cameras = BTreeMap::new();
    let mut calls = Vec::new();
    for event in &evidence.events {
        let at = event.at_ns.0;
        match &event.kind {
            EventKind::Present { timing, .. } => calls.extend(timing.host_present_call_ns),
            EventKind::Scenario { scenario: said } => {
                let (kind, name) = said.kind.virage();
                let name = match said.error {
                    Some(error) => error.name().to_owned(),
                    None if name.is_empty() => said.pass.to_string(),
                    None => name.to_owned(),
                };
                let [x, y, z] = said.position;
                write!(
                    scenario,
                    "{{\"event\":\"{kind}\",\"name\":\"{name}\",\"qpc_ticks\":{at},\"qpc_hz\":1000000000,\
                     \"position\":[{x:.4},{y:.4},{z:.4}],\"yaw_deg\":0.000,\"hour\":{}",
                    said.hour.unwrap_or(-1)
                )?;
                if let Some(weather) = said.weather_hash {
                    write!(scenario, ",\"weather_hash\":{weather}")?;
                }
                writeln!(scenario, "}}")?;
            }
            EventKind::CameraSample { camera } => {
                let file = match cameras.entry(camera.pass) {
                    std::collections::btree_map::Entry::Occupied(open) => open.into_mut(),
                    std::collections::btree_map::Entry::Vacant(new) => {
                        let mut file = create(&format!("p{}-flight-camera.csv", camera.pass))?;
                        writeln!(file, "seconds,x,y,z,route_error_m,route_yaw_deg,camera_yaw,camera_yaw_error")?;
                        new.insert(file)
                    }
                };
                let [x, y, z] = camera.position;
                writeln!(
                    file,
                    "{:.3},{x:.4},{y:.4},{z:.4},{:.2},{:.2},{:.2},{:.2}",
                    camera.seconds,
                    camera.route_error_m,
                    camera.route_yaw_deg,
                    camera.camera_yaw,
                    camera.camera_yaw_error
                )?;
            }
            EventKind::Process { cpu_percent, handles, threads, working_set_bytes, private_bytes } => {
                for (metric, value) in [
                    ("process.working_set_bytes", working_set_bytes.map(|v| v as f64)),
                    ("process.private_bytes", private_bytes.map(|v| v as f64)),
                    ("process.cpu_percent", Some(*cpu_percent)),
                    ("process.handles", Some(*handles as f64)),
                    ("process.threads", Some(*threads as f64)),
                ] {
                    if let Some(value) = value.filter(|v| v.is_finite()) {
                        writeln!(metrics, "{{\"metric\":\"{metric}\",\"value\":{value},\"qpc_ns\":{at}}}")?;
                    }
                }
            }
            _ => {}
        }
    }
    calls.sort_unstable();
    for at in &calls {
        writeln!(presents, "{at},1000000000,0")?;
    }
    // `frames.presents`: presents in each second.
    let mut second = calls.first().map_or(0, |first| first + 1_000_000_000);
    let mut count = 0u64;
    for &at in &calls {
        while at >= second {
            writeln!(metrics, "{{\"metric\":\"frames.presents\",\"value\":{count},\"qpc_ns\":{second}}}")?;
            (count, second) = (0, second + 1_000_000_000);
        }
        count += 1;
    }
    let mut frames = create("frames.csv")?;
    writeln!(frames, "elapsed_seconds,qpc_ticks,qpc_hz,swap_chain,frametime_ms,pass,phase")?;
    for row in stats::frame_rows(evidence, &calls) {
        let interval = row.interval_ns.map_or_else(String::new, |ns| (ns as f64 / 1e6).to_string());
        writeln!(
            frames,
            "{},{},1000000000,0,{interval},{},{}",
            row.elapsed_ns as f64 / 1e9,
            row.at_ns,
            row.pass,
            row.phase
        )?;
    }
    let mut load = create("load.jsonl")?;
    for sample in &track.load {
        let mut line = serde_json::to_value(sample).map_err(std::io::Error::other)?;
        line["top_cpu"] = serde_json::json!(sample.top_cpu);
        line["top_gpu"] = serde_json::json!(sample.top_gpu);
        writeln!(load, "{line}")?;
    }
    for mut file in [scenario, presents, metrics, frames, load].into_iter().chain(cameras.into_values()) {
        file.flush()?;
    }
    Ok(())
}
