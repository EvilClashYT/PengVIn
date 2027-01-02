//! Programs written by hand for an Intel Arc card. They read the title's memory at its own addresses and images through
//! the translator's set 0.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, Once};

use pengvin_shader::{LiteralSamplerSlot, Target};

pengvin_core::switch!(
    ARC_PROGRAMS = "dev.gpu.arc_programs",
    Intel,
    Launch,
    "Runs programs written by hand on an Intel Arc card in place of the translated ones."
);

/// What a constant buffer that is missing reads, `ZEROES` in `indexed_images.glsl`. It lies in the cell kept for the ray
/// queries' counter, clear of the counter's page.
const ZEROES: usize = (1 << 37) - (20 << 20) + (64 << 10);
const BYTES: usize = 4096;

pub(in crate::d3d12x) fn start() {
    static MADE: Once = Once::new();
    if !runs_on(&crate::d3d12x::backend::shader_target()) {
        return;
    }
    MADE.call_once(|| {
        assert!(
            crate::d3d12x::rq_null_tlas::cell(),
            "the empty constant buffer at {ZEROES:#x} cannot be made"
        );
        // SAFETY: `cell` mapped these bytes, and no program writes them.
        unsafe { std::ptr::write_bytes(ZEROES as *mut u8, 0, BYTES) };
    });
}

pub(super) fn runs_on(target: &Target) -> bool {
    target.arc && ARC_PROGRAMS.on()
}

/// Says once for each program that it stands in for the title's.
pub(super) fn chosen(name: &'static str) {
    static TOLD: Mutex<BTreeSet<&str>> = Mutex::new(BTreeSet::new());
    if TOLD.lock().unwrap_or_else(|e| e.into_inner()).insert(name) {
        tracing::info!(
            name,
            "dev.gpu.arc_programs: a program written by hand stands in for the title's"
        );
    }
}

/// The word each sampler's slot goes in: the specialization constant with the sampler's number, which `build.rs` checks.
pub(super) fn sampler_slots(words: &[u32], samplers: &[[u32; 4]]) -> Vec<LiteralSamplerSlot> {
    const DECORATE: u32 = 71;
    const SPEC_ID: u32 = 1;
    const SPEC_CONSTANT: u32 = 50;
    let mut numbers = BTreeMap::new();
    let mut slots = Vec::new();
    let mut at = 5;
    while at < words.len() {
        let size = (words[at] >> 16) as usize;
        match (words[at] & 0xffff, &words[at + 1..at + size]) {
            (DECORATE, &[id, SPEC_ID, number]) => {
                numbers.insert(id, number as usize);
            }
            (SPEC_CONSTANT, &[_, id, _]) => {
                if let Some(&number) = numbers.get(&id) {
                    let ssharp = samplers[number];
                    slots.push(LiteralSamplerSlot {
                        ssharp,
                        compare: ssharp[0] >> 12 & 7 != 0,
                        word_offset: at + 3,
                    });
                }
            }
            _ => {}
        }
        at += size;
    }
    slots
}
