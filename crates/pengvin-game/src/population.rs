//! How full the streets are: a share of the people, traffic and parked cars the title wants.
//!
//! What the title does (retail build, image offsets): three functions without arguments return how much of its
//! population it wants right now, each a product of the factors of the time, zone, weather and scripts, held to a
//! ceiling. +0x513f300 is for moving traffic, +0x4f566a0 for parked cars and +0x40580 for people. What spawns cars and
//! people reads them, and what is already there leaves as it always does, out of sight.
//!
//! So all three are hooked, and what they return is multiplied by the player's share, one for all of them or one of its
//! own. A script that asks for none still
//! gets none, and the cars and people a mission makes itself don't go through here.

use std::sync::atomic::Ordering::{Acquire, Relaxed};
use std::sync::atomic::{AtomicU32, AtomicUsize};

pengvin_core::bounded!(
    /// The share of the title's own people and traffic, 1.0 all of it.
    pub struct Population(f32) = 1.0,
    share if (0.25..=1.0).contains(&share),
    "a share from 0.25 to 1.0",
    slider 0.25 ..= 1.0 by 0.05
);

/// The three functions and the whole first instructions the hook moves.
const TRAFFIC: usize = 0x513_f300;
const TRAFFIC_HEAD: [u8; 8] = [0xc5, 0xfa, 0x10, 0x05, 0x0c, 0x8a, 0x36, 0x05];
const PARKED: usize = 0x4f5_66a0;
const PARKED_HEAD: [u8; 8] = [0xc5, 0xfa, 0x10, 0x05, 0x78, 0x16, 0x55, 0x05];
const PEOPLE: usize = 0x4_0580;
const PEOPLE_HEAD: [u8; 10] = [0x48, 0x83, 0xec, 0x48, 0xc5, 0xf8, 0x29, 0x7c, 0x24, 0x30];

/// What the title counts on its own, in the order of the hooks.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Traffic,
    Parked,
    People,
}

static ORIGINALS: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
static SHARE: AtomicU32 = AtomicU32::new(0x3f80_0000);
/// Each part's own share, 0 while it follows [`SHARE`].
static OWN: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];

pub fn population() -> Population {
    Population::new(f32::from_bits(SHARE.load(Relaxed))).unwrap_or_default()
}

/// Sets every part, also one that had a share of its own.
pub fn set_population(share: Population) {
    SHARE.store(share.get().to_bits(), Relaxed);
    for own in &OWN {
        own.store(0, Relaxed);
    }
}

/// The part's own share, None while it follows [`population`].
pub fn own(part: Part) -> Option<Population> {
    Population::new(f32::from_bits(OWN[part as usize].load(Relaxed))).ok()
}

pub fn set_own(part: Part, share: Option<Population>) {
    OWN[part as usize].store(share.map_or(0, |share| share.get().to_bits()), Relaxed);
}

/// Whether a part's own share differs from the one for all.
pub fn differs(all: Population, own: [Option<Population>; 3]) -> bool {
    own.into_iter().flatten().any(|share| share != all)
}

fn share(which: usize) -> f32 {
    let own = f32::from_bits(OWN[which].load(Relaxed));
    if own > 0.0 { own } else { f32::from_bits(SHARE.load(Relaxed)) }
}

unsafe extern "win64" fn wanted<const WHICH: usize>() -> f32 {
    // SAFETY: set to the checked function, which takes nothing and returns a float, before its hook was placed.
    let title = unsafe { std::mem::transmute::<usize, unsafe extern "win64" fn() -> f32>(ORIGINALS[WHICH].load(Acquire)) };
    // SAFETY: the title's own call.
    unsafe { title() * share(WHICH) }
}

/// # Safety
/// `base` maps the supported image of `size` bytes, whose entry point has not run.
pub unsafe fn install(base: usize, size: usize) {
    let regions = [(TRAFFIC, 81, 0x1a3a_154d_e405_b40e), (PARKED, 41, 0xcbc2_f585_2fe5_2f1e), (PEOPLE, 136, 0xfec3_49fa_6d03_cfc7)];
    for (at, len, hash) in regions {
        // SAFETY: inside the mapped image (checked first).
        if at + len > size || crate::first_person::fnv(unsafe { std::slice::from_raw_parts((base + at) as *const u8, len) }) != hash {
            tracing::info!("population: another title build, the streets stay as full as the title wants");
            return;
        }
    }
    let hooks: [(usize, &[u8], &[usize], usize); 3] = [
        (TRAFFIC, &TRAFFIC_HEAD, &[4], wanted::<0> as *const () as usize),
        (PARKED, &PARKED_HEAD, &[4], wanted::<1> as *const () as usize),
        (PEOPLE, &PEOPLE_HEAD, &[], wanted::<2> as *const () as usize),
    ];
    for ((at, head, relative, hook), original) in hooks.into_iter().zip(&ORIGINALS) {
        // SAFETY: whole instructions checked above, their PC-relative fields named, in code yet to run.
        if let Err(error) = unsafe { pengvin_loader::detour::detour(base + at, head, relative, hook, original) } {
            tracing::warn!(%error, "population: not hooked, some of the streets stay as full as the title wants");
            return;
        }
    }
    tracing::info!(share = population().get(), "population: people and traffic follow the player's share");
}
