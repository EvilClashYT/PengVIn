//! The show's instruments and noises.

use std::f32::consts::{PI, TAU};

use super::super::{chance, smooth};
use super::RATE;
use super::score::Cue;

#[derive(Clone, Copy)]
pub enum Kind {
    /// A second of the countdown.
    Tick,
    Cannon,
    /// A firework that opens, 1 for a usual one.
    Boom(f32),
    /// The sparks of one that hangs, for so many seconds.
    Crackle(f32),
    /// The climb of a shell, for so many seconds.
    Whistle(f32),
    /// Air that moves, for so many seconds and from one pitch to another.
    Rush(f32, f32, f32),
    Bell(f32),
    /// A soft piano's string.
    Key(f32),
    /// Strings far away: the pitch, for how many seconds and how bright.
    Strings(f32, f32, f32),
    Bass(f32, f32),
}

impl Kind {
    fn long(self) -> f32 {
        match self {
            Kind::Tick => 0.3,
            Kind::Cannon => 2.6,
            Kind::Boom(size) => 1.5 + size,
            Kind::Bell(_) => 3.6,
            Kind::Key(_) => 3.0,
            Kind::Crackle(long) | Kind::Whistle(long) | Kind::Rush(long, ..) | Kind::Strings(_, long, _) | Kind::Bass(_, long) => long,
        }
    }

    /// How much of it the hills answer.
    fn echo(self) -> f32 {
        match self {
            Kind::Tick | Kind::Bass(..) => 0.06,
            Kind::Cannon => 0.16,
            Kind::Boom(_) => 0.22,
            Kind::Crackle(_) | Kind::Rush(..) => 0.14,
            Kind::Whistle(_) | Kind::Bell(_) => 0.35,
            Kind::Key(_) => 0.24,
            Kind::Strings(..) => 0.2,
        }
    }
}

/// A number between -1 and 1 that never settles.
struct Noise(u32);

impl Noise {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as i32 as f32 / i32::MAX as f32
    }
}

/// Lets through what is lower than a pitch.
#[derive(Default, Clone, Copy)]
pub struct Low([f32; 2]);

impl Low {
    pub fn next(&mut self, value: f32, pitch: f32) -> f32 {
        let w = TAU * pitch / RATE;
        let k = w / (1.0 + w);
        self.0[0] += (value - self.0[0]) * k;
        self.0[1] += (self.0[0] - self.0[1]) * k;
        self.0[1]
    }
}

/// Lets through what is near a pitch, and rings the longer the narrower it is.
#[derive(Default, Clone, Copy)]
struct Near([f32; 2]);

impl Near {
    fn next(&mut self, value: f32, pitch: f32, narrow: f32) -> f32 {
        let g = (PI * (pitch / RATE).min(0.45)).tan();
        let k = 1.0 / narrow;
        let band = (self.0[0] + g * (value - self.0[1])) / (1.0 + g * (g + k));
        let low = self.0[1] + g * band;
        self.0 = [2.0 * band - self.0[0], 2.0 * low - self.0[1]];
        band * k
    }
}

/// A tone that dies away, turned a step further for every sample.
struct Ring {
    at: [f32; 2],
    step: [f32; 2],
}

impl Ring {
    /// `fades`: how many times it loses all but a third in a second.
    fn new(pitch: f32, loud: f32, fades: f32) -> Self {
        let ((sin, cos), left) = ((TAU * pitch / RATE).sin_cos(), (-fades / RATE).exp());
        Self { at: [0.0, loud], step: [sin * left, cos * left] }
    }

    fn next(&mut self) -> f32 {
        let ([sin, cos], [by_sin, by_cos]) = (self.at, self.step);
        self.at = [sin * by_cos + cos * by_sin, cos * by_cos - sin * by_sin];
        sin
    }
}

/// What rings when a bell or a string is struck.
fn struck(kind: Kind) -> Vec<Ring> {
    match kind {
        Kind::Bell(pitch) => [(1.0, 1.0, 1.5), (2.0, 0.24, 2.4), (3.0, 0.1, 4.0), (4.2, 0.06, 8.0)]
            .into_iter()
            .flat_map(|(over, loud, fades)| [1.0007, 0.9993].map(|off| Ring::new(pitch * over * off, loud * 0.5, fades)))
            .collect(),
        Kind::Key(pitch) => {
            let high = (pitch / 440.0).sqrt();
            [1.0, 0.42, 0.16, 0.08, 0.03]
                .into_iter()
                .zip(1..)
                .flat_map(|(loud, n)| {
                    let n = n as f32;
                    // A string's overtones are a little sharp, and it fades fast first and slowly then.
                    let over = pitch * n * (1.0 + 0.0004 * n * n);
                    [Ring::new(over, 0.75 * loud, (1.5 + 1.3 * n) * high), Ring::new(over, 0.25 * loud, (0.6 + 0.4 * n) * high)]
                })
                .collect()
        }
        _ => Vec::new(),
    }
}

pub struct Voice {
    kind: Kind,
    gain: [f32; 2],
    pub echo: f32,
    /// Samples since it started.
    age: u32,
    /// No two of a kind sound the same.
    own: f32,
    turns: [f32; 4],
    pop: [f32; 2],
    rings: Vec<Ring>,
    noise: Noise,
    low: [Low; 2],
    near: [Near; 2],
}

impl Voice {
    pub fn new(cue: &Cue, n: usize) -> Self {
        let side = (0.15 + 0.7 * cue.side.clamp(0.0, 1.0)) * PI / 2.0;
        Self {
            kind: cue.kind,
            gain: [cue.gain * side.cos() * 1.414, cue.gain * side.sin() * 1.414],
            echo: cue.kind.echo(),
            age: 0,
            own: 0.84 + 0.32 * chance(n * 7 + 3),
            turns: [0.0, 0.31, 0.57, 0.83].map(|turn: f32| (turn + chance(n)).fract()),
            pop: [0.0; 2],
            rings: struck(cue.kind),
            noise: Noise(0x9e37_79b9 ^ (n as u32 + 1).wrapping_mul(0x0101_6b2f)),
            low: [Low::default(); 2],
            near: [Near::default(); 2],
        }
    }

    pub fn over(&self) -> bool {
        self.age as f32 >= self.kind.long() * RATE
    }

    /// A tone whose pitch may change with every sample.
    fn tone(&mut self, pitch: f32) -> f32 {
        self.turns[0] = (self.turns[0] + pitch / RATE).fract();
        (self.turns[0] * TAU).sin()
    }

    pub fn next(&mut self) -> [f32; 2] {
        let s = self.age as f32 / RATE;
        if self.age == 0 && matches!(self.kind, Kind::Cannon | Kind::Boom(_)) {
            self.turns[0] = 0.0;
        }
        self.age += 1;
        let k = s / self.kind.long();
        let noise = self.noise.next();
        // Nothing is cut off while it still sounds.
        let ends = ((1.0 - k) * 6.0).clamp(0.0, 1.0);
        let fade = |by: f32| (-s * by).exp();
        let heard = match self.kind {
            Kind::Tick => {
                // A knock on wood.
                let knock = noise * fade(900.0) * 9.0;
                self.near[0].next(knock, 1180.0, 14.0) * 2.4 + self.near[1].next(knock, 2630.0, 9.0) + (TAU * 196.0 * s).sin() * 0.35 * fade(38.0)
            }
            Kind::Cannon => {
                let crack = (noise - self.low[1].next(noise, 1800.0)) * 0.35 * fade(60.0);
                let blast = self.low[0].next(noise, 110.0 + 3600.0 * fade(12.0)) * (2.4 * fade(5.5) + 0.8 * fade(1.7));
                let thump = self.tone(41.0 + 95.0 * fade(17.0)) * 1.25 * fade(4.8);
                (crack + blast + thump).tanh()
            }
            Kind::Boom(size) => {
                // Bright at first, then only what carries over the water, rolling a little.
                let crack = (noise - self.low[1].next(noise, 2400.0)) * 0.22 * fade(75.0);
                let slow = 5.0 / size.max(0.5);
                let roll = 0.8 + 0.2 * (TAU * (6.3 * self.own * s + self.own)).sin();
                let body = self.low[0].next(noise, (190.0 + 2700.0 * fade(10.0)) * self.own) * (2.7 * fade(slow * 1.5) + 0.9 * roll * fade(slow * 0.55));
                let thump = self.tone((48.0 + 75.0 * fade(20.0)) * self.own) * 0.75 * fade(slow * 1.5);
                (crack + body + thump).tanh()
            }
            Kind::Crackle(_) => {
                // Each spark snaps with a pitch of its own.
                if self.noise.next().abs() < 46.0 * (1.0 - k) / RATE {
                    self.pop = [0.3 + 0.7 * self.noise.next().powi(2), 2400.0 + 5200.0 * self.noise.next().abs()];
                }
                self.pop[0] *= 0.9925;
                let snap = self.near[0].next(noise * self.pop[0], self.pop[1].max(2400.0), 1.6) * 2.6;
                let hiss = (noise - self.low[0].next(noise, 5200.0)) * 0.02;
                (snap + hiss * (1.0 - k)) * smooth(k, 0.0, 0.15)
            }
            Kind::Whistle(_) => {
                let pitch = 760.0 * self.own * 2.3f32.powf(k) * (1.0 + 0.006 * (s * 39.0).sin());
                (self.near[0].next(noise, pitch, 26.0) * 5.0 + self.tone(pitch) * 0.12) * (k * PI).sin().max(0.0).powf(1.4)
            }
            Kind::Rush(_, from, to) => {
                let pitch = from * (to / from).powf(k);
                let (left, right) = (self.near[0].next(noise, pitch, 1.1), self.near[1].next(self.noise.next(), pitch * 1.07, 1.1));
                let swell = 1.5 * ends * (k * PI).sin().max(0.0).powf(1.5);
                return [left * swell * self.gain[0], right * swell * self.gain[1]];
            }
            Kind::Bell(_) => self.rings.iter_mut().map(Ring::next).sum::<f32>() * (s * 260.0).min(1.0),
            Kind::Key(_) => {
                // With the felt of its hammer.
                let felt = if s < 0.1 { self.low[0].next(noise, 900.0) * 0.25 * fade(90.0) } else { 0.0 };
                (self.rings.iter_mut().map(Ring::next).sum::<f32>() + felt) * (s * 160.0).min(1.0)
            }
            Kind::Strings(pitch, long, bright) => {
                let swell = smooth(s, 0.0, 0.8) * (1.0 - smooth(s, long - 1.2, long));
                let mut sides = [0.0; 2];
                for (i, off) in [0.9978, 1.0009, 1.0024, 0.9991].into_iter().enumerate() {
                    let sway = 1.0 + 0.0012 * (TAU * (4.6 + 0.2 * i as f32) * s).sin();
                    self.turns[i] = (self.turns[i] + pitch * off * sway / RATE).fract();
                    sides[i % 2] += self.turns[i] * 2.0 - 1.0;
                }
                let open = 380.0 + bright * (0.6 + 0.4 * swell);
                return [0, 1].map(|side| self.low[side].next(sides[side], open) * swell * self.gain[side]);
            }
            Kind::Bass(pitch, long) => {
                let turn = TAU * (pitch * s).fract();
                (turn.sin() + 0.22 * (2.0 * turn).sin() + 0.06 * (3.0 * turn).sin()) * smooth(s, 0.0, 0.06) * (1.0 - smooth(s, long - 0.5, long)) * (0.6 + 0.4 * fade(1.6))
            }
        };
        let heard = heard * ends * (s * 900.0).min(1.0);
        [heard * self.gain[0], heard * self.gain[1]]
    }
}
