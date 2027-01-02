//! What a function of the title's starts with, told by a fingerprint: PengVIn holds none of the title's
//! code for it.

use std::sync::atomic::AtomicUsize;

use super::{chain_builtin_detour, own_bytes};

/// How many bytes are looked at, and their fingerprint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Start {
    length: usize,
    print: u64,
}

impl Start {
    pub const fn new(length: usize, print: u64) -> Self {
        Self { length, print }
    }

    /// The fingerprint of `bytes`: the first eight bytes of their BLAKE3 hash.
    pub fn of(bytes: &[u8]) -> Self {
        let [a, b, c, d, e, f, g, h, ..] = *blake3::hash(bytes).as_bytes();
        Self::new(bytes.len(), u64::from_le_bytes([a, b, c, d, e, f, g, h]))
    }

    /// The bytes at `at` in memory, when they are the ones meant.
    pub fn mapped(self, at: usize) -> Option<Vec<u8>> {
        self.find(at, |at, out| {
            pengvin_loader::title_read::read(at as u64, out)
        })
    }

    fn find(self, at: usize, read: impl FnOnce(usize, &mut [u8]) -> bool) -> Option<Vec<u8>> {
        let mut found = vec![0; self.length];
        (read(at, &mut found) && Self::of(&found) == self).then_some(found)
    }
}

/// [`chain_builtin_detour`] for a function known by how it starts. One that a mod hooked before is
/// compared as the title's file on this computer has it.
pub fn chain_known_detour(
    target: usize,
    start: Start,
    detour: usize,
    original: &AtomicUsize,
) -> Result<(), String> {
    let found = start
        .mapped(target)
        .or_else(|| start.find(target, own_bytes::read))
        .ok_or("the title's code there is not as known")?;
    chain_builtin_detour(target, &found, detour, original)
}
