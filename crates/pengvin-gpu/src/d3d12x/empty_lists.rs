//! Lists the card need not get on Arc: those the title recorded nothing in, and those of nothing but barriers.
//!
//! ANV hands each of the title's lists to the kernel as a job of its own: they are begun for simultaneous use, and those
//! it does not chain. `xe` begins a job by emptying the read caches and ends it with a flush of the write caches and a
//! wait, and ANV flushes what `xe` leaves out at the end of each list. A queue has one ring, so between two jobs that is all
//! a list of plain barriers asks for. What asks for more is sent ([`Need`]).
//!
//! Only the array given to the driver gets shorter: waits, signals, the lane's value and what is kept until a list is
//! done still go by every list.
use smallvec::SmallVec;

use crate::vk::ffi::VkCommandBuffer;

pengvin_core::switch!(LEAVE_OUT = "dev.gpu.leave_out_empty_lists", Intel, Live,
    "Lists with nothing or only barriers in them are not sent to the card, which would start a job for each.");

pengvin_core::switch!(LEAVE_OUT_HANDED = "dev.gpu.leave_out_handed_lists", Intel, Live,
    "With dev.gpu.leave_out_empty_lists: lists whose barriers only take memory over or hand it on are not sent either.");

/// What a closed list the card need not get holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Idle {
    Nothing,
    Barriers,
    /// Barriers, and some of them are [`Need::Handed`].
    Handed,
}

/// What the title's barriers ask of a list that holds nothing else.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Need {
    /// The order the border between two jobs gives.
    Border,
    /// The same, but the last user of the memory or its next one is not named. Such a barrier is at
    /// most recorded as a full one, which flushes and empties no more than the border does. A next user on this queue is
    /// behind that border; one on another queue waits for a signal, and a batch keeps the list its signals follow.
    Handed,
    /// The list itself.
    List,
}

/// A probe writes into every list, and a running recording of the frame's work names them all.
fn all_needed() -> bool {
    #[cfg(feature = "frame-work")]
    if crate::vk::recorded::enabled() {
        return true;
    }
    crate::vk::probe::on()
}

/// Whether lists keep track of what is in them. Elsewhere they record as if this file were not there.
#[inline(always)]
pub(super) fn watched() -> bool {
    LEAVE_OUT.on()
}

pub(super) fn on() -> bool {
    watched()
        && !all_needed()
        && super::backend::initialized().is_some_and(|vk| vk.ctx.host().intel())
}

/// `cmds` without the `idle` ones, and where its batches end then. `ends`: where they end in `cmds`; the last one takes all
/// that is left. `None` when every list stays.
///
/// A batch keeps one list, which its signals follow, and a list of barriers goes only with another one behind it.
pub(super) fn without(
    cmds: &[VkCommandBuffer],
    ends: &[usize],
    idle: &[(VkCommandBuffer, Idle)],
    main_queue: bool,
) -> Option<(Vec<VkCommandBuffer>, SmallVec<[usize; 4]>)> {
    if idle.is_empty() || !on() {
        return None;
    }
    shorter(cmds, ends, idle, main_queue, LEAVE_OUT_HANDED.on())
}

fn shorter(
    cmds: &[VkCommandBuffer],
    ends: &[usize],
    idle: &[(VkCommandBuffer, Idle)],
    main_queue: bool,
    handed: bool,
) -> Option<(Vec<VkCommandBuffer>, SmallVec<[usize; 4]>)> {
    let is = |cmd: VkCommandBuffer, what: Idle| idle.iter().any(|&(own, holds)| own == cmd && holds == what);
    let mut kept = Vec::with_capacity(cmds.len());
    let mut kept_ends = SmallVec::with_capacity(ends.len());
    let mut start = 0;
    for at in 0..ends.len().max(1) {
        let end = if at + 1 < ends.len() { ends[at] } else { cmds.len() };
        let batch = &cmds[start..end];
        let last = batch.iter().rposition(|&cmd| !is(cmd, Idle::Nothing)).or(batch.len().checked_sub(1));
        kept.extend(batch.iter().enumerate().filter_map(|(at, &cmd)| {
            let goes = is(cmd, Idle::Nothing) || main_queue && (is(cmd, Idle::Barriers) || handed && is(cmd, Idle::Handed));
            (Some(at) == last || !goes).then_some(cmd)
        }));
        if at < ends.len() {
            kept_ends.push(kept.len());
        }
        start = end;
    }
    (kept.len() < cmds.len()).then_some((kept, kept_ends))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: (VkCommandBuffer, Idle) = (1, Idle::Nothing);
    const PLAIN: (VkCommandBuffer, Idle) = (2, Idle::Barriers);
    const HANDED: (VkCommandBuffer, Idle) = (3, Idle::Handed);

    fn kept(cmds: &[VkCommandBuffer], ends: &[usize], main_queue: bool, handed: bool) -> (Vec<VkCommandBuffer>, Vec<usize>) {
        shorter(cmds, ends, &[NONE, PLAIN, HANDED], main_queue, handed).map_or_else(|| (cmds.to_vec(), ends.to_vec()), |(cmds, ends)| (cmds, ends.to_vec()))
    }

    #[test]
    fn a_list_that_hands_memory_over_goes_only_with_its_switch_on_the_main_queue() {
        assert_eq!(kept(&[10, 1, 2, 3, 11], &[], true, false).0, [10, 3, 11]);
        assert_eq!(kept(&[10, 1, 2, 3, 11], &[], true, true).0, [10, 11]);
        assert_eq!(kept(&[10, 1, 2, 3, 11], &[], false, true).0, [10, 2, 3, 11]);
    }

    #[test]
    fn a_list_with_work_never_goes_and_the_order_stays() {
        assert_eq!(kept(&[10, 11, 12], &[], true, true).0, [10, 11, 12]);
        assert_eq!(kept(&[3, 10, 3, 11, 3, 12], &[], true, true).0, [10, 11, 12]);
    }

    #[test]
    fn every_batch_keeps_the_list_its_signals_follow() {
        assert_eq!(kept(&[10, 3, 3, 11], &[2, 4], true, true), (vec![10, 3, 11], vec![2, 3]));
        assert_eq!(kept(&[10, 3, 1], &[], true, true).0, [10, 3]);
        assert_eq!(kept(&[3], &[], true, true).0, [3]);
        assert_eq!(kept(&[3, 2, 1], &[], true, true).0, [2]);
    }
}
