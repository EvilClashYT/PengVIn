//! The small shadow maps of a frame, drawn next to each other on Arc.
//!
//! The title draws one light's map, orders its depth writes before later depth writes, and draws the next map. Behind that
//! barrier stands the kernel that writes the records of the next indirect mesh draws, in this command buffer or in one of
//! its own, so the card runs empty between two maps that have nothing to do with each other.
//!
//! Such a barrier is kept back. The records of the next map are written with those of the first, behind one full barrier in
//! front of the run, and its draws follow in the same command buffer. One full barrier behind the run, before anything but
//! another such map, stands for all that were kept back. Within the run only a map drawn twice waits for its own depth.

use super::super::barriers::{self, D3d12BarrierGroup};
use super::{BoundAttachment, CommandList, backend, plan};
use crate::vk::ffi::{
    VK_ACCESS_2_DEPTH_STENCIL_ATTACHMENT_READ_BIT, VK_ACCESS_2_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT, VK_FORMAT_D16_UNORM,
    VK_FORMAT_D16_UNORM_S8_UINT, VK_PIPELINE_STAGE_2_EARLY_FRAGMENT_TESTS_BIT, VK_PIPELINE_STAGE_2_LATE_FRAGMENT_TESTS_BIT,
};

const WIDEST: u32 = 1024;
const DEPTH_TESTS: u64 = VK_PIPELINE_STAGE_2_EARLY_FRAGMENT_TESTS_BIT | VK_PIPELINE_STAGE_2_LATE_FRAGMENT_TESTS_BIT;

/// A `D3D12_TEXTURE_BARRIER` from depth writes to depth writes: sync, access and layout, each before and after.
const DEPTH_AFTER_DEPTH: [u32; 6] = [0x20, 0x20, 0x20, 0x20, 4, 4];

/// A drawn map's part of its image, and its memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Map {
    image: u64,
    mip: u32,
    layers: (u32, u32),
    memory: (u64, u64),
}

impl Map {
    fn of(att: &BoundAttachment) -> Option<Self> {
        let native = att.native.filter(|_| att.drawn())?;
        // Outside the shared kind a twin is copied at each end of the pass.
        if !matches!(native.format, VK_FORMAT_D16_UNORM | VK_FORMAT_D16_UNORM_S8_UINT)
            || native.samples > 1
            || att.width.max(att.height) > WIDEST
            || !att.shared_shadow && (att.twin.is_some() || att.stencil_twin.is_some())
        {
            return None;
        }
        let layers = (att.first_layer, att.first_layer + att.layer_count.max(1));
        Some(Self { image: native.image, mip: att.mip, layers, memory: plan::attachment_memory(att)? })
    }

    fn meets(&self, other: &Self) -> bool {
        if self.image == other.image {
            return self.mip == other.mip && self.layers.0 < other.layers.1 && other.layers.0 < self.layers.1;
        }
        self.memory.0 < other.memory.1 && other.memory.0 < self.memory.1
    }
}

#[derive(Default)]
pub(super) struct Run {
    /// The command buffer was begun for a draw whose records are still kept, or a full barrier stands in front of their
    /// kernel, and nothing is recorded behind that.
    fresh: bool,
    /// All that the command buffer holds since then are these maps, each drawn in a pass of its own.
    maps: Vec<Map>,
    /// A barrier was kept back.
    owed: bool,
    /// The call at hand draws or only keeps state.
    going_on: bool,
    /// The last draw the title gave writes memory. Kept here, as the pipeline is out of the list while it draws.
    stores: bool,
}

impl Run {
    pub(super) fn reset(&mut self) {
        self.fresh = false;
        self.maps.clear();
        self.owed = false;
    }

    /// Whether the end of the run orders the map of the pass that ends.
    pub(super) fn owed(&self) -> bool {
        self.owed
    }

    pub(super) fn begun(&mut self) {
        self.reset();
        self.fresh = backend::initialized().is_some_and(|vk| vk.ctx.host().intel());
    }

    /// Whether the pass of `map` joins what is there. `None` for a pass that is no small map.
    fn takes(&mut self, map: Option<Map>) -> Join {
        let first = std::mem::take(&mut self.fresh);
        let Some(map) = map.filter(|_| if self.maps.is_empty() { first } else { self.owed }) else {
            self.maps.clear();
            return Join::No;
        };
        if self.maps.contains(&map) {
            return Join::Again;
        }
        if self.maps.iter().any(|drawn| drawn.meets(&map)) {
            return Join::No;
        }
        self.maps.push(map);
        Join::Apart
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Join {
    No,
    /// Over memory that no map of the run has.
    Apart,
    /// The very map of an earlier pass, which its depth writes must come after.
    Again,
}

/// Whether `groups` do no more than order depth writes.
fn order_depth_writes(groups: &[D3d12BarrierGroup]) -> bool {
    let mut any = false;
    for group in groups.iter().filter(|group| group.count != 0) {
        if group.ty != 1 || group.ptr.is_null() || group.count > barriers::MOST_READ {
            return false;
        }
        for k in 0..group.count as usize {
            // SAFETY: the title passes groups of `count` texture barriers of this size.
            let (words, flags) = unsafe {
                let entry = group.ptr.add(k * barriers::TEXTURE_BARRIER_BYTES);
                (entry.cast::<[u32; 6]>().read_unaligned(), entry.add(barriers::TEXTURE_BARRIER_FLAGS).cast::<u32>().read_unaligned())
            };
            if words != DEPTH_AFTER_DEPTH || flags != 0 {
                return false;
            }
        }
        any = true;
    }
    any
}

/// The list for a call that draws or only keeps state: a run goes on over it. Any other call ends it.
#[inline(always)]
pub(super) fn going_on<'a>(get: fn(super::This) -> &'a mut CommandList, this: super::This) -> &'a mut CommandList {
    super::aside::settle(this);
    // SAFETY: `this` is the title's list, as for `get`.
    unsafe { (*this.cast_mut().cast::<CommandList>()).lamps.going_on = true };
    let list = get(this);
    list.lamps.going_on = false;
    list
}

/// The list for a call that draws.
#[inline(always)]
pub(super) fn drawing<'a>(get: fn(super::This) -> &'a mut CommandList, this: super::This) -> &'a mut CommandList {
    let list = going_on(get, this);
    list.lamps.stores = list.graphics.pso.as_ref().is_none_or(|pso| pso.storage);
    if list.lamps.stores {
        list.lamps.maps.clear();
    }
    list
}

impl CommandList {
    /// A barrier was kept back and the next pass has not begun.
    pub(super) fn between_lamps(&self) -> bool {
        self.lamps.owed && !self.rendering
    }

    /// Keeps the title's barrier back when it stands between two small maps.
    pub(super) fn keep_lamps_together(&mut self, groups: &[D3d12BarrierGroup]) -> bool {
        if self.lamps.maps.is_empty()
            || !order_depth_writes(groups)
            || self.read_depth.is_some()
            || !self.pending_clears.is_empty()
            || self.counts_unread
            || !self.outside_queries_and_predication()
        {
            return false;
        }
        #[cfg(feature = "frame-work")]
        if self.work.is_some() || self.witness.is_some() {
            return false;
        }
        self.flush_compute_pass();
        self.flush_mesh_rows();
        self.flush_depth();
        // Flushing may have ended the pass.
        if self.lamps.maps.is_empty() || !self.rendering || !self.batch.as_mut().is_some_and(super::commands::Batch::behind_all) {
            return false;
        }
        let measured = self.measured;
        self.lamps.owed = true;
        self.close_pass();
        self.rest();
        self.measured = measured;
        true
    }

    /// The small map that the next pass draws, and no more than that.
    fn small_map(&self) -> Option<Map> {
        let alone = self.rtvs[..self.rtv_count].iter().all(Option::is_none) && self.read_depth.is_none() && !self.lamps.stores;
        self.dsv.filter(|_| alone).as_ref().and_then(Map::of)
    }

    /// Whether the next pass may be the first of a run.
    pub(super) fn at_small_map(&self) -> bool {
        self.small_map().is_some()
    }

    /// Before a pass: true when it is the next small map of a run, which needs no order of its own.
    pub(super) fn next_lamp(&mut self) -> bool {
        let owed = self.lamps.owed;
        if !self.lamps.fresh && !owed {
            self.lamps.reset();
            return false;
        }
        match self.lamps.takes(self.small_map()) {
            Join::No => {
                self.end_lamps();
                return false;
            }
            Join::Apart => {}
            Join::Again => barriers::emit(
                self.cmd,
                DEPTH_TESTS,
                VK_ACCESS_2_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT,
                DEPTH_TESTS,
                VK_ACCESS_2_DEPTH_STENCIL_ATTACHMENT_READ_BIT | VK_ACCESS_2_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT,
            ),
        }
        owed
    }

    /// The title's call is none that a run goes on over.
    #[inline(always)]
    pub(super) fn called_by_title(&mut self) {
        if !self.lamps.going_on && (self.lamps.owed || self.lamps.fresh || !self.lamps.maps.is_empty()) {
            self.leave_lamps();
        }
    }

    #[cold]
    fn leave_lamps(&mut self) {
        if self.lamps.owed {
            self.flush_compute_pass();
            self.flush_mesh_rows();
            self.flush_depth();
            self.pause_rendering();
        }
        self.end_lamps();
    }

    /// Outside a pass: the barriers that were kept back, before anything they may order.
    pub(super) fn end_lamps(&mut self) {
        let owed = self.lamps.owed;
        self.lamps.reset();
        if !owed || self.cmd == 0 {
            return;
        }
        barriers::full_barrier(self.cmd);
        self.dirty_stages.clear_all();
    }
}
