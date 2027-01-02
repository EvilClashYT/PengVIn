//! The sounds of the title's console menu, for the mods' games in it.
//!
//! The menu's script makes a sound from its bank and plays it at the TV, a call each, then cleans
//! it up. What it passed is kept and passed again for the same sound among ours, so it comes from
//! the same TV just as loud. Until the title's own menu made one there is nothing to repeat.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::lock;

/// A sound of the console's menu, by the title's name for it.
#[derive(Clone, Copy, PartialEq, Debug)]
#[repr(u32)]
pub(super) enum Sound {
    Move = 0xBB55_055B,
    Choose = 0xA232_ED09,
}

/// The menu's bank of sounds.
const BANK: u32 = 0xC114_AC5C;
/// `AUDIO::_AUDIO_SOUNDBANK_CREATE(bank's name, 0)`: the title's number for it.
const BANK_CREATE: u64 = 0x7597_4C32_670B_A685;
/// `AUDIO::_AUDIO_SOUNDBANK_CLEANUP(bank)`.
const BANK_CLEANUP: u64 = 0x8CEF_1452_C8BF_AFA2;
/// `AUDIO::_AUDIO_SOUNDBANK_SOUND_CREATE(bank, sound's name, how)`: the title's number for it, or
/// below 0. Made the menu's way, a sound still there is made anew in its place.
const CREATE: u64 = 0xEA8B_DD2E_7DA9_31BA;
/// `AUDIO::_AUDIO_SOUNDBANK_SOUND_PLAY(sound, how)`.
const PLAY: u64 = 0x8EC3_AB43_B3C1_28B2;
/// `AUDIO::_AUDIO_SOUNDBANK_SOUND_CLEANUP(sound)`.
const CLEANUP: u64 = 0x0640_0395_7193_92FD;
/// The title lets a sound of the menu be for this long.
const LASTS: Duration = Duration::from_millis(1500);

/// What [`CREATE`] and [`PLAY`] read of their `how`.
type Made = [u64; 4];
type Played = [u64; 10];

/// The title loads 16 bytes at once from 0x28 on, and faults where those are not aligned.
#[repr(C, align(16))]
struct PlayedAt {
    before: u64,
    how: Played,
}

#[derive(Default)]
struct State {
    bank: Option<u32>,
    made: Option<(u32, Made)>,
    how: Option<(Made, Played)>,
    /// The sound of ours there is, to be cleaned up.
    ours: Option<(u32, Instant)>,
    /// Not all of the title's calls are followed: no sound is made.
    unknown: bool,
}

#[derive(Default)]
pub(super) struct Sounds(Mutex<State>);

/// `args`' word `at`, 32-bit values with whatever was there above.
fn word(args: &[u64], at: usize) -> Option<u32> {
    args.get(at).map(|&w| w as u32)
}

/// The `N` words the argument `at` points to.
fn read<const N: usize>(args: &[u64], at: usize) -> Option<[u64; N]> {
    let mut words = [[0; 8]; N];
    pengvin_loader::title_read::read(*args.get(at)?, words.as_flattened_mut()).then(|| words.map(u64::from_le_bytes))
}

impl Sounds {
    /// Follows the title's calls, with `user` for [`heard`](Self::heard)'s and
    /// [`ending`](Self::ending)'s callers. False if any cannot be followed: ours are silent then.
    pub fn follow(
        &self,
        user: usize,
        ending: pengvin_mod::native_watch::NativePreFn,
        heard: pengvin_mod::native_watch::NativePostFn,
    ) -> bool {
        use super::super::native_watch::watch_builtin_for as watch;
        let before = [BANK_CLEANUP, CLEANUP].iter().all(|&hash| {
            watch(hash, Some(ending), None, user) != 0
        });
        let after = [BANK_CREATE, CREATE, PLAY].iter().all(|&hash| {
            watch(hash, None, Some(heard), user) != 0
        });
        let followed = before && after;
        if !followed {
            self.lose();
        }
        followed
    }

    /// The title's calls are not followed any more.
    pub fn lose(&self) {
        *lock(&self.0) = State { unknown: true, ..State::default() };
    }

    /// The title made its call `hash`, which gave `result`.
    pub fn heard(&self, hash: u64, args: &[u64], result: u64) {
        let mut state = lock(&self.0);
        if state.unknown {
            return;
        }
        let number = u32::try_from(result as i32).ok();
        match hash {
            BANK_CREATE if word(args, 0) == Some(BANK) => state.bank = number,
            CREATE if word(args, 1) == Some(Sound::Move as u32) => {
                state.bank = word(args, 0);
                state.made = number.zip(read(args, 2));
                // The title's now, and the title's to clean up.
                if state.ours.is_some_and(|(ours, _)| Some(ours) == number) {
                    state.ours = None;
                }
            }
            PLAY => {
                if let Some((_, made)) = state.made.take_if(|(sound, _)| Some(*sound) == word(args, 0))
                    && let Some(played) = read(args, 1)
                {
                    state.how = Some((made, played));
                }
            }
            _ => {}
        }
    }

    /// The title is about to make its call `hash`, which ends a sound or the bank.
    pub fn ending(&self, hash: u64, args: &[u64], call: impl FnMut(u64, &[u64]) -> Option<u64>) {
        let mut state = lock(&self.0);
        let what = word(args, 0);
        if hash == CLEANUP && state.ours.is_some_and(|(ours, _)| Some(ours) == what) {
            state.ours = None;
        } else if hash == BANK_CLEANUP && state.bank == what {
            state.bank = None;
            state.clean_up(call);
        }
    }

    /// One frame of the title: plays `sound` with `call`, on the script thread.
    pub fn tick(
        &self,
        now: Instant,
        sound: Option<Sound>,
        mut call: impl FnMut(u64, &[u64]) -> Option<u64>,
    ) {
        let mut state = lock(&self.0);
        if state.ours.is_some_and(|(_, since)| now.saturating_duration_since(since) >= LASTS) {
            state.clean_up(&mut call);
        }
        let Some(((sound, bank), (made, how))) = sound.zip(state.bank).zip(state.how) else {
            return;
        };
        let made = call(CREATE, &[bank.into(), sound as u64, made.as_ptr() as u64]);
        let Some(number) = made.and_then(|n| u32::try_from(n as i32).ok()) else {
            return;
        };
        if state.ours.is_some_and(|(before, _)| before != number) {
            state.clean_up(&mut call);
        }
        state.ours = Some((number, now));
        let at = PlayedAt { before: 0, how };
        call(PLAY, &[number.into(), at.how.as_ptr() as u64]);
    }
}

impl State {
    fn clean_up(&mut self, mut call: impl FnMut(u64, &[u64]) -> Option<u64>) {
        if let Some((sound, _)) = self.ours.take() {
            call(CLEANUP, &[sound.into()]);
        }
    }
}
