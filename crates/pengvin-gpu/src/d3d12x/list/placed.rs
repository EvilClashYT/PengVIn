//! Records of indirect mesh draws written in the title's own command buffer on Arc.
//!
//! A pass's draws are known only while it is recorded, and the kernel that writes their records runs ahead of it. Elsewhere
//! [`CommandList::open_batch`] ends the command buffer there and adds the kernel to it once the pass is over. `xe` waits for
//! all work at the end of each command buffer, so that costs Arc a stop in front of every such pass.
//!
//! Here the kernel's dispatch is recorded at once. It reads its size and its table from the list's memory, and the list
//! writes both when the batch ends, which is before the list is closed.

use super::*;
use crate::d3d12x::kernels::{self, Kernel};

const ROW: usize = kernels::RECORD_ROW as usize;
/// Rows one group of the kernel writes.
const GROUP: usize = 64;
/// Rows a list takes memory for at a time. A batch with more goes on in another table.
const ROWS: usize = 2048;
/// A table has room for this many at least.
const FEWEST: usize = 512;
/// The dispatch's size stands in front of the table.
const HEAD: usize = 64;

/// Memory of the list that no batch uses: room for a size, and behind it for whole groups of rows.
#[derive(Clone, Copy, Default)]
pub(super) struct Room {
    at: u64,
    rows: usize,
}

/// The size and the rows of a recorded dispatch, not written yet.
pub(super) struct Table(Room);

impl Table {
    pub(super) fn holds(&self, rows: usize) -> bool {
        rows <= self.0.rows
    }

    /// Writes the rows and the dispatch's size, and gives back the room behind them.
    pub(super) fn write<'a>(self, rows: impl ExactSizeIterator<Item = &'a [u8; ROW]>) -> Room {
        let Room { at, rows: most } = self.0;
        // SAFETY: the list's allocator gave these bytes to this table alone, and the list is not closed: nothing reads them yet.
        let used = fill(unsafe { std::slice::from_raw_parts_mut(at as *mut u8, HEAD + most * ROW) }, rows);
        Room { at: at + (HEAD + used * ROW) as u64, rows: (most - used).saturating_sub(GROUP) }
    }
}

/// The rows of whole groups it filled. Those the last group has left over get no draws.
fn fill<'a>(bytes: &mut [u8], rows: impl ExactSizeIterator<Item = &'a [u8; ROW]>) -> usize {
    let n = rows.len();
    let used = n.next_multiple_of(GROUP);
    let (size, table) = bytes.split_at_mut(HEAD);
    for (word, n) in size.chunks_exact_mut(4).zip([(used / GROUP) as u32, 1, 1]) {
        word.copy_from_slice(&n.to_le_bytes());
    }
    let (written, left) = table[..used * ROW].split_at_mut(n * ROW);
    for (slot, row) in written.chunks_exact_mut(ROW).zip(rows) {
        slot.copy_from_slice(row);
    }
    left.fill(0);
    used
}

impl CommandList {
    /// Records the kernel's dispatch ahead of the next pass, and the wait of the draws for it.
    pub(super) fn place_records(&mut self, vk: &backend::VkBackend) -> Option<Table> {
        if self.cmd == 0 || self.planned() || !vk.ctx.host().intel() {
            return None;
        }
        #[cfg(feature = "frame-work")]
        if self.work.is_some() {
            return None;
        }
        let bound = kernels::bound(Kernel::MeshPacked)?;
        let mut room = std::mem::take(&mut self.record_room);
        if room.rows < FEWEST {
            room = Room { at: self.alloc_list_upload(Writer::Cpu, HEAD + ROWS * ROW, HEAD), rows: ROWS };
        }
        if room.at == 0 {
            return None;
        }
        self.pause_rendering();
        self.quiesce();
        self.rest();
        let small = self.at_small_map();
        if small {
            // Maps drawn after this one may join it, and then nothing else stands between them and the work before.
            barriers::full_barrier(self.cmd);
            self.dirty_stages.clear_all();
        } else {
            barriers::before_records(self.cmd, &mut self.dirty_stages);
        }
        self.pen.own(self.cmd, *b"KRNL", Kernel::MeshPacked as u32);
        bound.bind(vk, self.cmd);
        let [low, high] = halves(to_gpu_va(room.at + HEAD as u64));
        record_push(&vk.fns, vk.pipeline_layout, self.cmd, 0, &[low, high, room.rows as u32, 0]);
        let info = backend::VkDispatchIndirect2Info {
            sType: backend::VK_STRUCTURE_TYPE_DISPATCH_INDIRECT_2_INFO_KHR,
            pNext: std::ptr::null(),
            range: backend::VkDeviceAddressRange { address: to_gpu_va(room.at), size: 12 },
            flags: backend::TITLE_ADDRESS,
        };
        marked(self.cmd, InternalSite::TabledRecords, || unsafe { (vk.fns.cmd_dispatch_indirect2)(self.cmd, &info) });
        self.rest();
        barriers::emit(
            self.cmd,
            backend::VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT,
            backend::VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT,
            backend::VK_PIPELINE_STAGE_2_DRAW_INDIRECT_BIT,
            backend::VK_ACCESS_2_INDIRECT_COMMAND_READ_BIT,
        );
        self.compute_clobbered();
        if small {
            self.lamps.begun();
        }
        Some(Table(room))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_fills_its_last_group_and_gives_back_the_rest() {
        for n in [1, 63, 64, 65, 1671, ROWS] {
            let mut bytes = vec![0xffu8; HEAD + ROWS * ROW];
            let rows: Vec<[u8; ROW]> = (0..n).map(|k| [k as u8; ROW]).collect();
            let room = Table(Room { at: bytes.as_mut_ptr() as u64, rows: ROWS }).write(rows.iter());
            let groups = n.div_ceil(GROUP);
            let size = [groups as u32, 1, 1].map(u32::to_le_bytes);
            assert_eq!(&bytes[..12], size.as_flattened());
            let (table, behind) = bytes[HEAD..].split_at(groups * GROUP * ROW);
            assert_eq!(&table[..n * ROW], rows.as_flattened());
            assert!(table[n * ROW..].iter().all(|&byte| byte == 0));
            assert!(behind.iter().all(|&byte| byte == 0xff));
            assert_eq!(room.at, behind.as_ptr() as u64);
            assert!(room.rows == 0 || HEAD + room.rows * ROW <= behind.len());
            assert_eq!(room.rows % GROUP, 0);
        }
    }
}
