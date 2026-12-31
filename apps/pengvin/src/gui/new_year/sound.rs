//! What the midnight show sounds like: made as it plays, from the same times the picture goes by.

use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use super::{END, SKIP, smooth};
use score::{Cue, score};
use voice::{Low, Voice};

mod score;
mod voice;

const RATE: f32 = 48_000.0;
/// Samples of each side made at a time.
const BLOCK: usize = 480;
/// How long the sound server keeps a sample before it is heard, in seconds.
const AHEAD: f32 = 0.06;
const VOLUME: f32 = 0.5;

/// The show's sound, until this is dropped.
pub struct Sound {
    over: Arc<AtomicBool>,
}

impl Sound {
    /// Plays along with a show whose time is 0 at `midnight`.
    pub fn start(midnight: Instant) -> Self {
        let over = Arc::new(AtomicBool::new(false));
        let heard = over.clone();
        let started = std::thread::Builder::new().name("new-year-sound".into()).spawn(move || {
            if let Err(why) = play(midnight, &heard) {
                tracing::warn!(why, "the midnight show stays silent");
            }
        });
        if let Err(why) = started {
            tracing::warn!(%why, "the midnight show stays silent");
        }
        Self { over }
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        self.over.store(true, Ordering::Relaxed);
    }
}

fn play(midnight: Instant, over: &AtomicBool) -> Result<(), &'static str> {
    let output = Output::open()?;
    let now = Instant::now();
    let t = if now < midnight { -(midnight - now).as_secs_f32() } else { (now - midnight).as_secs_f32() };
    let mut mixer = Mixer::new(t + AHEAD);
    let mut block = [0.0; BLOCK * 2];
    let mut left = 1.0;
    while left > 0.0 && mixer.time() < END {
        mixer.fill(&mut block);
        if over.load(Ordering::Relaxed) {
            for pair in block.as_chunks_mut::<2>().0 {
                left = (left - 1.0 / (SKIP * RATE)).max(0.0);
                pair[0] *= left;
                pair[1] *= left;
            }
        }
        output.write(&block)?;
    }
    Ok(())
}

/// The echo of the hills around the bay: eight lines that feed one another, so no single echo stands out.
struct Echo {
    lines: [Vec<f32>; 8],
    at: [usize; 8],
    low: [Low; 8],
    keep: [f32; 8],
}

impl Echo {
    fn new() -> Self {
        let long = [1559, 1913, 2311, 2719, 3163, 3677, 4153, 4801];
        Self {
            lines: long.map(|long| vec![0.0; long]),
            at: [0; 8],
            low: [Low::default(); 8],
            // A thousandth is left after 2.4 seconds.
            keep: long.map(|long| 10f32.powf(-3.0 * long as f32 / (RATE * 2.4))),
        }
    }

    fn next(&mut self, [left, right]: [f32; 2]) -> [f32; 2] {
        let mut heard = [0.0; 8];
        for i in 0..8 {
            heard[i] = self.low[i].next(self.lines[i][self.at[i]], 5200.0) * self.keep[i];
        }
        let shared = heard.iter().sum::<f32>() * 0.25;
        for i in 0..8 {
            let new = if i % 2 == 0 { left } else { right };
            self.lines[i][self.at[i]] = new + heard[i] - shared;
            self.at[i] = (self.at[i] + 1) % self.lines[i].len();
        }
        [heard[0] - heard[2] + heard[4] - heard[6], heard[1] - heard[3] + heard[5] - heard[7]]
    }
}

struct Mixer {
    from: f32,
    made: u32,
    cues: Vec<Cue>,
    next: usize,
    voices: Vec<Voice>,
    echo: Echo,
}

impl Mixer {
    fn new(from: f32) -> Self {
        let cues = score();
        let next = cues.iter().take_while(|cue| cue.at < from - 0.05).count();
        Self { from, made: 0, cues, next, voices: Vec::new(), echo: Echo::new() }
    }

    fn time(&self) -> f32 {
        self.from + self.made as f32 / RATE
    }

    fn fill(&mut self, block: &mut [f32; BLOCK * 2]) {
        for pair in block.as_chunks_mut::<2>().0 {
            let t = self.time();
            while let Some(cue) = self.cues.get(self.next).filter(|cue| cue.at <= t) {
                self.voices.push(Voice::new(cue, self.next));
                self.next += 1;
            }
            let (mut near, mut far) = ([0.0; 2], [0.0; 2]);
            for voice in &mut self.voices {
                let heard = voice.next();
                for side in 0..2 {
                    near[side] += heard[side];
                    far[side] += heard[side] * voice.echo;
                }
            }
            let echo = self.echo.next(far);
            // Gone with the picture, and never harsh however much opens at once.
            let shown = VOLUME * (1.0 - smooth(t, END - 2.2, END - 0.1));
            for side in 0..2 {
                pair[side] = ((near[side] + echo[side]) * shown).tanh();
            }
            self.made += 1;
        }
        self.voices.retain(|voice| !voice.over());
    }
}

const PA_STREAM_PLAYBACK: c_int = 1;
const PA_SAMPLE_FLOAT32LE: c_int = 5;

#[repr(C)]
struct SampleSpec {
    format: c_int,
    rate: u32,
    channels: u8,
}

#[repr(C)]
struct BufferAttr {
    most: u32,
    target: u32,
    before: u32,
    least: u32,
    fragment: u32,
}

type New = unsafe extern "C" fn(
    *const c_char,
    *const c_char,
    c_int,
    *const c_char,
    *const c_char,
    *const SampleSpec,
    *const c_void,
    *const BufferAttr,
    *mut c_int,
) -> *mut c_void;
type Write = unsafe extern "C" fn(*mut c_void, *const c_void, usize, *mut c_int) -> c_int;
type Free = unsafe extern "C" fn(*mut c_void);

/// The desktop's sound server, which PipeWire and PulseAudio both answer for. Lives on the thread that opened it.
struct Output {
    library: *mut c_void,
    stream: *mut c_void,
    write: Write,
}

impl Output {
    fn open() -> Result<Self, &'static str> {
        // SAFETY: a NUL-terminated name; the handle is closed in drop.
        let library = unsafe { libc::dlopen(c"libpulse-simple.so.0".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if library.is_null() {
            return Err("libpulse-simple.so.0 not found");
        }
        let mut output = Self { library, stream: null_mut(), write: no_write };
        let (new, write) = (output.symbol(c"pa_simple_new")?, output.symbol(c"pa_simple_write")?);
        // SAFETY: both have the signatures of `<pulse/simple.h>`.
        let new = unsafe { std::mem::transmute::<*mut c_void, New>(new) };
        output.write = unsafe { std::mem::transmute::<*mut c_void, Write>(write) };
        let spec = SampleSpec { format: PA_SAMPLE_FLOAT32LE, rate: RATE as u32, channels: 2 };
        let bytes = |seconds: f32| (seconds * RATE) as u32 * 8;
        let buffer = BufferAttr { most: u32::MAX, target: bytes(AHEAD), before: u32::MAX, least: bytes(0.01), fragment: u32::MAX };
        // SAFETY: valid C strings and structs, which the call copies.
        output.stream = unsafe {
            new(null(), c"PengVIn".as_ptr(), PA_STREAM_PLAYBACK, null(), c"New Year".as_ptr(), &spec, null(), &buffer, null_mut())
        };
        if output.stream.is_null() { Err("no sound server answers") } else { Ok(output) }
    }

    fn symbol(&self, name: &CStr) -> Result<*mut c_void, &'static str> {
        // SAFETY: a live handle and a NUL-terminated name.
        let symbol = unsafe { libc::dlsym(self.library, name.as_ptr()) };
        if symbol.is_null() { Err("libpulse-simple.so.0 lacks a function") } else { Ok(symbol) }
    }

    /// Waits until the server has room for `samples`.
    fn write(&self, samples: &[f32]) -> Result<(), &'static str> {
        // SAFETY: a live stream, and as many bytes as `samples` holds.
        let written = unsafe { (self.write)(self.stream, samples.as_ptr().cast(), size_of_val(samples), null_mut()) };
        if written < 0 { Err("the sound server went away") } else { Ok(()) }
    }
}

unsafe extern "C" fn no_write(_: *mut c_void, _: *const c_void, _: usize, _: *mut c_int) -> c_int {
    -1
}

impl Drop for Output {
    fn drop(&mut self) {
        if !self.stream.is_null() && let Ok(free) = self.symbol(c"pa_simple_free") {
            // SAFETY: the signature of `<pulse/simple.h>`, and a live stream that is not used again.
            unsafe { std::mem::transmute::<*mut c_void, Free>(free)(self.stream) };
        }
        // SAFETY: opened in `open`; the stream that needed it is gone.
        unsafe { libc::dlclose(self.library) };
    }
}
