//! Only send PCM to the grips of the selected controller. The native driver
//! owns its HID connection. With Steam Input, identify the physical pad separately.

use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};

use super::{Report, SteamClient};
use crate::input::audio::feel::{self, Feel, GAIN_DB, RATE};
use crate::input::{pad, steam_virtual};
use crate::thread::{self, Class};

static HD_STRENGTH: AtomicU32 = AtomicU32::new(0);
static SHUTDOWN: AtomicBool = AtomicBool::new(false);
// Zero means off, 1..=256 are Steam Input slots plus one. Native connections
// get distinct keys so a reconnect cannot inherit a previous acknowledgement.
const FIRST_NATIVE: u32 = u8::MAX as u32 + 2;
static WANTED: AtomicU32 = AtomicU32::new(0);
static PLAYING: AtomicU32 = AtomicU32::new(0);
static RUMBLE_STRENGTH: AtomicU32 = AtomicU32::new(0);
static MOTORS: AtomicU32 = AtomicU32::new(0);
static CAPTURING: AtomicU32 = AtomicU32::new(0);
static AUDIO: Mutex<VecDeque<[f32; 2]>> = Mutex::new(VecDeque::new());
static TITLE_MUTED: AtomicBool = AtomicBool::new(false);
static RESET_MIXER: AtomicBool = AtomicBool::new(false);
static OUTPUT: Mutex<Option<(File, Status)>> = Mutex::new(None);

/// The title's low and high motor levels, scaled by Rumble Strength.
pub fn set_motors((low, high): (u16, u16)) {
    MOTORS.store(u32::from(low) << 16 | u32::from(high), Ordering::Relaxed);
}

pub fn title_muted() -> bool {
    TITLE_MUTED.load(Ordering::Acquire)
}

/// Retire partial packets and the filter tail even if the player unmutes
/// before the output thread wakes up. Mod pulses have their own source.
pub fn set_title_muted(muted: bool) {
    if muted == title_muted() {
        return;
    }
    let mut audio = AUDIO.lock().unwrap_or_else(|e| e.into_inner());
    if muted {
        audio.clear();
        set_motors((0, 0));
        RESET_MIXER.store(true, Ordering::Release);
    }
    TITLE_MUTED.store(muted, Ordering::Release);
}

fn hd_strength() -> f32 {
    f32::from_bits(HD_STRENGTH.load(Ordering::Acquire))
}

pub fn enabled() -> bool {
    hd_strength() > 0.0 && !shutting_down()
}

pub(super) fn shutting_down() -> bool {
    SHUTDOWN.load(Ordering::Acquire)
}

pub fn set_strength(strength: f32) {
    HD_STRENGTH.store(strength.to_bits(), Ordering::Release);
    if strength == 0.0 && WANTED.swap(0, Ordering::AcqRel) != 0 {
        let mut audio = AUDIO.lock().unwrap_or_else(|e| e.into_inner());
        audio.clear();
        RESET_MIXER.store(true, Ordering::Release);
        tracing::info!("Steam Controller HD haptics disabled, using standard rumble");
    }
}

pub(in crate::input) fn route(slot: Option<u8>, strength: f32) -> bool {
    let want = select(slot.map_or(0, |n| u32::from(n) + 1), strength);
    if want != 0 {
        static START: Once = Once::new();
        START.call_once(|| {
            if let Err(error) = thread::spawn(Class::Audio, "pengvin-grips", 0, run) {
                tracing::warn!(%error, "Steam Controller haptics worker failed to start, falling back to standard rumble");
            }
        });
    }
    want != 0 && PLAYING.load(Ordering::Acquire) == want
}

fn select(key: u32, rumble: f32) -> u32 {
    let want = if enabled() { key } else { 0 };
    let previous = WANTED.load(Ordering::Acquire);
    if previous == 0 && want == 0 {
        return 0;
    }
    RUMBLE_STRENGTH.store(rumble.to_bits(), Ordering::Relaxed);
    if previous != want {
        WANTED.store(want, Ordering::Release);
        if previous != 0 && want == 0 {
            tracing::info!("Steam Controller no longer selected, falling back to standard rumble");
        }
    }
    want
}

pub fn capturing() -> bool {
    let slot = CAPTURING.load(Ordering::Acquire);
    slot != 0 && slot == WANTED.load(Ordering::Acquire)
}

/// Both grips have acknowledged playback. Until then use ordinary rumble.
pub fn playing() -> bool {
    let slot = PLAYING.load(Ordering::Acquire);
    slot != 0 && slot == WANTED.load(Ordering::Acquire)
}

// The title mixes 256 frames per call at 48 kHz. Keep at most four calls
// (21 ms), dropping old samples on stalls. Never wait for HID on the mixer.
const LIMIT: usize = 1024;
pub fn submit(left: &[f32], right: &[f32]) {
    if let Ok(mut audio) = AUDIO.try_lock()
        && capturing()
        && !title_muted()
    {
        for (&l, &r) in left.iter().zip(right) {
            if audio.len() == LIMIT {
                audio.pop_front();
            }
            audio.push_back([l, r]);
        }
    }
}

/// Whether the IDs Steam reports for a slot can belong to a controller with grip haptics.
pub fn matches_ids(ids: (u16, u16)) -> bool {
    matches!(ids, (0x28de, 0x1302..=0x1305))
}

// Steam describes the real controller behind each 28de:11ff virtual pad.
// Its PID can be 1302 even through a receiver. It does not identify which
// Puck interface to write, so also require exactly one reporting interface.
fn matches_slot(info: &str, wanted: u32) -> bool {
    let mut slots = steam_virtual::slots(info).filter(|(_, ids)| ids.is_none_or(matches_ids));
    matches!(slots.next(), Some((slot, Some(_))) if slot.checked_add(1) == Some(wanted))
        && slots.next().is_none()
}

fn paired(wanted: u32) -> bool {
    if let Some(info) = steam_virtual::read() {
        return matches_slot(&info, wanted);
    }
    let Some(home) = std::env::home_dir() else {
        return false;
    };
    [
        ".steam/root",
        ".steam/steam",
        ".local/share/Steam",
        ".var/app/com.valvesoftware.Steam/.local/share/Steam",
        "snap/steam/common/.local/share/Steam",
    ]
    .iter()
    .find_map(|root| fs::read_to_string(home.join(root).join("config/virtualgamepadinfo.txt")).ok())
    .is_some_and(|info| matches_slot(&info, wanted))
}

struct Interface {
    client: SteamClient,
    file: File,
    last: Option<Instant>,
    status: Status,
}

// The native input poll receives acknowledgements for the output thread.
// Low bits are accepted grips, high bits are refusals. Keep refusals until the next enable.
#[derive(Clone, Default)]
struct Status(Arc<AtomicU8>);

impl Status {
    fn update(&self, data: &[u8]) {
        if let [0x44, side @ 0..=1, flags, ..] = *data {
            let accepted = u8::from(flags & 0x20 != 0);
            let rejected = u8::from(flags & 0x50 != 0);
            self.0
                .fetch_or((accepted | rejected << 2) << side, Ordering::Release);
        }
    }
}

/// Owned by one native HID connection. Its input reader forwards status reports,
/// and its existing output thread sends both rumble and PCM.
pub(super) struct Native {
    pub client: SteamClient,
    pub rumble: AtomicU32,
    key: u32,
    status: Status,
}

impl Native {
    pub fn new(client: &SteamClient) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(FIRST_NATIVE);
        Self {
            client: client.clone(),
            rumble: AtomicU32::new(0),
            key: NEXT.fetch_add(1, Ordering::Relaxed),
            status: Status::default(),
        }
    }

    pub fn receive(&self, data: &[u8]) {
        self.status.update(data);
    }

    pub fn playing(&self) -> bool {
        PLAYING.load(Ordering::Acquire) == self.key
    }

    pub fn route(&self, strength: f32, wake: impl FnOnce()) -> bool {
        let previous = WANTED.load(Ordering::Acquire);
        let want = select(self.key, strength);
        if want != 0 && want != previous {
            wake();
        }
        want != 0 && PLAYING.load(Ordering::Acquire) == want
    }
}

#[derive(Default)]
pub(super) struct Playback {
    stream: Option<Stream>,
    next: Option<Instant>,
    log: FeedbackLog,
}

impl Playback {
    /// Motor changes can wake the driver between packets. Keep the PCM clock independent.
    pub fn tick(
        &mut self,
        pad: &Native,
        file: &File,
        now: Instant,
        stop_rumble: impl FnOnce() -> io::Result<()>,
    ) -> Option<Instant> {
        if !enabled() || WANTED.load(Ordering::Acquire) != pad.key {
            self.stream = None;
            self.next = None;
            return None;
        }
        if self.next.is_some_and(|next| next > now) {
            return self.next;
        }
        if self.stream.is_none() {
            self.stream = Stream::claim(&pad.client, pad.key);
        }
        let Some(stream) = self.stream.as_mut() else {
            return Some(now + Duration::from_millis(2));
        };
        // After the handoff the ordinary motor requests still carry mod pulses.
        // Mix those on the grips too, so no regular rumble packet replaces PCM.
        let levels = pad.rumble.load(Ordering::Relaxed);
        let extra = [levels as u16, (levels >> 16) as u16];
        let wait = match stream.tick(file, &pad.status, pad.key, extra, stop_rumble) {
            Ok(wait) => {
                if pad.playing() && self.log.changed(pad.key, Feedback::Streaming) {
                    tracing::info!(
                        rate_hz = RATE as usize / stream.format.stride(),
                        "Native Steam Controller HD haptics active"
                    );
                }
                wait
            }
            Err(error) => {
                self.stream = None;
                if self.log.changed(pad.key, Feedback::Failed(error.kind())) {
                    tracing::warn!(%error, "Native Steam Controller HD haptics failed, using standard rumble");
                }
                Duration::from_millis(500)
            }
        };
        self.next = Some(Instant::now() + wait);
        self.next
    }
}

impl Interface {
    fn poll(&mut self, now: Instant) -> io::Result<()> {
        let mut bytes = [0; 64];
        for _ in 0..64 {
            let n = match self.file.read(&mut bytes) {
                Ok(0) => return Err(io::ErrorKind::NotConnected.into()),
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            let data = &bytes[..n];
            if matches!(data, [0x79 | 0x46, 1]) {
                self.last = None;
            } else if Report::parse(data).is_some() {
                self.last = Some(now);
            } else {
                self.status.update(data);
            }
        }
        Ok(())
    }
}

fn scan(inputs: &mut Vec<Interface>) -> io::Result<()> {
    let clients = pad::steam_grip_clients(Path::new("/dev"), Path::new("/sys"));
    inputs.retain(|i| clients.contains(&i.client));
    for client in clients {
        if !inputs.iter().any(|i| i.client == client) {
            let file = client.open_verified()?;
            inputs.push(Interface {
                client,
                file,
                last: None,
                status: Status::default(),
            });
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Format {
    Cable,
    Receiver,
}

impl Format {
    fn frames(self) -> usize {
        match self {
            Self::Cable => 15,
            Self::Receiver => 31,
        }
    }

    fn stride(self) -> usize {
        match self {
            Self::Cable => 6,     // 48 kHz to 8 kHz, s16le
            Self::Receiver => 12, // 48 kHz to 4 kHz, G.711 mu-law
        }
    }

    fn period(self) -> Duration {
        Duration::from_micros((self.frames() * self.stride() * 1000 / 48) as u64)
    }

    fn enable(self) -> [u8; 4] {
        [
            0x86,
            2,
            2,
            match self {
                Self::Cable => 0,
                Self::Receiver => 9,
            },
        ]
    }
}

fn mu_law(sample: i16, ceiling: u16) -> u8 {
    let magnitude = sample.unsigned_abs().min(32635) + 132;
    let exponent = magnitude.ilog2() - 7;
    let mantissa = (magnitude >> (exponent + 3)) & 15;
    let sign = if sample < 0 { 0x80 } else { 0 };
    let code = (exponent as u8) << 4 | mantissa as u8;
    // At a quantization boundary the Puck can round above the slider.
    // Use the adjacent quieter code only when that would happen.
    let decoded = ((mantissa * 8 + 132) << exponent) - 132;
    !(sign | (code - u8::from(decoded > ceiling)))
}

// Report 0x88 has two fixed 31-byte areas, even for 30-byte s16 payloads.
fn packet(
    feel: &mut Feel,
    format: Format,
    input: &[[f32; 2]],
    strength: f32,
    extra: [u16; 2],
) -> ([u8; 64], bool) {
    let mut packet = [0; 64];
    packet[0] = 0x88;
    packet[1] = match format {
        Format::Cable => 30,
        Format::Receiver => 31,
    };
    let mut audible = false;
    // A motor request alone stays on ordinary rumble until HD playback takes over.
    let motors = if playing() && strength > 0.0 {
        let levels = if title_muted() {
            0
        } else {
            MOTORS.load(Ordering::Relaxed)
        };
        let title = [(levels >> 16) as u16, levels as u16];
        std::array::from_fn(|i| f32::from(title[i].max(extra[i])) / f32::from(u16::MAX))
    } else {
        [0.0; 2]
    };
    let gain = 10f32.powf(GAIN_DB / 20.0);
    // Keep the output bounded even when the title clips. Rumble and mod pulses
    // have their own strength, so only take out the common scale before limiting.
    // Use the sliders, not the current motor requests. Changing the scale on
    // every pulse would also change the volume of samples still in the filter.
    let rumble = f32::from_bits(RUMBLE_STRENGTH.load(Ordering::Relaxed));
    let scale = strength.max(rumble).min(1.0);
    let divisor = scale.max(f32::MIN_POSITIVE);
    let motors = motors.map(|level| level / divisor);
    let hd = strength / divisor;
    let ceiling = (scale * 32768.0) as u16;
    let quiet = feel::quiet();
    for (i, chunk) in input.chunks_exact(format.stride()).enumerate() {
        // Run the filter, motor oscillators and limiter at 48 kHz before decimating.
        let mut mixed = [0.0; 2];
        for &sample in chunk {
            mixed = feel.next(sample.map(|v| v * gain), hd, motors, quiet);
        }
        for (offset, level) in [2, 33].into_iter().zip(mixed) {
            let s = (level * f32::from(ceiling)).round() as i16;
            audible |= s.unsigned_abs() > 4;
            match format {
                Format::Cable => {
                    let at = offset + i * 2;
                    packet[at..at + 2].copy_from_slice(&s.to_le_bytes());
                }
                Format::Receiver => packet[offset + i] = mu_law(s, ceiling),
            }
        }
    }
    (packet, audible)
}

// These are HID *output* reports. Feature command 0x86 has a different
// meaning. Target 2 selects the two internal actuators, never the trackpads.
const BOTH: u8 = 0b11;

pub(super) fn report(mut file: &File, bytes: &[u8]) -> io::Result<()> {
    if file.write(bytes)? != bytes.len() {
        return Err(io::ErrorKind::WriteZero.into());
    }
    Ok(())
}

// Exit can run on a different thread while the worker is preparing a packet.
// Serialize the final disable with enable, PCM writes and publication of PLAYING.
pub(crate) fn shutdown() {
    SHUTDOWN.store(true, Ordering::Release);
    WANTED.store(0, Ordering::Release);
    stop();
}

fn stop() {
    release(&mut OUTPUT.lock().unwrap_or_else(|e| e.into_inner()));
}

fn release(held: &mut Option<(File, Status)>) {
    PLAYING.store(0, Ordering::Release);
    set_motors((0, 0));
    if let Some((file, status)) = held.take() {
        // A refusal may have arrived after the last tick, including during
        // cancellation or shutdown. Leave another producer's grip alone.
        let rejected = status.0.load(Ordering::Acquire) >> 2;
        let target = match BOTH & !rejected {
            1 => 0,
            2 => 1,
            BOTH => 2,
            _ => return,
        };
        let _ = report(&file, &[0x86, 1, target, 0]);
    }
}

struct Stream {
    node: SteamClient,
    format: Format,
    feel: Feel,
    last_effect: Option<Instant>,
    started: Instant,
    deadline: Instant,
}

impl Drop for Stream {
    fn drop(&mut self) {
        stop();
        CAPTURING.store(0, Ordering::Release);
    }
}

impl Stream {
    fn claim(node: &SteamClient, wanted: u32) -> Option<Self> {
        // A previous output thread may still be releasing the grips. It must
        // finish before we clear the audio queue or publish another output.
        let mut audio = AUDIO.lock().unwrap_or_else(|e| e.into_inner());
        if WANTED.load(Ordering::Acquire) != wanted
            || CAPTURING
                .compare_exchange(0, wanted, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        {
            return None;
        }
        let format = if node.product == 0x1302 {
            Format::Cable
        } else {
            Format::Receiver
        };
        audio.clear();
        audio.reserve(LIMIT);
        Some(Self {
            node: node.clone(),
            format,
            feel: Feel::default(),
            last_effect: None,
            started: Instant::now(),
            deadline: Instant::now(),
        })
    }

    fn tick(
        &mut self,
        file: &File,
        status: &Status,
        wanted: u32,
        extra: [u16; 2],
        stop_rumble: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<Duration> {
        let count = self.format.frames() * self.format.stride();
        let mut samples = [[0.0; 2]; 31 * 12];
        let samples = &mut samples[..count];
        {
            let mut audio = AUDIO.lock().unwrap_or_else(|e| e.into_inner());
            if RESET_MIXER.swap(false, Ordering::AcqRel) {
                self.feel = Feel::default();
            }
            if audio.len() < count && self.last_effect.is_none() {
                return Ok(Duration::from_millis(2));
            }
            let n = count.min(audio.len());
            for (dst, src) in samples.iter_mut().zip(audio.drain(..n)) {
                *dst = src;
            }
        }
        let (packet, audible) = packet(&mut self.feel, self.format, samples, hd_strength(), extra);
        let mut held = OUTPUT.lock().unwrap_or_else(|e| e.into_inner());
        // A mute, handoff or exit can arrive while the filter is running.
        if shutting_down()
            || RESET_MIXER.load(Ordering::Acquire)
            || WANTED.load(Ordering::Acquire) != wanted
        {
            return Ok(Duration::ZERO);
        }
        let now = Instant::now();
        if audible {
            if self.last_effect.is_none() {
                let output = file.try_clone()?;
                crate::sys::ensure_exit_flush();
                status.0.store(0, Ordering::Release);
                report(file, &self.format.enable())?;
                *held = Some((output, status.clone()));
                self.started = now;
                self.deadline = now;
            }
            self.last_effect = Some(now);
        } else if self
            .last_effect
            .is_some_and(|last| last.elapsed() >= Duration::from_secs(2))
        {
            release(&mut held);
            self.last_effect = None;
        }
        if self.last_effect.is_some() {
            let response = status.0.load(Ordering::Acquire);
            let rejected = response >> 2;
            if rejected != 0
                || (response != BOTH && self.started.elapsed() > Duration::from_millis(100))
            {
                release(&mut held);
                return Err(if rejected != 0 {
                    io::Error::other("controller rejected grip playback")
                } else {
                    io::Error::new(io::ErrorKind::TimedOut, "grip acknowledgement timed out")
                });
            }
            // End a held native rumble only after both acknowledgements, and
            // before PCM so the legacy stop cannot replace the first mixed packet.
            if response == BOTH && PLAYING.load(Ordering::Acquire) != wanted {
                stop_rumble()?;
            }
            report(file, &packet)?;
            if response == BOTH {
                PLAYING.store(wanted, Ordering::Release);
            }
        }
        self.deadline = (self.deadline + self.format.period()).max(now);
        Ok(self.deadline.saturating_duration_since(Instant::now()))
    }
}

// Keep the last outcome across retries. Pairing alone is not recovery:
// both grips must acknowledge the stream before the same failure can recur.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Feedback {
    Paired,
    Streaming,
    Idle,
    Unavailable(&'static str),
    Failed(io::ErrorKind),
}

#[derive(Default)]
struct FeedbackLog(Option<(u32, Feedback)>);

impl FeedbackLog {
    fn changed(&mut self, wanted: u32, next: Feedback) -> bool {
        if let Some((slot, last)) = self.0
            && slot == wanted
            && (next == Feedback::Paired || next == last)
        {
            return false;
        }
        if next == Feedback::Idle && self.0 != Some((wanted, Feedback::Streaming)) {
            return false;
        }
        self.0 = Some((wanted, next));
        true
    }

    fn unavailable(&mut self, wanted: u32, reason: &'static str) {
        if self.changed(wanted, Feedback::Unavailable(reason)) {
            tracing::warn!(
                slot = wanted - 1,
                reason,
                "Steam Controller HD haptics unavailable, falling back to standard rumble"
            );
        }
    }
}

fn run() {
    let mut log = FeedbackLog::default();
    while !shutting_down() {
        let wanted = WANTED.load(Ordering::Acquire);
        if enabled() && (1..FIRST_NATIVE).contains(&wanted) {
            if let Err(error) = serve(wanted, &mut log)
                && log.changed(wanted, Feedback::Failed(error.kind()))
            {
                tracing::warn!(slot = wanted - 1, %error, "Steam Controller HD haptics failed, falling back to standard rumble");
            }
        } else {
            log = FeedbackLog::default();
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn serve(wanted: u32, log: &mut FeedbackLog) -> io::Result<()> {
    let mut inputs = Vec::<Interface>::new();
    let mut stream = None::<Stream>;
    let mut rescan = Instant::now();
    // Newly opened Puck slots need time to deliver their first input report.
    let initial_wait = rescan + Duration::from_millis(250);
    while enabled() && WANTED.load(Ordering::Acquire) == wanted {
        let now = Instant::now();
        if now >= rescan {
            if !paired(wanted) {
                // A receiver may be plugged in while a different pad is in use.
                if log.0.is_some_and(|(slot, _)| slot == wanted) {
                    log.unavailable(
                        wanted,
                        "Steam Input metadata no longer identifies a unique Steam Controller",
                    );
                }
                return Ok(());
            }
            scan(&mut inputs)?;
            rescan = now + Duration::from_secs(1);
        }
        for input in &mut inputs {
            input.poll(now)?;
        }
        let mut live = inputs.iter_mut().filter(|i| {
            i.last
                .is_some_and(|t| t.elapsed() < Duration::from_millis(250))
        });
        let input = match (live.next(), live.next()) {
            (Some(input), None) => input,
            (first, _) => {
                if stream.take().is_some() || now >= initial_wait {
                    let reason = if first.is_some() {
                        "multiple controllers are reporting"
                    } else if inputs.is_empty() {
                        "no compatible USB or receiver interface"
                    } else {
                        "no live controller reports"
                    };
                    log.unavailable(wanted, reason);
                }
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
        };
        if stream.as_ref().is_some_and(|s| s.node != input.client) {
            stream = None;
            log.unavailable(wanted, "controller interface changed");
        }
        if stream.is_none() {
            stream = Stream::claim(&input.client, wanted);
        }
        let Some(player) = stream.as_mut() else {
            std::thread::sleep(Duration::from_millis(2));
            continue;
        };
        if log.changed(wanted, Feedback::Paired) {
            tracing::info!(path = %input.client.node.display(), slot = wanted - 1, "Steam Controller grips paired with Steam Input");
        }
        let wait = player.tick(&input.file, &input.status, wanted, [0; 2], || Ok(()))?;
        if PLAYING.load(Ordering::Acquire) == wanted {
            if log.changed(wanted, Feedback::Streaming) {
                tracing::info!(slot = wanted - 1, path = %input.client.node.display(),
                    rate_hz = RATE as usize / player.format.stride(), "Steam Controller HD haptics active");
            }
        } else if player.last_effect.is_none() && log.changed(wanted, Feedback::Idle) {
            tracing::info!(
                slot = wanted - 1,
                "Steam Controller HD haptics idle, returning to standard rumble"
            );
        }
        std::thread::sleep(wait);
    }
    Ok(())
}
