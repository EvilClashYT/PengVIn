//! Keeps some RAM free. Files the title reads at 100 MB a second fill it, and the kernel's cleaner then takes file cache
//! and asks every driver for memory too. Frames of twice the usual length are far more common while it does. What a group
//! gives back by itself never asks the drivers, so a thread of our own asks for that before RAM is full, and only for file
//! cache: nothing goes to swap.
//!
//! The kernel cannot be stopped inside one question, and a group whose file cache is in use makes it search the same pages
//! for up to 300 ms, while the title's frame stands still. So a step asks in small pieces, starts no piece when its time is
//! up, and leaves a group alone that was slow or found too little.
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(20);
/// Free RAM below which some is made, and how much there is then. The kernel's cleaner wakes at 100 to 250 MB on a
/// machine with 32 GB.
const LOW: u64 = 768 << 20;
const ENOUGH: u64 = 1 << 30;
/// With less RAM than this the title leaves little file cache, and the room would be made of files it still reads. A PC
/// of 24 GB shows about 23 GiB: the firmware keeps some.
const RAM_FROM: usize = 22 << 30;
/// Below this, room is made whatever it costs the frame.
const FLOOR: u64 = 400 << 20;
/// Asked for in one step, at most, and asked of the kernel at once.
const STEP: u64 = 64 << 20;
const PIECE: u64 = 4 << 20;
/// No piece starts when the step has taken this long, and below [`FLOOR`].
const STEP_TIME: Duration = Duration::from_millis(5);
const FLOOR_TIME: Duration = Duration::from_millis(20);
/// A group that took longer than [`STEP_TIME`] over a piece is left alone this many times as long.
const SLOW_SHARE: u32 = 50;
/// The longest a group is left alone, and what one gets that found too little.
const LEFT_ALONE: Duration = Duration::from_secs(15);
/// The same below [`FLOOR`], or where there is no other group to ask.
const REST: Duration = Duration::from_secs(2);

/// Gives `bytes` of the group's file cache back; `false` when the kernel found less.
fn give_back(group: &Path, bytes: u64) -> io::Result<bool> {
    match std::fs::write(group.join("memory.reclaim"), format!("{bytes} swappiness=0")) {
        Err(why) if why.kind() == io::ErrorKind::WouldBlock => Ok(false),
        done => done.map(|()| true),
    }
}

fn free() -> io::Result<u64> {
    let mut info = std::mem::MaybeUninit::<libc::sysinfo>::uninit();
    // SAFETY: the call fills the whole structure when it returns 0.
    let info = unsafe {
        if libc::sysinfo(info.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        info.assume_init()
    };
    Ok(info.freeram as u64 * u64::from(info.mem_unit))
}

/// Until when a group is left alone, and until when below [`FLOOR`]: there only a find of too little counts.
#[derive(Clone, Copy, Default)]
struct Rest {
    until: Duration,
    floor_until: Duration,
}

struct Rests(Vec<Rest>);

impl Rests {
    /// The group to ask. Below the floor too, one that is not left alone goes before one that is.
    fn free(&self, must: bool, now: Duration) -> Option<usize> {
        let rested = self.0.iter().position(|rest| rest.until <= now);
        rested.or_else(|| self.0.iter().position(|rest| must && rest.floor_until <= now))
    }

    /// Asks for `bytes` in pieces until they are given, the time is up or no group is left. `now` is any clock that runs
    /// on, `must` is set below the floor.
    fn step(
        &mut self,
        bytes: u64,
        must: bool,
        now: impl Fn() -> Duration,
        mut ask: impl FnMut(usize, u64) -> io::Result<bool>,
    ) -> io::Result<()> {
        let start = now();
        let time = if must { FLOOR_TIME } else { STEP_TIME };
        let most = if self.0.len() > 1 { LEFT_ALONE } else { REST };
        let mut given = 0;
        while given < bytes {
            let asked = now();
            if asked.saturating_sub(start) >= time {
                break;
            }
            let Some(place) = self.free(must, asked) else { break };
            let piece = PIECE.min(bytes - given);
            let full = ask(place, piece)?;
            let done = now();
            let took = done.saturating_sub(asked);
            let rest = &mut self.0[place];
            if !full {
                *rest = Rest { until: done + most, floor_until: done + REST };
                continue;
            }
            given += piece;
            if took > STEP_TIME {
                rest.until = done + (took * SLOW_SHARE).min(most);
            }
        }
        Ok(())
    }
}

fn keep(groups: &[PathBuf], on: fn() -> bool) -> io::Result<()> {
    let began = Instant::now();
    let mut rests = Rests(vec![Rest::default(); groups.len()]);
    let mut making = false;
    loop {
        let room = free()?;
        making = on() && room < if making { ENOUGH } else { LOW };
        let must = room < FLOOR;
        let mut rest = TICK;
        if making && rests.free(must, began.elapsed()).is_some() {
            rests.step(STEP.min(ENOUGH - room), must, || began.elapsed(), |place, piece| give_back(&groups[place], piece))?;
            if must && rests.free(must, began.elapsed()).is_some() {
                rest = Duration::from_millis(1);
            }
        }
        std::thread::sleep(rest);
    }
}

/// Starts the thread once, on a PC with enough RAM for it to help. It works while `on` says so.
pub fn start(on: fn() -> bool) {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| started(on));
}

fn started(on: fn() -> bool) {
    if crate::mem::total() < RAM_FROM {
        return;
    }
    let groups = crate::mem::cleaned_groups();
    if groups.is_empty() {
        tracing::info!("this process may not give file cache back: RAM is left to the kernel");
        return;
    }
    let work = move || {
        if let Err(why) = keep(&groups, on) {
            tracing::warn!(%why, "this kernel does not let us give file cache back");
        }
    };
    if let Err(why) = crate::thread::spawn(crate::thread::Class::Background, "pengvin-ram", 0, work) {
        tracing::warn!(%why, "no thread keeps RAM free");
    }
}
