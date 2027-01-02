//! The title caps the turn it reports for a fast wheel, in the direction the wheel rolls about the
//! vehicle's axle, but applies it about the part's own. Without this, rims fitted the other way
//! round (most right-hand ones) are reported as turning backward.

use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

use pengvin_loader::detour;

use crate::frame_rate::Patched;
use crate::resolution::{Site, matches};

const PLACES: Site = Site {
    at: 0x4f4_7a55,
    what: "a vehicle's call that places its wheels",
    bytes: &[0xe8, 0x76, 0x01, 0x00, 0x00],
};
const PLACE: usize = 0x4f4_7bd0;
const CAPS: Site = Site {
    at: 0x4f4_9237,
    what: "the call that caps a wheel part's turn",
    bytes: &[0xe8, 0x34, 0x07, 0x00, 0x00],
};
const CAP: usize = 0x4f4_9970;

/// The first row of a vehicle's matrix: its axle.
const VEHICLE_AXLE: usize = 0x40;

type Axis = [f32; 3];
type Place = unsafe extern "win64" fn(
    usize,
    usize,
    usize,
    usize,
    usize,
    usize,
    usize,
    usize,
    usize,
    usize,
) -> usize;
type Cap = unsafe extern "win64" fn(*const Axis, usize, usize, usize, usize, f32) -> f32;

static BASE: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static AXLE: Cell<Axis> = const { Cell::new([0.0; 3]) };
}

#[allow(clippy::too_many_arguments)]
unsafe extern "win64" fn place(
    wheels: usize,
    a: usize,
    vehicle: usize,
    b: usize,
    c: usize,
    d: usize,
    e: usize,
    f: usize,
    g: usize,
    h: usize,
) -> usize {
    let original =
        unsafe { std::mem::transmute::<usize, Place>(BASE.load(Ordering::Acquire) + PLACE) };
    let axle = if vehicle == 0 {
        [0.0; 3]
    } else {
        unsafe { *((vehicle + VEHICLE_AXLE) as *const Axis) }
    };
    let outer = AXLE.replace(axle);
    let placed = unsafe { original(wheels, a, vehicle, b, c, d, e, f, g, h) };
    AXLE.set(outer);
    placed
}

unsafe extern "win64" fn cap(
    axle: *const Axis,
    y: usize,
    z: usize,
    last_y: usize,
    last_z: usize,
    turn: f32,
) -> f32 {
    let original = unsafe { std::mem::transmute::<usize, Cap>(BASE.load(Ordering::Acquire) + CAP) };
    let own = unsafe { *axle };
    let same_way: f32 = own
        .iter()
        .zip(AXLE.get())
        .map(|(own, vehicle)| own * vehicle)
        .sum();
    unsafe {
        original(
            axle,
            y,
            z,
            last_y,
            last_z,
            if same_way < 0.0 { -turn } else { turn },
        )
    }
}

/// # Safety
/// The image at `base` is mapped and stays so, and no thread runs its code yet.
pub unsafe fn install(base: usize, size: usize) {
    for site in [&PLACES, &CAPS] {
        if unsafe { matches(base, size, site) } != Patched::Done {
            tracing::warn!(
                what = site.what,
                "wheel turn: the title's bytes are not the ones expected (another build?)"
            );
            return;
        }
    }
    BASE.store(base, Ordering::Release);
    for (site, hook) in [
        (&PLACES, place as *const () as usize),
        (&CAPS, cap as *const () as usize),
    ] {
        let bytes = site.bytes.first_chunk().unwrap();
        if let Err(error) = unsafe { detour::call_site(base + site.at, bytes, hook) } {
            tracing::warn!(%error, what = site.what, "wheel turn: some rims are reported as turning backward");
            return;
        }
    }
}
