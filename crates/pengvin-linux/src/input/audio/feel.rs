//! Mix 48 kHz stereo haptics and motor levels for DualSense and Steam Controller.
//!
//! The DualSense runs its actuators from 3 kHz samples and takes every 16th one of a wired 48 kHz stream as it is, so a tone above
//! 1.5 kHz comes back below it as a buzz. The PS5 sends 3 kHz samples, which hold no such tone. So both sides are
//! low-passed here. The same passband fits the Steam Controller at both 4 and 8 kHz.
//!
//! The PS5's gain often takes the title's haptics past full. Cutting the tops off is a buzz, too, so they are rounded as far
//! as that goes, and beyond it both sides are turned down together. Turned down alone, a crash would lose its body.
//!
//! The title's motor effects play here as well: sent as motor levels, they would replace the haptics on the pad.
//!
//! The filter is that of Chris346logo/dualsense-ps5-parity 1.3, and the limit follows Vodka Continued's (both
//! GPL-3.0-or-later).

use std::f64::consts::{PI, TAU};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

pub const RATE: u32 = 48_000;
/// Default gain for the title's native haptics, before adding motor effects.
pub const GAIN_DB: f32 = 20.0;

/// A Kaiser-windowed sinc: flat to 1.1 kHz and at least 53 dB down from 1.5 kHz on, 4 ms late.
const TAPS: usize = 385;
const BETA: f64 = 5.0;

static FILTER: LazyLock<[f32; TAPS]> = LazyLock::new(|| low_pass(1300.0));
// Trade fine texture for less audible buzz, with the same delay and tap count.
// The motor waves are added after this filter in either mode.
static QUIET_FILTER: LazyLock<[f32; TAPS]> = LazyLock::new(|| low_pass(400.0));
static QUIET: AtomicBool = AtomicBool::new(false);

pub fn quiet() -> bool {
    QUIET.load(Ordering::Relaxed)
}

pub fn set_quiet(on: bool) {
    QUIET.store(on, Ordering::Relaxed);
}

fn low_pass(cutoff_hz: f64) -> [f32; TAPS] {
    // The zeroth-order modified Bessel function of the first kind.
    let bessel = |x: f64| {
        let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
        while term > 1e-12 * sum {
            term *= (x / (2.0 * k)).powi(2);
            sum += term;
            k += 1.0;
        }
        sum
    };
    let middle = (TAPS - 1) as f64 / 2.0;
    let cut = 2.0 * cutoff_hz / f64::from(RATE);
    let taps: [f64; TAPS] = std::array::from_fn(|n| {
        let m = n as f64 - middle;
        let sinc = if m == 0.0 { 1.0 } else { (PI * cut * m).sin() / (PI * cut * m) };
        sinc * bessel(BETA * (1.0 - (m / middle).powi(2)).sqrt()) / bessel(BETA)
    });
    let sum: f64 = taps.iter().sum();
    taps.map(|tap| (tap / sum) as f32)
}

/// The heavy motor's wave on the left and the light one's on the right, low enough to be felt and not heard.
const MOTOR_HZ: [f64; 2] = [62.0, 150.0];
/// A motor at full, so that it leaves room for the haptics it plays with.
const MOTOR_LEVEL: f32 = 0.6;
/// The motors follow what is asked over this long, so that no effect starts or ends with a click.
const MOTOR_S: f64 = 0.004;

/// Above the first the haptics are turned down, so that they never pass the second. What is past full by then is rounded.
const KNEE: f32 = 1.1;
const TOP: f32 = 1.5;
const FULL: f32 = 0.98;
/// The limit sees 1 ms ahead and turns down within it, keeps that for a slow wave's whole period, then turns up again.
const AHEAD: usize = 48;
const HOLD: u32 = RATE * 16 / 1000;
const RISE_S: f64 = 0.04;

/// How far a value goes towards a new one each sample, to be there after about `seconds`.
fn pole(seconds: f64) -> f32 {
    (1.0 - (-1.0 / (f64::from(RATE) * seconds)).exp()) as f32
}

pub struct Feel {
    /// Each side's last [`TAPS`] samples, twice over, so that they are always one slice from the oldest on.
    history: Box<[[f32; 2 * TAPS]; 2]>,
    at: usize,
    quiet_mix: f32,
    motor: [f32; 2],
    phase: [f64; 2],
    limit: Limit,
}

impl Default for Feel {
    fn default() -> Self {
        Self {
            history: Box::new([[0.0; 2 * TAPS]; 2]),
            at: 0,
            quiet_mix: f32::from(quiet()),
            motor: [0.0; 2],
            phase: [0.0; 2],
            limit: Limit::default(),
        }
    }
}

impl Feel {
    /// Turns the title's haptics in channels 3 and 4 into what the pad plays. `motors` are the heavy and the light one,
    /// up to 1.
    pub fn play(&mut self, out: &mut [[f32; 4]], strength: f32, motors: [f32; 2]) {
        let quiet = quiet();
        for frame in out {
            [frame[2], frame[3]] = self.next([frame[2], frame[3]], strength, motors, quiet);
        }
    }

    pub(in crate::input) fn next(
        &mut self,
        sample: [f32; 2],
        strength: f32,
        motors: [f32; 2],
        quiet: bool,
    ) -> [f32; 2] {
        static FOLLOW: LazyLock<f32> = LazyLock::new(|| pole(MOTOR_S));
        for (history, x) in self.history.iter_mut().zip(sample) {
            let x = x * strength;
            let x = if x.is_finite() { x.clamp(-1000.0, 1000.0) } else { 0.0 };
            history[self.at] = x;
            history[self.at + TAPS] = x;
        }
        self.at = (self.at + 1) % TAPS;
        // Crossfade over one mixer block to avoid a click on a live change.
        const STEP: f32 = 1.0 / 256.0;
        self.quiet_mix = (self.quiet_mix + if quiet { STEP } else { -STEP }).clamp(0.0, 1.0);
        let mut both = [0.0; 2];
        for side in 0..2 {
            let history = &self.history[side][self.at..self.at + TAPS];
            let hd = match self.quiet_mix {
                0.0 => dot(history, &FILTER[..]),
                1.0 => dot(history, &QUIET_FILTER[..]),
                mix => {
                    let full = dot(history, &FILTER[..]);
                    full + mix * (dot(history, &QUIET_FILTER[..]) - full)
                }
            };
            both[side] = hd + self.motor(side, motors[side] * MOTOR_LEVEL, *FOLLOW);
        }
        self.limit.next(both)
    }

    fn motor(&mut self, side: usize, asked: f32, follow: f32) -> f32 {
        let level = &mut self.motor[side];
        *level += (asked - *level) * follow;
        if asked == 0.0 && *level < 1e-3 {
            *level = 0.0;
            self.phase[side] = 0.0;
            return 0.0;
        }
        self.phase[side] = (self.phase[side] + MOTOR_HZ[side] / f64::from(RATE)).fract();
        *level * (TAU * self.phase[side]).sin() as f32
    }
}

/// Holds both sides below [`TOP`] by turning them down as a whole, as far as the loudest part ahead needs, and rounds them
/// to stay below [`FULL`].
struct Limit {
    late: [[f32; 2]; AHEAD],
    needs: [f32; AHEAD],
    at: usize,
    gain: f32,
    held: u32,
}

impl Default for Limit {
    fn default() -> Self {
        Self { late: [[0.0; 2]; AHEAD], needs: [1.0; AHEAD], at: 0, gain: 1.0, held: 0 }
    }
}

impl Limit {
    fn next(&mut self, x: [f32; 2]) -> [f32; 2] {
        static RISE: LazyLock<f32> = LazyLock::new(|| pole(RISE_S));
        const FALL: f32 = 8.0 / AHEAD as f32;
        let level = x[0].abs().max(x[1].abs());
        let need = if level > KNEE {
            (KNEE + (TOP - KNEE) * ((level - KNEE) / (TOP - KNEE)).tanh()) / level
        } else {
            1.0
        };
        let want = self.needs.iter().fold(need, |a, &b| a.min(b));
        let out = std::mem::replace(&mut self.late[self.at], x);
        self.needs[self.at] = need;
        self.at = (self.at + 1) % AHEAD;
        if want < self.gain {
            self.gain += (want - self.gain) * FALL;
            self.held = HOLD;
        } else if self.held > 0 {
            self.held -= 1;
        } else {
            self.gain += (want - self.gain) * *RISE;
        }
        out.map(|x| {
            let x = (x * self.gain / TOP).clamp(-1.0, 1.0);
            // As steep as a line at rest, and level at the top.
            FULL * 1.5 * (x - x * x * x / 3.0)
        })
    }
}

/// In eight lanes, so that it is vectorised.
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let ((a, a_rest), (b, b_rest)) = (a.as_chunks::<8>(), b.as_chunks::<8>());
    let mut lanes = [0f32; 8];
    for (a, b) in a.iter().zip(b) {
        for i in 0..8 {
            lanes[i] += a[i] * b[i];
        }
    }
    lanes.iter().sum::<f32>() + a_rest.iter().zip(b_rest).map(|(a, b)| a * b).sum::<f32>()
}
