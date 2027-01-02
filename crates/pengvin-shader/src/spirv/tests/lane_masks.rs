//! Programs made at random from the shapes a console compiler gives to lanes that go apart: a branch under EXEC, an else
//! behind it, a loop lanes leave one by one, masks kept in scalar registers and read as words, branches on SCC and VCC.
//! With and without `Target::lane_masks` every lane ends with the registers the GFX10 interpreter gives it.

use std::collections::HashMap;

use super::super::{MASKS_FLAGS, MASKS_IDLE, MASKS_SHARED, ShaderOptions, ShaderStage, Target, Wave64, translate_gfx10_to_spirv};
use super::{Arg, asm, assert_spirv_valid, console_lanes, simt, sopp, store_by_lane, words_to_bytes};

const OUT: u64 = 0x2000_0000;
const VALUES: [u8; 5] = [1, 2, 3, 4, 5];
const KEPT: [u8; 3] = [60, 62, 64];

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % n
    }
}

enum Piece {
    Words(Vec<u32>),
    Branch(u32, usize),
    Label(usize),
}

struct Maker {
    rng: Rng,
    wide: bool,
    pieces: Vec<Piece>,
    labels: usize,
    next: u8,
}

impl Maker {
    fn op(&mut self, name: &str, dst: Option<Arg>, src: &[Arg]) {
        self.pieces.push(Piece::Words(asm(name, dst, src)));
    }

    fn mask(&mut self, name: &str, dst: u8, src: &[Arg]) {
        let name = format!("{name}_b{}", if self.wide { 64 } else { 32 });
        self.op(&name, Some(Arg::S(dst)), src);
    }

    fn label(&mut self) -> usize {
        self.labels += 1;
        self.labels - 1
    }

    fn value(&mut self) -> Arg {
        Arg::V(self.rng.below(6) as u8)
    }

    fn result(&mut self) -> Arg {
        Arg::V(VALUES[self.rng.below(VALUES.len())])
    }

    fn compare(&mut self) {
        let name = ["v_cmp_gt_u32", "v_cmp_lt_i32", "v_cmp_ne_u32"][self.rng.below(3)];
        let limit = Arg::Lit([0, 3, 9, 17, 40, 100][self.rng.below(6)]);
        let (a, b, mixed) = (self.value(), self.value(), Arg::V(7));
        self.op("v_xor_b32", Some(mixed), &[a, b]);
        self.op("v_and_b32", Some(mixed), &[Arg::Lit(0x3f), mixed]);
        self.op(name, None, &[limit, mixed]);
    }

    fn body(&mut self, depth: usize, from: usize) {
        for _ in 0..from + self.rng.below(4) {
            self.statement(depth);
        }
    }

    fn statement(&mut self, depth: usize) {
        let (exec, vcc) = (Arg::S(126), Arg::S(106));
        let kept = KEPT[self.rng.below(KEPT.len())];
        match self.rng.below(if depth == 0 { 6 } else { 12 }) {
            0 | 1 => {
                let name = ["v_add_nc_u32", "v_xor_b32", "v_sub_nc_u32"][self.rng.below(3)];
                let (d, a, b) = (self.result(), self.value(), self.value());
                self.op(name, Some(d), &[a, b]);
            }
            2 => {
                let (d, k) = (self.result(), self.rng.below(50) as u32);
                self.op("v_mov_b32", Some(d), &[Arg::Lit(k)]);
            }
            3 => {
                self.compare();
                let (d, a, b) = (self.result(), self.value(), self.value());
                self.op("v_cndmask_b32", Some(d), &[a, b]);
            }
            4 => {
                self.compare();
                let name = ["s_and", "s_or", "s_andn2", "s_xor"][self.rng.below(4)];
                self.mask(name, kept, &[Arg::S(kept), vcc]);
            }
            5 => {
                self.mask("s_mov", 106, &[Arg::S(kept)]);
                let (d, a, b) = (self.result(), self.value(), self.value());
                self.op("v_cndmask_b32", Some(d), &[a, b]);
                if self.rng.below(3) == 0 {
                    self.op(if self.wide { "s_bcnt1_i32_b64" } else { "s_bcnt1_i32_b32" }, Some(Arg::S(20)), &[Arg::S(kept)]);
                    let d = self.result();
                    self.op("v_mov_b32", Some(d), &[Arg::S(20)]);
                }
            }
            6..=8 => {
                let saved = self.next;
                self.next += 2;
                let over = self.label();
                let jumps = self.rng.below(2) == 0;
                self.compare();
                self.mask("s_and_saveexec", saved, &[vcc]);
                if jumps {
                    self.pieces.push(Piece::Branch(8, over));
                }
                self.body(depth - 1, 1);
                self.pieces.push(Piece::Label(over));
                if self.rng.below(2) == 0 {
                    self.mask("s_andn2", 126, &[Arg::S(saved), exec]);
                    self.body(depth - 1, 1);
                }
                if self.rng.below(2) == 0 {
                    self.mask("s_mov", 126, &[Arg::S(saved)]);
                } else {
                    self.mask("s_or", 126, &[Arg::S(saved), exec]);
                }
                self.next -= 2;
            }
            9 | 10 => {
                let (saved, count) = (self.next, self.next + 2);
                self.next += 4;
                let (head, out) = (self.label(), self.label());
                self.mask("s_mov", saved, &[exec]);
                self.op("s_mov_b32", Some(Arg::S(count)), &[Arg::Lit(0)]);
                self.pieces.push(Piece::Label(head));
                self.body(depth - 1, 1);
                self.compare();
                self.mask("s_andn2", 126, &[exec, vcc]);
                self.pieces.push(Piece::Branch(8, out));
                self.body(0, 0);
                self.op("s_add_u32", Some(Arg::S(count)), &[Arg::S(count), Arg::Lit(1)]);
                self.op("s_cmp_lt_u32", None, &[Arg::S(count), Arg::Lit(3)]);
                self.pieces.push(Piece::Branch(5, head));
                self.pieces.push(Piece::Label(out));
                self.mask("s_mov", 126, &[Arg::S(saved)]);
                self.next -= 4;
            }
            _ => {
                let (other, end) = (self.label(), self.label());
                self.compare();
                let branch = if self.rng.below(2) == 0 {
                    6
                } else {
                    self.op(if self.wide { "s_cmp_lg_u64" } else { "s_cmp_lg_u32" }, None, &[vcc, Arg::Code(128)]);
                    4
                };
                self.pieces.push(Piece::Branch(branch, other));
                self.body(depth - 1, 1);
                self.pieces.push(Piece::Branch(2, end));
                self.pieces.push(Piece::Label(other));
                self.body(depth - 1, 0);
                self.pieces.push(Piece::Label(end));
            }
        }
    }

    fn code(self) -> Vec<u8> {
        let mut at = HashMap::new();
        let mut pc = 0;
        for piece in &self.pieces {
            match piece {
                Piece::Words(w) => pc += w.len(),
                Piece::Branch(..) => pc += 1,
                Piece::Label(name) => drop(at.insert(*name, pc)),
            }
        }
        let mut words = Vec::new();
        for piece in &self.pieces {
            match piece {
                Piece::Words(w) => words.extend_from_slice(w),
                Piece::Branch(op, to) => words.push(sopp(*op, (at[to] as i64 - words.len() as i64 - 1) as i16)),
                Piece::Label(_) => {}
            }
        }
        words.push(super::S_ENDPGM);
        words_to_bytes(&words)
    }
}

fn make(seed: u64, wide: bool) -> Vec<u8> {
    let rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut m = Maker { rng, wide, pieces: Vec::new(), labels: 0, next: 24 };
    for reg in VALUES {
        m.op("v_mul_u32_u24", Some(Arg::V(reg)), &[Arg::Lit(u32::from(reg) * 7 + 3), Arg::V(0)]);
    }
    for kept in KEPT {
        m.compare();
        m.mask("s_mov", kept, &[Arg::S(106)]);
    }
    m.body(3, 3);
    m.mask("s_mov", 126, &[Arg::Code(193)]);
    for (k, reg) in VALUES.into_iter().enumerate() {
        m.pieces.push(Piece::Words(store_by_lane(10, reg, OUT + 0x1_0000 * k as u64)));
    }
    m.code()
}

fn compile(code: &[u8], wide: bool, lanes: u32, lane_masks: u8) -> Vec<u32> {
    let target = Target {
        wave64: Wave64::Paired,
        early_returns: true,
        flatten_lanes: true,
        uniform_halves: true,
        lane_masks,
        ..Target::default()
    };
    let opts = ShaderOptions { stage: ShaderStage::Compute, wave64: wide, workgroup_size: [lanes, 1, 1], target, ..ShaderOptions::default() };
    let made = translate_gfx10_to_spirv(code, &opts).unwrap();
    assert_spirv_valid(&made.as_bytes());
    made.words
}

fn sweep(seeds: std::ops::Range<u64>, forms: &[u8]) {
    let mut wrong = Vec::new();
    for seed in seeds {
        let wide = seed % 2 == 1;
        let lanes = if wide { 64 } else { 32 };
        let code = make(seed, wide);
        let want = console_lanes(&code, wide, lanes as usize, &[], &VALUES.map(usize::from));
        for &form in forms {
            let run = std::panic::catch_unwind(|| {
                let mut mem = HashMap::new();
                simt::run_workgroup(&compile(&code, wide, lanes, form), lanes as usize, &mut mem);
                mem
            });
            let same = run.is_ok_and(|mem| {
                want.iter().enumerate().all(|(k, of)| {
                    of.iter().enumerate().all(|(lane, value)| mem.get(&(OUT + 0x1_0000 * k as u64 + 4 * lane as u64)) == Some(value))
                })
            });
            if !same {
                wrong.push((seed, form));
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {:?}", wrong.len(), &wrong[..wrong.len().min(40)]);
}

const ALL: u8 = MASKS_FLAGS | MASKS_IDLE | MASKS_SHARED;

#[test]
fn lanes_that_go_apart_end_as_on_the_console() {
    sweep(0..60, &[0, ALL]);
}

#[test]
#[ignore = "minutes"]
fn lanes_that_go_apart_end_as_on_the_console_in_every_form() {
    sweep(0..3000, &[0, MASKS_FLAGS, MASKS_IDLE, MASKS_IDLE | MASKS_SHARED, ALL]);
}
