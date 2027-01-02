//! VIrage tracks flown as VIrage's `flight.rs` flies them
//! (GPL-3.0): per pass a scripted camera over the
//! route, the character hidden at its start, 14 s of warmup, then the flight in four quarters.

use std::time::{Duration, Instant};

use pengvin_core::virage::{CameraRow, CameraSample, Pass, SceneError, ScenarioEvent, ScenarioKind};

use super::{Ped, World};

pub(crate) mod boot;

const POSITION_TOLERANCE: f32 = 2.0;
const ROUTE_TOLERANCE: f32 = 6.0;
const CAMERA_PITCH: f32 = -0.12;
pub(crate) const FIELD_OF_VIEW: f32 = 50.0;
const WARMUP: Duration = Duration::from_secs(14);
const TELEPORT_WAIT: Duration = Duration::from_secs(20);
const FADED_FOR: Duration = Duration::from_secs(1);
const COOLDOWN: Duration = Duration::from_secs(2);
/// VIrage moves the camera from a tick that comes at most this often.
const PLACE_SPACING: Duration = Duration::from_millis(15);
const STORY_TICKS: u32 = 30;
const PLAYING_SPACING: Duration = Duration::from_millis(100);

/// What a track needs of the title beyond [`World`].
pub(crate) trait Stage {
    /// Story mode, not a loading screen: natives may be called.
    fn in_story(&self) -> bool;
    fn playing(&self) -> bool;
    fn faded_in(&self) -> bool;
    /// The title's next weather, read back.
    fn weather_readback(&self) -> u32;
    fn scenario(&self, event: ScenarioEvent);
    fn camera(&self, row: CameraRow);
    /// Sets the character's coordinates.
    fn put(&self, ped: Ped, at: [f32; 3]);
    fn densities(&self, pedestrians: Option<f32>, vehicles: Option<f32>);
    fn weather(&self, hash: u32);
    /// A scripted camera, on screen.
    fn open_camera(&self) -> Result<Camera, String>;
    /// `pitch` and `heading` in radians.
    fn place(&self, camera: Camera, at: [f32; 3], pitch: f32, heading: f32);
    fn focus(&self, at: [f32; 3], velocity: [f32; 3]);
    /// The rendered camera's position and heading in radians.
    fn rendered(&self) -> ([f32; 3], f32);
    fn close_camera(&self, camera: Camera);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Camera {
    pub(crate) id: i32,
    pub(crate) director: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    /// The player is in the world; the first pass begins.
    Ready,
    Done,
}

fn usable(p: [f32; 3]) -> bool {
    p.iter().all(|v| v.is_finite()) && p != [0.0; 3]
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn remainder(x: f32, y: f32) -> f32 {
    x - (x / y).round() * y
}

fn point(p: [f64; 3]) -> [f32; 3] {
    p.map(|v| v as f32)
}

fn catmull_rom(p: [[f32; 3]; 4], t: f32) -> [f32; 3] {
    let (square, cube) = (t * t, t * t * t);
    std::array::from_fn(|i| {
        let [a, b, c, d] = [p[0][i], p[1][i], p[2][i], p[3][i]];
        (2.0 * cube - 3.0 * square + 1.0) * b
            + (cube - 2.0 * square + t) * (c - a) / 2.0
            + (3.0 * square - 2.0 * cube) * c
            + (cube - square) * (d - b) / 2.0
    })
}

fn segment(points: &[[f32; 3]], fraction: f64) -> [f32; 3] {
    let legs = points.len() - 1;
    let time = fraction.clamp(0.0, 1.0) * legs as f64;
    let leg = (time as usize).min(legs - 1);
    let local = (time - leg as f64) as f32;
    let (from, to) = (points[leg], points[leg + 1]);
    if legs == 1 {
        return std::array::from_fn(|i| lerp(from[i], to[i], local));
    }
    let previous = points[leg.saturating_sub(1)];
    let next = points[(leg + 2).min(legs)];
    catmull_rom([previous, from, to, next], local)
}

#[derive(Clone, Copy)]
struct Sample {
    seconds: f64,
    position: [f32; 3],
    pitch: f32,
    yaw: f32,
}

/// Where the camera is at every moment of a pass.
enum Line {
    /// A recorded path, yaw unwrapped, in radians.
    Path(Vec<Sample>),
    /// Points, and the (length, fraction) table that makes the speed steady.
    Points { points: Vec<[f32; 3]>, by_length: Vec<(f32, f64)> },
}

struct Route {
    line: Line,
    seconds: f64,
}

impl Route {
    fn recorded(samples: &[CameraSample]) -> Line {
        let mut path = Vec::<Sample>::with_capacity(samples.len());
        for s in samples {
            let mut yaw = (s[5] as f32).to_radians();
            if let Some(last) = path.last() {
                yaw = last.yaw + remainder(yaw - last.yaw, std::f32::consts::TAU);
            }
            path.push(Sample {
                seconds: s[0],
                position: [s[1] as f32, s[2] as f32, s[3] as f32],
                pitch: (s[4] as f32).to_radians(),
                yaw,
            });
        }
        Line::Path(path)
    }

    /// The pass's route, flown from `from`, where the character stands.
    fn new(pass: &Pass, from: [f32; 3]) -> Self {
        let line = if let Some(samples) = &pass.path {
            Self::recorded(samples)
        } else {
            let points: Vec<[f32; 3]> = [from]
                .into_iter()
                .chain(pass.via.iter().copied().map(point))
                .chain([point(pass.end)])
                .collect();
            let mut by_length = vec![(0.0, 0.0)];
            let count = (points.len() - 1) * 16;
            let (mut previous, mut length) = (points[0], 0.0f32);
            for sample in 1..=count {
                let fraction = sample as f64 / count as f64;
                let current = segment(&points, fraction);
                length += distance(previous, current);
                by_length.push((length, fraction));
                previous = current;
            }
            Line::Points { points, by_length }
        };
        Self { line, seconds: f64::from(pass.seconds) }
    }

    fn path_at(path: &[Sample], seconds: f64) -> Sample {
        let (first, last) = (path[0].seconds, path[path.len() - 1].seconds);
        let time = (first + seconds).clamp(first, last);
        let next = path.partition_point(|s| s.seconds <= time).clamp(1, path.len() - 1);
        let leg = next - 1;
        let (from, to) = (path[leg], path[leg + 1]);
        let local = ((time - from.seconds) / (to.seconds - from.seconds)) as f32;
        let around = [
            path[leg.saturating_sub(1)].position,
            from.position,
            to.position,
            path[(leg + 2).min(path.len() - 1)].position,
        ];
        Sample {
            seconds: time,
            position: catmull_rom(around, local),
            pitch: lerp(from.pitch, to.pitch, local),
            yaw: remainder(lerp(from.yaw, to.yaw, local), std::f32::consts::TAU),
        }
    }

    /// A recorded path sample `elapsed` seconds into a pass of `self.seconds`.
    fn recorded_at(&self, path: &[Sample], elapsed: f64) -> Sample {
        let scale = (path[path.len() - 1].seconds - path[0].seconds) / self.seconds;
        Self::path_at(path, elapsed * scale)
    }

    fn position(&self, elapsed: f64) -> [f32; 3] {
        let fraction = (elapsed / self.seconds).clamp(0.0, 1.0);
        match &self.line {
            Line::Path(path) => self.recorded_at(path, fraction * self.seconds).position,
            Line::Points { points, by_length } => {
                let target = fraction as f32 * by_length[by_length.len() - 1].0;
                let next = by_length.partition_point(|s| s.0 < target);
                if next == 0 {
                    return points[0];
                }
                if next == by_length.len() {
                    return points[points.len() - 1];
                }
                let (a, b) = (by_length[next - 1], by_length[next]);
                segment(points, a.1 + (b.1 - a.1) * f64::from((target - a.0) / (b.0 - a.0)))
            }
        }
    }

    /// The camera for `elapsed`: eye position, pitch and heading in radians.
    fn pose(&self, elapsed: f64) -> ([f32; 3], f32, f32) {
        match &self.line {
            Line::Path(path) => {
                let s = self.recorded_at(path, elapsed);
                (self.position(elapsed), s.pitch, s.yaw)
            }
            Line::Points { .. } => {
                let mut eye = self.position(elapsed);
                eye[2] += 0.6;
                let ahead = self.position((elapsed + 0.6).min(self.seconds));
                let behind = self.position((elapsed - 0.6).max(0.0));
                (eye, CAMERA_PITCH, (behind[0] - ahead[0]).atan2(ahead[1] - behind[1]))
            }
        }
    }

    /// The camera a pass opens with, before the character has arrived.
    fn opening(pass: &Pass) -> ([f32; 3], f32, f32) {
        let start = point(pass.start);
        match &pass.path {
            Some(samples) => {
                let s = &samples[0];
                (start, (s[4] as f32).to_radians(), (s[5] as f32).to_radians())
            }
            None => {
                let toward = point(pass.via.first().copied().unwrap_or(pass.end));
                let heading = (start[0] - toward[0]).atan2(toward[1] - start[1]);
                ([start[0], start[1], start[2] + 0.6], CAMERA_PITCH, heading)
            }
        }
    }
}

struct Flying {
    route: Route,
    started: Instant,
    placed: Instant,
    at: [f32; 3],
    previous: [f32; 3],
    off_route_since: Option<f64>,
    next_sample: f64,
    next_change: usize,
    expected_hour: Option<u32>,
    mark: u8,
    marked_at: f64,
    checkpoint: Checkpoint,
    /// Where the camera was last rendered.
    seen: [f32; 3],
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Checkpoint {
    Flying,
    Sample,
    Read,
}

enum State {
    World { since: Instant, ticks: u32, ticked: Option<Instant> },
    Begin,
    Teleport { since: Instant, faded_since: Option<Instant> },
    Warmup { since: Instant },
    Fly(Box<Flying>),
    Cooldown { since: Instant },
    Done,
}

pub(crate) struct Run {
    passes: Vec<Pass>,
    index: usize,
    state: State,
    world_limit: Duration,
    player: Ped,
    camera: Option<Camera>,
    flown: bool,
}

impl Run {
    pub(crate) fn new(passes: Vec<Pass>, now: Instant, world_limit: Duration) -> Self {
        Self {
            passes,
            index: 0,
            state: State::World { since: now, ticks: 0, ticked: None },
            world_limit,
            player: [0; 2],
            camera: None,
            flown: false,
        }
    }

    /// The benchmark's measured window as a time: below 0 before the first flight, 0 from it,
    /// 1 once the last pass is over.
    pub(crate) fn time(&self) -> f32 {
        match self.state {
            State::Cooldown { .. } | State::Done => 1.0,
            _ if self.flown => 0.0,
            _ => -1.0,
        }
    }

    /// Gives the screen and the character back.
    pub(crate) fn release(&mut self, w: &impl World, s: &impl Stage) {
        if let Some(camera) = self.camera.take() {
            s.close_camera(camera);
            w.player_visible(self.player, true);
            w.freeze(self.player, false);
        }
    }

    /// Reports why the flight stops and gives the screen back.
    fn fail(&mut self, w: &impl World, s: &impl Stage, error: SceneError, position: [f32; 3]) -> SceneError {
        let flying = !matches!(self.state, State::World { .. });
        s.scenario(ScenarioEvent {
            kind: ScenarioKind::Error,
            pass: if flying { self.index as u32 + 1 } else { 0 },
            position,
            hour: flying.then(|| w.clock().0),
            weather_hash: None,
            error: Some(error),
        });
        self.release(w, s);
        self.state = State::Done;
        error
    }

    pub(crate) fn step(&mut self, now: Instant, w: &impl World, s: &impl Stage) -> Result<Option<Step>, SceneError> {
        if let State::World { since, ticks, ticked } = &mut self.state {
            // VIrage: 30 ticks of story mode at least 15 ms apart, then a look every 100 ms.
            let spacing = if *ticks < STORY_TICKS { PLACE_SPACING } else { PLAYING_SPACING };
            if ticked.is_some_and(|last| now.duration_since(last) < spacing) {
                return Ok(None);
            }
            *ticked = Some(now);
            if !s.in_story() {
                // The limit runs in story mode; the host's startup timeout covers loading.
                (*since, *ticks) = (now, 0);
                return Ok(None);
            }
            *ticks = (*ticks + 1).min(STORY_TICKS);
            if *ticks == STORY_TICKS && s.playing() {
                let player = w.player();
                let at = w.coords(player);
                if usable(at) && at[0].abs() + at[1].abs() > 10.0 && s.faded_in() {
                    let pass = &self.passes[0];
                    if let Some(anchor) = pass.anchor.map(point)
                        && distance(anchor, at) > pass.anchor_radius as f32
                    {
                        tracing::error!("virage: the world starts at {at:?}, expected within {} m of {anchor:?}", pass.anchor_radius);
                        return Err(self.fail(w, s, SceneError::AnchorMismatch, at));
                    }
                    self.player = player;
                    // No front-end menu ever shows in a direct start, so nothing else closes the splash.
                    pengvin_vk::console_side::close_splash();
                    self.state = State::Begin;
                    return Ok(Some(Step::Ready));
                }
            }
            return if now.duration_since(*since) >= self.world_limit {
                Err(self.fail(w, s, SceneError::PlayerOrSceneUnavailable, [0.0; 3]))
            } else {
                Ok(None)
            };
        }
        if matches!(self.state, State::Done) {
            return Ok(None);
        }
        if let State::Cooldown { since } = self.state {
            if now.duration_since(since) < COOLDOWN {
                return Ok(None);
            }
            self.state = State::Done;
            return Ok(Some(Step::Done));
        }
        let pass = &self.passes[self.index];
        // "This frame" natives: asked again on every tick of the pass.
        s.densities(pass.pedestrian_density.map(|v| v as f32), pass.vehicle_density.map(|v| v as f32));
        let start = point(pass.start);
        let index = self.index as u32 + 1;
        let report = |kind, position, weather_hash: Option<u32>| {
            s.scenario(ScenarioEvent {
                kind,
                pass: index,
                position,
                hour: Some(w.clock().0),
                weather_hash,
                error: None,
            });
        };
        match &mut self.state {
            State::Begin => {
                w.set_clock(pass.hour, 0);
                let anchor = w.coords(w.player());
                if self.index == 0 {
                    report(ScenarioKind::Anchor, anchor, None);
                }
                report(ScenarioKind::Pass, anchor, None);
                if let Some(weather) = pass.weather {
                    s.weather(weather.hash());
                }
                let (at, pitch, heading) = Route::opening(pass);
                let camera = match s.open_camera() {
                    Ok(camera) => camera,
                    Err(why) => {
                        tracing::error!("virage: {why}");
                        return Err(self.fail(w, s, SceneError::ScriptCameraNotCreated, at));
                    }
                };
                self.camera = Some(camera);
                s.place(camera, at, pitch, heading);
                w.player_visible(self.player, false);
                s.focus(at, [0.0; 3]);
                tracing::info!(
                    "virage: pass {index}/{} {} of {}: {} s at {:02}:00",
                    self.passes.len(),
                    pass.name,
                    pass.part.as_deref().unwrap_or(&pass.track),
                    pass.seconds,
                    pass.hour
                );
                report(ScenarioKind::Teleport, start, None);
                if distance(w.coords(w.player()), start) > POSITION_TOLERANCE {
                    // The title's own teleport, once, as VIrage asks it.
                    w.start_teleport(start, w.heading(self.player));
                    self.state = State::Teleport { since: now, faded_since: None };
                } else {
                    w.freeze(self.player, true);
                    report(ScenarioKind::Warmup, start, None);
                    self.state = State::Warmup { since: now };
                }
            }
            State::Teleport { since, faded_since } => {
                let near = distance(w.coords(w.player()), start) <= POSITION_TOLERANCE;
                if near {
                    w.freeze(self.player, true);
                }
                if near && s.faded_in() {
                    faded_since.get_or_insert(now);
                } else {
                    *faded_since = None;
                }
                if faded_since.is_some_and(|f| now.duration_since(f) >= FADED_FOR)
                    || now.duration_since(*since) >= TELEPORT_WAIT
                {
                    w.freeze(self.player, true);
                    if distance(w.coords(w.player()), start) > POSITION_TOLERANCE {
                        s.put(self.player, start);
                    }
                    report(ScenarioKind::Warmup, start, None);
                    self.state = State::Warmup { since: now };
                }
            }
            State::Warmup { since } => {
                if now.duration_since(*since) < WARMUP {
                    return Ok(None);
                }
                let at = w.coords(w.player());
                if !usable(at) || distance(at, start) > POSITION_TOLERANCE || w.player() != self.player {
                    tracing::error!("virage: the player is at {at:?}, not {start:?}");
                    return Err(self.fail(w, s, SceneError::FlightPositionMismatch, at));
                }
                let camera = self.camera.expect("a camera from the pass's start");
                let route = Route::new(pass, at);
                let (eye, pitch, heading) = route.pose(0.0);
                s.place(camera, Route::opening(pass).0, pitch, heading);
                s.focus(route.position(0.0), [0.0; 3]);
                let hour = w.clock().0;
                if hour != i64::from(pass.hour) {
                    return Err(self.fail(w, s, SceneError::FlightClockReadbackMismatch, at));
                }
                report(ScenarioKind::Flight, at, pass.weather.map(|_| s.weather_readback()));
                self.flown = true;
                self.state = State::Fly(Box::new(Flying {
                    route,
                    started: now,
                    placed: now - PLACE_SPACING,
                    at: eye,
                    previous: eye,
                    off_route_since: None,
                    next_sample: 1.0,
                    next_change: 0,
                    expected_hour: None,
                    mark: 1,
                    marked_at: 0.0,
                    checkpoint: Checkpoint::Flying,
                    seen: at,
                }));
            }
            State::Fly(f) => {
                let camera = self.camera.expect("a camera from the pass's start");
                let elapsed = now.duration_since(f.started).as_secs_f64();
                let quarter = f64::from(pass.seconds) / 4.0;
                let place = |f: &mut Flying| {
                    let (eye, pitch, heading) = f.route.pose(elapsed);
                    let point = f.route.position(elapsed);
                    let ahead = f.route.position((elapsed + 0.5).min(f.route.seconds));
                    (f.previous, f.at, f.placed) = (f.at, eye, now);
                    s.place(camera, eye, pitch, heading);
                    s.focus(point, std::array::from_fn(|i| (ahead[i] - point[i]) * 2.0));
                };
                // Once a second; off the route every 0.1 s, failing after a whole second.
                let sample = |f: &mut Flying| {
                    let (actual, yaw) = s.rendered();
                    let error = distance(f.at, actual).min(distance(f.previous, actual));
                    let tolerance = ROUTE_TOLERANCE.max(distance(
                        f.route.position((elapsed - 0.25).max(0.0)),
                        f.route.position(elapsed),
                    ));
                    let heading = f.route.pose(elapsed).2.to_degrees();
                    let camera_yaw = yaw.to_degrees();
                    f.seen = actual;
                    s.camera(CameraRow {
                        pass: index,
                        seconds: elapsed,
                        position: actual,
                        route_error_m: error,
                        route_yaw_deg: heading,
                        camera_yaw,
                        camera_yaw_error: remainder(camera_yaw - heading, 360.0).abs(),
                    });
                    if s.faded_in() && usable(actual) && error <= tolerance {
                        f.off_route_since = None;
                        f.next_sample = elapsed + 1.0;
                        return true;
                    }
                    if elapsed - *f.off_route_since.get_or_insert(elapsed) < 1.0 {
                        f.next_sample = elapsed + 0.1;
                        return true;
                    }
                    tracing::error!("virage: camera {error:.1} m off the route at {actual:?}");
                    false
                };
                let half = f.mark == 2
                    && (pass.hour_after_half.is_some_and(|h| h != pass.hour) || pass.weather_after_half.is_some());
                match f.checkpoint {
                    Checkpoint::Flying if elapsed < f64::from(f.mark) * quarter => {
                        while let Some(&(at, hour)) = pass.hour_changes.get(f.next_change)
                            && elapsed >= at
                        {
                            w.set_clock(hour, 0);
                            f.expected_hour = Some(hour);
                            f.next_change += 1;
                        }
                        if now.duration_since(f.placed) >= PLACE_SPACING {
                            place(f);
                            if elapsed >= f.next_sample && !sample(f) {
                                let seen = f.seen;
                                return Err(self.fail(w, s, SceneError::CameraNotOnRoute, seen));
                            }
                        }
                    }
                    // The camera keeps flying through the checkpoint.
                    Checkpoint::Flying => {
                        place(f);
                        f.checkpoint = Checkpoint::Sample;
                    }
                    Checkpoint::Sample => {
                        if !sample(f) {
                            let seen = f.seen;
                            return Err(self.fail(w, s, SceneError::CameraNotOnRoute, seen));
                        }
                        if half {
                            if let Some(hour) = pass.hour_after_half.filter(|&h| h != pass.hour) {
                                w.set_clock(hour, 0);
                                f.expected_hour = Some(hour);
                            }
                            if let Some(weather) = pass.weather_after_half {
                                s.weather(weather.hash());
                            }
                            place(f);
                        }
                        f.checkpoint = Checkpoint::Read;
                    }
                    Checkpoint::Read => {
                        let hour = w.clock().0;
                        let seen = f.seen;
                        if f.expected_hour.is_some_and(|expected| hour != i64::from(expected)) {
                            return Err(self.fail(w, s, SceneError::FlightClockReadbackMismatch, seen));
                        }
                        let took = elapsed - f.marked_at;
                        if (took - quarter).abs() > 1.0 {
                            tracing::error!("virage: a quarter took {took:.1} s, not {quarter:.1} s");
                            return Err(self.fail(w, s, SceneError::PhaseDuration, seen));
                        }
                        let mark = f.mark;
                        (f.mark, f.marked_at, f.checkpoint) = (mark + 1, elapsed, Checkpoint::Flying);
                        let kind = match mark {
                            1 => ScenarioKind::Quarter,
                            2 => ScenarioKind::Half,
                            3 => ScenarioKind::ThreeQuarters,
                            _ => ScenarioKind::Finish,
                        };
                        let weather = pass.weather_after_half.filter(|_| mark >= 2).or(pass.weather);
                        report(kind, seen, weather.map(|_| s.weather_readback()));
                        if mark == 4 {
                            self.release(w, s);
                            self.index += 1;
                            self.state = if self.index == self.passes.len() {
                                s.scenario(ScenarioEvent {
                                    kind: ScenarioKind::Session,
                                    pass: 0,
                                    position: w.coords(w.player()),
                                    hour: Some(hour),
                                    weather_hash: None,
                                    error: None,
                                });
                                State::Cooldown { since: now }
                            } else {
                                State::Begin
                            };
                        }
                    }
                }
            }
            State::World { .. } | State::Cooldown { .. } | State::Done => {}
        }
        Ok(None)
    }
}
