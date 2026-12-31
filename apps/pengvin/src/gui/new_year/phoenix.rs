//! The phoenix that rises over the Earth and flies the camera home: a constellation come alive, stars and the threads of
//! light between them.

use std::f32::consts::{PI, TAU};

use super::light::{Joint, Sprites};
use super::{AQUA, Bay, Colour, FIRE, GOLD, PALE, Point, ROSE, WHITE, chance, mix, plus, smooth, tint, turned};

const BORN: f32 = 20.7;
const GONE: f32 = 30.75;

/// Where the bird is drawn: its own measure has the wings about 1100 wide.
struct Bird {
    at: Point,
    lean: f32,
    unit: f32,
    t: f32,
}

impl Bird {
    fn place(&self, p: Point) -> Point {
        plus(self.at, turned([p[0] * self.unit, p[1] * self.unit], self.lean))
    }

    /// How far a part `far` from the chest has taken shape, 0 there to 1 at the tips.
    fn shown(&self, far: f32) -> f32 {
        smooth(self.t - BORN, 0.1 + 1.5 * far, 0.7 + 1.5 * far)
    }

    /// A star that flies in from around the bird as its part takes shape.
    fn star(&self, n: usize, p: Point, far: f32, size: f32, colour: Colour, out: &mut Sprites) {
        let born = self.t - BORN;
        let come = smooth(born, 1.1 * far, 0.7 + 1.5 * far);
        let angle = chance(n + 11) * TAU + (1.0 - come) * 2.2;
        let away = (1.0 - come) * (180.0 + 520.0 * chance(n + 12));
        let at = self.place(plus(p, [angle.cos() * away, angle.sin() * away]));
        let blink = 0.8 + 0.2 * (self.t * (2.5 + 4.0 * chance(n + 13)) + TAU * chance(n + 14)).sin();
        let shine = smooth(born, 0.0, 0.35) * blink;
        let least = self.unit.max(0.35);
        if size > 5.0 {
            out.glow(at, 3.2 * size * least, colour, 0.3 * shine);
            out.star(at, 2.6 * size * least, tint(colour, WHITE, 0.55), 0.8 * shine);
        }
        out.spark(at, 1.5 * size * least + 1.2, tint(colour, WHITE, 0.75), shine);
    }

    /// A thread of light from the chest's side outwards, with light running along it.
    fn thread(&self, points: &[Point], far: (f32, f32), wide: f32, colour: Colour, power: f32, out: &mut Sprites) {
        let last = (points.len() - 1).max(1) as f32;
        for (more, share) in [(4.5, 0.14), (1.0, 1.0)] {
            let path: Vec<Joint> = points
                .iter()
                .enumerate()
                .map(|(i, &p)| {
                    let k = i as f32 / last;
                    let away = far.0 + (far.1 - far.0) * k;
                    // Fine at both ends, so none begins or stops with a cut.
                    let fine = 0.3 + 0.7 * smooth(k, 0.0, 0.1).min(1.0 - 0.6 * k);
                    let run = 0.78 + 0.22 * (self.t * 5.0 - away * 9.0).sin();
                    let hue = if more > 1.0 { colour } else { tint(colour, WHITE, 0.3) };
                    Joint { at: self.place(p), wide: (wide * more * fine * self.unit).max(0.9), colour: hue, power: power * share * run * self.shown(away) }
                })
                .collect();
            out.trail(&path);
        }
    }

    /// Long threads that sway behind it, strung with small stars.
    fn tail(&self, out: &mut Sprites) {
        const LAST: i32 = 4;
        let born = self.t - BORN;
        for i in -LAST..=LAST {
            let b = i as f32 / LAST as f32;
            let path: [Point; 29] = std::array::from_fn(|j| {
                let v = j as f32 / 28.0;
                let sway = v * (14.0 + 32.0 * v) * (v * 6.0 - born * 2.8 + b * 2.6).sin();
                [b * (9.0 + 300.0 * v.powf(1.5) - 34.0 * (PI * v).sin()) + sway, 80.0 + 10.0 * b * b + v * (350.0 - 90.0 * b.abs())]
            });
            let colour = [GOLD, AQUA, ROSE][(i + LAST) as usize % 3];
            self.thread(&path, (0.2, 1.0), 2.6, colour, 0.8, out);
            for j in 1..9 {
                let n = 3000 + (i + LAST) as usize * 20 + j;
                // They drift down the thread.
                let v = ((j as f32 + born * 0.35).rem_euclid(8.0) / 8.0 * 27.0).min(27.0);
                let at = mix(path[v as usize], path[v as usize + 1], v.fract());
                self.star(n, at, 0.2 + 0.03 * v, 2.6 * (1.0 - v / 40.0), colour, out);
            }
            self.star(3400 + (i + LAST) as usize, path[28], 1.0, 9.0, colour, out);
        }
    }

    fn wing(&self, side: f32, beat: f32, out: &mut Sprites) {
        const FEATHERS: usize = 15;
        // The hand follows the arm a little later.
        let (arm, fore, hand) = (beat.sin(), (beat - 0.6).sin(), (beat - 1.2).sin());
        let up = [0.38 + 0.36 * arm, 0.5 + 0.3 * fore, 0.2 + 0.42 * hand];
        let mut joints = [[24.0, -46.0]; 4];
        for (i, long) in [112.0, 140.0, 84.0].into_iter().enumerate() {
            joints[i + 1] = plus(joints[i], [long * up[i].cos(), -long * up[i].sin()]);
        }
        let bone = |k: f32| {
            let s = 1.0 - k;
            let part = [s * s * s, 3.0 * s * s * k, 3.0 * s * k * k, k * k * k];
            let sum = |axis: usize| (0..4).map(|i| joints[i][axis] * part[i]).sum::<f32>();
            [sum(0) * side, sum(1)]
        };
        let flex = 0.3 * (beat - 1.0).cos();
        // Up from level, by how far out along the wing.
        let fan = |k: f32| -1.42 + 0.2 * arm + (up[2] + 1.6 - 0.2 * arm) * k.powf(1.3);
        let base = if side > 0.0 { 1000 } else { 2000 };
        let mut inner = Vec::with_capacity(FEATHERS);
        let mut outer = Vec::with_capacity(FEATHERS);
        for i in 0..FEATHERS {
            const STEPS: usize = 12;
            let k = i as f32 / (FEATHERS - 1) as f32;
            let long = 138.0 + 270.0 * smooth(k, 0.15, 0.86) - 50.0 * smooth(k, 0.86, 1.0);
            let angle = if side > 0.0 { -fan(k) } else { PI + fan(k) };
            let bend = -side * (0.24 - flex) * (0.4 + 0.6 * k);
            let mut spine = [bone(0.04 + 0.96 * k); STEPS + 1];
            for j in 0..STEPS {
                let (sin, cos) = (angle + bend * (j as f32 + 0.5) / STEPS as f32).sin_cos();
                spine[j + 1] = plus(spine[j], [cos * long / STEPS as f32, sin * long / STEPS as f32]);
            }
            let (near, far) = (0.15 + 0.5 * k, 0.4 + 0.6 * k);
            let colour = tint(FIRE, GOLD, 0.35 + 0.65 * k);
            // The feather's two edges, from the bone to the star at its tip.
            for edge in [-1.0f32, 1.0] {
                let path: [Point; STEPS + 1] = std::array::from_fn(|j| {
                    let v = j as f32 / STEPS as f32;
                    let open = edge * 11.0 * (PI * v.powf(1.4)).sin().max(0.0);
                    let (sin, cos) = (angle + bend * v).sin_cos();
                    plus(spine[j], [-sin * open, cos * open])
                });
                self.thread(&path, (near, far), 1.9, if edge > 0.0 { colour } else { FIRE }, 0.62, out);
            }
            let n = base + i * 12;
            for j in 0..7 {
                let v = (j as f32 + 0.3 + 0.6 * chance(n + j)) / 7.5;
                let along = v * STEPS as f32;
                let at = mix(spine[along as usize], spine[along as usize + 1], along.fract());
                self.star(n + j, plus(at, [0.0, 10.0 * (chance(n + j + 500) - 0.5)]), near + (far - near) * v, 2.0 + 2.2 * chance(n + j + 700), if j % 3 == 0 { PALE } else { colour }, out);
            }
            self.star(n + 8, spine[0], near, 5.6, PALE, out);
            self.star(n + 9, spine[5], near + 0.1, 5.2, colour, out);
            self.star(n + 10, spine[STEPS], far, 7.4 + 2.0 * k, GOLD, out);
            // Across to the feather before, so that the wing holds together in triangles.
            if let Some((&bone, &middle)) = inner.last().zip(outer.last()) {
                let (low, high) = if i % 2 == 0 { (bone, spine[5]) } else { (spine[0], middle) };
                self.thread(&[low, mix(low, high, 0.5), high], (near, near), 1.4, GOLD, 0.34, out);
                self.thread(&[middle, mix(middle, spine[9], 0.5), spine[9]], (near, far), 1.4, GOLD, 0.3, out);
            }
            inner.push(spine[0]);
            outer.push(spine[5]);
        }
        self.thread(&inner, (0.1, 0.65), 4.6, PALE, 0.95, out);
        self.thread(&outer, (0.25, 0.75), 1.7, GOLD, 0.5, out);
        // A line of stars over the front edge.
        for i in 0..22 {
            let k = i as f32 / 21.0;
            self.star(base + 400 + i, plus(bone(k), [0.0, -12.0 - 5.0 * (k * 9.0 + self.t * 2.0).sin()]), 0.1 + 0.55 * k, 2.6, WHITE, out);
        }
        for i in 0..5 {
            let k = i as f32 / 4.0;
            out.glow(self.place(bone(k)), 150.0 * self.unit, FIRE, 0.13 * self.shown(0.1 + 0.5 * k));
        }
    }

    fn body(&self, out: &mut Sprites) {
        // The left side from the tail up to the beak, and the right side back down from the crown.
        const FRONT: [Point; 8] = [[0.0, 104.0], [-30.0, 52.0], [-46.0, -6.0], [-38.0, -58.0], [-16.0, -98.0], [-6.0, -130.0], [-18.0, -158.0], [-34.0, -172.0]];
        const BACK: [Point; 8] = [[0.0, 104.0], [30.0, 54.0], [44.0, -4.0], [40.0, -56.0], [30.0, -100.0], [24.0, -138.0], [12.0, -176.0], [-14.0, -196.0]];
        const BEAK: [Point; 4] = [[-14.0, -196.0], [-40.0, -190.0], [-74.0, -168.0], [-34.0, -172.0]];
        // Smooth through every star.
        let round = |line: &[Point; 8]| -> Vec<Point> {
            (0..=42)
                .map(|step| {
                    let along = step as f32 / 6.0;
                    let (i, f) = ((along as isize).min(6), along - along.floor().min(6.0));
                    let p = |i: isize| line[i.clamp(0, 7) as usize];
                    let (a, b, c, d) = (p(i - 1), p(i), p(i + 1), p(i + 2));
                    let on = |x: usize| b[x] + 0.5 * f * (c[x] - a[x] + f * (2.0 * a[x] - 5.0 * b[x] + 4.0 * c[x] - d[x] + f * (3.0 * (b[x] - c[x]) + d[x] - a[x])));
                    [on(0), on(1)]
                })
                .collect()
        };
        out.glow(self.place([0.0, -20.0]), 170.0 * self.unit, GOLD, 0.34 * self.shown(0.0));
        for (n, line) in [(4000, &FRONT), (4100, &BACK)] {
            self.thread(&round(line), (0.0, 0.3), 3.6, GOLD, 0.95, out);
            for (i, &p) in line.iter().enumerate().skip(1) {
                self.star(n + i, p, 0.04 * i as f32, 7.0, PALE, out);
            }
        }
        self.thread(&BEAK, (0.3, 0.34), 3.2, PALE, 0.95, out);
        // Across from side to side, as a constellation is drawn.
        for i in 1..7 {
            let middle = mix(FRONT[i], BACK[i], 0.5);
            self.thread(&[FRONT[i], middle, BACK[i + 1]], (0.04 * i as f32, 0.04 * i as f32), 1.6, FIRE, 0.6, out);
            self.thread(&[BACK[i], middle, FRONT[i + 1]], (0.04 * i as f32, 0.04 * i as f32), 1.6, FIRE, 0.6, out);
            self.star(4200 + i, middle, 0.04 * i as f32, 5.2, GOLD, out);
        }
        for i in 0..80 {
            let k = chance(i + 4300) * 6.999;
            let across = |line: &[Point; 8]| mix(line[k as usize], line[k as usize + 1], k.fract());
            let at = mix(across(&FRONT), across(&BACK), 0.08 + 0.84 * chance(i + 4400));
            self.star(4500 + i, at, 0.04 * k, 1.8 + 2.4 * chance(i + 4600), if i % 3 == 0 { WHITE } else { PALE }, out);
        }
        self.star(4700, [-24.0, -183.0], 0.32, 6.0, AQUA, out);
        self.star(4701, BEAK[2], 0.34, 5.6, WHITE, out);
        // The crest sweeps back from the crown.
        for i in 0..5 {
            let k = i as f32 / 4.0;
            let sway = 0.08 * (self.t * 3.4 - k * 1.5).sin();
            let mut at = [-12.0 + 16.0 * k, -196.0 + 12.0 * k];
            let mut path = vec![at];
            for j in 0..8 {
                let (sin, cos) = (-1.45 + 1.1 * k + sway + 0.1 * j as f32).sin_cos();
                let step = 14.5 - 3.0 * (k - 0.4).abs();
                at = plus(at, [cos * step, sin * step]);
                path.push(at);
            }
            self.thread(&path, (0.32, 0.45), 2.4, if i % 2 == 0 { GOLD } else { FIRE }, 0.9, out);
            self.star(4710 + i, path[4], 0.4, 3.0, PALE, out);
            self.star(4720 + i, at, 0.45, 6.2, GOLD, out);
        }
    }
}

impl Bay {
    pub(super) fn phoenix(&self, t: f32, out: &mut Sprites) {
        if !(BORN..GONE + 0.8).contains(&t) {
            return;
        }
        let route = |t: f32| -> (Point, f32) {
            let up = smooth(t, BORN + 0.2, BORN + 2.0);
            let away = smooth(t, 26.4, 28.3);
            let space = mix([0.5, 0.62], [0.5, 0.48], up);
            let float = [0.012 * (t * 1.7).sin(), 0.012 * (t * 2.3).cos()];
            // Round the penguin from behind it and in over the town.
            let k = ((t - 27.2) / (GONE - 27.2)).clamp(0.0, 1.0);
            let k = k * k * (3.0 - 2.0 * k) * 0.6 + k * 0.4;
            let curve = |a: f32, b: f32, c: f32, d: f32| {
                let s = 1.0 - k;
                a * s * s * s + 3.0 * b * s * s * k + 3.0 * c * s * k * k + d * k * k * k
            };
            let bay = [curve(0.78, 0.66, -0.12, 0.27), curve(0.12, 0.62, 0.62, 0.33)];
            let at = mix(plus(space, float), bay, away);
            let size = (0.4 + 0.6 * up) * (1.0 - 0.7 * away) * (1.0 - 0.6 * smooth(t, GONE - 0.5, GONE));
            (self.at(at), size)
        };
        let (at, size) = route(t.min(GONE));
        let scale = out.scale;
        let born = t - BORN;
        // The one star left in the dark, and the ring it sends out as it breaks.
        out.glow(at, self.height * 0.8, FIRE, 0.6 * (-born * 1.9).exp());
        out.glow(at, self.height * 0.22, WHITE, 1.3 * (-born * 4.0).exp());
        if born < 0.9 {
            let ring: Vec<Joint> = (0..=96)
                .map(|i| {
                    let angle = i as f32 / 96.0 * TAU;
                    let far = self.height * 0.75 * (1.0 - (1.0 - born / 0.9).powi(3));
                    Joint { at: plus(at, [angle.cos() * far, angle.sin() * far]), wide: (3.0 + 22.0 * born) * scale, colour: tint(PALE, GOLD, born), power: 0.5 * (1.0 - born / 0.9).powi(2) }
                })
                .collect();
            out.trail(&ring);
        }
        // The embers it leaves behind.
        for i in 0..560 {
            let when = BORN + 0.6 + (GONE - BORN - 0.6) * i as f32 / 560.0;
            let age = t - when;
            let life = 0.6 + 1.1 * chance(i + 800);
            if !(0.0..life).contains(&age) {
                continue;
            }
            let (from, size) = route(when);
            let spread = (60.0 + 420.0 * size) * scale;
            let side = chance(i + 1) - 0.5;
            let drift = |age: f32| {
                let curl = 10.0 * (age * 6.0 + i as f32).sin() * scale;
                plus(from, [side * spread * (1.0 + age) + curl, (chance(i + 2) - 0.45) * spread * 0.4 + 120.0 * age * age * scale])
            };
            let shine = (1.0 - age / life) * (0.75 + 0.25 * (age * 30.0 + i as f32 * TAU * 0.37).sin());
            let colour = tint(WHITE, FIRE, age / life);
            out.streak(drift(age), drift((age - 0.05).max(0.0)), 1.3, colour, 0.7 * shine);
            out.spark(drift(age), (5.0 + 6.0 * chance(i + 3)) * scale, colour, shine);
        }
        if t > GONE {
            return;
        }
        let (before, _) = route(t - 0.05);
        let lean = ((at[0] - before[0]) / self.height * 7.0).clamp(-0.6, 0.6) * smooth(t, 26.2, 27.2);
        let bird = Bird { at, lean, unit: 0.8 * scale * size * (1.0 + 0.04 * smooth(t, 22.6, 26.0)), t };
        let beat = born * (5.0 + 3.6 * smooth(t, 26.0, 27.5)) - 1.2;
        out.glow(at, 420.0 * bird.unit, FIRE, 0.22 * bird.shown(0.2));
        out.glow(at, 210.0 * bird.unit, GOLD, 0.2 * bird.shown(0.0));
        bird.tail(out);
        bird.wing(-1.0, beat, out);
        bird.wing(1.0, beat, out);
        bird.body(out);
        self.reflect(t, 9000, at[0], GOLD, 0.8 * smooth(t, 27.0, 28.0), out);
    }
}
