//! Copies to the card's memory that the title does not wait for. It flushes the constants and the
//! scene's tables on the thread that builds the frame, and the card reads them only in work that
//! is submitted later, so the submission waits instead ([`settled`]).

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::OnceLock;
use std::sync::atomic::Ordering;

use pengvin_linux::thread::{Class, spawn};
use pengvin_probe::{Condvar, Mutex};

use super::{AT, CARD_COPIES_APART, live_lines, lock, pieces, send};

/// A shorter copy is over before a thread wakes.
const WORTH: usize = 64 * 1024;

struct Copy {
    base: usize,
    lines: Vec<Range<usize>>,
}

struct Copies {
    left: VecDeque<Copy>,
    asked: u64,
    landed: u64,
    card_waits: bool,
}

static COPIES: Mutex<Copies> = Mutex::new(Copies { left: VecDeque::new(), asked: 0, landed: 0, card_waits: false });
static ASKED: Condvar = Condvar::new();
static LANDED: Condvar = Condvar::new();

fn runs() -> bool {
    static RUNS: OnceLock<bool> = OnceLock::new();
    *RUNS.get_or_init(|| {
        spawn(Class::Present, "pengvin-copies", 0, work)
            .inspect_err(|why| tracing::warn!(%why, "title parameters: no thread for the copies, the title waits for them"))
            .is_ok()
    })
}

fn work() {
    let mut copies = lock(&COPIES);
    loop {
        let Some(Copy { base, lines }) = copies.left.pop_front() else {
            copies = ASKED.wait(copies).unwrap_or_else(|e| e.into_inner());
            continue;
        };
        drop(copies);
        if AT.load(Ordering::Acquire) == base {
            lines.into_iter().flat_map(pieces).for_each(|piece| send(base, piece));
        }
        copies = lock(&COPIES);
        copies.landed += 1;
        LANDED.notify_all();
    }
}

/// Whether the copy is taken over; if not, the caller makes it. The rows in use are looked up here:
/// the title may free one before the thread gets to it, while the frame still reads it.
pub(super) fn take(base: usize, at: usize, len: usize) -> bool {
    if len < WORTH || !CARD_COPIES_APART.on() || !runs() {
        return false;
    }
    let mut lines = Vec::new();
    if !live_lines(base, at, len, &mut |live| lines.push(live)) {
        lines.clear();
        lines.push(at - base..at - base + len);
    }
    let mut copies = lock(&COPIES);
    if copies.card_waits {
        return false;
    }
    copies.left.push_back(Copy { base, lines });
    copies.asked += 1;
    drop(copies);
    ASKED.notify_one();
    true
}

/// Waits until every copy asked for before the call has landed. The title's submissions and signals
/// call it before they take a lock: the work they send or let go may read what the title flushed.
pub fn settled() {
    let mut copies = lock(&COPIES);
    let asked = copies.asked;
    while copies.landed < asked {
        copies = LANDED.wait(copies).unwrap_or_else(|e| e.into_inner());
    }
}

/// The card is about to wait on a word in memory by itself. The title may store that word right
/// after its flush, with no submission in between, so from here on the title makes its own copies.
pub fn card_waits() {
    lock(&COPIES).card_waits = true;
}
