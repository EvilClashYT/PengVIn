//! One Sony pad gets the title's light bar, triggers and controller audio: the one the player uses. A pad that is only
//! connected, whatever its name, its bus and its age, takes nothing from the one in use and inherits nothing from it.

use std::path::Path;
use pengvin_probe::{Condvar, Mutex, MutexGuard};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use pengvin_linux::input::pad::{self, Found, Kind, Plugged, SonyOutput};
use pengvin_linux::input::report::{Output, Trigger};

/// Which pad has the outputs, and what its light bar and triggers show.
pub(crate) struct Sony {
    state: Mutex<State>,
    changed: Condvar,
    /// Published with the motor destination under the lock. The mixer must never wait for it.
    playing: AtomicBool,
    /// How often the outputs went to another pad. Changed under the lock, and read without it where nothing may wait.
    handoffs: AtomicUsize,
    /// Whether the player holds the pad that has the outputs. Changed and read as `handoffs`. The high half is how often
    /// the keyboard had taken over when that was found out, plus one, and zero while nobody holds it. The low half counts
    /// the changes.
    hold: AtomicU64,
}

struct State {
    out: Output,
    /// The handoffs when the title asked for the triggers in `out`.
    asked: usize,
    /// The pad that has the outputs. One of another brand has them too, and no use for them.
    holder: Option<Arc<Plugged>>,
    /// The audio stream that is playing on this holder, if any.
    motors: Option<AudioMotors>,
    resume: Option<Resume>,
    /// The player used the holder. Otherwise it was only the one that could be meant.
    used: bool,
    /// [`Target::sole`] as it was last answered. A pad that joins later does not change it.
    sole: bool,
}

/// What a pad shows now, and the handoffs up to then.
#[derive(Clone, PartialEq)]
struct Shown {
    out: Output,
    handoffs: usize,
    resume: Option<Resume>,
}

/// The Sony pad that has the outputs, as a scan found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Target {
    pub(crate) pad: Found,
    pub(crate) plugged: Plugged,
    /// No other DualSense could be meant. Voices leave the main output only then.
    pub(crate) sole: bool,
}

pub(crate) static SONY: Sony = Sony {
    state: Mutex::new(State {
        out: Output {
            triggers: [None, None],
            light_bar: None,
            player_indicator: None,
        },
        asked: 0,
        holder: None,
        motors: None,
        resume: None,
        used: false,
        sole: false,
    }),
    changed: Condvar::new(),
    playing: AtomicBool::new(false),
    handoffs: AtomicUsize::new(0),
    hold: AtomicU64::new(0),
};
const RESCAN: Duration = Duration::from_secs(2);

/// The kernel's last motor report may still be on its way. Ask for haptics again after a short
/// interval, even if the light bar and triggers do not change. Only accepted writes count.
#[derive(Clone, PartialEq)]
struct Resume {
    session: AudioMotors,
    at: Instant,
    again: bool,
    failures: u8,
}

impl Resume {
    fn after(&self, sent: bool, now: Instant) -> Option<Self> {
        let failures = if sent { 0 } else { self.failures + 1 };
        if (sent && !self.again) || failures >= 3 {
            return None;
        }
        Some(Self {
            session: self.session.clone(),
            at: now + Duration::from_millis(50),
            again: self.again && !sent,
            failures,
        })
    }
}

/// One audio session's motor input. An old request can update only that session, even on a quick switch back.
#[derive(Clone, Default)]
pub struct AudioMotors(Arc<Levels>);

/// The two sources change independently. Publish both sides of each request together.
#[derive(Default)]
struct Levels {
    title: AtomicU64,
    mods: AtomicU32,
}

impl PartialEq for AudioMotors {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl AudioMotors {
    /// Keep the original requests. A strength change can reach the audio worker before the input poll.
    pub fn set(&self, (heavy, light): (f32, f32), mods: (u16, u16)) {
        let title = u64::from(heavy.to_bits()) << 32 | u64::from(light.to_bits());
        self.0.title.store(title, Ordering::Release);
        self.0.mods.store(u32::from(mods.0) << 16 | u32::from(mods.1), Ordering::Release);
    }

    /// The host accepted the stop, or no ordinary motor was running on this connection.
    pub fn resume_haptics(&self) {
        let mut state = SONY.state();
        if state.motors.as_ref() == Some(self) && state.resume.is_none() {
            state.resume = Some(Resume {
                session: self.clone(),
                at: Instant::now(),
                again: true,
                failures: 0,
            });
            SONY.changed.notify_all();
        }
    }

    pub(crate) fn levels(&self, title: bool) -> [f32; 2] {
        let request = if title { self.0.title.load(Ordering::Acquire) } else { 0 };
        let mods = self.0.mods.load(Ordering::Acquire);
        let strength = crate::pad_effects::rumble_strength().get();
        // The same single conversion as on the ordinary motor path.
        [1, 0].map(|i| {
            let asked = f32::from_bits((request >> (i * 32)) as u32);
            let level = (asked * strength * f32::from(u16::MAX)) as u16;
            let pulse = (f32::from((mods >> (i * 16)) as u16) * strength) as u16;
            f32::from(level.max(pulse)) / f32::from(u16::MAX)
        })
    }
}

/// Whether `pad` plays its motor levels with its haptics. Sent to the pad, they would replace those.
pub fn audio_motors(pad: &Plugged) -> Option<AudioMotors> {
    if !SONY.playing() {
        return None;
    }
    let state = SONY.state();
    state.motors.as_ref().filter(|_| state.holder.as_deref() == Some(pad)).cloned()
}

pub(crate) fn show(out: Output) {
    let mut state = SONY.state();
    if out != state.out {
        state.out = out;
        SONY.changed.notify_all();
    }
}

/// Says which pad the player used last. `None` for one whose hardware nobody can name, such as a remapper's.
pub fn used(pad: Option<Plugged>) {
    let mut state = SONY.state();
    state.used = pad.is_some();
    if let Some(pad) = pad
        && state.holder.as_deref() != Some(&pad)
    {
        SONY.hand_over(&mut state, pad);
    }
}

/// The pad that has the outputs gets trigger effects, voices and haptics only while `in_hand` says that the player holds
/// it, as of the keyboard's `takeovers`. The title does not say when that changes, so the input poll calls this. The pad
/// keeps the outputs, and once it is used again it gets what the title asks for by then.
pub fn follow_input(takeovers: u64, in_hand: impl FnOnce(&Plugged) -> bool) {
    let state = SONY.state();
    let Some(holder) = state.holder.clone() else {
        // A pad that gets the outputs from now on is not held before somebody has looked at it.
        SONY.set_hold(None);
        return;
    };
    // The title, the writer and the audio need the lock, and must not wait for a look at the pads.
    drop(state);
    let held = in_hand(&holder);
    let state = SONY.state();
    // No answer outlives a handoff. Each makes a new `Arc`, even for a pad that has had the outputs before, and the next
    // poll asks about that one.
    if let Some(now) = &state.holder
        && Arc::ptr_eq(now, &holder)
    {
        SONY.set_hold(held.then_some(takeovers));
    }
}

/// Which pad is meant while nobody has used one: the only DualSense, or without any the only DualShock 4. Of several, a
/// wired one gets what it always did, voices excepted (`false`). Between those on the radio nothing is guessed.
fn meant(pads: &[(Plugged, Found)]) -> Option<(usize, bool)> {
    let dualsense = pads.iter().any(|(_, pad)| pad.kind.is_dualsense());
    let alike: Vec<usize> = (0..pads.len())
        .filter(|&at| pads[at].1.kind.is_dualsense() == dualsense)
        .collect();
    match alike[..] {
        [only] => Some((only, true)),
        _ => alike
            .into_iter()
            .find(|&at| pads[at].1.is_usb())
            .map(|at| (at, false)),
    }
}

impl Sony {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn handoffs(&self) -> usize {
        self.handoffs.load(Ordering::Acquire)
    }

    /// Goes up whenever the player takes the pad that has the outputs in hand or lets go of it.
    pub(crate) fn holds(&self) -> usize {
        self.hold.load(Ordering::Acquire) as u32 as usize
    }

    /// Whether the player holds the pad that has the outputs. A key ends that at once, and only the input poll can find
    /// it anew: that the title goes by a pad again is not enough, as a script or a menu can press one. Before the first
    /// poll it counts as held only without keyboard support.
    pub(crate) fn in_hand(&self) -> bool {
        let hold = self.hold.load(Ordering::Acquire);
        let (_, takeovers) = rico::keyboard_events::pad_ownership();
        hold >> 32 == takeovers + 1
    }

    /// Called under the lock. If the player was found to hold the pad, `found` is the keyboard's takeovers up to then.
    fn set_hold(&self, found: Option<u64>) {
        let hold = self.hold.load(Ordering::Relaxed);
        let held = found.map_or(0, |takeovers| takeovers + 1);
        if hold >> 32 != held {
            let changes = (hold as u32).wrapping_add(1);
            self.hold
                .store(held << 32 | u64::from(changes), Ordering::Release);
            self.changed.notify_all();
        }
    }

    /// Only the audio worker starts and closes sessions. A handoff can end one before the worker notices.
    pub(crate) fn start_audio(&self, handoffs: usize) -> Option<AudioMotors> {
        let mut state = self.state();
        if self.handoffs() != handoffs {
            return None;
        }
        let motors = AudioMotors::default();
        state.motors = Some(motors.clone());
        self.playing.store(true, Ordering::Release);
        Some(motors)
    }

    pub(crate) fn playing(&self) -> bool {
        self.playing.load(Ordering::Acquire)
    }

    pub(crate) fn close_audio(&self) {
        self.stop_audio(&mut self.state());
    }

    fn stop_audio(&self, state: &mut State) {
        self.playing.store(false, Ordering::Release);
        state.motors = None;
        if state.resume.take().is_some() {
            self.changed.notify_all();
        }
    }

    fn hand_over(&self, state: &mut State, to: Plugged) {
        self.stop_audio(state);
        state.holder = Some(Arc::new(to));
        // First, so that nobody who sees the handoff takes the hold on the pad before for one on this.
        self.set_hold(None);
        self.handoffs.fetch_add(1, Ordering::Release);
        self.changed.notify_all();
    }

    /// The pad that has the outputs, if it is among those that a scan finds, and the handoffs up to then.
    pub(crate) fn target(&self) -> (Option<Target>, usize) {
        loop {
            let handoffs = self.handoffs();
            let mut pads: Vec<_> = pad::scan(Path::new("/dev"), Path::new("/sys"))
                .into_iter()
                .filter(|pad| pad.kind.is_dualsense() || pad.kind == Kind::DualShock4)
                .map(|pad| (Plugged::at(&pad.event), pad))
                .collect();
            // A remapper's copy can have the IDs of the pad behind it. That pad is still the only one.
            if pads.iter().any(|(_, pad)| !pad.is_virtual()) {
                pads.retain(|(_, pad)| !pad.is_virtual());
            }
            let mut state = self.state();
            // One that was taken up meanwhile may not have been there for this scan.
            if self.handoffs() == handoffs {
                let target = self.choose(&mut state, pads);
                return (target, self.handoffs());
            }
        }
    }

    fn choose(&self, state: &mut State, mut pads: Vec<(Plugged, Found)>) -> Option<Target> {
        let meant = meant(&pads);
        let held = pads
            .iter()
            .position(|(plugged, _)| state.holder.as_deref() == Some(plugged));
        let (at, sole) = match held {
            // Whoever joined since does not make it any less the one.
            Some(at) => (at, state.used || state.sole || meant == Some((at, true))),
            // It left or is of another brand. The others lie as idle as before.
            None if state.used => return None,
            None => meant?,
        };
        let (plugged, pad) = pads.swap_remove(at);
        state.sole = sole;
        if state.holder.is_none() {
            state.holder = Some(Arc::new(plugged.clone()));
        } else if held.is_none() {
            self.hand_over(state, plugged.clone());
        }
        Some(Target { pad, plugged, sole })
    }

    /// The handoffs so far, if `pad` has the outputs after them.
    pub(crate) fn held_by(&self, pad: &Plugged) -> Option<usize> {
        let state = self.state();
        (state.holder.as_deref() == Some(pad)).then(|| self.handoffs())
    }

    /// The title asks for trigger effects now, so they are for the pad that has the outputs now. True if those it asked
    /// for before were for another pad: they end here, and the same effect asked for again is a new one.
    pub(crate) fn first_effects(&self) -> bool {
        let mut state = self.state();
        let handoffs = self.handoffs();
        if state.asked == handoffs {
            return false;
        }
        state.asked = handoffs;
        state.out.triggers = freed(state.out.triggers);
        true
    }

    /// The light bar is the title's whoever plays. A trigger effect stays with the pad it was asked for on, and rests while
    /// nobody holds that pad.
    fn shown(&self, state: &State) -> Shown {
        let handoffs = self.handoffs();
        let mut out = state.out;
        if !self.in_hand() || state.asked != handoffs {
            out.triggers = freed(out.triggers);
        }
        Shown { out, handoffs, resume: state.resume.clone() }
    }

    /// Waits for a handoff after `handoffs`. False if there is none for as long as `patience`.
    pub(crate) fn wait_for_handoff(&self, handoffs: usize, patience: Duration) -> bool {
        let (_state, waited) = self
            .changed
            .wait_timeout_while(self.state(), patience, |_| self.handoffs() == handoffs)
            .unwrap_or_else(|e| e.into_inner());
        !waited.timed_out()
    }
}

fn freed(triggers: [Option<Trigger>; 2]) -> [Option<Trigger>; 2] {
    triggers.map(|effect| effect.map(|_| Trigger::Off))
}

pub(crate) fn start() -> bool {
    if !rico::enabled() {
        // Nobody has to use a pad first, and the title can ask for effects before the first poll.
        let _state = SONY.state();
        SONY.set_hold(Some(0));
    }
    let worker = pengvin_linux::thread::spawn(
        pengvin_linux::thread::Class::Io,
        "pengvin-sony-pad",
        0,
        run,
    );
    if let Err(error) = worker {
        tracing::warn!(%error, "Sony pad: output thread failed to start");
        return false;
    }
    true
}

fn run() {
    let mut device: Option<SonyOutput> = None;
    let mut found = None;
    // The handoffs up to which `found` is right.
    let mut handoffs = 0;
    let mut next_scan = Instant::now();
    loop {
        let now = Instant::now();
        let mut shown = SONY.shown(&SONY.state());
        while shown.handoffs != handoffs || now >= next_scan {
            next_scan = now + RESCAN;
            let (target, up_to) = SONY.target();
            let selected = target.map(|target| (target.pad, target.plugged));
            let changed = selected != found;
            if changed {
                // Frees the triggers of a pad that is still there.
                device = None;
            }
            if device.is_none()
                && let Some((pad, plugged)) = selected.as_ref()
            {
                match SonyOutput::open(pad) {
                    // Its names can have gone to another pad since the scan.
                    Ok(open) if plugged.still() => {
                        tracing::info!(name = %pad.name, path = %pad.event.display(), "Sony pad: output reports enabled");
                        device = Some(open);
                    }
                    other if changed => {
                        // First what the player can do about it.
                        let reason =
                            pad::access_problem(pad).or_else(|| other.err().map(|e| e.to_string()));
                        tracing::warn!(name = %pad.name, ?reason, "Sony pad: output reports unavailable");
                    }
                    _ => {}
                }
            }
            found = selected;
            handoffs = up_to;
            shown = SONY.shown(&SONY.state());
        }

        let repeat = shown.resume.as_ref().is_some_and(|r| r.at <= Instant::now());
        if (repeat || shown.out != Output::default()) && let Some(pad) = device.as_mut() {
            let result = pad.set_outputs(&shown.out, repeat);
            if repeat {
                let mut state = SONY.state();
                // Do not credit an old write to a new session, even on the same connection.
                if state.resume == shown.resume {
                    state.resume = shown.resume.as_ref().and_then(|r| r.after(result.is_ok(), Instant::now()));
                    shown.resume = state.resume.clone();
                }
            }
            if let Err(error) = result {
                tracing::warn!(%error, "Sony pad: output write failed");
                if !repeat || error.kind() != std::io::ErrorKind::WouldBlock || shown.resume.is_none() {
                    device = None;
                }
            }
        }

        // Without a handle keep the request for the next scan. An overdue repeat must not spin.
        let mut wake = next_scan;
        if device.is_some() && let Some(request) = &shown.resume {
            wake = wake.min(request.at);
        }
        // Release the lock during the wait, and never hold it across device I/O.
        let _wait = SONY
            .changed
            .wait_timeout_while(
                SONY.state(),
                wake.saturating_duration_since(Instant::now()),
                |state| SONY.shown(state) == shown,
            )
            .unwrap_or_else(|e| e.into_inner());
    }
}
