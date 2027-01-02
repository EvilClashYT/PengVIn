use std::io;
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::{Duration, Instant};

use pengvin_linux::input::audio::dualsense::{BLOCK, Link, PERIOD};
use pengvin_linux::input::audio::feel::{Feel, GAIN_DB, RATE};
use pengvin_linux::input::audio::{Backend, Player, usb_card};
use pengvin_linux::input::pad::Plugged;
use pengvin_linux::input::steam::grips;

use crate::sony_pad::{AudioMotors, SONY, Target};

mod mix;
mod ps5;
use mix::{Bus, Mixer};

/// The mixer's per-group output step (title offset) and its first 17 bytes
/// (`push rsi; push rdi; push rbx; sub rsp, 0xa0; mov rsi, [rcx+0x7b0]`, all
/// position independent).
const OUTPUT_STEP: usize = 0x4e5_9960;
const OUTPUT_PROLOGUE: [u8; 17] = [
    0x56, 0x57, 0x53, 0x48, 0x81, 0xec, 0xa0, 0x00, 0x00, 0x00, 0x48, 0x8b, 0xb1, 0xb0, 0x07, 0x00,
    0x00,
];
/// The mix group manager (a pointer, title offset) and the `PadHaptics`
/// group's index (u16, a field of the audio engine object at 0x14aa31d00).
const MANAGER: usize = 0xa92_4088;
const PAD_HAPTICS_ID: usize = 0xaa3_6944;
/// The same for the SFX group, whose output step is the boundary between two frames.
const SFX_ID: usize = 0xaa3_6932;
const GROUP_COUNT: usize = 0x14;
const GROUPS: usize = 0x18;
const GROUP_SIZE: usize = 0x820;
const GROUP_BUFFERS: usize = 0x670;
const GROUP_CHANNELS: usize = 0x7d0;

const FRAME: usize = 256;
/// The chunks that may wait for the worker.
const QUEUE: usize = 24;

pengvin_core::bounded!(
    /// HD haptics strength: 0.0 leaves ordinary rumble, 1.0 is the default, up to 1.5.
    pub struct HapticsStrength(f32) = 1.0,
    level if (0.0..=1.5).contains(&level),
    "a strength from 0.0 to 1.5",
    slider 0.0 ..= 1.5 by 0.05
);

pengvin_core::bounded!(
    /// How loud a DualSense's speaker plays over Bluetooth, in dB. A wired one keeps the title's level.
    pub struct SpeakerGain(f32) = -16.0,
    db if (-24.0..=4.0).contains(&db),
    "a gain from -24 to 4 dB",
    slider -24.0 ..= 4.0 by 1.0
);

pengvin_core::bounded!(
    /// The title's gain over Bluetooth, before [`HapticsStrength`]. A wired pad keeps its usual gain.
    pub struct HapticsGain(f32) = 20.0,
    db if (0.0..=20.0).contains(&db),
    "a gain from 0 to 20 dB",
    slider 0.0 ..= 20.0 by 1.0
);

static SPEAKER_GAIN_DB: AtomicU32 = AtomicU32::new((-16.0f32).to_bits());
static POLICE_RADIO: AtomicBool = AtomicBool::new(true);
static POLICE_SCANNER: AtomicBool = AtomicBool::new(true);

/// The gain and strength are applied to the same samples. Publish both with the switches so
/// a block can never combine the previous gain with a newly enabled strength.
#[derive(Clone, Copy, PartialEq)]
pub struct Actuators {
    pub enabled: bool,
    pub mix: bool,
    pub strength: HapticsStrength,
    pub gain: HapticsGain,
}

// Both sliders are nonnegative. Use the sign bits for the switches, keeping the full precision
// of file settings between ticks. A clear bit means the default, on.
const DISABLED: u64 = 1 << 63;
const UNMIXED: u64 = 1 << 31;
static ACTUATORS: AtomicU64 = AtomicU64::new((1.0f32.to_bits() as u64) << 32 | GAIN_DB.to_bits() as u64);

impl Actuators {
    fn unpack(bits: u64) -> Self {
        let strength = f32::from_bits((bits >> 32) as u32).abs();
        let gain = f32::from_bits(bits as u32).abs();
        Self {
            enabled: bits & DISABLED == 0,
            mix: bits & UNMIXED == 0,
            strength: HapticsStrength::new(strength).unwrap_or_default(),
            gain: HapticsGain::new(gain).unwrap_or_default(),
        }
    }

    fn level(self) -> f32 {
        if self.enabled { self.strength.get() } else { 0.0 }
    }

    /// The title's motor effects play on their own or together with its audio haptics.
    pub fn plays_title_motors(self) -> bool {
        self.level() == 0.0 || self.mix
    }
}

pub fn actuators() -> Actuators {
    Actuators::unpack(ACTUATORS.load(Ordering::Acquire))
}

pub fn set_actuators(next: Actuators) {
    let mut bits = u64::from(next.strength.get().abs().to_bits()) << 32 | u64::from(next.gain.get().abs().to_bits());
    if !next.enabled {
        bits |= DISABLED;
    }
    if !next.mix {
        bits |= UNMIXED;
    }
    let previous = Actuators::unpack(ACTUATORS.swap(bits, Ordering::AcqRel));
    grips::set_strength(next.level());
    if next.level() == 0.0 && previous.level() != 0.0 {
        invalidate(Bus::Actuator);
    }
}

static IMAGE: AtomicUsize = AtomicUsize::new(0);
static TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);

/// One group's samples of one frame, on their way to the pad's worker.
struct Chunk {
    tick: usize,
    generation: usize,
    bus: Bus,
    left: [f32; FRAME],
    right: [f32; FRAME],
}

/// One bounded delivery queue. The title never waits for the DSP or a hardware write.
static TX: OnceLock<SyncSender<Chunk>> = OnceLock::new();
static LOST: AtomicUsize = AtomicUsize::new(0);
/// Counts the title's frames while a DualSense plays, so that the groups of one frame stay together.
static FRAME_ID: AtomicUsize = AtomicUsize::new(0);
static SONY_LAYERS: AtomicBool = AtomicBool::new(false);
static GENERATION: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
/// The voices' epoch in which the pad last showed that it is ready for them. They go there while that epoch lasts. The
/// first value is one that never comes.
static ROUTE: AtomicUsize = AtomicUsize::new(usize::MAX);
static SPEAKER_ENABLED: AtomicBool = AtomicBool::new(true);
static SPEAKER_INSTALLED: AtomicBool = AtomicBool::new(false);
static AUDIO_MUTED: AtomicBool = AtomicBool::new(false);

fn invalidate(bus: Bus) {
    GENERATION[bus as usize].fetch_add(1, Ordering::AcqRel);
}

/// Changes with everything after which older samples must not play: [`invalidate`], a key that took over from the pad,
/// a handoff to another pad, and the player taking the pad in hand or letting go of it. They all only count up, so none
/// hides another, not even between two looks at them.
fn epoch(bus: Bus) -> usize {
    let (_, keyboard) = rico::keyboard_events::pad_ownership();
    GENERATION[bus as usize]
        .load(Ordering::Acquire)
        .wrapping_add(keyboard as usize)
        .wrapping_add(SONY.handoffs())
        .wrapping_add(SONY.holds())
}

/// Whether the title's voices go to the pad and not to the main output. A key, a handoff, a setting and the player
/// letting go of the pad change the answer at once, before the worker knows.
pub(crate) fn voices_on_pad() -> bool {
    // The route first: the epoch is then no older, and as its parts only count up, it matches only if none has moved.
    ROUTE.load(Ordering::Acquire) == epoch(Bus::Speaker)
}

fn enabled(bus: Bus) -> bool {
    match bus {
        Bus::Speaker => SONY.playing() && voices_on_pad(),
        // Keep muted samples out of the queue, even on a quick return to the previous level.
        Bus::Actuator => dualsense_felt(),
    }
}

/// Whether voices may leave the main output: only for a pad that the player holds. That the title goes by a pad is not
/// enough, as it can be another one, or only a menu that presses a button.
fn speaker_allowed() -> bool {
    controller_speaker() && !AUDIO_MUTED.load(Ordering::Acquire) && SONY.in_hand()
}

/// Whether the DualSense speaker is enabled for controller audio output.
pub fn controller_speaker() -> bool {
    SPEAKER_ENABLED.load(Ordering::Acquire)
}

/// Routes DualSense speaker voices to the controller (`on = true`) or back to the main mix (`on = false`).
pub fn set_controller_speaker(on: bool) {
    if SPEAKER_ENABLED.swap(on, Ordering::AcqRel) == on {
        return;
    }
    if !on {
        invalidate(Bus::Speaker);
    }
    tracing::info!(on, "haptics: controller speaker switched");
}

/// Mute keeps voices off the pad's speaker, too. What the player chose for that speaker stays as it is.
pub fn set_audio_muted(muted: bool) {
    AUDIO_MUTED.store(muted, Ordering::Release);
    if muted {
        invalidate(Bus::Speaker);
    }
}

pub fn speaker_gain_db() -> SpeakerGain {
    let raw = f32::from_bits(SPEAKER_GAIN_DB.load(Ordering::Acquire));
    SpeakerGain::new(raw).unwrap_or_default()
}

/// Sets the Bluetooth speaker's level live.
pub fn set_speaker_gain_db(gain: SpeakerGain) {
    SPEAKER_GAIN_DB.store(gain.get().to_bits(), Ordering::Release);
}

/// Whether dispatch calls go to the controller's speaker while voices do.
pub fn police_radio() -> bool {
    POLICE_RADIO.load(Ordering::Acquire)
}

/// Applies from the next call on. One that is playing stays where it is.
pub fn set_police_radio(on: bool) {
    POLICE_RADIO.store(on, Ordering::Release);
}

/// Whether the calls that a nearby scanner plays go to the controller's speaker while voices do.
pub fn police_scanner() -> bool {
    POLICE_SCANNER.load(Ordering::Acquire)
}

/// Applies from the next call on, as for the radio.
pub fn set_police_scanner(on: bool) {
    POLICE_SCANNER.store(on, Ordering::Release);
}

/// Whether the player feels the title's haptics now, on a DualSense in hand.
fn dualsense_felt() -> bool {
    SONY.playing() && SONY.in_hand() && actuators().level() > 0.0 && !ps5::muted()
}

fn steam_capture() -> bool {
    grips::capturing() && !ps5::muted()
}

/// Keep ordinary motor tracks until both grips have taken over from Steam Input.
fn mixing_motors() -> bool {
    dualsense_felt() || (grips::playing() && !ps5::muted())
}

/// Only the input poll changes the shared layer switch. A paired Steam Controller
/// needs the extra waveforms even while idle, to start playback.
pub fn update_layers() {
    let muted = ps5::muted();
    grips::set_title_muted(muted);
    ps5::play_layers(SONY_LAYERS.load(Ordering::Acquire) || (grips::capturing() && !muted));
}

/// # Safety
/// The title's image is mapped at `base`, and `slot` is the offset of a group's index.
unsafe fn group_for(base: usize, slot: usize) -> Option<usize> {
    // SAFETY: globals of the mapped image; the manager and its groups are the
    // title's, alive while its mixer runs.
    unsafe {
        let manager = std::ptr::read_volatile((base + MANAGER) as *const usize);
        if manager == 0 {
            return None;
        }
        let id = std::ptr::read_volatile((base + slot) as *const u16);
        let count = std::ptr::read_volatile((manager + GROUP_COUNT) as *const u32);
        let groups = std::ptr::read_volatile((manager + GROUPS) as *const usize);
        (id != 0xffff && u32::from(id) < count && groups != 0)
            .then(|| groups + usize::from(id) * GROUP_SIZE)
    }
}

unsafe extern "win64" fn output_step(group: usize) {
    let base = IMAGE.load(Ordering::Relaxed);
    // SAFETY: the title's group, on its mixer thread, after the frame's mix and effects.
    unsafe {
        let sony = SONY.playing();
        let steam = steam_capture();
        if sony || steam {
            if group_for(base, PAD_HAPTICS_ID) == Some(group) {
                take(group, Bus::Actuator, steam);
            } else if sony && crate::pad_speaker::group() == Some(group) {
                take(group, Bus::Speaker, false);
            } else if sony && group_for(base, SFX_ID) == Some(group) {
                FRAME_ID.fetch_add(1, Ordering::Relaxed);
            }
        }
        let original = TRAMPOLINE.load(Ordering::Relaxed);
        std::mem::transmute::<usize, unsafe extern "win64" fn(usize)>(original)(group);
    }
}

/// # Safety
/// `group` is the title's `PadHaptics` or "Pad" group, during its output step.
unsafe fn take(group: usize, bus: Bus, steam: bool) {
    // Before the samples are read: whatever ends them meanwhile makes them old.
    let generation = epoch(bus);
    // SAFETY: fields of the title's group; its buffers hold FRAME floats each.
    unsafe {
        let channels = std::ptr::read_volatile((group + GROUP_CHANNELS) as *const u32) as usize;
        let buffers = (group + GROUP_BUFFERS) as *const *const f32;
        if channels == 0 {
            return;
        }
        let left = *buffers;
        let right = if channels >= 2 { *buffers.add(1) } else { left };
        if left.is_null() || right.is_null() {
            return;
        }
        let left = std::slice::from_raw_parts(left, FRAME);
        let right = std::slice::from_raw_parts(right, FRAME);
        if steam {
            grips::submit(left, right);
        }
        push(bus, generation, left, right);
    }
}

/// Queues samples for the DualSense if `bus` plays there and nothing has ended them since `generation`.
fn push(bus: Bus, generation: usize, left: &[f32], right: &[f32]) {
    if !enabled(bus) || epoch(bus) != generation {
        return;
    }
    if let Some(tx) = TX.get() {
        let chunk = Chunk {
            tick: FRAME_ID.load(Ordering::Relaxed),
            generation,
            bus,
            left: left.try_into().unwrap(),
            right: right.try_into().unwrap(),
        };
        if tx.try_send(chunk).is_err() {
            LOST.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// # Safety
/// The retail image at `base` is mapped for `size` bytes and has yet to run.
pub unsafe fn install_asked(base: usize, size: usize) {
    if base == 0
        || base.checked_add(size).is_none()
        || OUTPUT_STEP + OUTPUT_PROLOGUE.len() > size
        || MANAGER + 8 > size
        || PAD_HAPTICS_ID + 2 > size
    {
        return;
    }
    let at = base + OUTPUT_STEP;
    // SAFETY: the prologue is inside the mapped image.
    let found = unsafe { (at as *const [u8; OUTPUT_PROLOGUE.len()]).read() };
    if found != OUTPUT_PROLOGUE {
        tracing::warn!("haptics: unexpected title mixer prologue");
        return;
    }
    let mut code = OUTPUT_PROLOGUE.to_vec();
    code.extend(pengvin_loader::near::absolute_jump(at + OUTPUT_PROLOGUE.len()));
    let trampoline = match pengvin_linux::mem::code(&code) {
        Ok(code) => code,
        Err(error) => {
            tracing::warn!(%error, "haptics: could not build the mixer trampoline");
            return;
        }
    };
    TRAMPOLINE.store(trampoline.as_ptr() as usize, Ordering::Relaxed);
    IMAGE.store(base, Ordering::Relaxed);
    let target = pengvin_loader::near::absolute_jump(output_step as *const () as usize);
    // SAFETY: the verified prologue is idle and the continuation is ready.
    if let Err(error) = unsafe {
        pengvin_linux::mem::patch(at, found.len(), |bytes| {
            bytes.fill(0x90);
            bytes[..target.len()].copy_from_slice(&target);
        })
    } {
        tracing::warn!(%error, "haptics: could not patch the title mixer");
        return;
    }
    // SAFETY: this is the same mapped and idle image.
    unsafe { ps5::install(base, size) };
    // SAFETY: as above.
    let speaker = unsafe { crate::pad_speaker::install(base, size) };
    SPEAKER_INSTALLED.store(speaker, Ordering::Release);
    let (tx, rx) = sync_channel(QUEUE);
    if TX.set(tx).is_err() {
        return;
    }
    if let Err(error) = pengvin_linux::thread::spawn(
        pengvin_linux::thread::Class::Audio,
        "pengvin-haptics",
        0,
        move || play(rx),
    ) {
        tracing::warn!(%error, "haptics: controller audio thread failed to start");
    }
}

/// The pad that has the outputs, if it is one that plays audio, and the handoffs up to then.
fn audio_target() -> (Option<Target>, usize) {
    let (target, handoffs) = SONY.target();
    let target = target.filter(|target| target.pad.kind.is_dualsense());
    (target, handoffs)
}

impl Target {
    /// The HID side, which voices and all Bluetooth audio need. Without it a wired pad still plays its actuators.
    fn open_link(&self) -> io::Result<Option<Link>> {
        self.sole
            .then(|| Link::open(&self.pad, &self.plugged))
            .transpose()
    }

    /// The wired pad's sound card. It can go to another pad while it is opened, so the pad is checked after that. And
    /// before it: once the pad is gone, every retry would open the card for nothing.
    fn open_card<'a>(&self, backend: &'a Backend, card: u32) -> io::Result<Player<'a>> {
        let check = || match self.plugged.still() {
            true => Ok(()),
            false => Err(io::Error::other(
                "the controller's event node is missing or changed",
            )),
        };
        check()?;
        let player = Player::open(backend, card, RATE)?
            .ok_or_else(|| io::Error::other("no matching four-channel USB sink"))?;
        check()?;
        Ok(player)
    }
}

#[derive(Default)]
struct Playback {
    generations: [usize; 2],
    /// The handoffs up to which the session's pad is known to have the outputs.
    handoffs: usize,
    /// The heavy and the light motor's levels for this session only.
    motors: Option<AudioMotors>,
    /// The session's pad lost them for good. It only has to come to rest.
    over: bool,
    /// The log says that the voices are on the pad.
    routed: bool,
    usb: bool,
    mixer: Mixer,
}

impl Playback {
    /// Notices a handoff. `pad`, the session's, can have the outputs again by now.
    fn follow(&mut self, pad: &Plugged) {
        // A draining session must leave the next handoff for the restart loop.
        if !self.over && SONY.handoffs() != self.handoffs {
            match SONY.held_by(pad) {
                Some(handoffs) => {
                    self.handoffs = handoffs;
                    self.motors = None;
                }
                None => self.over = true,
            }
        }
    }

    /// Whether the session's pad still has the outputs. If not, the title mixes for the next one, and the player can hold
    /// that.
    fn ours(&self) -> bool {
        !self.over && SONY.handoffs() == self.handoffs
    }

    /// The motor levels for this pad. Once another pad has the outputs they are for that one, and with them this pad
    /// would never come to rest. They are read first, so that a handoff in between counts as well.
    fn motors(&self, title: bool) -> [f32; 2] {
        let Some(motors) = &self.motors else { return [0.0; 2] };
        // A key can end the hold and the player can pick up the same pad during this read.
        let holds = SONY.holds();
        let levels = motors.levels(title);
        if self.ours() && SONY.in_hand() && holds == SONY.holds() && !crate::pad_effects::benchmark_controls_player() {
            levels
        } else {
            [0.0; 2]
        }
    }

    /// The Mix switch only affects the title's motor contribution while its haptics play.
    /// Mods can still ask for a pulse. Without haptics the title retains ordinary rumble.
    fn feedback(&self, feel: &mut Feel, out: &mut [[f32; 4]], controls: Actuators) {
        let muted = ps5::muted();
        let strength = if muted { 0.0 } else { controls.level() };
        let title = !muted && controls.plays_title_motors();
        let mut motors = self.motors(title);
        // A live edit can turn Mix off and raise rumble while this block is being mixed.
        // Never apply that new level to a title effect the same edit just excluded.
        if title && !actuators().plays_title_motors() {
            motors = self.motors(false);
        }
        feel.play(out, strength, motors);
    }

    /// Puts the voices on the pad once it is `ready` for them, or back on the main output. A pad shows that it is ready
    /// with what it was given last, so that counts for the epoch in which this was mixed and for no later one.
    fn publish(&mut self, ready: bool) {
        let on = voices_on_pad();
        let made = self.generations[Bus::Speaker as usize];
        let active = ready && speaker_allowed() && made == epoch(Bus::Speaker);
        if on && active {
            return;
        }
        if on {
            invalidate(Bus::Speaker);
        }
        // The route can also have ended by itself.
        if std::mem::take(&mut self.routed) {
            tracing::info!(active = false, "DualSense: speaker route");
        }
        if active {
            // If the voices have ended since the look at their epoch, that one is over and never matches again.
            ROUTE.store(made, Ordering::Release);
            self.routed = true;
            tracing::info!(active = true, "DualSense: speaker route");
        }
    }

    fn clear_if_changed(&mut self, bus: Bus) -> bool {
        let saved = &mut self.generations[bus as usize];
        let now = epoch(bus);
        if *saved == now {
            return false;
        }
        *saved = now;
        match bus {
            Bus::Speaker => self.mixer.clear_voice(),
            Bus::Actuator => self.mixer.clear_actuators(),
        }
        true
    }

    /// Mixes the next samples. True if the voices before them have ended since: nothing of them may be heard any more,
    /// also not out of an encoder.
    fn fill(&mut self, rx: &Receiver<Chunk>, out: &mut [[f32; 4]], feel: &mut Feel) -> bool {
        let mut voices_ended = self.clear_if_changed(Bus::Speaker);
        self.clear_if_changed(Bus::Actuator);
        // Looked at after the epochs: what the title mixes for the next pad is not for this one.
        let ours = self.ours();
        if !ours {
            self.mixer.clear_voice();
        }
        if !ours || !dualsense_felt() {
            self.mixer.clear_actuators();
        }
        for item in rx.try_iter().take(QUEUE) {
            if ours && item.generation == self.generations[item.bus as usize] && enabled(item.bus) {
                self.mixer
                    .push_at(item.tick, item.bus, &item.left, &item.right);
            }
        }
        let controls = actuators();
        self.mixer.fill(out, enabled(Bus::Speaker), self.usb, controls.gain);
        // A handoff or a quick off and on can cross the mix. Discard just the old channels
        // before encoding them or applying the new strength to them.
        if self.clear_if_changed(Bus::Speaker) {
            for frame in &mut *out {
                frame[..2].fill(0.0);
            }
            voices_ended = true;
        }
        if self.clear_if_changed(Bus::Actuator) || crate::pad_effects::benchmark_controls_player() {
            for frame in &mut *out {
                frame[2..].fill(0.0);
            }
        }
        self.feedback(feel, out, controls);
        voices_ended
    }
}

fn play(rx: Receiver<Chunk>) {
    let mut previous = String::new();
    let mut retry = 250;
    loop {
        let (target, handoffs) = audio_target();
        let mut playback = Playback {
            handoffs,
            ..Playback::default()
        };
        let result = target
            .ok_or_else(|| io::Error::other("no eligible DualSense audio output"))
            .and_then(|target| session(&target, &rx, &mut playback));
        SONY.close_audio();
        SONY_LAYERS.store(false, Ordering::Release);
        playback.publish(false);
        if playback.motors.is_some() {
            invalidate(Bus::Actuator);
            tracing::info!(
                dropped = playback.mixer.dropped,
                lost_callbacks = LOST.swap(0, Ordering::Relaxed),
                "DualSense: closed controller audio, returning voices to main mix"
            );
            previous.clear();
            retry = 250;
        }
        if let Err(error) = result {
            let why = error.to_string();
            if previous != why {
                tracing::info!(%why, "DualSense: waiting for controller audio");
                previous = why;
            }
        }
        // A pad that is taken up meanwhile does not have to wait.
        let handed_over = SONY.wait_for_handoff(playback.handoffs, Duration::from_millis(retry));
        retry = if handed_over {
            250
        } else {
            (retry * 2).min(2000)
        };
    }
}

/// Plays on `target` until it has lost the outputs and come to rest.
fn session(target: &Target, rx: &Receiver<Chunk>, playback: &mut Playback) -> io::Result<()> {
    let mut link = target.open_link()?;
    let pad = &target.pad;
    playback.usb = pad.is_usb();
    let backend;
    let mut stream = None;
    if pad.is_usb() {
        let card = usb_card(Path::new("/sys"), pad)
            .ok_or_else(|| io::Error::other("no matching USB card"))?;
        backend = Backend::load()?;
        stream = Some(target.open_card(&backend, card)?);
    }
    let mut feel = Feel::default();
    let mut buffer = [[0.0; 4]; BLOCK];
    let mut next = Instant::now();
    let mut next_scan = next + Duration::from_millis(500);
    let (mut progress, mut primed) = (next, false);
    let mut sent = [0u64; 2];
    let mut report = next + Duration::from_secs(30);
    loop {
        let now = Instant::now();
        if now >= next_scan {
            let found = audio_target().0;
            match found.filter(|found| found.pad == target.pad && found.plugged == target.plugged) {
                // A wired pad among several can turn out to be the one. Its actuators play on, and it gets voices, too.
                Some(found) if link.is_none() => link = found.open_link()?,
                Some(_) => {}
                None => playback.over = true,
            }
            next_scan = now + Duration::from_millis(500);
        }
        playback.follow(&target.plugged);
        SONY_LAYERS.store(dualsense_felt() && playback.ours(), Ordering::Release);
        // It is let go once its actuators are told to rest.
        if playback.over && link.as_ref().is_none_or(Link::settled) {
            return Ok(());
        }
        let enabled = match &mut link {
            // The hold can be one on the next pad by now, so `ours` comes after it.
            Some(link) if !playback.over => {
                link.permit()?
                    && speaker_allowed()
                    && SPEAKER_INSTALLED.load(Ordering::Acquire)
                    && playback.ours()
            }
            _ => false,
        };
        if !enabled {
            playback.publish(false);
        }
        if let Some(link) = &mut link {
            link.route(enabled)?;
        }
        if let Some(player) = stream.as_mut() {
            let written = player.play(&mut buffer[..FRAME], |out| {
                playback.fill(rx, out, &mut feel);
            })?;
            if written == 0 {
                if player.reopening() {
                    progress = Instant::now();
                } else if progress.elapsed() > Duration::from_millis(250) {
                    return Err(io::Error::other("USB output clock stopped"));
                }
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }
            progress = Instant::now();
            // The first write only fills the server's initial buffer. Keep voices on
            // their normal route until the stream requests more samples.
            if !std::mem::replace(&mut primed, true) {
                continue;
            }
        } else {
            let link = link
                .as_mut()
                .ok_or_else(|| io::Error::other("missing Bluetooth link"))?;
            // What ended the voices since the last packet can be over by now, and then `route` saw nothing of it.
            if playback.fill(rx, &mut buffer, &mut feel) {
                link.restart_voices()?;
            }
            match link.send(&buffer)? {
                398 => sent[0] += 1,
                142 => sent[1] += 1,
                _ => {}
            }
        }
        if !playback.over && playback.motors.is_none()
            && let Some(motors) = SONY.start_audio(playback.handoffs)
        {
            playback.motors = Some(motors);
            tracing::info!(
                usb = pad.is_usb(),
                path = %pad.event.display(),
                "DualSense: controller audio started"
            );
        }
        let ready = enabled && playback.ours() && link.as_ref().is_some_and(Link::speaker_ready);
        playback.publish(ready);
        if now >= report {
            tracing::info!(
                speaker_packets = sent[0],
                actuator_packets = sent[1],
                lost_callbacks = LOST.load(Ordering::Relaxed),
                dropped = playback.mixer.dropped,
                mixer_ticks = FRAME_ID.load(Ordering::Relaxed),
                "DualSense: controller audio counters"
            );
            report = now + Duration::from_secs(30);
        }
        if stream.is_none() {
            let done = Instant::now();
            next += PERIOD;
            if done > next {
                next = done + PERIOD;
            }
            std::thread::sleep(next.saturating_duration_since(Instant::now()));
        }
    }
}
