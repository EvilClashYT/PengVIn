//! Hot air that does not blur what is behind it. The title bends the picture in place, so it cannot read the pixels around
//! its own any more and takes all it bends from a copy of half the size. Most of the haze bends by less than a pixel, and
//! there the copy only costs the far end of a street or a shore its detail. Here such a pixel stays its own, and only what
//! the bend changes in the copy goes on top of it. The further it bends, the more of the title's own is left.
use std::sync::atomic::{AtomicBool, Ordering};

static ON: AtomicBool = AtomicBool::new(false);

/// Takes effect in the programs compiled from here on.
pub fn set(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

pub(super) fn shader_key() -> [u8; 1] {
    [u8::from(ON.load(Ordering::Relaxed))]
}

const BENDS_PICTURE: u32 = 0x3351_a1b3;
const BYTES: usize = 3520;

/// What of its own a pixel keeps, by the square of the bend in pixels: all up to half a pixel, nothing from one and a half.
const KEEPS: f32 = 1.125;
const LOSES: u32 = MINUS_HALF;

/// The first load of the part that bends, where the program still has the place it bends to.
const BENDS: usize = 0x93c;
const LOADS_SIZE: [u32; 2] = [0xf424_021c, 0xfa00_0044];
/// The program has read the copy, and starts to mix it into the picture.
const MIXES: usize = 0xb20;
const TAKES_COPY: u32 = V_SUB_F32 | 39 << 17 | COPY << 9 | VECTOR | PICTURE;
/// The last instruction of that.
const MIXED: usize = 0xb4c;
const ADDS_BLUE: u32 = V_FMAC_F32 | (PICTURE + 2) << 17 | HAZE << 9 | VECTOR | 10;

/// Registers of the program: the pixel, the place it bends to, the picture with its mist, how much of that is mist and
/// how much haze, and what it read of the copy.
const PIXEL: u32 = 0;
const BENT: u32 = 2;
const PICTURE: u32 = 6;
const MIST: u32 = 9;
const HAZE: u32 = 11;
const COPY: u32 = 35;
const SIZE: u32 = 20;
const TEXEL: u32 = 22;
/// The one register it leaves alone from `BENDS` to `MIXES`. It holds the bend.
const BEND: u32 = 39;
/// Those it is done with at `MIXES`, and at `BENDS` the first two.
const OWN: u32 = 4;
const SHARP: u32 = 21;
const THERE: u32 = 24;
const TO: u32 = 28;
const SHARE: u32 = 30;
const HERE: u32 = 31;

const VECTOR: u32 = 0x100;
const LITERAL: u32 = 0xff;
const ZERO: u32 = 0x80;
const HALF: u32 = 0xf0;
const MINUS_HALF: u32 = 0xf1;
const ONE: u32 = 0xf2;
const SIXTEEN: u32 = 0x90;
const S_NOP: u32 = 0xbf80_0000;
const S_WAITCNT_VMCNT: u32 = 0xbf8c_3f70;
const V_ADD_F32: u32 = 0x0600_0000;
const V_SUB_F32: u32 = 0x0800_0000;
const V_MUL_F32: u32 = 0x1000_0000;
const V_MAX_F32: u32 = 0x2000_0000;
const V_LSHRREV_B32: u32 = 0x2c00_0000;
const V_FMAC_F32: u32 = 0x5600_0000;
const V_CVT_PKRTZ_F16_F32: u32 = 0x5e00_0000;
const V_CVT_F32_U32: u32 = 0x7e00_0c00;
const V_CVT_F32_F16: u32 = 0x7e00_1600;
const V_FMA_F32: u32 = 0xd54b_0000;
const CLAMP: u32 = 0x8000;
const MINUS_LAST: u32 = 0x8000_0000;
/// `image_load` of the picture and `image_sample_lz` of the copy, three colours each, as the program has them.
const LOADS_PICTURE: [u32; 2] = [0xf000_1708, 0x000a_0000];
const SAMPLES_COPY: [u32; 2] = [0xf09c_0708, 0x0086_0000];

/// `op to, a, b`, with a vector register `b`.
const fn op2(op: u32, to: u32, a: u32, b: u32) -> u32 {
    op | to << 17 | b << 9 | a
}

const fn op1(op: u32, to: u32, from: u32) -> u32 {
    op | to << 17 | VECTOR | from
}

/// The middle of the pixel, in pixels, in `OWN`.
const MIDDLE: [u32; 4] = [
    op1(V_CVT_F32_U32, OWN, PIXEL),
    op1(V_CVT_F32_U32, OWN + 1, PIXEL + 1),
    op2(V_ADD_F32, OWN, HALF, OWN),
    op2(V_ADD_F32, OWN + 1, HALF, OWN + 1),
];

const fn sample(to: u32, at: u32) -> [u32; 2] {
    [SAMPLES_COPY[0], SAMPLES_COPY[1] | to << 8 | at]
}

fn s_branch(from: usize, to: usize) -> u32 {
    0xbf82_0000 | u32::from((to as i64 - from as i64 - 1) as i16 as u16)
}

fn bend(words: &mut Vec<u32>) {
    words.extend(MIDDLE);
    for axis in 0..2 {
        // The place in pixels, less the middle.
        words.extend([V_FMA_F32 | OWN + axis, SIZE + axis | (VECTOR | BENT + axis) << 9 | (VECTOR | OWN + axis) << 18 | MINUS_LAST]);
    }
    words.push(op2(V_CVT_PKRTZ_F16_F32, BEND, VECTOR | OWN, OWN + 1));
}

fn sharpen(words: &mut Vec<u32>) {
    words.extend([op1(V_CVT_F32_F16, TO, BEND), op2(V_LSHRREV_B32, TO + 1, SIXTEEN, BEND), op1(V_CVT_F32_F16, TO + 1, TO + 1)]);
    words.extend([op2(V_MUL_F32, SHARE, VECTOR | TO, TO), op2(V_FMAC_F32, SHARE, VECTOR | TO + 1, TO + 1)]);
    words.extend([V_FMA_F32 | CLAMP | SHARE, VECTOR | SHARE | LOSES << 9 | LITERAL << 18, KEEPS.to_bits()]);
    // As much of it as the title takes of the copy.
    words.extend([op2(V_MUL_F32, SHARE, VECTOR | HAZE, SHARE), op2(V_SUB_F32, SHARP, ONE, MIST), op2(V_MUL_F32, SHARE, VECTOR | SHARP, SHARE)]);
    words.extend(MIDDLE);
    for axis in 0..2 {
        words.push(op2(V_ADD_F32, TO + axis, VECTOR | OWN + axis, TO + axis));
        words.push(op2(V_MUL_F32, TO + axis, TEXEL + axis, TO + axis));
        words.push(op2(V_MUL_F32, OWN + axis, TEXEL + axis, OWN + axis));
    }
    words.extend([LOADS_PICTURE[0], LOADS_PICTURE[1] | SHARP << 8 | PIXEL]);
    words.extend(sample(THERE, TO));
    words.extend(sample(HERE, OWN));
    words.push(S_WAITCNT_VMCNT);
    for colour in 0..3 {
        let sharp = SHARP + colour;
        words.push(op2(V_ADD_F32, sharp, VECTOR | sharp, THERE + colour));
        words.push(op2(V_SUB_F32, sharp, VECTOR | sharp, HERE + colour));
        words.push(op2(V_MAX_F32, sharp, ZERO, sharp));
        words.push(op2(V_SUB_F32, sharp, VECTOR | sharp, COPY + colour));
        words.push(op2(V_MUL_F32, sharp, VECTOR | SHARE, sharp));
    }
}

/// What it adds goes behind the program, which keeps every other instruction where it is.
pub(super) fn keep(id: u32, code: &[u8]) -> Option<Vec<u8>> {
    if !ON.load(Ordering::Relaxed) || id != BENDS_PICTURE || code.len() != BYTES {
        return None;
    }
    let mut words: Vec<u32> = code.as_chunks::<4>().0.iter().map(|word| u32::from_le_bytes(*word)).collect();
    let [bends, mixes, mixed] = [BENDS, MIXES, MIXED].map(|at| at / 4);
    if words[bends..bends + 2] != LOADS_SIZE || words[mixes] != TAKES_COPY || words[mixed] != ADDS_BLUE {
        return None;
    }
    let behind = words.len();
    words[bends] = s_branch(bends, behind);
    words[bends + 1] = S_NOP;
    bend(&mut words);
    words.extend(LOADS_SIZE);
    words.push(s_branch(words.len(), bends + 1));

    words[mixes] = s_branch(mixes, words.len());
    sharpen(&mut words);
    words.push(TAKES_COPY);
    words.push(s_branch(words.len(), mixes + 1));

    words[mixed] = s_branch(mixed, words.len());
    words.push(ADDS_BLUE);
    words.extend((0..3).map(|colour| op2(V_ADD_F32, PICTURE + colour, VECTOR | PICTURE + colour, SHARP + colour)));
    words.push(s_branch(words.len(), mixed + 1));
    Some(words.iter().flat_map(|word| word.to_le_bytes()).collect())
}
