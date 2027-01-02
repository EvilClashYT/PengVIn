//! Use the PS5's engine and motor effects while a DualSense or Steam Controller plays HD haptics.
//!
//! Found by Chris346logo/dualsense-ps5-parity 1.3 (GPL-3.0-or-later), and the layers by a-elkaim for larp and swad231 for
//! VODKA (GPL-3.0).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use pengvin_loader::detour::detour;

/// Finds the settings of the engine's haptics for a class of vehicle, by a key that differs between the builds. With this
/// build's they fade as the car revs up. With the PS5's a floored car is at its strongest.
const ENGINE: usize = 0x83_ca10;
const ENGINE_ENTRY: [u8; 7] = [0xff, 0xc9, 0x83, 0xf9, 0x04, 0x77, 0x1b];
const FIND: usize = 0x83_ca40;
/// For classes 1 to 5. The fourth has none.
const KEYS: [Option<EngineKeys>; 5] = [
    Some(EngineKeys { here: 0x4e02_24c1, ps5: 0xb021_20b1 }),
    Some(EngineKeys { here: 0xe585_9c7d, ps5: 0x95e6_2057 }),
    Some(EngineKeys { here: 0x27f0_c939, ps5: 0x9fee_c5bd }),
    None,
    Some(EngineKeys { here: 0xfcd1_a8e2, ps5: 0x8097_c4c8 }),
];

#[derive(Clone, Copy)]
struct EngineKeys {
    here: u32,
    ps5: u32,
}

/// Shakes the pad for vehicles, weapons and impacts: a duration, a strength and a delay.
const SHAKE: usize = 0x112_d920;
const SHAKE_ENTRY: [u8; 12] = [0x48, 0x83, 0xec, 0x38, 0xc5, 0xf2, 0x59, 0x05, 0x64, 0xa8, 0x71, 0x05];
/// The same for the motor tracks that some sounds carry, such as the engine's. The PS5 has no use for them, as its pad
/// plays those sounds' haptics.
const TRACK: usize = 0x223_4860;
const TRACK_ENTRY: [u8; 12] = [0x48, 0x83, 0xec, 0x38, 0xc5, 0xf2, 0x59, 0x05, 0x24, 0x39, 0x61, 0x04];
/// Splits one strength between the two motors.
const SPLIT: usize = 0x43a_2ba0;
const SPLIT_ENTRY: [u8; 16] = [
    0xc5, 0xfa, 0x10, 0x05, 0x30, 0x43, 0xc2, 0x01, 0xc5, 0xe8, 0x57, 0xd2, 0xc5, 0xfa, 0x5d, 0xc1,
];
/// Both shakes multiply by the player's vibration strength, which their entries read here.
const STRENGTH: usize = 0x684_8190;
/// Where they hand the two motors' levels, and the object that takes them.
const SUBMIT: usize = 0x112_d9d0;
const SHAKES: usize = 0xab7_78d0;

/// The branch after the title asks whether its pad has haptics, which this build's never has. Taken, sounds such as crashes,
/// wheels, surfaces and water play the layers that were made for them.
const LAYERS: usize = 0x43_b9e0;
const LAYERS_OFF: [u8; 2] = [0x75, 0x06];
const LAYERS_ON: u8 = 0xeb;

type Find = extern "win64" fn(u32) -> usize;
type Shake = extern "win64" fn(i32, f32, i32) -> usize;
type Track = extern "win64" fn(i32, f32) -> usize;
type Split = extern "win64" fn(*mut u8, f32);
type Submit = extern "win64" fn(usize, i32, i32, i32, i32, i32) -> usize;

static BASE: AtomicUsize = AtomicUsize::new(0);
static ENGINE_WAS: AtomicUsize = AtomicUsize::new(0);
static SHAKE_WAS: AtomicUsize = AtomicUsize::new(0);
static TRACK_WAS: AtomicUsize = AtomicUsize::new(0);
static SPLIT_WAS: AtomicUsize = AtomicUsize::new(0);
static HAS_LAYERS: AtomicBool = AtomicBool::new(false);
static LAYERS_PLAY: AtomicBool = AtomicBool::new(false);
/// The classes that the log has told about.
static TOLD: AtomicU32 = AtomicU32::new(0);

/// # Safety
/// `F` is the type of the function at `address`.
unsafe fn function<F: Copy>(address: usize) -> F {
    const { assert!(size_of::<F>() == size_of::<usize>()) };
    // SAFETY: the caller's.
    unsafe { std::mem::transmute_copy(&address) }
}

/// Does all that the title's own does, which is therefore never called.
extern "win64" fn engine(class: u32) -> usize {
    let index = class.wrapping_sub(1) as usize;
    let Some(keys) = KEYS.get(index).copied().flatten() else {
        return 0;
    };
    // The engine lookup can precede the first waveform that wakes the grips.
    if super::dualsense_felt() || super::steam_capture() {
        let found = find(keys.ps5);
        if TOLD.fetch_or(1 << index, Ordering::Relaxed) & 1 << index == 0 {
            tracing::info!(class, found = found != 0, "haptics: the PS5's engine settings");
        }
        if found != 0 {
            return found;
        }
    }
    find(keys.here)
}

fn find(key: u32) -> usize {
    // SAFETY: the function that the title's lookup calls, with one of its keys.
    let find = unsafe { function::<Find>(BASE.load(Ordering::Acquire) + FIND) };
    find(key)
}

fn shake_level(strength: f32) -> i32 {
    if strength > 0.0 { strength.min(1.0).mul_add(254.0, 1.0) as i32 } else { 0 }
}

/// The title's own vibration strength, once its place is known.
fn player_strength() -> Option<f32> {
    if SHAKE_WAS.load(Ordering::Acquire) == 0 {
        return None;
    }
    // SAFETY: an aligned number of the mapped image, which the title's shake reads as well.
    let number = unsafe { &*((BASE.load(Ordering::Acquire) + STRENGTH) as *const AtomicU32) };
    Some(f32::from_bits(number.load(Ordering::Relaxed)))
}

/// Whether the player has turned vibration off in the title.
pub(super) fn muted() -> bool {
    // The title stores 0.00001 for Off when loading the player's settings.
    matches!(player_strength(), Some(0.0 | 0.00001))
}

/// Switch the title's extra haptic layers from the input poll alone.
pub(super) fn play_layers(on: bool) {
    if !HAS_LAYERS.load(Ordering::Acquire) || LAYERS_PLAY.swap(on, Ordering::Relaxed) == on {
        return;
    }
    let at = BASE.load(Ordering::Acquire) + LAYERS;
    let first = if on { LAYERS_ON } else { LAYERS_OFF[0] };
    // SAFETY: the branch that `install` found. The title can run it meanwhile and reads one form or the other, as they differ
    // in one byte.
    match unsafe { pengvin_linux::mem::patch(at, 1, |code| code[0] = first) } {
        Ok(()) => tracing::debug!(on, "haptics: the title's extra layers"),
        Err(error) => {
            HAS_LAYERS.store(false, Ordering::Release);
            tracing::warn!(%error, "haptics: the title's extra layers could not be switched");
        }
    }
}

extern "win64" fn shake(duration: i32, strength: f32, delay: i32) -> usize {
    if !super::mixing_motors() {
        // SAFETY: set before the title could get here.
        let shake = unsafe { function::<Shake>(SHAKE_WAS.load(Ordering::Acquire)) };
        return shake(duration, strength, delay);
    }
    let base = BASE.load(Ordering::Acquire);
    let level = shake_level(strength * player_strength().unwrap_or(1.0));
    // SAFETY: called as the title's function calls it.
    let submit = unsafe { function::<Submit>(base + SUBMIT) };
    submit(base + SHAKES, duration, level, duration, level, delay)
}

extern "win64" fn track(duration: i32, strength: f32) -> usize {
    if super::mixing_motors() {
        return 0;
    }
    // SAFETY: set before the title could get here.
    let track = unsafe { function::<Track>(TRACK_WAS.load(Ordering::Acquire)) };
    track(duration, strength)
}

/// The heavy and the light motor for one strength.
fn split_levels(strength: f32) -> (f32, f32) {
    if strength.is_nan() || strength <= 0.0 {
        (0.0, 0.0)
    } else if strength < 0.1 {
        (0.0, strength * 5.833_333_5 + 0.416_666_7)
    } else {
        (strength.min(1.0) * 0.925 + 0.075, if strength < 0.9 { 0.0 } else { 1.0 })
    }
}

extern "win64" fn split(motors: *mut u8, strength: f32) {
    if !super::mixing_motors() {
        // SAFETY: set before the title could get here.
        let split = unsafe { function::<Split>(SPLIT_WAS.load(Ordering::Acquire)) };
        return split(motors, strength);
    }
    let (heavy, light) = split_levels(strength);
    // SAFETY: the title's object, where its function writes the same two numbers.
    unsafe {
        motors.add(0x10).cast::<f32>().write_unaligned(light);
        motors.add(0x14).cast::<f32>().write_unaligned(heavy);
    }
}

/// # Safety
/// The image of `size` bytes at `base` stays mapped and nothing of it runs yet.
pub(super) unsafe fn install(base: usize, size: usize) {
    if SHAKES >= size {
        return;
    }
    BASE.store(base, Ordering::Release);
    // The offsets are those of the 32-bit addresses in the entries. The engine's ends with a branch, but its copy never runs.
    let places: [(&str, usize, &[u8], &[usize], usize, &AtomicUsize); 4] = [
        ("engine", ENGINE, &ENGINE_ENTRY, &[], engine as *const () as usize, &ENGINE_WAS),
        ("shake", SHAKE, &SHAKE_ENTRY, &[8], shake as *const () as usize, &SHAKE_WAS),
        ("track", TRACK, &TRACK_ENTRY, &[8], track as *const () as usize, &TRACK_WAS),
        ("split", SPLIT, &SPLIT_ENTRY, &[4], split as *const () as usize, &SPLIT_WAS),
    ];
    for (what, at, entry, addresses, hook, was) in places {
        // SAFETY: whole instructions at the start of an idle function, compared first, and the hook has its signature.
        match unsafe { detour(base + at, entry, addresses, hook, was) } {
            Ok(()) => tracing::info!(what, "haptics: PS5 effects for DualSense and Steam Controller"),
            Err(error) => tracing::warn!(what, %error, "haptics: stays as on the Xbox"),
        }
    }
    // SAFETY: inside the image.
    let layers = unsafe { ((base + LAYERS) as *const [u8; 2]).read() } == LAYERS_OFF;
    HAS_LAYERS.store(layers, Ordering::Release);
    tracing::info!(layers, "haptics: the title's extra layers");
}
