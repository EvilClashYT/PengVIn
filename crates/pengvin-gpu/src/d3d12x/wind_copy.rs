//! Two programs of the title's wind store one word a lane: the one that copies the finished field for the CPU and the
//! step that marks the field's cells. Into RAM such small stores reach 0.33 GB/s on an Arc card and hold up every queue;
//! a plain copy of the same bytes is about 25 times faster. The program gets a copy of its table whose destination is card
//! memory of the list, and the list copies the finished field to the title's address right behind it, so the title's own
//! fence covers the copy too.

use pengvin_linux::title::read;

pengvin_core::switch!(WIND = "dev.gpu.arc_wind", Intel, Launch,
    "Two programs of the wind write their field on the card, which a copy then brings to RAM.");

/// The user word with the table's address (below 4 GiB) in both programs; the constants' descriptor comes first there.
pub(super) const TABLE_WORD: usize = 5;
pub(super) const TABLE_WORDS: usize = 28;
/// More than any field seen: a wrong reading must not take the list's memory.
const MOST: u64 = 4 << 20;

pub(super) struct Program {
    id: u32,
    pub(super) name: &'static str,
    /// The destination's descriptor, in words of the table.
    destination: usize,
    /// The field's width and height are the constants at 0x90 shifted right by this.
    shift: u32,
}

const PROGRAMS: [Program; 2] = [
    Program { id: 0x5cc5_34b9, name: "wind copy", destination: 24, shift: 1 },
    Program { id: 0x7c64_7da1, name: "wind step", destination: 16, shift: 0 },
];

impl Program {
    /// Runs `tell` at the first dispatch that was moved (`moved`) or left alone.
    pub(super) fn first(&self, moved: bool, tell: impl FnOnce()) {
        static TOLD: [std::sync::Once; 4] = [const { std::sync::Once::new() }; 4];
        TOLD[2 * usize::from(self.id == PROGRAMS[1].id) + usize::from(moved)].call_once(tell);
    }
}

/// The program with this hash, where the switch is on.
pub(super) fn program(id: u32) -> Option<&'static Program> {
    if !WIND.on() {
        return None;
    }
    PROGRAMS.iter().find(|p| p.id == id)
}

pub(super) struct Field {
    table: [u32; TABLE_WORDS],
    destination: usize,
    pub(super) at: u64,
    pub(super) bytes: u64,
}

fn base([low, high]: [u32; 2]) -> u64 {
    u64::from(low) | u64::from(high & 0xffff) << 32
}

/// The bytes `groups` write, only when they fill the array without a gap: the copy behind them must carry nothing else.
fn filled([x, y]: [u32; 2], groups: [u32; 3]) -> Option<u64> {
    let [gx, gy, gz] = groups.map(u64::from);
    if gz == 0 || x == 0 || y == 0 || gx * 4 != u64::from(x) || gy * 4 != u64::from(y) {
        return None;
    }
    let bytes = (gx * gy).checked_mul(gz)?.checked_mul(256)?;
    (bytes <= MOST).then_some(bytes)
}

/// The bytes a buffer descriptor holds.
fn holds(descriptor: &[u32]) -> u64 {
    u64::from(descriptor[2]) * u64::from((descriptor[1] >> 16 & 0x3fff).max(1))
}

impl Field {
    pub(super) fn read(program: &Program, table: u32, groups: [u32; 3]) -> Result<Self, &'static str> {
        if table < 0x1_0000 || table & 3 != 0 {
            return Err("no table");
        }
        let table = read::<[u32; TABLE_WORDS]>(table as usize).ok_or("the table cannot be read")?;
        let constants = base([table[0], table[1]]);
        if constants < 0x1_0000 || constants & 3 != 0 {
            return Err("no constants");
        }
        let size = read::<[u32; 2]>(constants as usize + 0x90).ok_or("the constants cannot be read")?;
        let bytes = filled(size.map(|n| n >> program.shift), groups).ok_or("the groups do not fill the field")?;
        let destination = &table[program.destination..][..4];
        let at = base([destination[0], destination[1]]);
        if at < 0x1_0000 || at & 3 != 0 || holds(destination) < bytes || !crate::um::mapped(at as usize, bytes as usize) {
            return Err("the destination does not hold the field");
        }
        Ok(Self { table, destination: program.destination, at, bytes })
    }

    /// The program's table with `to` as the destination.
    pub(super) fn table_to(&self, to: u64) -> [u32; TABLE_WORDS] {
        let mut table = self.table;
        let [low, high, ..] = &mut table[self.destination..] else { unreachable!() };
        *low = to as u32;
        *high = *high & 0xffff_0000 | (to >> 32) as u32 & 0xffff;
        table
    }
}
