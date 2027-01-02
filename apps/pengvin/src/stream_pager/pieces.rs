//! The pager's RAM on Arc in pages of ours that the card borrows, so the kernel can not take it out.
//!
//! There a pool of the driver's own is one kernel buffer for each block. When free memory is short, the kernel's cleaner
//! waits for the card to take one of them, holding the lock every submission needs, and the frame waits with it. Here
//! the blocks and the lone 64 KiB pages are pieces of [`CHUNK`]s: a buffer for each piece would have every submission
//! lock some 1500 of them.
//!
//! A chunk is made by the pool maker's thread only ([`prepare`]), never on a title thread. With no piece ready a block
//! gets a pool of the driver's own. Chunks stay for the run.
use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use pengvin_gpu::um;

use super::PAGE;
use super::backing::GRAIN;

pengvin_core::switch!(HOLD_PAGER_RAM = "dev.gpu.hold_pager_ram", Never, Launch,
    "Keeps streamed memory in pages the kernel can not take from the card, up to a quarter of the RAM, on an Intel card and a PC with 24 GB or more.");

const CHUNK: usize = 64 << 20;
const PIECES: usize = CHUNK / PAGE;
/// Marks a piece among the ids of `um`'s pools, which count up from 0.
const PIECE: u32 = 1 << 31;
/// A PC of 24 GB shows about 23 GiB: the firmware keeps some.
const RAM_FROM: usize = 22 << 30;
/// How long a piece that was shown rests before it is used again: work on the card that still reads it is done by then,
/// or the kernel has stopped it.
const REST: Duration = Duration::from_secs(10);

struct Chunk {
    pool: u32,
    cpu: usize,
    piece: usize,
}

struct Pieces {
    chunks: Vec<Chunk>,
    /// Zeroed and shown nowhere: 64 KiB pages, blocks.
    clean: [Vec<u32>; 2],
    resting: [VecDeque<(Instant, u32)>; 2],
    full: bool,
}

static HELD: Mutex<Pieces> =
    Mutex::new(Pieces { chunks: Vec::new(), clean: [const { Vec::new() }; 2], resting: [const { VecDeque::new() }; 2], full: false });

fn lock() -> MutexGuard<'static, Pieces> {
    HELD.lock().unwrap_or_else(PoisonError::into_inner)
}

fn slot(len: usize) -> Option<usize> {
    [PAGE, GRAIN].iter().position(|&piece| piece == len)
}

/// How many chunks this PC may hold. The kernel can not swap them out until the title ends.
fn most() -> usize {
    let ram = pengvin_linux::mem::total();
    let arc = pengvin_gpu::device_vendor_id() == Some(0x8086);
    if arc && ram >= RAM_FROM && HOLD_PAGER_RAM.on() { (ram / 4).min(8 << 30) / CHUNK } else { 0 }
}

impl Pieces {
    fn add(&mut self, pool: u32, cpu: usize, slot: usize) {
        let piece = [PAGE, GRAIN][slot];
        let first = self.chunks.len() * PIECES;
        self.chunks.push(Chunk { pool, cpu, piece });
        self.clean[slot].extend((0..CHUNK).step_by(piece).rev().map(|at| PIECE | (first + at / PAGE) as u32));
    }

    fn find(&self, id: u32) -> Option<(&Chunk, usize)> {
        let at = (id & PIECE != 0).then_some((id & !PIECE) as usize)?;
        Some((self.chunks.get(at / PIECES)?, at % PIECES * PAGE))
    }

    fn slot_of(&self, id: u32) -> Option<usize> {
        self.find(id).and_then(|(chunk, _)| slot(chunk.piece))
    }
}

/// Makes a chunk when no piece of `len` bytes is ready and there is room for one.
pub(super) fn prepare(len: usize) {
    let Some(slot) = slot(len) else { return };
    {
        let pieces = lock();
        let rested = pieces.resting[slot].front().is_some_and(|(since, _)| since.elapsed() >= REST);
        if pieces.full || rested || !pieces.clean[slot].is_empty() {
            return;
        }
    }
    // Zeroing a chunk takes some 50 ms: not under the lock, which title threads take. Only this thread adds chunks.
    let held = lock().chunks.len();
    let made = if held < most() { um::dense_pool(CHUNK as u64, 0, um::Origin::TitlePages) } else { None };
    let mut pieces = lock();
    match made {
        Some((pool, cpu)) => pieces.add(pool, cpu, slot),
        None => {
            pieces.full = true;
            if held != 0 {
                tracing::info!(held_mib = (held * CHUNK) >> 20, "stream pager: no more memory is held in place, further blocks are the driver's own");
            }
        }
    }
}

/// A piece of `len` zeroed bytes that is ready.
pub(super) fn take(len: usize) -> Option<u32> {
    let slot = slot(len)?;
    let mut pieces = lock();
    if let Some(id) = pieces.clean[slot].pop() {
        return Some(id);
    }
    let (_, id) = pieces.resting[slot].pop_front_if(|(since, _)| since.elapsed() >= REST)?;
    let (chunk, at) = pieces.find(id)?;
    let cpu = (chunk.cpu + at) as *mut u8;
    drop(pieces);
    // SAFETY: the piece lies in its chunk's window, which stays mapped; it is shown nowhere and nobody else has it.
    unsafe { cpu.write_bytes(0, len) };
    Some(id)
}

/// The pool and the offset behind an id of ours; any other id is a pool itself.
pub(super) fn place(id: u32, offset: usize) -> (u32, usize) {
    if id & PIECE == 0 {
        return (id, offset);
    }
    let pieces = lock();
    let (chunk, at) = pieces.find(id).expect("a piece of a chunk that was made");
    (chunk.pool, at + offset)
}

/// Lets go of a pool that was never shown, or of a piece, which is ready again at once.
pub(super) fn unused(id: u32) {
    if id & PIECE == 0 {
        um::pool_gone(id);
        return;
    }
    let mut pieces = lock();
    match pieces.slot_of(id) {
        Some(slot) => pieces.clean[slot].push(id),
        None => {
            drop(pieces);
            um::pool_gone(id);
        }
    }
}

/// Lets go of a pool whose views are gone, or of a piece, which rests first.
pub(super) fn gone(id: u32) {
    if id & PIECE == 0 {
        um::pool_gone(id);
        return;
    }
    let mut pieces = lock();
    match pieces.slot_of(id) {
        Some(slot) => pieces.resting[slot].push_back((Instant::now(), id)),
        None => {
            drop(pieces);
            um::pool_gone(id);
        }
    }
}
