//! The New Year: how long is left on December 31 by the player's own clock, and the show the launcher plays at midnight.
//!
//! Everything in the show follows from one time in seconds, 0 at midnight. The interface draws the bay, the penguin and
//! the words from [`NewYearFrame`]; the fireworks, the light and the sky above the bay come from the graphics card, as a
//! picture the interface lays over the bay.

use std::cell::{Cell, RefCell};
use std::f32::consts::{PI, TAU};
use std::time::{Duration, Instant};

use pengvin_gui::slint::{self, ComponentHandle};
use pengvin_gui::{App as Ui, AppWindow, Ink, NewYear, NewYearFrame, Page};

mod light;
mod phoenix;
mod sound;

use light::{Joint, Light, Sky, Sprites};
use sound::Sound;

/// The show's last seconds of the old year.
pub const COUNTDOWN: f32 = 10.0;
/// Where the show starts for a player who was away at midnight.
pub const LATE: f32 = -1.6;
const END: f32 = 38.0;
const SKIP: f32 = 0.4;
/// How far up the camera looks when it leaves the bay, in window heights.
const SPACE: f32 = 1.9;
/// The launcher's top bar, `Ink.header-height`.
const HEADER: f32 = 64.0;

/// The seconds left in the year by the local clock, on December 31 only.
pub fn seconds_left() -> Option<f32> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?;
    let today = now.as_secs() as libc::time_t;
    // SAFETY: a zeroed tm is valid, localtime_r fills it from a valid time and mktime reads it.
    let midnight = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&today, &mut tm);
        if (tm.tm_mon, tm.tm_mday) != (11, 31) {
            return None;
        }
        (tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec, tm.tm_isdst) = (32, 0, 0, 0, -1);
        libc::mktime(&mut tm)
    };
    Some((midnight - today) as f32 - now.subsec_nanos() as f32 / 1e9)
}

#[derive(Default)]
pub struct Show {
    /// When the show's time was 0, so a slow frame never slows it down.
    midnight: Cell<Option<Instant>>,
    from: Cell<f32>,
    skipped: Cell<Option<Instant>>,
    light: RefCell<Option<Light>>,
    sound: RefCell<Option<Sound>>,
    /// The graphics card could not draw it: the home page keeps its still picture.
    failed: Cell<bool>,
}

impl Show {
    pub fn running(&self) -> bool {
        self.midnight.get().is_some()
    }

    /// Starts the show at `from` seconds, below 0 before midnight.
    pub fn begin(&self, ui: &AppWindow, from: f32) {
        if self.running() || self.failed.get() || ui.global::<Ink>().get_by_processor() {
            return;
        }
        let now = Instant::now();
        self.midnight.set(if from < 0.0 { Some(now + Duration::from_secs_f32(-from)) } else { now.checked_sub(Duration::from_secs_f32(from)) });
        if ui.global::<NewYear>().get_sound() {
            self.sound.replace(self.midnight.get().map(Sound::start));
        }
        self.from.set(from);
        self.skipped.set(None);
        let shown = ui.global::<NewYear>();
        shown.set_frame(NewYearFrame { zoom: 1.0, ..Default::default() });
        shown.set_showing(true);
        ui.window().request_redraw();
    }

    pub fn skip(&self) {
        if self.running() && self.skipped.get().is_none() {
            self.skipped.set(Some(Instant::now()));
            self.sound.take();
        }
    }

    pub fn end(&self, ui: &AppWindow) {
        if self.midnight.take().is_some() {
            ui.global::<NewYear>().set_showing(false);
            self.sound.take();
        }
    }

    /// Prepares the next frame, just before the window is drawn: the show's while it runs, and otherwise the fireworks over
    /// the home page. Whether the show is over.
    pub fn paint(&self, state: &slint::RenderingState, api: &slint::GraphicsAPI<'_>, ui: &AppWindow) -> bool {
        match state {
            slint::RenderingState::BeforeRendering => {}
            slint::RenderingState::RenderingTeardown => {
                self.put_out(api, ui);
                return self.running();
            }
            _ => return false,
        }
        let ink = ui.global::<Ink>();
        let shown = ui.global::<NewYear>();
        let app = ui.global::<Ui>();
        let size = ui.window().size();
        let scale = ui.window().scale_factor();
        let (width, height) = (size.width as f32 / scale, size.height as f32 / scale);
        let Some(midnight) = self.midnight.get() else {
            if ink.get_gala() <= 0.0 || !ink.get_fireworks() || !ink.get_motion() || ink.get_by_processor() || app.get_page() != Page::Home || app.get_title_running() {
                self.put_out(api, ui);
            } else if ink.get_focused() && !self.failed.get() {
                // The page is shorter under a notice.
                let bay = Bay::new(width, HEADER + shown.get_bay_height(), false);
                let mut sprites = Sprites::new(height / 900.0);
                bay.home(ink.get_clock(), &mut sprites);
                let lit = self.draw(api, ui, &bay.sky(LATE), &sprites, (width, height));
                shown.set_live(lit);
            }
            return false;
        };
        let now = Instant::now();
        let t = if now < midnight { -(midnight - now).as_secs_f32() } else { (now - midnight).as_secs_f32() };
        let skipped = self.skipped.get().map_or(0.0, |at| (now - at).as_secs_f32() / SKIP);
        if t >= END || skipped >= 1.0 {
            return true;
        }
        let bay = Bay::new(width, height, self.from.get() < LATE);
        let mut frame = bay.frame(t);
        frame.shown = smooth(t, self.from.get(), self.from.get() + 1.0).min(1.0 - smooth(t, END - 1.6, END)).min(1.0 - skipped);
        let mut sprites = Sprites::new(height / 900.0);
        bay.light(t, &mut sprites);
        if !self.draw(api, ui, &bay.sky(t), &sprites, (width, height)) {
            return true;
        }
        shown.set_frame(frame);
        ui.window().request_redraw();
        false
    }

    /// Whether the graphics card drew the picture.
    fn draw(&self, api: &slint::GraphicsAPI<'_>, ui: &AppWindow, sky: &Sky, sprites: &Sprites, space: (f32, f32)) -> bool {
        let mut light = self.light.borrow_mut();
        if light.is_none() && !self.failed.get() {
            match Light::new(api) {
                Ok(new) => *light = Some(new),
                Err(why) => {
                    tracing::warn!(%why, "new year fireworks left out");
                    self.failed.set(true);
                }
            }
        }
        let size = ui.window().size();
        let picture = light.as_mut().and_then(|light| light.draw(sky, sprites, (size.width, size.height), space));
        let drawn = picture.is_some();
        if let Some(picture) = picture {
            ui.global::<NewYear>().set_light(picture);
        }
        drawn
    }

    /// Gives back what the graphics card holds, once the interface no longer shows it.
    fn put_out(&self, api: &slint::GraphicsAPI<'_>, ui: &AppWindow) {
        if let Some(light) = self.light.borrow_mut().take() {
            let shown = ui.global::<NewYear>();
            shown.set_live(false);
            shown.set_light(slint::Image::default());
            light.destroy(api);
        }
    }
}

type Point = [f32; 2];
type Colour = [f32; 3];

const GOLD: Colour = [1.0, 0.62, 0.2];
const PALE: Colour = [1.0, 0.82, 0.46];
const WHITE: Colour = [1.0, 0.95, 0.8];
const AQUA: Colour = [0.22, 0.86, 1.0];
const ROSE: Colour = [1.0, 0.28, 0.45];
const LILAC: Colour = [0.66, 0.36, 1.0];
const MINT: Colour = [0.22, 1.0, 0.66];
const FIRE: Colour = [1.0, 0.45, 0.1];

/// 0 at `from` to 1 at `to`, slow at both ends.
fn smooth(t: f32, from: f32, to: f32) -> f32 {
    let k = ((t - from) / (to - from)).clamp(0.0, 1.0);
    k * k * (3.0 - 2.0 * k)
}

/// The same number between 0 and 1 for the same `n`, scattered over all of them.
fn chance(n: usize) -> f32 {
    let mut v = (n as u32).wrapping_add(0x9e37_79b9);
    for _ in 0..2 {
        v = ((v >> 16) ^ v).wrapping_mul(0x045d_9f3b);
    }
    ((v >> 16) ^ v) as f32 / u32::MAX as f32
}

fn mix(a: Point, b: Point, k: f32) -> Point {
    [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k]
}

fn tint(a: Colour, b: Colour, k: f32) -> Colour {
    [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k, a[2] + (b[2] - a[2]) * k]
}

fn turned([x, y]: Point, angle: f32) -> Point {
    let (sin, cos) = angle.sin_cos();
    [x * cos - y * sin, x * sin + y * cos]
}

fn plus(a: Point, b: Point) -> Point {
    [a[0] + b[0], a[1] + b[1]]
}

/// What the cannon fires: when, when it arrives, where to in parts of the window, and its colour.
struct Shot {
    at: f32,
    opens: f32,
    to: Point,
    colour: Colour,
}

/// The middle of the sky the penguin leaves free: the countdown and the year.
const STAGE: Point = [0.27, 0.33];
/// The first opens over the bay. The others climb straight to space, where each becomes a constellation.
const SHOTS: [Shot; 4] = [
    Shot { at: -0.62, opens: 0.0, to: STAGE, colour: PALE },
    Shot { at: 7.1, opens: 11.2, to: [0.22, 0.42], colour: AQUA },
    Shot { at: 7.9, opens: 12.3, to: [0.5, 0.42], colour: ROSE },
    Shot { at: 8.7, opens: 13.4, to: [0.78, 0.42], colour: GOLD },
];

#[derive(Clone, Copy, PartialEq)]
enum Style {
    Peony,
    /// An open flower with a second one inside it.
    Double,
    Ring,
    /// Long golden threads that hang.
    Willow,
}

struct Burst {
    at: f32,
    to: Point,
    radius: f32,
    colour: Colour,
    style: Style,
}

/// The fireworks around the cannon's own, `n` counting through them.
fn bursts() -> impl Iterator<Item = (usize, Burst)> {
    // From, to and how far apart; the last run is the grand finale.
    [(1.2, 6.6, 0.55), (7.4, 10.4, 1.5), (28.6, 36.0, 0.2)].into_iter().enumerate().flat_map(|(run, (from, to, every))| {
        let count = ((to - from) / every) as usize;
        (0..count).map(move |i| {
            let n = run * 100 + i;
            let r = |k: usize| chance(n * 17 + k);
            // Right of the penguin, or in the gap between it and the words; the finale fills the sky's edges too.
            let x = match i % 5 {
                0 | 2 => 0.8 + 0.17 * r(1),
                1 => 0.5 + 0.09 * r(1),
                3 if run != 1 => 0.03 + 0.07 * r(1),
                _ => 0.62 + 0.3 * r(1),
            };
            let style = match (r(2) * 5.0) as u32 {
                0 => Style::Ring,
                1 => Style::Double,
                2 if run == 2 => Style::Willow,
                3 => Style::Willow,
                _ => Style::Peony,
            };
            let colour = if style == Style::Willow { GOLD } else { [PALE, AQUA, ROSE, GOLD, LILAC, MINT, PALE][(r(3) * 6.99) as usize] };
            let size = if run == 1 { 0.075 } else { 0.1 };
            let y = if x > 0.6 && x < 0.8 { 0.05 + 0.06 * r(4) } else { 0.1 + 0.24 * r(4) };
            (n, Burst { at: from + every * (i as f32 + 0.6 * r(5)), to: [x, y], radius: size + 0.075 * r(6), colour, style })
        })
    })
}

/// Strokes that draw a shape between -1 and 1.
type Strokes = Vec<Vec<Point>>;

fn arc(centre: Point, radius: Point, from: f32, to: f32) -> Vec<Point> {
    (0..=14).map(|i| {
        let angle = (from + (to - from) * i as f32 / 14.0).to_radians();
        [centre[0] + radius[0] * angle.cos(), centre[1] + radius[1] * angle.sin()]
    }).collect()
}

/// A digit in a box 1.2 wide and 2 high.
fn digit(value: u32) -> Strokes {
    match value {
        0 => vec![arc([0.0, 0.0], [0.6, 1.0], -90.0, 270.0)],
        1 => vec![vec![[-0.34, -0.62], [0.08, -1.0], [0.08, 1.0]]],
        2 => {
            let mut top = arc([0.0, -0.42], [0.58, 0.58], -190.0, 35.0);
            top.extend([[-0.6, 1.0], [0.62, 1.0]]);
            vec![top]
        }
        3 => vec![arc([-0.02, -0.5], [0.54, 0.5], -160.0, 90.0), arc([-0.02, 0.5], [0.6, 0.5], -90.0, 160.0)],
        4 => vec![vec![[0.3, 1.0], [0.3, -1.0], [-0.62, 0.42], [0.62, 0.42]]],
        5 => {
            let mut stroke = vec![[0.54, -1.0], [-0.42, -1.0], [-0.52, -0.12]];
            stroke.extend(arc([0.0, 0.36], [0.6, 0.64], -140.0, 150.0));
            vec![stroke]
        }
        6 => vec![arc([0.0, 0.38], [0.58, 0.62], 0.0, 360.0), vec![[-0.58, 0.38], [-0.4, -0.4], [0.3, -1.0]]],
        7 => vec![vec![[-0.6, -1.0], [0.6, -1.0], [-0.16, 1.0]]],
        8 => vec![arc([0.0, -0.52], [0.48, 0.48], 0.0, 360.0), arc([0.0, 0.48], [0.6, 0.52], 0.0, 360.0)],
        _ => vec![arc([0.0, -0.38], [0.58, 0.62], 0.0, 360.0), vec![[0.58, -0.38], [0.4, 0.4], [-0.3, 1.0]]],
    }
}

/// The three constellations: code, a heart and a penguin.
fn constellation(which: usize) -> (Strokes, Colour) {
    match which {
        0 => (vec![vec![[-0.48, -0.55], [-1.05, 0.0], [-0.48, 0.55]], vec![[0.24, -0.86], [-0.24, 0.86]], vec![[0.48, -0.55], [1.05, 0.0], [0.48, 0.55]]], AQUA),
        1 => (
            vec![
                vec![[0.0, 0.92], [-0.84, 0.14], [-0.97, -0.28], [-0.79, -0.7], [-0.39, -0.83], [0.0, -0.53], [0.39, -0.83], [0.79, -0.7], [0.97, -0.28], [0.84, 0.14], [0.0, 0.92]],
                vec![[-0.84, 0.14], [-0.44, -0.11], [0.0, -0.53], [0.44, -0.11], [0.84, 0.14]],
                vec![[-0.44, -0.11], [0.0, 0.92], [0.44, -0.11], [-0.44, -0.11]],
            ],
            ROSE,
        ),
        _ => (
            vec![
                vec![[-0.96, -0.63], [-0.4, -0.78], [-0.04, -1.01], [0.41, -0.93], [0.68, -0.49], [0.63, -0.05], [0.93, 0.61], [0.5, 0.38], [0.46, 0.77], [0.63, 0.92], [-0.53, 0.92], [-0.3, 0.72], [-0.46, 0.26], [-0.77, 0.52], [-0.45, -0.15], [-0.37, -0.45], [-0.96, -0.63]],
                vec![[-0.37, -0.45], [-0.01, -0.66], [0.35, -0.45], [0.04, -0.14], [-0.37, -0.45]],
                vec![[0.04, -0.14], [-0.18, 0.28], [-0.04, 0.7], [0.46, 0.77]],
            ],
            GOLD,
        ),
    }
}

/// The window's measures, and where things stand in it.
struct Bay {
    width: f32,
    height: f32,
    /// One of the penguin picture's own units.
    art: f32,
    /// The middle of the cannon's breech, and the penguin's feet.
    breech: Point,
    feet: Point,
    /// The bay picture's unit and its corner.
    unit: f32,
    corner: Point,
    /// Whether the show began before midnight, with seconds to count.
    counting: bool,
}

impl Bay {
    /// The same measures as `NewYearShow` in new-year.slint.
    fn new(width: f32, height: f32, counting: bool) -> Self {
        const EDGE: f32 = 24.0;
        let page = height - HEADER;
        let art_height = (page * 0.81).min(width * 0.56).round();
        let art = art_height / 1274.0;
        let x = (width - art_height * 1860.0 / 1274.0 - EDGE).round();
        let y = HEADER + (page - art_height - EDGE).round();
        let at = |u: f32, v: f32| [x + (u - 480.0) * art, y + (v - 78.0) * art];
        let unit = (width / 1581.0).max(page / 923.0);
        Self { width, height, art, breech: at(1240.0, 900.0), feet: at(1370.0, 1352.0), unit, corner: [width - 1581.0 * unit, height - 923.0 * unit], counting }
    }

    fn at(&self, part: Point) -> Point {
        [part[0] * self.width, part[1] * self.height]
    }

    fn rise(t: f32) -> f32 {
        SPACE * (smooth(t, 9.0, 11.5) - smooth(t, 26.2, 28.6))
    }

    fn zoom(t: f32) -> f32 {
        1.0 + 0.13 * (smooth(t, -5.0, -1.0) - smooth(t, 1.0, 4.5)) + 0.07 * (smooth(t, 5.6, 7.0) - smooth(t, 9.2, 11.0)) + 0.06 * (smooth(t, 29.5, 33.0) - smooth(t, 34.5, 37.0))
    }

    /// Where the camera shows a place in the bay.
    fn seen(&self, at: Point, t: f32) -> Point {
        let (zoom, about) = (Self::zoom(t), [self.width * 0.5, self.height * 0.62]);
        [about[0] + (at[0] - about[0]) * zoom, about[1] + (at[1] - about[1]) * zoom + Self::rise(t) * self.height]
    }

    fn aim_at(&self, shot: usize) -> f32 {
        if shot > 0 {
            return 56.0 + 8.0 * shot as f32;
        }
        let to = self.at(SHOTS[shot].to);
        (self.breech[1] - to[1]).atan2(self.breech[0] - to[0]).to_degrees()
    }

    fn aim(&self, t: f32) -> f32 {
        let mut aim = 24.0;
        for (i, shot) in SHOTS.iter().enumerate() {
            aim += (self.aim_at(i) - aim) * smooth(t, shot.at - 1.0, shot.at - 0.15);
        }
        aim + (36.0 - aim) * smooth(t, 12.0, 14.0) + 0.7 * (t * 1.7).sin()
    }

    /// How hard the cannon kicks, 1 as it fires.
    fn recoil(t: f32) -> f32 {
        SHOTS.iter().filter(|shot| t >= shot.at).map(|shot| (-(t - shot.at) * 5.5).exp()).sum()
    }

    fn lean(t: f32) -> f32 {
        let kick: f32 = SHOTS.iter().map(|shot| t - shot.at).filter(|&dt| dt > 0.0).map(|dt| (-dt * 3.2).exp() * (dt * 11.0).sin()).sum();
        3.2 * kick + 0.5 * (t * 2.1).sin() * smooth(t, -7.0, -5.0) * (1.0 - smooth(t, 35.0, 37.0))
    }

    fn cannon(t: f32) -> f32 {
        smooth(t, -6.2, -4.0).max(smooth(t, LATE - 0.2, -0.9)) * (1.0 - smooth(t, 34.6, 36.2))
    }

    /// The cannon's mouth, as the camera shows it.
    fn mouth(&self, t: f32) -> Point {
        let aim = self.aim(t).to_radians();
        let reach = (418.0 - 60.0 * Self::recoil(t)) * self.art;
        let [x, y] = plus(self.breech, [-reach * aim.cos(), -reach * aim.sin()]);
        let leaned = turned([x - self.feet[0], y - self.feet[1]], Self::lean(t).to_radians());
        self.seen(plus(self.feet, leaned), t)
    }

    fn frame(&self, t: f32) -> NewYearFrame {
        let left = -t;
        let into = left.ceil() - left;
        let name = |i: usize| {
            let at = SHOTS[i + 1].opens + 0.7;
            smooth(t, at, at + 0.9) * (1.0 - smooth(t, 18.9, 19.6))
        };
        NewYearFrame {
            shown: 1.0,
            zoom: Self::zoom(t),
            rise: Self::rise(t),
            lean: Self::lean(t),
            cannon: Self::cannon(t),
            aim: self.aim(t),
            recoil: 60.0 * Self::recoil(t),
            count: left.ceil().max(0.0) as i32,
            count_shown: if self.counting && (-COUNTDOWN..0.0).contains(&t) { smooth(into, 0.0, 0.09) * (1.0 - smooth(into, 0.8, 0.99)) } else { 0.0 },
            count_size: 1.0 + 0.35 * (-into * 11.0).exp(),
            greeting: smooth(t, 0.7, 1.5) * (1.0 - smooth(t, 6.2, 6.9)) + smooth(t, 31.0, 31.8) * (1.0 - smooth(t, 36.2, 37.0)),
            farewell: smooth(t, 31.8, 32.6) * (1.0 - smooth(t, 36.2, 37.0)),
            thanks: smooth(t, 11.0, 12.0) * (1.0 - smooth(t, 18.9, 19.6)),
            developers: name(0),
            supporters: name(1),
            players: name(2),
        }
    }

    fn sky(&self, t: f32) -> Sky {
        Sky {
            time: t + 20.0,
            rise: Self::rise(t) / SPACE,
            top: self.corner[1] + Self::rise(t) * self.height,
            earth: smooth(t, 10.4, 12.8) * (1.0 - smooth(t, 26.4, 27.8)),
            dawn: smooth(t, 15.0, 21.5) * (1.0 - 0.25 * smooth(t, 21.6, 23.0)) * (1.0 - smooth(t, 26.8, 28.0)),
        }
    }

    /// The fireworks over the home page, where its still picture has them. Each comes back near its place for as long as
    /// `clock` runs.
    fn home(&self, clock: f32, out: &mut Sprites) {
        for (i, (x, y, radius, period, start)) in
            [(585.0, 250.0, 118.0, 7.0, 2.0), (1397.0, 150.0, 170.0, 8.0, 0.4), (1231.0, 374.0, 66.0, 6.0, 3.6), (800.0, 120.0, 84.0, 9.0, 5.0)].into_iter().enumerate()
        {
            let turn = ((clock + start) / period).floor();
            let n = 500 + i + 4 * (turn as usize % 97);
            let r = |k: usize| chance(n * 23 + k) - 0.5;
            let to = [self.corner[0] + (x + r(0) * radius * 0.9) * self.unit, self.corner[1] + (y + r(1) * radius * 0.5) * self.unit];
            let style = [Style::Willow, Style::Peony, Style::Willow, Style::Double][n / 4 % 4];
            // Long before midnight, where the camera rests.
            let at = -100.0;
            let burst = Burst {
                at,
                to: [to[0] / self.width, to[1] / self.height],
                radius: radius * (1.0 + 0.3 * r(2)) * self.unit / self.height,
                colour: if style == Style::Willow { GOLD } else { PALE },
                style,
            };
            self.burst(at + clock + start - turn * period - 1.0, n, &burst, out);
        }
    }

    /// Everything that glows at `t`.
    fn light(&self, t: f32, out: &mut Sprites) {
        let in_bay = Self::rise(t) < 0.9;
        if in_bay {
            self.stars(t, out);
            self.countdown(t, out);
            self.gather(t, out);
            for (n, burst) in bursts() {
                self.burst(t, n, &burst, out);
            }
            self.year(t, 0.0, 6.3, out);
            self.year(t, 30.7, 36.0, out);
            self.reflect_town(t, out);
        }
        self.shell(t, 0, out);
        // A breath of darkness before the phoenix is born.
        let dark = 0.45 * smooth(t, 19.9, 20.4) * (1.0 - smooth(t, 20.7, 21.4));
        if dark > 0.0 {
            out.disc(self.at([0.5, 0.5]), self.width.max(self.height) * 2.0, WHITE, 0.0, dark);
        }
        for which in 0..3 {
            self.climb(t, which + 1, out);
            self.constellation(t, which, out);
        }
        self.phoenix(t, out);
        self.muzzle(t, out);
    }

    /// A ring of sixty marks around the last seconds, one going out at a time.
    fn countdown(&self, t: f32, out: &mut Sprites) {
        let shown = smooth(t, -COUNTDOWN, -COUNTDOWN + 0.8) * (1.0 - smooth(t, -0.12, 0.0));
        if t >= 0.0 || shown <= 0.0 || !self.counting {
            return;
        }
        let centre = self.at(STAGE);
        let radius = self.height * 0.17;
        let into = (-t).ceil() + t;
        out.glow(centre, radius * 1.7, GOLD, 0.16 * shown * (1.0 + (-into * 5.0).exp()));
        for i in 0..60 {
            let angle = i as f32 / 60.0 * TAU - PI / 2.0;
            let out_from = radius * if i % 5 == 0 { 0.9 } else { 0.95 };
            let [sin, cos] = [angle.sin(), angle.cos()];
            let lit = if i as f32 / 60.0 > into { 1.4 } else { 0.28 };
            out.line(plus(centre, [cos * out_from, sin * out_from]), plus(centre, [cos * radius, sin * radius]), if i % 5 == 0 { 2.4 } else { 1.5 }, PALE, lit * shown);
        }
        let angle = into * TAU - PI / 2.0;
        let tip = plus(centre, [angle.cos() * radius, angle.sin() * radius]);
        out.glow(tip, 26.0 * out.scale, GOLD, 0.8 * shown);
        out.star(tip, 15.0 * out.scale, WHITE, shown);
        // The ring the second sends out as it falls.
        let wave = radius * (1.0 + into * 0.75);
        for i in 0..90 {
            let angle = i as f32 / 90.0 * TAU;
            out.glow(plus(centre, [angle.cos() * wave, angle.sin() * wave]), 5.0 * out.scale, PALE, 0.5 * shown * (1.0 - into).powi(3));
        }
    }

    /// Sparks drawn into the cannon before it fires.
    fn gather(&self, t: f32, out: &mut Sprites) {
        for shot in &SHOTS {
            let long = 0.8;
            let k = (t - shot.at + long) / long;
            if !(0.0..1.0).contains(&k) {
                continue;
            }
            let mouth = self.mouth(t);
            out.glow(mouth, (30.0 + 60.0 * k) * out.scale, shot.colour, 0.8 * k * k);
            for j in 0..80 {
                let own = (k * 1.5 - chance(j + 40) * 0.5).clamp(0.0, 1.0);
                if own <= 0.0 || own >= 1.0 {
                    continue;
                }
                let angle = chance(j) * TAU + own * 2.6;
                let far = (1.0 - own).powf(1.4) * (90.0 + 150.0 * chance(j + 90)) * out.scale;
                let at = plus(mouth, [angle.cos() * far, angle.sin() * far]);
                out.streak(at, plus(mouth, [(angle - 0.12).cos() * far * 1.16, (angle - 0.12).sin() * far * 1.16]), 1.8, tint(shot.colour, WHITE, 0.4), own.min(1.0) * 0.9);
            }
        }
    }

    fn muzzle(&self, t: f32, out: &mut Sprites) {
        for shot in &SHOTS {
            let dt = t - shot.at;
            if !(0.0..0.9).contains(&dt) {
                continue;
            }
            let (mouth, aim) = (self.mouth(shot.at + 0.001), self.aim(shot.at).to_radians());
            let mouth = plus(mouth, [0.0, (Self::rise(t) - Self::rise(shot.at)) * self.height]);
            for i in 0..14 {
                let angle = aim + (chance(i + 57) - 0.5) * 0.9;
                let far = (60.0 + 190.0 * chance(i + 51)) * (1.0 - (-dt * 3.0).exp()) * out.scale;
                let at = plus(mouth, [-angle.cos() * far, -angle.sin() * far - 26.0 * dt * out.scale]);
                let lit = tint([0.34, 0.42, 0.62], shot.colour, (-dt * 5.0).exp());
                out.glow(at, (26.0 + 90.0 * dt + 30.0 * chance(i + 53)) * out.scale, lit, 0.2 * (1.0 - dt / 0.9).powi(2));
            }
            out.glow(mouth, 190.0 * out.scale, shot.colour, 1.1 * (-dt * 9.0).exp());
            out.glow(mouth, 70.0 * out.scale, WHITE, 1.6 * (-dt * 13.0).exp());
            for i in 0..90 {
                let life = 0.25 + 0.6 * chance(i + 3);
                let k = dt / life;
                if k >= 1.0 {
                    continue;
                }
                let angle = aim + (chance(i + 7) - 0.5) * 1.3;
                let far = (70.0 + 230.0 * chance(i + 11)) * out.scale;
                let place = |k: f32| plus(mouth, [-angle.cos() * far * (1.0 - (-k * 2.4).exp()), -angle.sin() * far * (1.0 - (-k * 2.4).exp()) + 70.0 * out.scale * k * k]);
                out.streak(place(k), place((k - 0.14).max(0.0)), 2.2, if i % 3 == 0 { WHITE } else { shot.colour }, 1.0 - k);
            }
        }
    }

    /// Where a shell is, 0 at the cannon to 1 where it opens.
    fn flight(&self, shot: usize, k: f32) -> Point {
        let from = self.mouth(SHOTS[shot].at);
        let k = 1.0 - (1.0 - k).powf(1.35);
        let straight = mix(from, self.at(SHOTS[shot].to), k);
        plus(straight, [0.0, -0.07 * self.height * 4.0 * k * (1.0 - k)])
    }

    fn shell(&self, t: f32, i: usize, out: &mut Sprites) {
        let shot = &SHOTS[i];
        let (dt, long) = (t - shot.at, shot.opens - shot.at);
        if dt < 0.0 || dt > long + 0.6 {
            return;
        }
        let mut path = Vec::with_capacity(40);
        for j in 0..40 {
            let k = (dt - j as f32 * 0.009) / long;
            if !(0.0..=1.0).contains(&k) {
                continue;
            }
            let at = self.flight(i, k);
            let left = (1.0 - j as f32 / 40.0).powi(2);
            path.push(Joint { at, wide: (1.0 + 4.0 * left) * out.scale.max(1.0), colour: tint(shot.colour, WHITE, 0.6), power: 0.8 * left });
            out.glow(at, (10.0 + 20.0 * left) * out.scale, shot.colour, 0.16 * left);
        }
        out.trail(&path);
        for j in 0..110 {
            let k = chance(j + 501);
            let age = dt - k * long;
            if !(0.0..0.6).contains(&age) {
                continue;
            }
            let off = [(chance(j + 21) - 0.5) * 130.0 * age * out.scale, ((chance(j + 133) - 0.5) * 130.0 * age + 110.0 * age * age) * out.scale];
            out.spark(plus(self.flight(i, k), off), (4.0 + 4.0 * chance(j)) * out.scale, if j % 3 == 0 { shot.colour } else { WHITE }, (1.0 - age / 0.6).powi(2));
        }
        if dt < long {
            let at = self.flight(i, dt / long);
            out.glow(at, 60.0 * out.scale, shot.colour, 0.6);
            out.star(at, 20.0 * out.scale, WHITE, 1.0);
        }
    }

    fn burst(&self, t: f32, n: usize, burst: &Burst, out: &mut Sprites) {
        let dt = t - burst.at;
        let climb = 0.95;
        if dt < -climb || dt > 3.6 {
            return;
        }
        // The camera nears the bay, but the sky is far away: only its own turn of the head moves it.
        let shift = [0.0, Self::rise(t) * self.height];
        let centre = plus(self.at(burst.to), shift);
        let scale = out.scale;
        if dt < 0.12 {
            let from = [centre[0] + (chance(n + 5) - 0.5) * 120.0 * scale, self.height * 0.72 + shift[1]];
            let place = |k: f32| plus(mix(from, centre, 1.0 - (1.0 - k) * (1.0 - k)), [(k * 14.0).sin() * 3.0 * scale * (1.0 - k), 0.0]);
            let k = 1.0 + dt / climb;
            for j in 0..12 {
                let (a, b) = (k - j as f32 * 0.018, k - (j + 1) as f32 * 0.018);
                if b > 0.0 && a <= 1.0 {
                    out.line(place(a), place(b), 2.6 * (1.0 - j as f32 / 12.0) + 0.6, PALE, 0.7 * (1.0 - j as f32 / 12.0).powi(2) * smooth(k, 0.0, 0.25));
                }
            }
            if k <= 1.0 {
                out.glow(place(k), 15.0 * scale, GOLD, 0.6 * smooth(k, 0.0, 0.25));
            }
        }
        if dt < 0.0 {
            return;
        }
        let radius = burst.radius * self.height;
        let flash = (-dt * 8.0).exp();
        out.glow(centre, radius * 1.9, burst.colour, 0.42 * flash + 0.13 * (-dt * 1.3).exp());
        out.glow(centre, 34.0 * scale, WHITE, 1.6 * flash);
        // Its smoke drifts off, lit by what still burns.
        let smoke = smooth(dt, 0.15, 0.9) * (1.0 - dt / 3.6);
        for i in 0..7 {
            let angle = i as f32 * 2.4 + chance(n + i) * TAU;
            let far = radius * (0.25 + 0.5 * chance(n * 3 + i));
            let at = plus(centre, [angle.cos() * far + 16.0 * dt * scale, angle.sin() * far * 0.8 + 6.0 * dt * scale]);
            out.glow(at, radius * (0.5 + 0.14 * dt), tint([0.3, 0.38, 0.58], burst.colour, 0.5 * (-dt * 1.1).exp()), 0.055 * smoke);
        }
        // A small one is far away: fewer and finer sparks.
        let near = (burst.radius / 0.15).clamp(0.45, 1.0);
        let scale = scale * near.sqrt();
        let count = match burst.style {
            Style::Ring => 90.0,
            Style::Willow => 120.0,
            _ => 180.0,
        } * near;
        let count = count as usize;
        let (fall, slow, steps) = if burst.style == Style::Willow { (0.3, 1.5, 12) } else { (0.2, 2.2, 7) };
        for i in 0..count {
            let r = |k: usize| chance(n * 911 + i * 7 + k);
            let angle = i as f32 * 2.399_963 + 0.2 * r(0);
            let mut reach = {
                let z = r(1) * 2.0 - 1.0;
                (1.0 - z * z).sqrt() * (0.82 + 0.24 * r(2))
            };
            let mut colour = tint(burst.colour, WHITE, 0.3 * r(3));
            let mut life = 1.5 + 1.0 * r(4);
            match burst.style {
                Style::Double if i % 3 == 0 => {
                    reach *= 0.48;
                    colour = WHITE;
                }
                Style::Double | Style::Peony => {}
                Style::Ring => {
                    reach = 0.96 + 0.05 * r(2);
                    life = 1.5 + 0.35 * r(4);
                }
                Style::Willow => {
                    reach = 0.45 + 0.6 * r(2);
                    life = 2.5 + 0.9 * r(4);
                }
            }
            if dt >= life {
                continue;
            }
            let tilt = if burst.style == Style::Ring { [1.0, 0.62] } else { [1.0, 1.0] };
            let way = turned([angle.cos() * reach * tilt[0], angle.sin() * reach * tilt[1]], if burst.style == Style::Ring { chance(n) * PI } else { 0.0 });
            let place = |t: f32| {
                let far = radius * (1.0 - (-t * slow).exp());
                [centre[0] + way[0] * far, centre[1] + way[1] * far + fall * radius * t * t]
            };
            let left = 1.0 - dt / life;
            let shine = (left * 1.9).min(1.0) * (0.8 + 0.2 * (dt * (14.0 + 12.0 * r(5)) + r(6) * TAU).sin());
            let lag = (0.05 + 0.09 * dt).min(0.2) * if burst.style == Style::Willow { 0.68 } else { 0.36 };
            let head = place(dt);
            // White-hot at first, its own colour as it slows, and a deeper one behind.
            let hot = tint(colour, WHITE, 0.6 * (-dt * 5.0).exp());
            let path: Vec<Joint> = (0..=steps)
                .map(|j| {
                    let back = j as f32 / steps as f32;
                    let fade = 1.0 - back;
                    let deep = [colour[0], colour[1] * (1.0 - 0.35 * back), colour[2] * (1.0 - 0.45 * back)];
                    Joint {
                        at: place((dt - j as f32 * lag).max(0.0)),
                        wide: ((0.5 + 1.5 * fade) * scale).max(1.0),
                        colour: tint(deep, hot, fade * fade),
                        power: shine * 0.7 * fade * fade * ((0.5 + 1.5 * fade) * scale).min(1.0),
                    }
                })
                .collect();
            out.trail(&path);
            out.glow(head, 9.0 * scale, burst.colour, 0.35 * shine);
            out.spark(head, 8.0 * scale, hot, 0.85 * shine);
            if burst.style == Style::Willow {
                // Glitter falls out of the trail.
                for j in 0..3 {
                    let own = |k: usize| chance(n * 577 + i * 31 + j * 5 + k);
                    let back = (0.1 + 0.9 * own(0)) * lag * steps as f32;
                    let on = (dt * (15.0 + 14.0 * own(1)) + own(2) * TAU).sin().max(0.0).powi(6);
                    let at = plus(place((dt - back).max(0.0)), [(own(3) - 0.5) * 9.0 * scale, own(4) * 12.0 * scale]);
                    out.spark(at, 5.0 * scale, PALE, on * left.min(1.0));
                }
            }
            if left < 0.45 && r(5) > 0.55 {
                // The last of it crackles.
                let on = (dt * (21.0 + 9.0 * r(6)) + r(1) * TAU).sin().max(0.0).powi(4);
                out.star(plus(head, [(r(2) - 0.5) * 12.0 * scale, (r(3) - 0.5) * 12.0 * scale]), 8.0 * scale, WHITE, on * (left / 0.45).sqrt());
            }
        }
        self.reflect(t, n, centre[0], burst.colour, 0.8 * (-dt * 1.2).exp() * smooth(dt, 0.0, 0.08), out);
    }

    /// Light on the bay under something bright at `x`.
    fn reflect(&self, t: f32, n: usize, x: f32, colour: Colour, power: f32, out: &mut Sprites) {
        if power < 0.02 {
            return;
        }
        for i in 0..34 {
            let k = i as f32 / 34.0;
            let u = (x - self.corner[0]) / self.unit + (chance(n + i * 5) - 0.5) * (50.0 + 130.0 * k) + 6.0 * (t * 3.0 + i as f32).sin();
            let v = 690.0 + 165.0 * k;
            // Where the shore ends, on the left.
            if u < 620.0 && v > 700.0 + 0.32 * (u - 290.0) || u < 330.0 {
                continue;
            }
            let long = (8.0 + 26.0 * chance(n + i * 9)) * (0.6 + k);
            let at = |u: f32| self.seen([self.corner[0] + u * self.unit, self.corner[1] + v * self.unit], t);
            let blink = 0.55 + 0.45 * (t * 6.0 + chance(i) * TAU).sin();
            out.line(at(u - long), at(u + long), 2.4, colour, power * (1.0 - k) * blink * 0.6);
        }
    }

    /// The year over the bay lights the water while it stands.
    fn reflect_town(&self, t: f32, out: &mut Sprites) {
        let power = Self::standing(t, 0.0, 6.3) + Self::standing(t, 30.7, 36.0);
        for i in 0..4 {
            self.reflect(t, 7000 + i * 40, self.width * (0.19 + 0.06 * i as f32), GOLD, 0.5 * power, out);
        }
    }

    fn standing(t: f32, from: f32, to: f32) -> f32 {
        smooth(t, from, from + 0.7) * (1.0 - smooth(t, to, to + 0.9))
    }

    /// The new year, written by the sparks of one firework that fly to their places, stay and rain down.
    fn year(&self, t: f32, from: f32, to: f32, out: &mut Sprites) {
        let dt = t - from;
        if dt < 0.0 || t > to + 2.0 {
            return;
        }
        let centre = self.at(STAGE);
        let scale = out.scale;
        let size = self.height * 0.105;
        out.glow(centre, self.height * 0.75, GOLD, 0.7 * (-dt * 4.0).exp() + 0.07 * Self::standing(t, from, to));
        out.glow(centre, self.height * 0.2, WHITE, 1.5 * (-dt * 7.0).exp());
        let year = super::preferences::greeted_year(super::local_date()).unsigned_abs();
        let mut n = 0;
        for place in 0..4u32 {
            let strokes = digit(year / 10u32.pow(3 - place) % 10);
            let middle = [centre[0] + (place as f32 - 1.5) * size * 1.62, centre[1]];
            for stroke in &strokes {
                // A tube of light under the sparks, so the year reads from afar.
                let lit = smooth(dt, 0.9, 1.7) * (1.0 - smooth(t, to - 0.1, to + 0.5)) * (0.9 + 0.1 * (t * 5.0 + place as f32).sin());
                for (wide, colour, power) in [(26.0, GOLD, 0.16), (8.0, GOLD, 0.5), (2.6, PALE, 0.9)] {
                    let wide = (wide * scale).max(1.0);
                    let mut path: Vec<Joint> =
                        stroke.iter().map(|on| Joint { at: [middle[0] + on[0] * size, middle[1] + on[1] * size], wide, colour, power: power * lit }).collect();
                    // The light fades past both ends.
                    for end in 0..2 {
                        if let [.., before, last] = &path[..] {
                            let long = (last.at[0] - before.at[0]).hypot(last.at[1] - before.at[1]).max(0.01);
                            let at = plus(last.at, [(last.at[0] - before.at[0]) / long * wide, (last.at[1] - before.at[1]) / long * wide]);
                            path.push(Joint { at, wide, colour, power: 0.0 });
                        }
                        if end == 0 {
                            path.reverse();
                        }
                    }
                    out.trail(&path);
                }
                for pair in stroke.windows(2) {
                    let long = (pair[1][0] - pair[0][0]).hypot(pair[1][1] - pair[0][1]);
                    let dots = (long * 26.0).ceil() as usize;
                    for i in 0..dots {
                        n += 1;
                        let r = |k: usize| chance(n * 13 + k + 4000);
                        let on = mix(pair[0], pair[1], i as f32 / dots as f32);
                        let home = plus(middle, [on[0] * size + (r(0) - 0.5) * 7.0 * scale, on[1] * size + (r(1) - 0.5) * 7.0 * scale]);
                        // Out past its place in a wide flower, then in to it.
                        let angle = r(2) * TAU;
                        let wide = self.height * (0.12 + 0.3 * r(3));
                        let flower = |s: f32| {
                            let far = wide * (1.0 - (-s * 3.4).exp());
                            [centre[0] + angle.cos() * far * 1.35, centre[1] + angle.sin() * far * 0.8 + 0.03 * self.height * s * s]
                        };
                        let place = |s: f32| mix(flower(s), home, smooth(s, 0.22 + 0.3 * r(4), 0.95 + 0.45 * r(4)));
                        let gone = t - to - 0.7 * r(5);
                        let (at, tail, shine) = if gone > 0.0 {
                            let drop = |s: f32| plus(home, [(r(6) - 0.5) * 90.0 * s * scale, (20.0 * s + 190.0 * s * s) * scale]);
                            (drop(gone), drop((gone - 0.09).max(0.0)), 1.0 - gone / 1.3)
                        } else {
                            (place(dt), place((dt - 0.045).max(0.0)), 1.0)
                        };
                        if shine <= 0.0 {
                            continue;
                        }
                        let twinkle = 0.72 + 0.28 * (t * (3.0 + 5.0 * r(7)) + r(6) * TAU).sin();
                        let colour = if n % 4 == 0 { WHITE } else { tint(GOLD, PALE, r(1)) };
                        out.streak(at, tail, 1.9, colour, 0.75 * shine);
                        out.spark(at, (7.0 + 4.0 * r(3)) * scale, colour, 0.95 * shine * twinkle);
                        if n % 9 == 0 {
                            let blink = (t * (1.5 + r(5)) + r(4) * TAU).sin().max(0.0).powi(5);
                            out.star(at, 17.0 * scale * blink + 3.0, WHITE, shine * blink);
                        }
                    }
                }
            }
        }
    }

    /// Small stars over the bay, fainter towards the hills.
    fn stars(&self, t: f32, out: &mut Sprites) {
        let lift = Self::rise(t);
        let shown = smooth(t, -COUNTDOWN, -COUNTDOWN + 2.0) * (1.0 - smooth(lift, 0.1, 0.5));
        for i in 0..170 {
            let y = chance(i * 3 + 9001);
            let blink = 0.6 + 0.4 * (t * (0.7 + 2.0 * chance(i + 9400)) + TAU * chance(i + 9700)).sin();
            let bright = chance(i + 9900).powi(3);
            let at = self.seen([chance(i * 3 + 9000) * self.width, y * 0.5 * self.height], t);
            let colour = [[0.72, 0.82, 1.0], WHITE, PALE][i % 3];
            out.spark(at, (3.0 + 5.0 * bright) * out.scale, colour, shown * blink * (0.16 + 0.6 * bright) * (1.0 - y).powf(0.7));
        }
    }

    /// Where a shot to space is, 0 at the cannon to 1 where it opens, as the camera shows it at `t`.
    fn ascent(&self, shot: usize, k: f32, t: f32) -> Point {
        let Shot { at, to, .. } = SHOTS[shot];
        let aim = self.aim(at).to_radians();
        let from = plus(self.mouth(at), [0.0, -Self::rise(at) * self.height]);
        // Out along the barrel first, then to its own place.
        let bend = plus(from, [-aim.cos() * self.height * 0.9, -aim.sin() * self.height * 0.9]);
        let target = self.at([to[0], to[1] - SPACE]);
        let k = k * (1.45 - 0.45 * k);
        plus(mix(mix(from, bend, k), mix(bend, target, k), k), [0.0, Self::rise(t) * self.height])
    }

    /// A shot on its way to space, with two threads of light wound around its path.
    fn climb(&self, t: f32, shot: usize, out: &mut Sprites) {
        const STEPS: usize = 72;
        let Shot { at: fired, opens, colour, .. } = SHOTS[shot];
        let (dt, long) = (t - fired, opens - fired);
        if dt < 0.0 || dt > long + 1.0 {
            return;
        }
        let scale = out.scale;
        let k = dt / long;
        for strand in 0..3 {
            let mut path = Vec::with_capacity(STEPS);
            for i in 0..STEPS {
                let age = i as f32 / STEPS as f32;
                let own = k - age * 0.24;
                if !(0.0..=1.0).contains(&own) {
                    continue;
                }
                let mut at = self.ascent(shot, own, t);
                let left = (1.0 - age).powi(2);
                let (wide, hue, power) = if strand == 2 {
                    (1.4 + 6.5 * left, tint(colour, WHITE, 0.25 + 0.6 * left), 0.95 * left)
                } else {
                    let turn = own * 46.0 + strand as f32 * PI;
                    // Closed at the head and at both ends of the way.
                    let far = 26.0 * scale * smooth(age, 0.0, 0.12) * smooth(own, 0.0, 0.1);
                    at = plus(at, [turn.cos() * far, turn.sin() * far * 0.3]);
                    (1.0 + 1.3 * left, if strand == 0 { colour } else { PALE }, 0.7 * left * (0.65 + 0.35 * turn.sin()))
                };
                path.push(Joint { at, wide: (wide * scale).max(1.0), colour: hue, power });
                if strand == 2 && i % 3 == 0 {
                    out.glow(at, 30.0 * scale * (0.4 + 0.6 * left), colour, 0.2 * left);
                }
            }
            out.trail(&path);
        }
        for i in 0..240 {
            let own = chance(i + 300 + shot * 1000);
            let age = (k - own) * long;
            let life = 0.5 + 0.7 * chance(i + 36);
            if !(0.0..life).contains(&age) {
                continue;
            }
            let fall = |age: f32| {
                let off = [(chance(i + 31) - 0.5) * 150.0 * age * scale, (60.0 * (chance(i + 34) - 0.3) * age + 130.0 * age * age) * scale];
                plus(self.ascent(shot, own, t), off)
            };
            let shine = (1.0 - age / life).powi(2) * (0.7 + 0.3 * (age * 40.0 + i as f32).sin());
            let hue = if i % 3 == 0 { WHITE } else { tint(colour, PALE, 0.3) };
            out.streak(fall(age), fall((age - 0.05).max(0.0)), 1.2, hue, 0.7 * shine);
            out.spark(fall(age), (4.0 + 4.0 * chance(i + 38)) * scale, hue, shine);
        }
        if k < 1.0 {
            let at = self.ascent(shot, k, t);
            out.glow(at, 80.0 * scale, colour, 0.7);
            out.star(at, 34.0 * scale * (0.9 + 0.1 * (t * 31.0).sin()), WHITE, 1.0);
            out.spark(at, 26.0 * scale, WHITE, 1.0);
        }
    }

    /// A shot opens among the stars and its sparks settle into a shape, which later feeds the phoenix.
    fn constellation(&self, t: f32, which: usize, out: &mut Sprites) {
        let Shot { opens, to, .. } = SHOTS[which + 1];
        let age = t - opens;
        let gone = smooth(t, 19.0 + 0.12 * which as f32, 20.45);
        let scale = out.scale;
        if which == 0 && (20.2..20.75).contains(&t) {
            // All that is left of the three: one star.
            let lit = smooth(t, 20.2, 20.45);
            let at = self.at([0.5, 0.62]);
            out.glow(at, self.height * 0.1, GOLD, 0.5 * lit);
            out.star(at, self.height * 0.05 * (0.8 + 0.2 * (t * 40.0).sin()), WHITE, lit);
            out.spark(at, self.height * 0.012, WHITE, lit);
        }
        if age < 0.0 || gone >= 1.0 {
            return;
        }
        let (strokes, colour) = constellation(which);
        let camera = [0.0, (Self::rise(t) - SPACE) * self.height];
        let home = plus(self.at(to), camera);
        let swing = turned([(gone * PI).sin() * 0.16 * self.height, 0.0], which as f32 * 2.1 + gone * 4.0);
        let centre = plus(mix(home, plus(self.at([0.5, 0.62]), camera), gone), swing);
        let size = 0.1 * self.height * (1.0 - gone) * (1.0 + 0.012 * (t * 1.3).sin());
        let turn = gone * 5.0 + 0.02 * (t * 0.8 + which as f32).sin();
        let place = |p: Point| plus(centre, turned([p[0] * size, p[1] * size], turn));
        out.glow(home, self.height * 0.3, colour, 0.8 * (-age * 4.0).exp());
        out.glow(home, self.height * 0.08, WHITE, 1.6 * (-age * 7.0).exp());
        // A thin cloud of its own light behind it.
        let shown = smooth(age, 0.1, 1.2) * (1.0 - gone);
        for i in 0..6 {
            let angle = i as f32 * 1.05 + t * 0.12;
            out.glow(plus(centre, [angle.cos() * size * 0.6, angle.sin() * size * 0.5]), size * (0.9 + 0.3 * chance(i + which * 9)), colour, 0.05 * shown);
        }
        // The shot opens, and its sparks turn back to where the lines will be.
        let pairs: Vec<&[Point]> = strokes.iter().flat_map(|stroke| stroke.windows(2)).collect();
        for i in 0..260 {
            let stays = i % 13 < 8;
            let life = if stays { 1.9 } else { 0.8 + 0.9 * chance(i + 70) };
            if age > life {
                continue;
            }
            let angle = i as f32 * 2.399_963;
            let far = (0.07 + 0.17 * chance(i + 3)) * self.height;
            let to = pairs[i * 7 % pairs.len()];
            let to = place(mix(to[0], to[1], chance(i + 5)));
            let at = |s: f32| {
                let far = far * (1.0 - (-s * 5.0).exp());
                let open = plus(home, [angle.cos() * far, angle.sin() * far + 0.012 * self.height * s * s]);
                if stays { mix(open, to, smooth(s, 0.4 + 0.2 * chance(i + 8), 1.2 + 0.2 * chance(i + 9))) } else { open }
            };
            let left = if stays { 1.0 - smooth(age, 1.4, 1.9) } else { 1.0 - age / life };
            let hue = tint(colour, WHITE, 0.25 + 0.55 * (-age * 5.0).exp());
            out.streak(at(age), at((age - 0.1).max(0.0)), 1.6, hue, 0.8 * left);
            out.spark(at(age), 6.5 * scale, hue, left);
        }
        let mut n = 0;
        for (s, stroke) in strokes.iter().enumerate() {
            // Drawn from its first star to its last without a break.
            let long: f32 = stroke.windows(2).map(|pair| (pair[1][0] - pair[0][0]).hypot(pair[1][1] - pair[0][1])).sum();
            let drawn = long * smooth(age, 0.95 + 0.08 * s as f32, 1.6 + 0.08 * s as f32 + 0.05 * long);
            let mut so_far = 0.0;
            let mut points = vec![stroke[0]];
            for pair in stroke.windows(2) {
                let step = (pair[1][0] - pair[0][0]).hypot(pair[1][1] - pair[0][1]);
                let part = ((drawn - so_far) / step).clamp(0.0, 1.0);
                if part <= 0.0 {
                    break;
                }
                points.push(mix(pair[0], pair[1], part));
                so_far += step;
            }
            if points.len() > 1 {
                for (wide, hue, power) in [(11.0, colour, 0.13), (3.2, colour, 0.6), (1.3, tint(colour, WHITE, 0.75), 0.85)] {
                    let path: Vec<Joint> = points
                        .iter()
                        .enumerate()
                        .map(|(i, &p)| Joint { at: place(p), wide: (wide * scale).max(1.0), colour: hue, power: power * (0.8 + 0.2 * (t * 2.6 + i as f32 * 1.3).sin()) })
                        .collect();
                    out.trail(&path);
                }
                // Light that runs along the lines.
                for pair in points.windows(2) {
                    for i in 0..2 {
                        n += 1;
                        let along = (chance(n + 40) + t * 0.22).fract();
                        out.spark(place(mix(pair[0], pair[1], along)), 7.0 * scale, tint(colour, WHITE, 0.5), 0.8 * (along * PI).sin() * (1.0 - 0.3 * i as f32));
                    }
                }
            }
            let mut passed = 0.0;
            for (i, &p) in stroke.iter().enumerate() {
                if i > 0 {
                    passed += (p[0] - stroke[i - 1][0]).hypot(p[1] - stroke[i - 1][1]);
                }
                if drawn <= 0.0 || drawn + 0.001 < passed || i > 0 && p == stroke[0] {
                    continue;
                }
                // Each star flares as the line reaches it.
                let lit = ((drawn - passed) * 3.0 + smooth(age, 1.6, 2.1)).clamp(0.0, 1.0);
                let flare = 1.0 + 1.4 * (-(drawn - passed) * 3.0).exp() * smooth(drawn, 0.0, 0.2) * (1.0 - smooth(age, 2.0, 2.7));
                let great = 0.75 + 0.5 * chance(i * 7 + s * 31 + which);
                let blink = 0.85 + 0.15 * (t * (2.0 + 3.0 * chance(i + 61)) + i as f32 * 2.1).sin();
                let at = place(p);
                out.glow(at, 17.0 * scale * great * flare, colour, 0.5 * lit);
                out.spark(at, 11.0 * scale * great * flare, WHITE, lit);
                out.star(at, 19.0 * scale * great * flare * blink, tint(colour, WHITE, 0.6), 0.75 * lit);
            }
        }
    }
}
