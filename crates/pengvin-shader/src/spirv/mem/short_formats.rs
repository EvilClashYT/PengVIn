//! Loads and stores in a format only the descriptor holds, for [`super::format_arms`] on a host where a read nobody kept
//! is made at the unbound address 0 and gives zero.
//!
//! The arms of `format_arms.rs` each hold a read of their own. Here the element is read once, as words, whatever its
//! format: a format of whole words is done then, and only the others run the code that takes the words apart. The format
//! comes from a scalar register, so a wave runs or skips that code as one.

use super::format_arms::FormatSite;
use super::*;

/// The formats made of whole 32-bit words, of four 16-bit channels, and the UINT and SINT ones, a bit each.
const WHOLE: u128 = 0x7 << 20 | 0x7 << 62 | 0x3f << 72;
const HALVES: u128 = 0x7f << 65;
const FIRST_OF_HALVES: u32 = 65;

/// The sizes of an element in bytes and the first format that has each, up to the next one.
const SIZES: [(u32, u32); 6] = [(7, 2), (20, 4), (62, 8), (72, 12), (75, 16), (78, 0)];

fn integers() -> u128 {
    (1..78).filter(|&format| matches!(gfx10_format_entry(format) >> 24 & 7, 4 | 5)).fold(0, |all, format| all | 1 << format)
}

/// What the format word says, all of it one value for a wave.
struct Shown {
    format: u32,
    whole: u32,
    bytes: u32,
}

/// One result: whether its selector names a channel the format has, and what it is where not, in and out of range.
struct Chosen {
    named: u32,
    other: u32,
    outside: u32,
}

/// How the channels of an element that is not made of whole words are read.
struct Packed {
    nfmt: u32,
    sign: u32,
    widths: [u32; 4],
    starts: [u32; 4],
    count: u32,
}

impl LoweringCtx<'_> {
    pub(super) fn short_formats(&self) -> bool {
        self.opts.target.short_formats && self.format_arms() && self.reads_ahead()
    }

    fn held_word(&mut self, value: u32) -> u32 {
        let u32_ty = self.b.ty_u32();
        let var = self.b.local_var(u32_ty);
        self.b.store(var, value);
        var
    }

    /// Whether the format is in `set`.
    fn format_in(&mut self, format: u32, set: u128) -> u32 {
        let (u32_ty, bool_ty) = (self.b.ty_u32(), self.b.ty_bool());
        let [zero, one, low, two_words] = [0, 1, 32, 64].map(|k| self.b.const_u32(k));
        let words = [0, 32, 64].map(|at| self.b.const_u32((set >> at) as u32));
        let first = self.b.emit_res(OP_U_LESS_THAN, bool_ty, &[format, low]);
        let last = self.b.emit_res(OP_U_GREATER_THAN_EQUAL, bool_ty, &[format, two_words]);
        let word = self.b.select(u32_ty, last, words[2], words[1]);
        let word = self.b.select(u32_ty, first, words[0], word);
        let bit = self.b.const_u32(31);
        let bit = self.b.emit_res(OP_BITWISE_AND, u32_ty, &[format, bit]);
        let hit = self.b.emit_res(OP_BITFIELD_U_EXTRACT, u32_ty, &[word, bit, one]);
        self.b.emit_res(OP_I_NOT_EQUAL, bool_ty, &[hit, zero])
    }

    fn shown(&mut self, w3: u32) -> Shown {
        let (u32_ty, bool_ty) = (self.b.ty_u32(), self.b.ty_bool());
        let format = self.buffer_format(w3, None);
        let whole = self.format_in(format, WHOLE);
        let mut bytes = self.b.const_u32(1);
        for (first, size) in SIZES {
            let (first, size) = (self.b.const_u32(first), self.b.const_u32(size));
            let from = self.b.emit_res(OP_U_GREATER_THAN_EQUAL, bool_ty, &[format, first]);
            bytes = self.b.select(u32_ty, from, size, bytes);
        }
        let zero = self.b.const_u32(0);
        let known = self.b.emit_res(OP_I_NOT_EQUAL, bool_ty, &[format, zero]);
        Shown { format, whole, bytes: self.b.select(u32_ty, known, bytes, zero) }
    }

    /// The bytes before the word that holds the channel the first selector names: a load of one channel reads that word.
    pub(super) fn first_word_named(&mut self, w3: u32) -> u32 {
        let (u32_ty, bool_ty) = (self.b.ty_u32(), self.b.ty_bool());
        let format = self.buffer_format(w3, None);
        let whole = self.format_in(format, WHOLE);
        let [zero, one, two, three, word] = [0, 1, 2, 3, !3].map(|k| self.b.const_u32(k));
        let (first, count) = (self.b.const_u32(FIRST_OF_HALVES), self.b.const_u32(HALVES.count_ones()));
        let halves = self.b.emit_res(OP_I_SUB, u32_ty, &[format, first]);
        let halves = self.b.emit_res(OP_U_LESS_THAN, bool_ty, &[halves, count]);
        let shift = self.b.select(u32_ty, halves, one, zero);
        let shift = self.b.select(u32_ty, whole, two, shift);
        let channel = self.b.emit_res(OP_BITWISE_AND, u32_ty, &[w3, three]);
        let byte = self.b.emit_res(OP_SHIFT_LEFT_LOGICAL, u32_ty, &[channel, shift]);
        self.b.emit_res(OP_BITWISE_AND, u32_ty, &[byte, word])
    }

    fn named_channel(&mut self, w3: u32, c: usize, count: u32, one: u32) -> Chosen {
        let (u32_ty, bool_ty) = (self.b.ty_u32(), self.b.ty_bool());
        let [zero, sel_1, sel_x, sel_w] = [0, 1, 4, 7].map(|k| self.b.const_u32(k));
        let sel = self.entry_field(w3, 3 * c as u32, 3);
        // Selectors under 4 wrap to more than any channel count.
        let at = self.b.emit_res(OP_I_SUB, u32_ty, &[sel, sel_x]);
        let named = self.b.emit_res(OP_U_LESS_THAN, bool_ty, &[at, count]);
        let explicit = self.b.emit_res(OP_I_EQUAL, bool_ty, &[sel, sel_1]);
        let last = self.b.emit_res(OP_I_EQUAL, bool_ty, &[sel, sel_w]);
        let ones = self.b.emit_res(OP_LOGICAL_OR, bool_ty, &[explicit, last]);
        Chosen {
            named,
            other: self.b.select(u32_ty, ones, one, zero),
            outside: self.b.select(u32_ty, explicit, one, zero),
        }
    }

    fn packed(&mut self, w3: u32) -> Packed {
        let u32_ty = self.b.ty_u32();
        let (entry, widths) = self.format_widths(w3, None);
        let [second, third, _] = self.width_sums(widths);
        let (zero, one) = (self.b.const_u32(0), self.b.const_u32(1));
        let nfmt = self.entry_field(entry, 24, 3);
        Packed {
            nfmt,
            // The odd number formats are the signed ones.
            sign: self.b.emit_res(OP_BITWISE_AND, u32_ty, &[nfmt, one]),
            widths,
            starts: [zero, widths[0], second, third],
            count: self.entry_field(entry, 28, 3),
        }
    }

    /// The registers of formatted loads with one format word, as [`Self::load_by_format`] gives them.
    pub(super) fn load_once(&mut self, sites: &[FormatSite], number_format: bool) -> (Vec<[u32; 4]>, Option<u32>) {
        let (u32_ty, u64_ty, bool_ty) = (self.b.ty_u32(), self.b.ty_u64(), self.b.ty_bool());
        let [zero, two, three, four] = [0, 2, 3, 4].map(|k| self.b.const_u32(k));
        let FormatSite { w3, comps, .. } = sites[0];
        let Shown { format, whole, bytes } = self.shown(w3);
        // A byte or a half is read in the word that holds it, and a half across two words from one byte before it on.
        let below = self.b.emit_res(OP_U_LESS_THAN, bool_ty, &[bytes, four]);
        let spare = self.b.emit_res(OP_I_SUB, u32_ty, &[four, bytes]);
        let spare = self.b.select(u32_ty, below, spare, zero);

        let elements: Vec<(u32, u32, u32)> = sites
            .iter()
            .map(|site| {
                let room = self.format_room(site);
                let kept = self.element_kept(site, room, bytes);
                let low = self.b.emit_res(OP_U_CONVERT, u32_ty, &[site.elem_va]);
                let skipped = self.b.emit_res(OP_BITWISE_AND, u32_ty, &[low, three]);
                let skipped = self.b.glsl(u32_ty, GLSL_U_MIN, &[skipped, spare]);
                let low = self.b.emit_res(OP_I_SUB, u32_ty, &[low, skipped]);
                let c32 = self.b.const_u32(32);
                let high = self.b.emit_res(OP_SHIFT_RIGHT_LOGICAL, u64_ty, &[site.elem_va, c32]);
                let high = self.b.emit_res(OP_U_CONVERT, u32_ty, &[high]);
                let va = self.pack_u64(low, high);
                (kept, self.kept_address(kept, va), skipped)
            })
            .collect();

        let words: Vec<Vec<u32>> = if comps == 1 {
            elements.iter().map(|&(_, at, _)| vec![self.phys_load_u32(at)]).collect()
        } else {
            let eight = self.b.const_u32(8);
            let long = self.b.emit_res(OP_U_GREATER_THAN, bool_ty, &[bytes, eight]);
            let vars: Vec<[u32; 4]> = sites.iter().map(|_| std::array::from_fn(|_| self.b.local_var(u32_ty))).collect();
            let arms = self.open_if_else(long);
            for n in [4, 2] {
                let loaded: Vec<Vec<u32>> = elements.iter().map(|&(_, at, _)| self.load_words(at, n, false)).collect();
                for (vars, loaded) in vars.iter().zip(loaded) {
                    for (k, &var) in vars.iter().enumerate() {
                        self.b.store(var, loaded.get(k).copied().unwrap_or(zero));
                    }
                }
                if n == 4 {
                    self.open_else(arms);
                }
            }
            self.close_if(arms[1]);
            vars.iter().map(|vars| vars.iter().map(|&var| self.b.load(u32_ty, var)).collect()).collect()
        };

        let integer = self.format_in(format, integers());
        let (int_one, float_one) = (self.b.const_u32(1), self.b.const_u32(1.0f32.to_bits()));
        let one = self.b.select(u32_ty, integer, int_one, float_one);
        let whole_count = self.b.emit_res(OP_SHIFT_RIGHT_LOGICAL, u32_ty, &[bytes, two]);
        let outs: Vec<Vec<u32>> = words.iter().map(|w| (0..comps).map(|c| self.held_word(w[c])).collect()).collect();
        let count = self.held_word(whole_count);
        let nfmt = number_format.then(|| self.packed(w3).nfmt);

        let arms = self.open_if_else(whole);
        if comps > 1 {
            let order = (0..comps as u32).fold(0, |all, c| all | (4 + c) << (3 * c));
            let (mask, order) = (self.b.const_u32((1 << (3 * comps)) - 1), self.b.const_u32(order));
            let asked = self.b.emit_res(OP_BITWISE_AND, u32_ty, &[w3, mask]);
            let turned = self.b.emit_res(OP_I_NOT_EQUAL, bool_ty, &[asked, order]);
            let end = self.open_if(turned);
            let uvec4_ty = self.b.ty_uvec4();
            let channels: Vec<u32> = (0..comps as u32)
                .map(|c| {
                    let sel = self.entry_field(w3, 3 * c, 3);
                    self.b.emit_res(OP_BITWISE_AND, u32_ty, &[sel, three])
                })
                .collect();
            for (words, out) in words.iter().zip(&outs) {
                let element = self.b.composite_construct(uvec4_ty, words);
                for (&var, &channel) in out.iter().zip(&channels) {
                    let word = self.b.emit_res(OP_VECTOR_EXTRACT_DYNAMIC, u32_ty, &[element, channel]);
                    self.b.store(var, word);
                }
            }
            self.close_if(end);
        }
        self.open_else(arms);
        let packed = self.packed(w3);
        self.b.store(count, packed.count);
        self.take_apart(w3, &packed, &words, &elements, &outs);
        self.close_if(arms[1]);

        let count = self.b.load(u32_ty, count);
        let chosen: Vec<Chosen> = (0..comps).map(|c| self.named_channel(w3, c, count, one)).collect();
        let all = chosen[1..].iter().fold(chosen[0].named, |all, c| self.b.emit_res(OP_LOGICAL_AND, bool_ty, &[all, c.named]));
        let fixed = self.b.emit_res(OP_LOGICAL_NOT, bool_ty, &[all]);
        let end = self.open_if(fixed);
        for (out, &(kept, ..)) in outs.iter().zip(&elements) {
            for (&var, c) in out.iter().zip(&chosen) {
                let value = self.b.load(u32_ty, var);
                let other = self.b.select(u32_ty, kept, c.other, c.outside);
                let value = self.b.select(u32_ty, c.named, value, other);
                self.b.store(var, value);
            }
        }
        self.close_if(end);
        let loaded = outs
            .iter()
            .map(|out| {
                let mut loaded = [zero; 4];
                for (value, &var) in loaded.iter_mut().zip(out) {
                    *value = self.b.load(u32_ty, var);
                }
                loaded
            })
            .collect();
        (loaded, nfmt)
    }

    /// The channels the selectors name out of the one or two words of each element.
    fn take_apart(&mut self, w3: u32, packed: &Packed, words: &[Vec<u32>], elements: &[(u32, u32, u32)], outs: &[Vec<u32>]) {
        let (u32_ty, f32_ty, bool_ty, uvec4_ty) = (self.b.ty_u32(), self.b.ty_f32(), self.b.ty_bool(), self.b.ty_uvec4());
        let [zero, one, two, three, four, six, c31, c32] = [0, 1, 2, 3, 4, 6, 31, 32].map(|k| self.b.const_u32(k));
        let comps = outs[0].len();
        let widths = self.b.composite_construct(uvec4_ty, &packed.widths);
        let starts = self.b.composite_construct(uvec4_ty, &packed.starts);
        let fields: Vec<[u32; 3]> = (0..comps as u32)
            .map(|c| {
                let sel = self.entry_field(w3, 3 * c, 3);
                let channel = self.b.emit_res(OP_BITWISE_AND, u32_ty, &[sel, three]);
                let width = self.b.emit_res(OP_VECTOR_EXTRACT_DYNAMIC, u32_ty, &[widths, channel]);
                let start = self.b.emit_res(OP_VECTOR_EXTRACT_DYNAMIC, u32_ty, &[starts, channel]);
                let second = self.b.emit_res(OP_U_GREATER_THAN_EQUAL, bool_ty, &[start, c32]);
                [width, self.b.emit_res(OP_BITWISE_AND, u32_ty, &[start, c31]), second]
            })
            .collect();
        let signed = self.b.emit_res(OP_I_NOT_EQUAL, bool_ty, &[packed.sign, zero]);
        let raws: Vec<Vec<u32>> = words
            .iter()
            .zip(elements)
            .map(|(words, &(_, _, skipped))| {
                let skipped = self.b.emit_res(OP_SHIFT_LEFT_LOGICAL, u32_ty, &[skipped, three]);
                fields
                    .iter()
                    .map(|&[width, start, second]| {
                        let word = match words[..] {
                            [word] => word,
                            _ => self.b.select(u32_ty, second, words[1], words[0]),
                        };
                        let bit = self.b.emit_res(OP_I_ADD, u32_ty, &[start, skipped]);
                        let unsigned = self.b.emit_res(OP_BITFIELD_U_EXTRACT, u32_ty, &[word, bit, width]);
                        let low = self.b.emit_res(OP_BITFIELD_S_EXTRACT, u32_ty, &[word, bit, width]);
                        self.b.select(u32_ty, signed, low, unsigned)
                    })
                    .collect()
            })
            .collect();
        for (out, raws) in outs.iter().zip(&raws) {
            for (&var, &raw) in out.iter().zip(raws) {
                self.b.store(var, raw);
            }
        }
        let float = self.b.emit_res(OP_I_EQUAL, bool_ty, &[packed.nfmt, six]);
        let floats = self.open_if_else(float);
        for (out, raws) in outs.iter().zip(&raws) {
            for ((&var, &raw), &[width, ..]) in out.iter().zip(raws).zip(&fields) {
                let widened = self.widen_small_float(raw, width);
                self.b.store(var, widened);
            }
        }
        self.open_else(floats);
        let number = self.b.emit_res(OP_U_LESS_THAN, bool_ty, &[packed.nfmt, four]);
        let end = self.open_if(number);
        let norm = self.b.emit_res(OP_U_LESS_THAN, bool_ty, &[packed.nfmt, two]);
        let snorm = self.b.emit_res(OP_I_EQUAL, bool_ty, &[packed.nfmt, one]);
        // No scaled value is below the other floor.
        let (minus_one, below) = (self.b.const_f32(-1.0), self.b.const_f32(-65536.0));
        let least = self.b.select(f32_ty, snorm, minus_one, below);
        let scales: Vec<[u32; 2]> = fields
            .iter()
            .map(|&[width, ..]| {
                let magnitude = self.b.emit_res(OP_I_SUB, u32_ty, &[width, packed.sign]);
                let magnitude = self.b.select(u32_ty, norm, magnitude, one);
                self.norm_scale(magnitude)
            })
            .collect();
        for (out, raws) in outs.iter().zip(&raws) {
            for ((&var, &raw), &[max, inverse]) in out.iter().zip(raws).zip(&scales) {
                // 16 bits at most, so an unsigned value converts as a signed one.
                let value = self.b.emit_res(OP_CONVERT_S_TO_F, f32_ty, &[raw]);
                let scaled = self.norm_divide(value, max, inverse);
                let scaled = self.b.glsl(f32_ty, GLSL_F_MAX, &[scaled, least]);
                let scaled = self.b.bitcast(u32_ty, scaled);
                self.b.store(var, scaled);
            }
        }
        self.close_if(end);
        self.close_if(floats[1]);
    }

    /// Stores with one format word, in their order, as [`Self::store_by_format`] makes them.
    pub(super) fn store_once(&mut self, sites: &[FormatSite], vals: &[[u32; 4]], raw_halves: Option<[u32; 4]>) {
        let (u32_ty, bool_ty) = (self.b.ty_u32(), self.b.ty_bool());
        let zero = self.b.const_u32(0);
        let FormatSite { w3, comps, .. } = sites[0];
        let Shown { whole, bytes, .. } = self.shown(w3);
        let kept: Vec<u32> = sites
            .iter()
            .map(|site| {
                let room = self.format_room(site);
                self.element_kept(site, room, bytes)
            })
            .collect();
        let words: Vec<[u32; 4]> = vals
            .iter()
            .map(|vals| std::array::from_fn(|c| self.held_word(if c < comps { vals[c] } else { zero })))
            .collect();
        let apart = self.b.emit_res(OP_LOGICAL_NOT, bool_ty, &[whole]);
        let end = self.open_if(apart);
        let packed = self.packed(w3);
        for (vals, words) in vals.iter().zip(&words) {
            let [low, high] = self.put_together(&packed, &vals[..comps], raw_halves);
            self.b.store(words[0], low);
            self.b.store(words[1], high);
        }
        self.close_if(end);
        let words: Vec<[u32; 4]> = words.iter().map(|words| words.map(|var| self.b.load(u32_ty, var))).collect();

        let [two, four, eight, twelve] = [2, 4, 8, 12].map(|k| self.b.const_u32(k));
        let alone = (sites.len() == 1).then(|| self.open_if(kept[0]));
        let store = |ctx: &mut Self, size: usize| {
            for ((site, words), &kept) in sites.iter().zip(&words).zip(&kept) {
                let end = alone.is_none().then(|| ctx.open_if(kept));
                match size {
                    1 => {
                        let ty = ctx.b.ty_u8();
                        let byte = ctx.b.emit_res(OP_U_CONVERT, ty, &[words[0]]);
                        ctx.phys_store_u8(site.elem_va, byte);
                    }
                    2 => {
                        let ty = ctx.b.ty_u16();
                        let half = ctx.b.emit_res(OP_U_CONVERT, ty, &[words[0]]);
                        ctx.phys_store_u16(site.elem_va, half);
                    }
                    _ => ctx.store_words(site.elem_va, &words[..size / 4]),
                }
                if let Some(end) = end {
                    ctx.close_if(end);
                }
            }
        };
        let at_least = |ctx: &mut Self, size: u32| ctx.b.emit_res(OP_U_GREATER_THAN_EQUAL, bool_ty, &[bytes, size]);
        let small = self.b.emit_res(OP_U_LESS_THAN_EQUAL, bool_ty, &[bytes, four]);
        let halves = self.open_if_else(small);
        let whole_word = at_least(self, four);
        let arms = self.open_if_else(whole_word);
        store(self, 4);
        self.open_else(arms);
        let wide = at_least(self, two);
        let sizes = self.open_if_else(wide);
        store(self, 2);
        self.open_else(sizes);
        let known = self.b.emit_res(OP_I_NOT_EQUAL, bool_ty, &[bytes, zero]);
        let end = self.open_if(known);
        store(self, 1);
        self.close_if(end);
        self.close_if(sizes[1]);
        self.close_if(arms[1]);
        self.open_else(halves);
        let pair = self.b.emit_res(OP_I_EQUAL, bool_ty, &[bytes, eight]);
        let arms = self.open_if_else(pair);
        store(self, 8);
        self.open_else(arms);
        let triple = self.b.emit_res(OP_I_EQUAL, bool_ty, &[bytes, twelve]);
        let sizes = self.open_if_else(triple);
        store(self, 12);
        self.open_else(sizes);
        store(self, 16);
        self.close_if(sizes[1]);
        self.close_if(arms[1]);
        self.close_if(halves[1]);
        if let Some(end) = alone {
            self.close_if(end);
        }
    }

    /// The one or two words of an element whose channels are under 32 bits.
    fn put_together(&mut self, packed: &Packed, vals: &[u32], raw_halves: Option<[u32; 4]>) -> [u32; 2] {
        let (u32_ty, f32_ty, bool_ty) = (self.b.ty_u32(), self.b.ty_f32(), self.b.ty_bool());
        let [zero, four, five, six, c31, c32] = [0, 4, 5, 6, 31, 32].map(|k| self.b.const_u32(k));
        // A channel the format does not have is converted from zero, which every format can hold.
        let vals: Vec<u32> = vals
            .iter()
            .enumerate()
            .map(|(c, &given)| {
                let channel = self.b.const_u32(c as u32);
                let present = self.b.emit_res(OP_U_LESS_THAN, bool_ty, &[channel, packed.count]);
                self.b.select(u32_ty, present, given, zero)
            })
            .collect();
        let raws: Vec<u32> = vals.iter().map(|_| self.b.local_var(u32_ty)).collect();
        let float = self.b.emit_res(OP_I_EQUAL, bool_ty, &[packed.nfmt, six]);
        let floats = self.open_if_else(float);
        for (c, (&given, &var)) in vals.iter().zip(&raws).enumerate() {
            let f = self.b.bitcast(f32_ty, given);
            let raw = self.float_channel(given, f, packed.widths[c], raw_halves.map(|halves| halves[c]));
            self.b.store(var, raw);
        }
        self.open_else(floats);
        let number = self.b.emit_res(OP_U_LESS_THAN, bool_ty, &[packed.nfmt, four]);
        let numbers = self.open_if_else(number);
        for (c, (&given, &var)) in vals.iter().zip(&raws).enumerate() {
            let f = self.b.bitcast(f32_ty, given);
            let raw = self.norm_channel(f, packed.widths[c], packed.nfmt);
            self.b.store(var, raw);
        }
        self.open_else(numbers);
        let signed = self.b.emit_res(OP_I_EQUAL, bool_ty, &[packed.nfmt, five]);
        for (c, (&given, &var)) in vals.iter().zip(&raws).enumerate() {
            let [uint, sint] = self.int_channel(given, packed.widths[c]);
            let raw = self.b.select(u32_ty, signed, sint, uint);
            self.b.store(var, raw);
        }
        self.close_if(numbers[1]);
        self.close_if(floats[1]);
        let mut words = [zero; 2];
        for (c, &var) in raws.iter().enumerate() {
            let raw = self.b.load(u32_ty, var);
            let raw = self.b.emit_res(OP_BITFIELD_U_EXTRACT, u32_ty, &[raw, zero, packed.widths[c]]);
            if c == 0 {
                words[0] = raw;
                continue;
            }
            let start = self.b.emit_res(OP_BITWISE_AND, u32_ty, &[packed.starts[c], c31]);
            let raw = self.b.emit_res(OP_SHIFT_LEFT_LOGICAL, u32_ty, &[raw, start]);
            if c == 1 {
                words[0] = self.b.emit_res(OP_BITWISE_OR, u32_ty, &[words[0], raw]);
                continue;
            }
            let second = self.b.emit_res(OP_U_GREATER_THAN_EQUAL, bool_ty, &[packed.starts[c], c32]);
            for (word, here) in words.iter_mut().zip([false, true]) {
                let (yes, no) = if here { (raw, zero) } else { (zero, raw) };
                let part = self.b.select(u32_ty, second, yes, no);
                *word = self.b.emit_res(OP_BITWISE_OR, u32_ty, &[*word, part]);
            }
        }
        words
    }
}
