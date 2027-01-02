//! What the card's copy of the scene's tables holds. The title flushes all of them every frame,
//! and about a third is what it flushed the frame before.

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{BYTES, CARD_TABLES_KNOWN, STRIPE_BYTES, TABLES, stream};

const ROW: usize = 1024;
const ROWS: usize = (BYTES - TABLES) / ROW;

const _: () = assert!(STRIPE_BYTES.is_multiple_of(ROW) && TABLES.is_multiple_of(STRIPE_BYTES));

#[repr(align(64))]
struct Held(UnsafeCell<[u8; BYTES - TABLES]>);

// SAFETY: a range is read and written only while its stripe is held ([`send`]).
unsafe impl Sync for Held {}

static HELD: Held = Held(UnsafeCell::new([0; BYTES - TABLES]));
/// The rows the card holds as `HELD` does. Read and written under the row's stripe.
static KNOWN: [AtomicBool; ROWS] = [const { AtomicBool::new(false) }; ROWS];

/// Copies the rows that differ from what the card holds, `at` bytes into the tables. The card gets
/// them from `HELD`: the title may write a row while it is read, and the two must stay the same.
/// With the switch off they go straight to the card, and `HELD` no longer knows them.
///
/// # Safety
/// `from` and `to` are `at` bytes into the title's tables and the card's, both mapped whole.
/// `at + len` is inside the tables, and the range is in one stripe, which is held.
pub(super) unsafe fn send(from: *const u8, to: *mut u8, at: usize, len: usize) {
    let rows = at / ROW..(at + len).div_ceil(ROW);
    if !CARD_TABLES_KNOWN.on() {
        KNOWN[rows].iter().for_each(|known| known.store(false, Ordering::Relaxed));
        // SAFETY: the ranges the caller vouches for.
        unsafe { stream(from, to, len) };
        return;
    }
    let held = HELD.0.get().cast::<u8>();
    for row in rows {
        let known = KNOWN[row].load(Ordering::Relaxed);
        let whole = row * ROW..(row + 1) * ROW;
        // A row that is not known goes whole, so that all of it is known after.
        let part = if known { whole.start.max(at)..whole.end.min(at + len) } else { whole };
        // SAFETY: a row is inside one stripe and inside the tables, which are mapped whole.
        unsafe {
            let (from, to) = (from.sub(at).add(part.start), to.sub(at).add(part.start));
            let held = held.add(part.start);
            if known && libc::memcmp(from.cast(), held.cast(), part.len()) == 0 {
                pengvin_probe::tally!("title parameters: bytes the card already had", part.len());
                continue;
            }
            std::ptr::copy_nonoverlapping(from, held, part.len());
            stream(held, to, part.len());
        }
        KNOWN[row].store(true, Ordering::Relaxed);
    }
}
