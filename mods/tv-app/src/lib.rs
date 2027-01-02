//! A game in the console's menu, and a channel of the TVs. Each has a thread that draws and
//! plays sound while the TV wants it, at the title's own pace.

use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Instant;

use pengvin_mod::input::{PAD_DPAD_DOWN, PAD_DPAD_UP, Pad, VK_DOWN, VK_RETURN, VK_S, VK_UP, VK_W};
use pengvin_mod::tv::{Handle, Listing, Program, TV_CHANNEL, TV_CONTROLS, TV_OFF, TV_PAUSED};
use pengvin_mod::{Host, NativeMod, declare_mod};

const WIDTH: usize = 320;
const HEIGHT: usize = 240;
const RATE: u32 = 48_000;
/// Samples kept ready: enough not to break off, few enough to follow the picture.
const AHEAD: usize = 2400;

type Color = [u8; 3];
const GROUND: Color = [16, 22, 40];
const LINE: Color = [70, 90, 140];
const LIGHT: Color = [240, 242, 248];
const BALL: Color = [255, 190, 60];

struct TvExample {
    threads: Mutex<Vec<(Arc<dyn Stop>, JoinHandle<()>)>>,
}

impl NativeMod for TvExample {
    fn init(host: Host) -> Result<Self, String> {
        let art = art();
        let game = Listing {
            name: "Wall Ball",
            size: (WIDTH as u32, HEIGHT as u32),
            about: "Keep the ball off the left side. It gets faster.",
            detail: "Single Player",
            art: Some((WIDTH as u32, HEIGHT as u32, &art.0)),
            ..Listing::default()
        };
        let card = Listing {
            name: "Test Card",
            flags: TV_CHANNEL | TV_CONTROLS,
            size: (WIDTH as u32, HEIGHT as u32),
            // As wide as the TV: its bars are only stretched.
            shape: (16, 9),
            ..Listing::default()
        };
        let example = Self { threads: Mutex::default() };
        let started = example.start::<WallBall>(host, &game).and_then(|()| example.start::<TestCard>(host, &card));
        if started.is_err() {
            // No thread may outlive a mod that is not loaded.
            example.shutdown();
        }
        started.map(|()| example)
    }

    fn shutdown(&self) {
        for (stage, thread) in lock(&self.threads).drain(..) {
            stage.stop();
            let _ = thread.join();
        }
    }
}

impl TvExample {
    fn start<S: Show>(&self, host: Host, listing: &Listing<'_>) -> Result<(), String> {
        let stage = Arc::new(Stage {
            now: Mutex::new(Now { state: Some(TV_OFF), show: S::default() }),
            changed: Condvar::new(),
        });
        let handle = host.tv().add(listing, stage.clone()).ok_or("the TV takes no programs")?;
        let playing = stage.clone();
        let thread = std::thread::Builder::new()
            .name(listing.name.to_owned())
            .spawn(move || playing.play(host, handle))
            .map_err(|e| e.to_string())?;
        lock(&self.threads).push((stage, thread));
        Ok(())
    }
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(|e| e.into_inner())
}

/// What a program shows, plays and does.
trait Show: Default + Send + 'static {
    /// Moves on by `seconds` and draws.
    fn step(&mut self, seconds: f32, picture: &mut Picture);
    /// The pitch to play now, or 0.
    fn pitch(&self) -> f32;
    fn key(&mut self, _vk: u8, _down: bool) {}
    fn mouse(&mut self, _dy: i32) {}
    fn pad(&mut self, _pad: &Pad) {}
}

/// A program and where it is, shared by its thread and the title's.
struct Stage<S> {
    now: Mutex<Now<S>>,
    changed: Condvar,
}

struct Now<S> {
    /// `TV_*`, or `None` once the mod shuts down.
    state: Option<u32>,
    show: S,
}

trait Stop: Send + Sync {
    fn stop(&self);
}

impl<S: Show> Stop for Stage<S> {
    fn stop(&self) {
        lock(&self.now).state = None;
        self.changed.notify_all();
    }
}

impl<S: Show> Program for Stage<S> {
    fn state(&self, state: u32) {
        let mut now = lock(&self.now);
        if state == TV_OFF {
            now.show = S::default();
        }
        now.state = now.state.map(|_| state);
        self.changed.notify_all();
    }

    fn key(&self, vk: u8, down: bool, _repeats: u16, _modifiers: u8) {
        lock(&self.now).show.key(vk, down);
    }

    fn mouse(&self, _buttons: u8, _dx: i32, dy: i32, _wheel: i32) {
        lock(&self.now).show.mouse(dy);
    }

    fn pad(&self, _slot: u32, pad: &Pad) {
        lock(&self.now).show.pad(pad);
    }
}

impl<S: Show> Stage<S> {
    fn play(&self, host: Host, handle: Handle) {
        let mut picture = Picture::new(GROUND);
        let mut sound = None;
        let mut phase = 0.0;
        let mut last = Instant::now();
        loop {
            let mut now = lock(&self.now);
            while matches!(now.state, Some(TV_OFF | TV_PAUSED)) {
                now = self.changed.wait(now).unwrap_or_else(|e| e.into_inner());
                last = Instant::now();
            }
            if now.state.is_none() {
                break;
            }
            let seconds = last.elapsed().as_secs_f32().min(0.05);
            last = Instant::now();
            now.show.step(seconds, &mut picture);
            let pitch = now.show.pitch();
            drop(now);

            // Neither call is made with the lock held: the title may be waiting for it.
            host.tv().show(handle, &picture.0);
            let sound = *sound.get_or_insert_with(|| host.audio().stream_open(RATE, 1, 1.0));
            if let Some(sound) = sound {
                hum(host, sound, pitch, &mut phase);
            }
            host.tv().wait(handle, 20);
        }
        if let Some(Some(sound)) = sound {
            host.audio().stream_close(sound);
        }
    }
}

/// Fills the stream up with a tone of `pitch`, as loud as the player has the TV.
fn hum(host: Host, stream: u32, pitch: f32, phase: &mut f32) {
    let missing = AHEAD.saturating_sub(host.audio().stream_queued(stream));
    let gain = if pitch > 0.0 { 0.15 * host.tv().volume() } else { 0.0 };
    let samples: Vec<f32> = (0..missing)
        .map(|_| {
            *phase = (*phase + pitch / RATE as f32).fract();
            (*phase * std::f32::consts::TAU).sin() * gain
        })
        .collect();
    host.audio().stream_write(stream, &samples);
}

const PADDLE: f32 = 48.0;
const SIZE: f32 = 8.0;

/// A ball between three walls and the player's paddle.
struct WallBall {
    paddle: f32,
    /// Up and down, as the keys and the pad hold it.
    keys: [bool; 2],
    push: f32,
    ball: [f32; 2],
    speed: [f32; 2],
    hits: usize,
    /// How much longer the last hit sounds.
    beep: f32,
}

impl Default for WallBall {
    fn default() -> Self {
        Self {
            paddle: (HEIGHT as f32 - PADDLE) / 2.0,
            keys: [false; 2],
            push: 0.0,
            ball: [160.0, 100.0],
            speed: [130.0, 90.0],
            hits: 0,
            beep: 0.0,
        }
    }
}

impl Show for WallBall {
    fn step(&mut self, seconds: f32, picture: &mut Picture) {
        let (width, height) = (WIDTH as f32, HEIGHT as f32);
        let push = self.push + f32::from(self.keys[1]) - f32::from(self.keys[0]);
        self.paddle = (self.paddle + push * 240.0 * seconds).clamp(0.0, height - PADDLE);
        self.beep = (self.beep - seconds).max(0.0);
        for (at, speed) in self.ball.iter_mut().zip(self.speed) {
            *at += speed * seconds;
        }
        let [x, y] = self.ball;
        let mut hit = false;
        if (y < 0.0 && self.speed[1] < 0.0) || (y > height - SIZE && self.speed[1] > 0.0) {
            self.speed[1] = -self.speed[1];
            hit = true;
        }
        if x > width - SIZE && self.speed[0] > 0.0 {
            self.speed[0] = -self.speed[0];
            hit = true;
        }
        let there = y + SIZE > self.paddle && y < self.paddle + PADDLE;
        if x < 20.0 && x > 8.0 && self.speed[0] < 0.0 && there {
            self.speed = [-self.speed[0] * 1.05, (y + SIZE / 2.0 - self.paddle - PADDLE / 2.0) * 7.0];
            self.hits += 1;
            hit = true;
        }
        if hit {
            self.beep = 0.05;
        }
        if x < -SIZE {
            let (paddle, keys, push) = (self.paddle, self.keys, self.push);
            *self = Self { paddle, keys, push, ..Self::default() };
        }

        picture.fill([0, 0, WIDTH, HEIGHT], GROUND);
        for y in (0..HEIGHT).step_by(16) {
            picture.fill([WIDTH / 2, y, 2, 8], LINE);
        }
        for hit in 0..self.hits.min(28) {
            picture.fill([16 + hit * 10, 8, 6, 6], LINE);
        }
        picture.fill([12, self.paddle as usize, 8, PADDLE as usize], LIGHT);
        let place = |v: f32, most: usize| (v.max(0.0) as usize).min(most - SIZE as usize);
        picture.fill([place(self.ball[0], WIDTH), place(self.ball[1], HEIGHT), SIZE as usize, SIZE as usize], BALL);
    }

    fn pitch(&self) -> f32 {
        if self.beep > 0.0 { 660.0 } else { 0.0 }
    }

    fn key(&mut self, vk: u8, down: bool) {
        match vk {
            VK_W | VK_UP => self.keys[0] = down,
            VK_S | VK_DOWN => self.keys[1] = down,
            _ => {}
        }
    }

    fn mouse(&mut self, dy: i32) {
        self.paddle += dy as f32 * 0.4;
    }

    fn pad(&mut self, pad: &Pad) {
        let held = |button: u32| f32::from(pad.buttons & button != 0);
        let stick = if pad.left_y.abs() > 0.15 { -pad.left_y } else { 0.0 };
        self.push = (stick + held(PAD_DPAD_DOWN) - held(PAD_DPAD_UP)).clamp(-1.0, 1.0);
    }
}

/// Bars of color with a line that crosses them. Enter turns its tone on and off.
#[derive(Default)]
struct TestCard {
    seconds: f32,
    tone: bool,
}

impl Show for TestCard {
    fn step(&mut self, seconds: f32, picture: &mut Picture) {
        const BARS: [Color; 8] = [
            [235, 235, 235],
            [235, 235, 16],
            [16, 235, 235],
            [16, 235, 16],
            [235, 16, 235],
            [235, 16, 16],
            [16, 16, 235],
            [16, 16, 16],
        ];
        self.seconds = (self.seconds + seconds) % 4.0;
        let bar = WIDTH / BARS.len();
        for (at, color) in BARS.into_iter().enumerate() {
            picture.fill([at * bar, 0, bar, HEIGHT], color);
        }
        let x = (self.seconds / 4.0 * WIDTH as f32) as usize;
        picture.fill([x.min(WIDTH - 2), HEIGHT * 3 / 4, 2, HEIGHT / 4], LIGHT);
    }

    fn pitch(&self) -> f32 {
        if self.tone { 440.0 } else { 0.0 }
    }

    fn key(&mut self, vk: u8, down: bool) {
        self.tone ^= vk == VK_RETURN && down;
    }
}

/// A picture of the size both programs have.
struct Picture(Vec<u8>);

impl Picture {
    fn new([r, g, b]: Color) -> Self {
        Self([r, g, b, 255].repeat(WIDTH * HEIGHT))
    }

    fn fill(&mut self, [x, y, w, h]: [usize; 4], [r, g, b]: Color) {
        for row in y..y + h {
            for pixel in self.0[(row * WIDTH + x) * 4..][..w * 4].as_chunks_mut::<4>().0 {
                *pixel = [r, g, b, 255];
            }
        }
    }
}

/// What the console's menu shows of the game: one moment of it.
fn art() -> Picture {
    let mut picture = Picture::new(GROUND);
    let mut game = WallBall { ball: [236.0, 96.0], hits: 6, ..WallBall::default() };
    game.step(0.0, &mut picture);
    picture
}

declare_mod!(TvExample);
