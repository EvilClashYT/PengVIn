//! The noise of the title's bounced light goes on from frame to frame instead of starting again every 32 frames.
//!
//! Each frame's preparation (+0x22_a494) counts frames and keeps the count's low 5 bits, or its low 16 while the
//! title gathers light without end (+0x520_53d0). The light's constants take it from +0x876_a1c0, and the programs
//! draw from it where a probe stands and which way its rays go. With 5 bits a still view gets the same 32 pictures of
//! grain over and over, which shows as a pulse. The count now always keeps 16 bits. The programs hash it or take its
//! low 3 bits; none uses it whole as a place in a table.

use crate::frame_rate::Patched;
use crate::resolution::{Site, write};

const KEEPS: Site = Site {
    at: 0x22_a4a0,
    what: "how much of the frame count the light's noise keeps",
    bytes: &[
        0xba, 0x1f, 0x00, 0x00, 0x00, // mov edx, 0x1f
        0xff, 0xc1, // inc ecx
        0x84, 0xc0, // test al, al
        0x41, 0x0f, 0x45, 0xd0, // cmovne edx, r8d
        0x21, 0xca, // and edx, ecx
        0x89, 0x15, 0x6f, 0xfc, 0x53, 0x08, // mov [+0x876_a124], edx
        0x89, 0x15, 0x05, 0xfd, 0x53, 0x08, // mov [+0x876_a1c0], edx
    ],
};
const KEEPS_16_BITS: [u8; 5] = [0xba, 0xff, 0xff, 0x00, 0x00]; // mov edx, 0xffff

/// # Safety
/// The image of `size` bytes at `base` stays mapped and no thread runs its code yet.
pub unsafe fn apply(base: usize, size: usize) {
    // SAFETY: the caller's promise; `write` compares the site's bytes first.
    match unsafe { write(base, size, &KEEPS, &KEEPS_16_BITS) } {
        Patched::Done => tracing::info!("light noise: goes on past 32 frames"),
        other => tracing::warn!(
            "light noise: NOT changed, {} at +{:#x}: {other:?}",
            KEEPS.what,
            KEEPS.at
        ),
    }
}
