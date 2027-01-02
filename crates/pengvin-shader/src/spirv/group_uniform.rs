//! Proof that every wave of a compute group comes to each `s_barrier` together.
//!
//! [`has_nonuniform_barrier`](super::wave64::has_nonuniform_barrier) looks at the shape of the control flow alone: a
//! barrier behind any early exit counts as one that some waves may miss. Many programs leave early on a flag they read
//! back from group memory after a barrier, and every wave reads the same flag. This follows the values: which registers
//! may differ between waves, which branches hang on them, and whether a barrier lies where only some waves come.
//! Whatever it does not know counts as different, which leaves the barrier as it was.

use super::cfg::{Cfg, Cond, Terminator};
use super::wave64::is_safe_mask_b64_bitwise;
use crate::gfx10::effects::{Effects, Spaces};
use crate::gfx10::{Encoding, Fields, Instruction, Operand};

const EXEC_BITS: u128 = 3 << 126;
/// `null` reads as 0 whatever was written to it.
const NULL_BIT: u128 = 1 << 125;
const ALL_LANES: u8 = 193;

#[derive(Clone, PartialEq, Eq)]
struct State {
    /// Scalars that may differ between waves.
    waves: u128,
    /// Scalars that, read as a lane mask, may differ between lanes (a superset of `waves`).
    lanes: u128,
    /// Vector registers that may differ between lanes or waves.
    vectors: [bool; 256],
    scc: bool,
    /// EXEC is known to hold every lane.
    full: bool,
}

impl State {
    fn merge(&mut self, other: &Self) -> bool {
        let before = self.clone();
        self.waves |= other.waves;
        self.lanes |= other.lanes;
        for (a, b) in self.vectors.iter_mut().zip(other.vectors) {
            *a |= b;
        }
        self.scc |= other.scc;
        self.full &= other.full;
        *self != before
    }

    fn set_full(&mut self, full: bool) {
        self.full = full;
        if full {
            self.waves &= !EXEC_BITS;
            self.lanes &= !EXEC_BITS;
        } else {
            self.waves |= EXEC_BITS;
            self.lanes |= EXEC_BITS;
        }
    }

    /// `differs`: what this wave gets here may not be what another gets (a racing read, or a place only some waves reach).
    fn step(&mut self, inst: &Instruction, fields: &Fields, effects: &Effects, differs: bool) {
        let name = inst.name().unwrap_or("");
        let sources = sources(fields);
        let mut varies = differs
            || effects.sgpr.read.0 & self.waves & !NULL_BIT != 0
            || effects.scc.read && self.scc
            || sources.iter().any(|s| matches!(s, Operand::Const(c) if !matches!(c, 128..=208 | 240..=248 | 251..=253)))
            || effects.vgpr.read.regs().any(|r| self.vectors[usize::from(r)]);
        // The effects of a swap name only its source as read, and both registers as written.
        varies |= name == "v_swap_b32" && effects.vgpr.write.regs().any(|r| self.vectors[usize::from(r)]);
        let mut mask_varies = true;
        if effects.exec.masked {
            if !matches!(name, "v_readfirstlane_b32" | "v_readlane_b32") {
                varies |= !self.full
                    || effects.lanes.cross
                    || effects.lanes.mask.is_some_and(|m| self.lanes >> (m & 0x7E) & 3 != 0)
                    || name.starts_with("v_mbcnt")
                    || name.contains("addtid")
                    || effects.memory.write.any()
                    || effects.memory.touches(Spaces::SCRATCH.or(Spaces::GDS));
                mask_varies = varies;
            }
        } else {
            varies |= ["s_getreg", "s_sendmsg", "s_memtime", "s_memrealtime", "s_get_waveid"].iter().any(|p| name.starts_with(p));
            if is_safe_mask_b64_bitwise(name) || matches!(name, "s_mov_b64" | "s_cselect_b64") {
                mask_varies = varies
                    || effects.sgpr.read.0 & self.lanes & !NULL_BIT != 0
                    || !sources.iter().all(|s| matches!(s, Operand::Scalar { .. } | Operand::Const(128 | ALL_LANES)));
            }
        }
        let written = effects.sgpr.write.0;
        let replaced = written & effects.sgpr.def.0;
        let put = |old: u128, differs: bool| if differs { old | written } else { old & !replaced };
        self.waves = put(self.waves, varies);
        self.lanes = put(self.lanes, varies || mask_varies);
        if effects.scc.write {
            self.scc = varies;
        }
        for r in effects.vgpr.write.regs() {
            let old = &mut self.vectors[usize::from(r)];
            *old = varies || *old && !effects.vgpr.def.contains(r);
        }
        if effects.exec.write {
            let every = sources.first() == Some(&Operand::Const(ALL_LANES));
            self.set_full(every && matches!(name, "s_or_saveexec_b64" | "s_mov_b64"));
        }
    }
}

fn sources(fields: &Fields) -> &[Operand] {
    match fields {
        Fields::Sop { src, .. } => src.as_slice(),
        Fields::Valu(v) => v.src.as_slice(),
        Fields::Buffer { soffset, .. } | Fields::Smem { soffset, .. } => std::slice::from_ref(soffset),
        _ => &[],
    }
}

/// Scalar loads and sampled textures read what no dispatch writes while it runs: the title has put it in a read-only state.
fn read_only(inst: &Instruction, fields: &Fields) -> bool {
    inst.name().is_some_and(|name| name.starts_with("s_load_") || name.starts_with("s_buffer_load_"))
        || matches!(fields, Fields::Image { sampler: Some(_), .. })
}

/// The first byte of LDS an access can touch and the byte after its last one, from its instruction offset and the
/// constant its address was set to just before (`None`: no known end).
fn lds_range(insts: &[Instruction], fields: &[Fields], effects: &[Effects], at: usize) -> (u32, Option<u32>) {
    let Fields::Ds { addr: Some(Operand::Vector { reg, .. }), offset0, offset1, .. } = &fields[at] else { return (0, None) };
    let name = insts[at].name().unwrap_or("");
    let bytes = if name.ends_with("_b64") { 8 } else { 4 };
    let (offset0, offset1) = (u32::from(*offset0), u32::from(*offset1));
    let first = if name.contains("2st64_") {
        offset0.min(offset1) * bytes * 64
    } else if name.contains("read2_") || name.contains("write2_") {
        offset0.min(offset1) * bytes
    } else if name.starts_with("ds_read") || name.starts_with("ds_write") {
        offset0 | offset1 << 8
    } else {
        return (0, None);
    };
    if !matches!(name, "ds_read_b32" | "ds_read_b64" | "ds_read_u8" | "ds_read_i8" | "ds_read_u16" | "ds_read_i16") {
        return (first, None);
    }
    let set = (0..at).rev().find(|&i| effects[i].vgpr.write.contains(*reg));
    let base = set.filter(|&i| insts[i].name() == Some("v_mov_b32")).and_then(|i| match &fields[i] {
        Fields::Valu(v) if v.neg | v.abs == 0 && v.sdwa.is_none() && v.dpp.is_none() => match v.src.as_slice() {
            [Operand::Const(c @ 128..=192)] => Some(u32::from(c - 128)),
            [Operand::Literal(v)] => Some(*v),
            _ => None,
        },
        _ => None,
    });
    // Lanes that were off at the move read elsewhere: `step` trusts a register only if it was set with every lane on.
    base.map_or((first, None), |base| {
        let from = base.saturating_add(first);
        (from, from.checked_add(bytes))
    })
}

/// The reads that may give two waves different values because something writes the same memory meanwhile. Other groups
/// run beside this one, so buffers and images count as written if the program writes any. Group memory counts as
/// written only between the same two barriers: waves go from barrier to barrier together, or the proof fails anyway.
fn racing(cfg: &Cfg, fields: &[Vec<Fields>], effects: &[Vec<Effects>]) -> Vec<Vec<bool>> {
    let shared = Spaces::GLOBAL.or(Spaces::SCALAR);
    let writes_shared = effects.iter().flatten().any(|e| e.memory.write.has(shared));
    let mut races: Vec<Vec<bool>> = cfg
        .blocks
        .iter()
        .zip(fields)
        .zip(effects)
        .map(|((block, fields), effects)| {
            let block = block.insts.iter().zip(fields).zip(effects);
            block.map(|((i, f), e)| writes_shared && e.memory.read.has(shared) && !read_only(i, f)).collect()
        })
        .collect();
    let mut starts = vec![(0, 0)];
    for (b, block) in effects.iter().enumerate() {
        starts.extend(block.iter().enumerate().filter(|(_, e)| e.fence.barrier).map(|(i, _)| (b, i + 1)));
    }
    for start in starts {
        let mut reads = Vec::new();
        let mut written_from = None::<u32>;
        let mut seen = vec![false; cfg.blocks.len()];
        let mut stack = vec![start];
        while let Some((b, from)) = stack.pop() {
            let mut open = true;
            for (i, e) in effects[b].iter().enumerate().skip(from) {
                if e.fence.barrier {
                    open = false;
                    break;
                }
                let range = || lds_range(&cfg.blocks[b].insts, &fields[b], &effects[b], i);
                // A flat address can point into LDS.
                let flat = cfg.blocks[b].insts[i].encoding == Encoding::Flat;
                if e.memory.read.has(Spaces::LDS) || flat {
                    reads.push((b, i, range().1));
                }
                if e.memory.write.has(Spaces::LDS) || flat && e.memory.write.any() {
                    let first = range().0;
                    written_from = Some(written_from.map_or(first, |w| w.min(first)));
                }
            }
            if open {
                for s in cfg.successors(b) {
                    if !std::mem::replace(&mut seen[s], true) {
                        stack.push((s, 0));
                    }
                }
            }
        }
        let Some(written_from) = written_from else { continue };
        for (b, i, end) in reads {
            races[b][i] |= end.is_none_or(|end| end > written_from);
        }
    }
    races
}

/// For each block, the blocks every path from it to the end passes (itself included). `None` when some block never gets
/// to the end.
fn postdominators(next: &[Vec<usize>]) -> Option<Vec<Vec<bool>>> {
    let n = next.len();
    let mut ends: Vec<bool> = next.iter().map(Vec::is_empty).collect();
    let mut changed = true;
    while changed {
        changed = false;
        for b in 0..n {
            if !ends[b] && next[b].iter().any(|&s| ends[s]) {
                ends[b] = true;
                changed = true;
            }
        }
    }
    if ends.contains(&false) {
        return None;
    }
    let mut after = vec![vec![true; n]; n];
    changed = true;
    while changed {
        changed = false;
        for b in (0..n).rev() {
            let new: Vec<bool> =
                (0..n).map(|p| p == b || !next[b].is_empty() && next[b].iter().all(|&s| after[s][p])).collect();
            if new != after[b] {
                after[b] = new;
                changed = true;
            }
        }
    }
    Some(after)
}

/// The blocks only some waves may be in when `b` sends them different ways: from its successors up to where every path
/// meets again. In a loop that is the whole body, `b` too.
fn split_region(b: usize, next: &[Vec<usize>], after: &[Vec<bool>]) -> Vec<usize> {
    let mut seen = vec![false; next.len()];
    let mut stack = next[b].clone();
    let mut region = Vec::new();
    while let Some(u) = stack.pop() {
        let meets = u != b && after[b][u];
        if meets || std::mem::replace(&mut seen[u], true) {
            continue;
        }
        region.push(u);
        stack.extend(&next[u]);
    }
    region
}

/// Whether all waves of the group are proven to reach every `s_barrier` of a wave64 compute program together. `uniform`
/// counts the leading SGPRs that start equal in every wave. A group of `one_wave` has nothing to compare scalars with:
/// only a branch on a lane mask can split its two halves.
pub(super) fn barriers_are_uniform(cfg: &Cfg, uniform: usize, one_wave: bool) -> bool {
    let n = cfg.blocks.len();
    let known = |t: &Terminator| match t {
        Terminator::Branch { cond_op: cond_op @ Cond::Op(_), .. } => {
            let (regs, scc) = cond_op.reads(true);
            regs.any() || scc
        }
        Terminator::Jump(_) | Terminator::End => true,
        _ => false,
    };
    let indirect = |i: &Instruction| i.name().is_none_or(|n| ["movrel", "gpr_idx", "swaprel"].iter().any(|p| n.contains(p)));
    if !cfg.blocks.iter().all(|b| known(&b.term) && !b.insts.iter().any(indirect)) {
        return false;
    }
    let fields: Vec<Vec<Fields>> =
        cfg.blocks.iter().map(|b| b.insts.iter().map(|i| i.fields(true)).collect()).collect();
    let effects: Vec<Vec<Effects>> = cfg
        .blocks
        .iter()
        .zip(&fields)
        .map(|(b, f)| b.insts.iter().zip(f).map(|(i, f)| Effects::of(i, f, true)).collect())
        .collect();
    let next: Vec<Vec<usize>> = (0..n).map(|b| cfg.successors(b)).collect();
    let Some(after) = postdominators(&next) else { return false };
    let races = racing(cfg, &fields, &effects);
    let barrier: Vec<bool> = effects.iter().map(|b| b.iter().any(|e| e.fence.barrier)).collect();
    let start = State {
        waves: !((1u128 << uniform.min(106)) - 1),
        lanes: !0,
        vectors: [true; 256],
        scc: true,
        full: false,
    };
    // The blocks only some waves reach. Each round can find more: what is written there differs after it.
    let mut some = vec![false; n];
    loop {
        let mut at: Vec<Option<State>> = vec![None; n];
        at[0] = Some(start.clone());
        let mut work = vec![0];
        let mut splits = vec![false; n];
        while let Some(b) = work.pop() {
            let Some(mut state) = at[b].clone() else { continue };
            for (i, inst) in cfg.blocks[b].insts.iter().enumerate() {
                state.step(inst, &fields[b][i], &effects[b][i], some[b] || races[b][i]);
            }
            if let Terminator::Branch { cond_op, taken, not_taken } = cfg.blocks[b].term {
                let (regs, scc) = cond_op.reads(true);
                splits[b] = taken != not_taken && (regs.0 & state.waves != 0 || scc && state.scc && !one_wave);
            }
            for &s in &next[b] {
                let grew = match &mut at[s] {
                    Some(old) => old.merge(&state),
                    slot => {
                        *slot = Some(state.clone());
                        true
                    }
                };
                if grew && !work.contains(&s) {
                    work.push(s);
                }
            }
        }
        let mut grew = false;
        for b in (0..n).filter(|&b| splits[b]) {
            for r in split_region(b, &next, &after) {
                if barrier[r] {
                    return false;
                }
                grew |= !std::mem::replace(&mut some[r], true);
            }
        }
        if !grew {
            return true;
        }
    }
}
