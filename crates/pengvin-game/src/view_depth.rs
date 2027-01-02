//! The draw that puts the depth back into 0..1 in the frame that switches to first person.
//!
//! For that frame the title draws the world into 0..0.9 of the depth range. `0x2618720` then copies the depth and
//! scales it back with one full-screen draw. The draw's pipeline is first made when it is first needed, by a job, and
//! until that job is done the title drops the draw. So the first switch of a session keeps the scaled depth for a
//! frame, and everything that places the world from it is about 11% too far away.
//!
//! The title can wait for a pipeline: it sets [`WAIT`] in the command context around draws that must not be missing.
//! This does the same around this one draw.

use std::sync::OnceLock;

use crate::frame_rate::Patched;
use crate::resolution::{Site, matches};

/// In the title's command context: 1 makes a missing pipeline on the spot, 0 leaves it to a job.
const WAIT: usize = 0x1_26e2;

const DRAW_CALL: Site = Site {
    at: 0x261_8e9f,
    what: "the call that draws the depth back into its range",
    bytes: &[
        0x48, 0x89, 0xf1, 0xc5, 0xf8, 0x11, 0x4a, 0x28, 0x4c, 0x89, 0x42, 0x38, 0xc5, 0xf8, 0x13, 0x72, 0x40, 0xe8,
        0x3b, 0x1e, 0xc9, 0xfd,
    ],
};
const CALL_AT: usize = 0x261_8eb0;
const CALL: [u8; 5] = [0xe8, 0x3b, 0x1e, 0xc9, 0xfd];

const DRAW: Site = Site {
    at: 0x2a_acf0,
    what: "the function that draws the vertices set up before",
    bytes: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x8b, 0x81, 0x90, 0x21, 0x01, 0x00],
};

/// Where the title reads [`WAIT`] on its way to a pipeline.
const READS: Site = Site {
    at: 0x3_2759,
    what: "the read of the context's byte before the pipeline lookup",
    bytes: &[0x8a, 0x97, 0xe2, 0x26, 0x01, 0x00, 0xe8, 0x6c, 0x7e, 0xb2, 0x00],
};

type Draw = unsafe extern "win64" fn(*mut u8);

static TITLE: OnceLock<Draw> = OnceLock::new();

unsafe extern "win64" fn drawn(context: *mut u8) {
    let Some(&draw) = TITLE.get() else { return };
    // SAFETY: the title's own context, which only this thread records into, and its own function.
    unsafe {
        let wait = context.add(WAIT);
        let before = wait.read();
        wait.write(1);
        draw(context);
        wait.write(before);
    }
}

/// # Safety
/// The title's image is mapped at `base` and none of its threads runs yet.
pub unsafe fn install(base: usize, size: usize) {
    for site in [&DRAW_CALL, &DRAW, &READS] {
        // SAFETY: forwarded from the caller.
        if unsafe { matches(base, size, site) } != Patched::Done {
            tracing::warn!("first person depth: {} differs (another build?)", site.what);
            return;
        }
    }
    // SAFETY: the function's bytes were checked above.
    TITLE.get_or_init(|| unsafe { std::mem::transmute::<usize, Draw>(base + DRAW.at) });
    // SAFETY: the call's bytes were checked above, and no thread runs it yet.
    if let Err(error) = unsafe { pengvin_loader::detour::call_site(base + CALL_AT, &CALL, drawn as *const () as usize) } {
        tracing::warn!(%error, "first person depth: the draw is not hooked");
    }
}
