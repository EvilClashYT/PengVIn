//! Buffer accesses whose format is only in the descriptor, for a host that decodes formats in instructions of its own.
//!
//! The generic code in `mem.rs` decodes every format at once in every lane. Here a selection on the format comes first:
//! single 8 and 16-bit channels (formats 1 to 13) and whole 32-bit words (20 to 22, 62 to 64, 72 to 77) have short code
//! of their own, and every other format takes the generic code. The format comes from a scalar register, which is one
//! value for a wave, so a wave runs one arm. Nothing depends on that: each lane takes the arm of its own format.
//!
//! Loads, or stores, that follow each other with the same format word wait for one another and share the selection.

use super::*;

/// The first format, the channel count, of the formats made of whole 32-bit words: UINT, SINT, FLOAT from the first on.
const WORD_FORMATS: [(u32, u32); 4] = [(20, 1), (62, 2), (72, 3), (75, 4)];
const LAST_NARROW: u32 = 13;
const FIRST_16_BIT: u32 = 7;
const NARROW_FLOAT: u32 = 13;

/// Whether a program has any, but not many, accesses in a descriptor's format. Shaders of about 100 KB that shade many
/// materials have most of them: with arms each takes seconds to compile.
pub fn few_format_accesses(code: &[u8]) -> bool {
    const MOST: usize = 24;
    // MUBUF with one of the `format` opcodes. A literal may look like one, so the instructions have the last word.
    let format_op = |word: u32| {
        let op = word >> 18 & 0x7f | (word >> 25 & 1) << 7;
        word >> 26 == 0b11_1000 && matches!(op, 0..=7 | 0x26 | 0x27 | 0x80..=0x87)
    };
    code.as_chunks::<4>().0.iter().any(|&word| format_op(u32::from_le_bytes(word)))
        && crate::gfx10::decode(code).is_ok_and(|insts| {
            let accesses = insts
                .iter()
                .filter(|i| i.encoding == crate::gfx10::Encoding::Mubuf && i.words.first().copied().is_some_and(format_op));
            (1..=MOST).contains(&accesses.count())
        })
}

#[derive(Clone, Copy)]
pub(super) struct FormatSite {
    pub w3: u32,
    pub elem_va: u32,
    pub active: u32,
    pub bounds: Bounds,
    pub comps: usize,
}

const MOST_AT_ONCE: usize = 16;

/// An access that waits for the ones after it.
#[derive(Clone, Copy)]
pub(crate) struct WaitingAccess {
    site: FormatSite,
    data: WaitingData,
    /// The state of the instruction, for when its registers are written.
    coherent: bool,
    exec_all: bool,
    unmasked: Option<[u64; 4]>,
}

#[derive(Clone, Copy)]
enum WaitingData {
    Load { reg: u8 },
    Store { vals: [u32; 4] },
}

/// Which lanes are on and past their index check, and the bytes in range from the offset on; no limit without `left`.
#[derive(Clone, Copy)]
pub(super) struct Room {
    on: u32,
    left: Option<u32>,
}

/// A formatted element of `channels` channels.
#[derive(Clone, Copy)]
struct Element {
    channels: u32,
    one: u32,
}

/// The kept element of one access and the address its load reads.
#[derive(Clone, Copy)]
struct Kept {
    kept: u32,
    at: u32,
}

/// What a result register takes: channel `at` of the element, or `other` where its selector names no channel.
#[derive(Clone, Copy)]
struct Selected {
    from_element: u32,
    at: u32,
    other: u32,
    outside: u32,
}

/// `format` is one of whole words: `words` of them, `kind` 0 UINT, 1 SINT, 2 FLOAT.
#[derive(Clone, Copy)]
struct WordFormat {
    is: u32,
    words: u32,
    kind: u32,
}

/// A narrow channel: `odd` number formats are the signed ones.
#[derive(Clone, Copy)]
struct Narrow {
    wide: u32,
    bytes: u32,
    nfmt: u32,
    odd: u32,
}

impl LoweringCtx<'_> {
    /// Whether an access of a format not known before the program runs takes an arm by its format.
    pub(super) fn format_arms(&self) -> bool {
        self.opts.target.format_arms && self.title_space() && !self.card_host() && self.harness.is_none()
    }

    /// Whether the access may wait: where each lane's registers are its own variables and no other half of the wave runs between.
    fn may_wait(&self, data_reg: u8, comps: usize) -> bool {
        self.fused_grouping
            && !self.w64.active()
            && self.lane_gate.is_none()
            && self.vgpr_array_var.is_none()
            && !self.is_shared_vgpr(data_reg.saturating_add(comps as u8 - 1))
    }

    fn wait_with(&mut self, site: FormatSite, data: WaitingData) {
        let same = |a: &WaitingAccess| {
            a.site.w3 == site.w3
                && a.site.comps == site.comps
                && a.coherent == self.coherent
                && matches!(a.data, WaitingData::Load { .. }) == matches!(data, WaitingData::Load { .. })
        };
        if self.waiting_formats.first().is_some_and(|a| !same(a)) || self.waiting_formats.len() == MOST_AT_ONCE {
            self.close_waiting_formats();
        }
        let access = WaitingAccess { site, data, coherent: self.coherent, exec_all: self.exec_all, unmasked: self.unmasked_vgprs };
        self.waiting_formats.push(access);
    }

    /// A load that writes its registers at once or, where that is the same, with the loads after it.
    pub(super) fn load_or_wait(&mut self, site: FormatSite, reg: u8) {
        self.wait_with(site, WaitingData::Load { reg });
        if !self.may_wait(reg, site.comps) {
            self.close_waiting_formats();
        }
    }

    pub(super) fn store_or_wait(&mut self, site: FormatSite, vals: [u32; 4], reg: u8) {
        self.wait_with(site, WaitingData::Store { vals });
        if !self.may_wait(reg, site.comps) {
            self.close_waiting_formats();
        }
    }

    /// Whether the waiting accesses have to be made before this instruction: unless it is another of them or works on
    /// vector registers no waiting load writes.
    pub(crate) fn waiting_formats_must_close(&self, name: &str, fields: &crate::gfx10::Fields) -> bool {
        use crate::gfx10::Fields;
        let Some(first) = self.waiting_formats.first() else {
            return false;
        };
        let touches = |op: &Operand| match *op {
            Operand::Vector { reg, dwords } => self.waiting_formats.iter().any(|a| match a.data {
                WaitingData::Load { reg: first } => {
                    let written = u32::from(first)..u32::from(first) + a.site.comps as u32;
                    let used = u32::from(reg)..u32::from(reg) + u32::from(dwords.max(1));
                    written.start < used.end && used.start < written.end
                }
                WaitingData::Store { .. } => false,
            }),
            _ => false,
        };
        match fields {
            Fields::Valu(v) => {
                name.starts_with("v_cmpx")
                    || name.starts_with("v_movrel")
                    || name.starts_with("v_swaprel")
                    || matches!(v.dst, Some(Operand::Scalar { code: 126 | 127, .. }))
                    || v.src.iter().chain(&v.dst).any(touches)
            }
            Fields::Buffer { data, addr, .. } => {
                let kind = match first.data {
                    WaitingData::Load { .. } => "buffer_load_format_",
                    WaitingData::Store { .. } => "buffer_store_format_",
                };
                !name.starts_with(kind) || name.contains("_d16") || touches(addr) || data.as_ref().is_some_and(touches)
            }
            _ => name != "s_waitcnt",
        }
    }

    pub(crate) fn close_waiting_formats(&mut self) {
        let waiting = std::mem::take(&mut self.waiting_formats);
        let Some(first) = waiting.first() else {
            return;
        };
        let state = (self.coherent, self.exec_all, self.unmasked_vgprs);
        self.coherent = first.coherent;
        let sites: Vec<FormatSite> = waiting.iter().map(|a| a.site).collect();
        let vals: Vec<[u32; 4]> =
            waiting.iter().filter_map(|a| if let WaitingData::Store { vals } = a.data { Some(vals) } else { None }).collect();
        if vals.is_empty() {
            let (loaded, _) = self.load_by_format(&sites, false);
            for (access, loaded) in waiting.iter().zip(loaded) {
                let WaitingData::Load { reg } = access.data else { continue };
                (self.exec_all, self.unmasked_vgprs) = (access.exec_all, access.unmasked);
                for (c, &value) in loaded.iter().enumerate().take(access.site.comps) {
                    self.write_vgpr(reg.saturating_add(c as u8), value);
                }
            }
        } else {
            self.store_by_format(&sites, &vals, None);
        }
        (self.coherent, self.exec_all, self.unmasked_vgprs) = state;
    }

    /// Whether an access under `cond` is on and past its index check, and the bytes in range from its offset on; `None` where
    /// the offset is not checked.
    fn bytes_to_end(&mut self, cond: u32, bounds: Bounds) -> (u32, Option<(u32, u32)>) {
        let (u32_ty, bool_ty) = (self.b.ty_u32(), self.b.ty_bool());
        let gated = match bounds.gate {
            Some(gate) => self.b.emit_res(OP_LOGICAL_AND, bool_ty, &[cond, gate]),
            None => cond,
        };
        if bounds.checks_offset.is_none() && !bounds.check_offset_const {
            return (gated, None);
        }
        // Without a check of the offset `limit` is all ones.
        let inside = self.b.emit_res(OP_U_LESS_THAN_EQUAL, bool_ty, &[bounds.byte_off, bounds.limit]);
        let mut left = self.b.emit_res(OP_I_SUB, u32_ty, &[bounds.limit, bounds.byte_off]);
        if let Some(checks) = bounds.checks_offset {
            let max = self.b.const_u32(u32::MAX);
            left = self.b.select(u32_ty, checks, left, max);
        }
        (gated, Some((self.b.emit_res(OP_LOGICAL_AND, bool_ty, &[gated, inside]), left)))
    }

    pub(super) fn format_room(&mut self, site: &FormatSite) -> Option<Room> {
        if site.bounds.vertex.is_some() {
            return None;
        }
        let (gated, offset) = self.bytes_to_end(site.active, site.bounds);
        Some(match offset {
            Some((on, left)) => Room { on, left: Some(left) },
            None => Room { on: gated, left: None },
        })
    }

    /// Whether an element of `bytes` bytes, never 0, is loaded or stored.
    pub(super) fn element_kept(&mut self, site: &FormatSite, room: Option<Room>, bytes: u32) -> u32 {
        let bool_ty = self.b.ty_bool();
        let (on, fits) = match room {
            Some(Room { on, left: None }) => return on,
            Some(Room { on, left: Some(left) }) => (on, self.b.emit_res(OP_U_LESS_THAN_EQUAL, bool_ty, &[bytes, left])),
            None => (site.active, self.within(site.bounds, bytes)),
        };
        self.b.emit_res(OP_LOGICAL_AND, bool_ty, &[on, fits])
    }

    /// The address of the element, title address 0 for one that is not kept: aligned, and zero on the host.
    pub(super) fn kept_address(&mut self, kept: u32, va: u32) -> u32 {
        let u64_ty = self.b.ty_u64();
        let nowhere = self.b.const_u64(0);
        self.b.select(u64_ty, kept, va, nowhere)
    }

    fn format_from(&mut self, format: u32, first: u32, count: u32) -> (u32, u32) {
        let (u32_ty, bool_ty) = (self.b.ty_u32(), self.b.ty_bool());
        let (first, count) = (self.b.const_u32(first), self.b.const_u32(count));
        let kind = self.b.emit_res(OP_I_SUB, u32_ty, &[format, first]);
        (kind, self.b.emit_res(OP_U_LESS_THAN, bool_ty, &[kind, count]))
    }

    fn word_format(&mut self, format: u32) -> WordFormat {
        let (u32_ty, bool_ty) = (self.b.ty_u32(), self.b.ty_bool());
        let zero = self.b.const_u32(0);
        let mut found = WordFormat { is: self.b.const_bool(false), words: zero, kind: zero };
        for (n, (first, words)) in WORD_FORMATS.into_iter().enumerate() {
            let (kind, hit) = self.format_from(format, first, 3);
            let words = self.b.const_u32(words);
            found = if n == 0 {
                WordFormat { is: hit, words, kind }
            } else {
                WordFormat {
                    is: self.b.emit_res(OP_LOGICAL_OR, bool_ty, &[found.is, hit]),
                    words: self.b.select(u32_ty, hit, words, found.words),
                    kind: self.b.select(u32_ty, hit, kind, found.kind),
                }
            };
        }
        found
    }

    fn narrow_format(&mut self, format: u32) -> Narrow {
        let (u32_ty, bool_ty) = (self.b.ty_u32(), self.b.ty_bool());
        let [zero, one, two, first_16] = [0, 1, 2, FIRST_16_BIT].map(|k| self.b.const_u32(k));
        let wide = self.b.emit_res(OP_U_GREATER_THAN_EQUAL, bool_ty, &[format, first_16]);
        let first = self.b.select(u32_ty, wide, first_16, one);
        let nfmt = self.b.emit_res(OP_I_SUB, u32_ty, &[format, first]);
        let low = self.b.emit_res(OP_BITWISE_AND, u32_ty, &[nfmt, one]);
        let odd = self.b.emit_res(OP_I_NOT_EQUAL, bool_ty, &[low, zero]);
        Narrow { wide, bytes: self.b.select(u32_ty, wide, two, one), nfmt, odd }
    }

    /// Integer 1 for UINT and SINT, float 1.0 for the others.
    fn format_one(&mut self, integer: u32) -> u32 {
        let u32_ty = self.b.ty_u32();
        let (int, float) = (self.b.const_u32(1), self.b.const_u32(1.0f32.to_bits()));
        self.b.select(u32_ty, integer, int, float)
    }

    fn selected(&mut self, w3: u32, c: usize, e: &Element) -> Selected {
        let (u32_ty, bool_ty) = (self.b.ty_u32(), self.b.ty_bool());
        let [zero, sel_1, sel_x, sel_w] = [0, 1, 4, 7].map(|k| self.b.const_u32(k));
        let sel = self.entry_field(w3, 3 * c as u32, 3);
        // Selectors under 4 wrap to more than any channel count.
        let at = self.b.emit_res(OP_I_SUB, u32_ty, &[sel, sel_x]);
        let from_element = self.b.emit_res(OP_U_LESS_THAN, bool_ty, &[at, e.channels]);
        let explicit = self.b.emit_res(OP_I_EQUAL, bool_ty, &[sel, sel_1]);
        let last = self.b.emit_res(OP_I_EQUAL, bool_ty, &[sel, sel_w]);
        let ones = self.b.emit_res(OP_LOGICAL_OR, bool_ty, &[explicit, last]);
        Selected {
            from_element,
            at,
            other: self.b.select(u32_ty, ones, e.one, zero),
            outside: self.b.select(u32_ty, explicit, e.one, zero),
        }
    }

    fn give(&mut self, out: u32, s: &Selected, kept: u32, value: u32) {
        let u32_ty = self.b.ty_u32();
        let value = self.b.select(u32_ty, s.from_element, value, s.other);
        let value = self.b.select(u32_ty, kept, value, s.outside);
        self.b.store(out, value);
    }

    fn kept_elements(&mut self, sites: &[FormatSite], rooms: &[Option<Room>], bytes: u32) -> Vec<Kept> {
        sites
            .iter()
            .zip(rooms)
            .map(|(site, &room)| {
                let kept = self.element_kept(site, room, bytes);
                Kept { kept, at: self.kept_address(kept, site.elem_va) }
            })
            .collect()
    }

    /// The registers of formatted loads with one format word, and with `number_format` the format's number format.
    pub(super) fn load_by_format(&mut self, sites: &[FormatSite], number_format: bool) -> (Vec<[u32; 4]>, Option<u32>) {
        if self.short_formats() {
            return self.load_once(sites, number_format);
        }
        let u32_ty = self.b.ty_u32();
        let zero = self.b.const_u32(0);
        let FormatSite { w3, comps, .. } = sites[0];
        let outs: Vec<Vec<u32>> = sites.iter().map(|_| (0..comps).map(|_| self.b.local_var(u32_ty)).collect()).collect();
        let nfmt = number_format.then(|| self.b.local_var(u32_ty));
        let rooms: Vec<Option<Room>> = sites.iter().map(|site| self.format_room(site)).collect();
        let format = self.buffer_format(w3, None);
        let (_, narrow) = self.format_from(format, 1, LAST_NARROW);
        let words = self.word_format(format);

        let outer = self.open_if_else(narrow);
        self.load_narrow(sites, &rooms, format, &outs, nfmt);
        self.open_else(outer);
        let inner = self.open_if_else(words.is);
        self.load_whole_words(sites, &rooms, words, &outs, nfmt);
        self.open_else(inner);
        self.load_any_format(sites, format, &outs, nfmt);
        self.close_if(inner[1]);
        self.close_if(outer[1]);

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
        (loaded, nfmt.map(|var| self.b.load(u32_ty, var)))
    }

    fn load_narrow(
        &mut self,
        sites: &[FormatSite],
        rooms: &[Option<Room>],
        format: u32,
        outs: &[Vec<u32>],
        nfmt: Option<u32>,
    ) {
        let (u32_ty, bool_ty) = (self.b.ty_u32(), self.b.ty_bool());
        let n = self.narrow_format(format);
        if let Some(var) = nfmt {
            self.b.store(var, n.nfmt);
        }
        let elements = self.kept_elements(sites, rooms, n.bytes);
        let values: Vec<u32> = sites.iter().map(|_| self.b.local_var(u32_ty)).collect();
        let sizes = self.open_if_else(n.wide);
        for wide in [true, false] {
            let loaded: Vec<u32> =
                elements.iter().map(|e| if wide { self.phys_load_u16(e.at) } else { self.phys_load_u8(e.at) }).collect();
            for (loaded, &var) in loaded.into_iter().zip(&values) {
                let word = self.b.emit_res(OP_U_CONVERT, u32_ty, &[loaded]);
                self.b.store(var, word);
            }
            if wide {
                self.open_else(sizes);
            }
        }
        self.close_if(sizes[1]);
        let words: Vec<u32> = values.iter().map(|&var| self.b.load(u32_ty, var)).collect();

        let (_, integer) = self.format_from(n.nfmt, 4, 2);
        let float = self.b.const_u32(NARROW_FLOAT);
        let float = self.b.emit_res(OP_I_EQUAL, bool_ty, &[format, float]);
        let floats = self.open_if_else(float);
        for (&word, &var) in words.iter().zip(&values) {
            let widened = self.widened_half(word);
            self.b.store(var, widened);
        }
        self.open_else(floats);
        let (zero, bits) = (self.b.const_u32(0), self.b.const_u32(8));
        let bits = self.b.emit_res(OP_I_MUL, u32_ty, &[n.bytes, bits]);
        let whole: Vec<u32> = words
            .iter()
            .map(|&word| {
                let signed = self.b.emit_res(OP_BITFIELD_S_EXTRACT, u32_ty, &[word, zero, bits]);
                self.b.select(u32_ty, n.odd, signed, word)
            })
            .collect();
        let integers = self.open_if_else(integer);
        for (&whole, &var) in whole.iter().zip(&values) {
            self.b.store(var, whole);
        }
        self.open_else(integers);
        let scale = self.narrow_scale(&n);
        for (&whole, &var) in whole.iter().zip(&values) {
            let scaled = self.narrow_number(whole, scale);
            self.b.store(var, scaled);
        }
        self.close_if(integers[1]);
        self.close_if(floats[1]);

        let e = Element { channels: self.b.const_u32(1), one: self.format_one(integer) };
        let selected: Vec<Selected> = (0..sites[0].comps).map(|c| self.selected(sites[0].w3, c, &e)).collect();
        for ((out, element), &value) in outs.iter().zip(&elements).zip(&values) {
            let value = self.b.load(u32_ty, value);
            for (&var, s) in out.iter().zip(&selected) {
                self.give(var, s, element.kept, value);
            }
        }
    }

    fn widened_half(&mut self, half: u32) -> u32 {
        let (u32_ty, f32_ty, vec2_ty) = (self.b.ty_u32(), self.b.ty_f32(), self.b.ty_vec2_f32());
        let pair = self.b.glsl(vec2_ty, GLSL_UNPACK_HALF_2X16, &[half]);
        let f = self.b.composite_extract(f32_ty, pair, 0);
        let widened = self.b.bitcast(u32_ty, f);
        self.keep_typed_half_nan(half, widened)
    }

    /// The largest value of a UNORM, SNORM, USCALED or SSCALED channel, its inverse and the least result.
    fn narrow_scale(&mut self, n: &Narrow) -> [u32; 3] {
        let (f32_ty, bool_ty) = (self.b.ty_f32(), self.b.ty_bool());
        let two = self.b.const_u32(2);
        let norm = self.b.emit_res(OP_U_LESS_THAN, bool_ty, &[n.nfmt, two]);
        let by_format = |ctx: &mut Self, of: &dyn Fn(f32) -> f32| {
            let [short, byte, signed_short, signed_byte, scaled] =
                [65535.0, 255.0, 32767.0, 127.0, 1.0].map(|max| ctx.b.const_f32(of(max)));
            let unsigned = ctx.b.select(f32_ty, n.wide, short, byte);
            let signed = ctx.b.select(f32_ty, n.wide, signed_short, signed_byte);
            let own = ctx.b.select(f32_ty, n.odd, signed, unsigned);
            ctx.b.select(f32_ty, norm, own, scaled)
        };
        let max = by_format(self, &|max| max);
        let inverse = by_format(self, &|max| 1.0 / max);
        // SNORM's most negative code is -1; no scaled 16-bit value is below the other floor.
        let (minus_one, below) = (self.b.const_f32(-1.0), self.b.const_f32(-65536.0));
        [max, inverse, self.b.select(f32_ty, norm, minus_one, below)]
    }

    /// Such a channel as a float; `whole` is sign extended where the format is signed.
    fn narrow_number(&mut self, whole: u32, [max, inverse, floor]: [u32; 3]) -> u32 {
        let (u32_ty, f32_ty) = (self.b.ty_u32(), self.b.ty_f32());
        let f = self.b.emit_res(OP_CONVERT_S_TO_F, f32_ty, &[whole]);
        let quotient = self.norm_divide(f, max, inverse);
        let clamped = self.b.glsl(f32_ty, GLSL_F_MAX, &[quotient, floor]);
        self.b.bitcast(u32_ty, clamped)
    }

    fn load_whole_words(
        &mut self,
        sites: &[FormatSite],
        rooms: &[Option<Room>],
        format: WordFormat,
        outs: &[Vec<u32>],
        nfmt: Option<u32>,
    ) {
        let (u32_ty, u64_ty, bool_ty) = (self.b.ty_u32(), self.b.ty_u64(), self.b.ty_bool());
        let [zero, two, three, four] = [0, 2, 3, 4].map(|k| self.b.const_u32(k));
        if let Some(var) = nfmt {
            let uint_on = self.b.emit_res(OP_I_ADD, u32_ty, &[format.kind, four]);
            self.b.store(var, uint_on);
        }
        let bytes = self.b.emit_res(OP_SHIFT_LEFT_LOGICAL, u32_ty, &[format.words, two]);
        let integer = self.b.emit_res(OP_U_LESS_THAN, bool_ty, &[format.kind, two]);
        let e = Element { channels: format.words, one: self.format_one(integer) };
        let selected: Vec<Selected> = (0..sites[0].comps).map(|c| self.selected(sites[0].w3, c, &e)).collect();
        if let [s] = &selected[..] {
            // Only the word the selector names is read.
            let word_at = self.b.select(u32_ty, s.from_element, s.at, zero);
            let word_at = self.b.emit_res(OP_SHIFT_LEFT_LOGICAL, u32_ty, &[word_at, two]);
            let word_at = self.b.emit_res(OP_U_CONVERT, u64_ty, &[word_at]);
            let loaded: Vec<(u32, u32)> = sites
                .iter()
                .zip(rooms)
                .map(|(site, &room)| {
                    let kept = self.element_kept(site, room, bytes);
                    let at = self.b.emit_res(OP_I_ADD, u64_ty, &[site.elem_va, word_at]);
                    let at = self.kept_address(kept, at);
                    (kept, self.phys_load_u32(at))
                })
                .collect();
            for (out, (kept, word)) in outs.iter().zip(loaded) {
                self.give(out[0], s, kept, word);
            }
            return;
        }
        let elements = self.kept_elements(sites, rooms, bytes);
        let vars: Vec<[u32; 4]> = sites.iter().map(|_| std::array::from_fn(|_| self.b.local_var(u32_ty))).collect();
        self.by_word_count(format.words, |ctx, n| {
            let loaded: Vec<Vec<u32>> = elements.iter().map(|e| ctx.load_words(e.at, n, false)).collect();
            for (vars, loaded) in vars.iter().zip(loaded) {
                for (k, &var) in vars.iter().enumerate() {
                    ctx.b.store(var, loaded.get(k).copied().unwrap_or(zero));
                }
            }
        });
        let uvec4_ty = self.b.ty_uvec4();
        let at: Vec<u32> = selected.iter().map(|s| self.b.glsl(u32_ty, GLSL_U_MIN, &[s.at, three])).collect();
        for ((out, element), vars) in outs.iter().zip(&elements).zip(&vars) {
            let words = vars.map(|var| self.b.load(u32_ty, var));
            let whole = self.b.composite_construct(uvec4_ty, &words);
            for ((&var, s), &at) in out.iter().zip(&selected).zip(&at) {
                let word = self.b.emit_res(OP_VECTOR_EXTRACT_DYNAMIC, u32_ty, &[whole, at]);
                self.give(var, s, element.kept, word);
            }
        }
    }

    /// `body` for 1, 2, 3 or 4 words, whichever `words` is.
    fn by_word_count(&mut self, words: u32, mut body: impl FnMut(&mut Self, usize)) {
        let bool_ty = self.b.ty_bool();
        let [two, three, four] = [2, 3, 4].map(|k| self.b.const_u32(k));
        let many = self.b.emit_res(OP_U_GREATER_THAN_EQUAL, bool_ty, &[words, three]);
        let halves = self.open_if_else(many);
        for (most, n) in [(four, 4), (two, 2)] {
            let whole = self.b.emit_res(OP_I_EQUAL, bool_ty, &[words, most]);
            let arms = self.open_if_else(whole);
            body(self, n);
            self.open_else(arms);
            body(self, n - 1);
            self.close_if(arms[1]);
            if n == 4 {
                self.open_else(halves);
            }
        }
        self.close_if(halves[1]);
    }

    fn load_any_format(&mut self, sites: &[FormatSite], format: u32, outs: &[Vec<u32>], nfmt: Option<u32>) {
        let bool_ty = self.b.ty_bool();
        let FormatSite { w3, comps, .. } = sites[0];
        if let Some(var) = nfmt {
            let entry = self.format_entry(format);
            let nfmt = self.entry_field(entry, 24, 3);
            self.b.store(var, nfmt);
        }
        let bytes = self.formatted_byte_count(w3, None);
        for (site, out) in sites.iter().zip(outs) {
            let whole = self.within(site.bounds, bytes);
            let kept = self.b.emit_res(OP_LOGICAL_AND, bool_ty, &[site.active, whole]);
            let arms = self.open_if_else(kept);
            let loaded = self.emit_formatted_load(site.elem_va, w3, None, comps);
            for (&var, value) in out.iter().zip(loaded) {
                self.b.store(var, value);
            }
            self.open_else(arms);
            let outside = self.formatted_outside(w3, None, comps);
            for (&var, value) in out.iter().zip(outside) {
                self.b.store(var, value);
            }
            self.close_if(arms[1]);
        }
    }

    /// Stores with one format word, in their order. `raw_halves`: the halves a `d16` store was given, which a 16-bit FLOAT
    /// channel keeps as they are.
    pub(super) fn store_by_format(&mut self, sites: &[FormatSite], vals: &[[u32; 4]], raw_halves: Option<[u32; 4]>) {
        if self.short_formats() {
            return self.store_once(sites, vals, raw_halves);
        }
        let bool_ty = self.b.ty_bool();
        let w3 = sites[0].w3;
        let rooms: Vec<Option<Room>> = sites.iter().map(|site| self.format_room(site)).collect();
        let format = self.buffer_format(w3, None);
        let (_, narrow) = self.format_from(format, 1, LAST_NARROW);
        let words = self.word_format(format);

        let outer = self.open_if_else(narrow);
        self.store_narrow(sites, &rooms, format, vals, raw_halves);
        self.open_else(outer);
        let inner = self.open_if_else(words.is);
        self.store_whole_words(sites, &rooms, words, vals);
        self.open_else(inner);
        let bytes = self.formatted_byte_count(w3, None);
        for (site, vals) in sites.iter().zip(vals) {
            let whole = self.within(site.bounds, bytes);
            let kept = self.b.emit_res(OP_LOGICAL_AND, bool_ty, &[site.active, whole]);
            let end = self.open_if(kept);
            self.emit_formatted_store(site.elem_va, w3, None, vals, site.comps, raw_halves);
            self.close_if(end);
        }
        self.close_if(inner[1]);
        self.close_if(outer[1]);
    }

    fn store_narrow(
        &mut self,
        sites: &[FormatSite],
        rooms: &[Option<Room>],
        format: u32,
        vals: &[[u32; 4]],
        raw_halves: Option<[u32; 4]>,
    ) {
        let (u32_ty, bool_ty) = (self.b.ty_u32(), self.b.ty_bool());
        let n = self.narrow_format(format);
        let kept: Vec<u32> = sites.iter().zip(rooms).map(|(site, &room)| self.element_kept(site, room, n.bytes)).collect();
        let float = self.b.const_u32(NARROW_FLOAT);
        let float = self.b.emit_res(OP_I_EQUAL, bool_ty, &[format, float]);
        let bits: Vec<u32> = sites.iter().map(|_| self.b.local_var(u32_ty)).collect();
        let floats = self.open_if_else(float);
        for (vals, &var) in vals.iter().zip(&bits) {
            let half = match raw_halves {
                Some(raw) => raw[0],
                None => self.narrowed_half(vals[0]),
            };
            self.b.store(var, half);
        }
        self.open_else(floats);
        let (_, integer) = self.format_from(n.nfmt, 4, 2);
        let integers = self.open_if_else(integer);
        for (vals, &var) in vals.iter().zip(&bits) {
            let whole = self.saturated(vals[0], &n);
            self.b.store(var, whole);
        }
        self.open_else(integers);
        for (vals, &var) in vals.iter().zip(&bits) {
            let scaled = self.normalized(vals[0], &n);
            self.b.store(var, scaled);
        }
        self.close_if(integers[1]);
        self.close_if(floats[1]);
        let bits: Vec<u32> = bits.iter().map(|&var| self.b.load(u32_ty, var)).collect();

        let (u8_ty, u16_ty) = (self.b.ty_u8(), self.b.ty_u16());
        let sizes = self.open_if_else(n.wide);
        for wide in [true, false] {
            for ((site, &kept), &bits) in sites.iter().zip(&kept).zip(&bits) {
                let end = self.open_if(kept);
                let value = self.b.emit_res(OP_U_CONVERT, if wide { u16_ty } else { u8_ty }, &[bits]);
                if wide {
                    self.phys_store_u16(site.elem_va, value);
                } else {
                    self.phys_store_u8(site.elem_va, value);
                }
                self.close_if(end);
            }
            if wide {
                self.open_else(sizes);
            }
        }
        self.close_if(sizes[1]);
    }

    /// An f32 as a half, toward zero; a NaN keeps its sign and its high payload bits, at least 1.
    fn narrowed_half(&mut self, given: u32) -> u32 {
        let (u32_ty, f32_ty, bool_ty) = (self.b.ty_u32(), self.b.ty_f32(), self.b.ty_bool());
        let f = self.b.bitcast(f32_ty, given);
        let cut = self.half_bits_toward_zero(f);
        let nan = self.b.emit_res(OP_IS_NAN, bool_ty, &[f]);
        let [one, c10, c13, c16, sign_bit, inf] = [1, 10, 13, 16, 0x8000, 0x7c00].map(|k| self.b.const_u32(k));
        let payload = self.b.emit_res(OP_BITFIELD_U_EXTRACT, u32_ty, &[given, c13, c10]);
        let payload = self.b.glsl(u32_ty, GLSL_U_MAX, &[payload, one]);
        let high = self.b.emit_res(OP_SHIFT_RIGHT_LOGICAL, u32_ty, &[given, c16]);
        let sign = self.b.emit_res(OP_BITWISE_AND, u32_ty, &[high, sign_bit]);
        let kept = self.b.emit_res(OP_BITWISE_OR, u32_ty, &[sign, inf]);
        let kept = self.b.emit_res(OP_BITWISE_OR, u32_ty, &[kept, payload]);
        self.b.select(u32_ty, nan, kept, cut)
    }

    /// UINT and SINT stores clamp to what the channel holds.
    fn saturated(&mut self, given: u32, n: &Narrow) -> u32 {
        let u32_ty = self.b.ty_u32();
        let [one, short, byte] = [1, 0xffff, 0xff].map(|k| self.b.const_u32(k));
        let most = self.b.select(u32_ty, n.wide, short, byte);
        let unsigned = self.b.glsl(u32_ty, GLSL_U_MIN, &[given, most]);
        let high = self.b.emit_res(OP_SHIFT_RIGHT_LOGICAL, u32_ty, &[most, one]);
        let low = self.b.emit_res(OP_NOT, u32_ty, &[high]);
        let signed = self.b.glsl(u32_ty, GLSL_S_CLAMP, &[given, low, high]);
        self.b.select(u32_ty, n.odd, signed, unsigned)
    }

    /// USCALED stores as UNORM and SSCALED as SNORM, as in the generic code.
    fn normalized(&mut self, given: u32, n: &Narrow) -> u32 {
        let f32_ty = self.b.ty_f32();
        let f = self.b.bitcast(f32_ty, given);
        let [short, byte, signed_short, signed_byte, zero, minus_one] =
            [65535.0, 255.0, 32767.0, 127.0, 0.0, -1.0].map(|k| self.b.const_f32(k));
        let unsigned = self.b.select(f32_ty, n.wide, short, byte);
        let signed = self.b.select(f32_ty, n.wide, signed_short, signed_byte);
        let scale = self.b.select(f32_ty, n.odd, signed, unsigned);
        let bound = self.b.select(f32_ty, n.odd, minus_one, zero);
        self.norm_store(f, bound, scale)
    }

    /// A 32-bit channel stores the register as it is, and 0 where the instruction gives none.
    fn store_whole_words(&mut self, sites: &[FormatSite], rooms: &[Option<Room>], format: WordFormat, vals: &[[u32; 4]]) {
        let u32_ty = self.b.ty_u32();
        let (zero, two) = (self.b.const_u32(0), self.b.const_u32(2));
        let bytes = self.b.emit_res(OP_SHIFT_LEFT_LOGICAL, u32_ty, &[format.words, two]);
        let kept: Vec<u32> = sites.iter().zip(rooms).map(|(site, &room)| self.element_kept(site, room, bytes)).collect();
        self.by_word_count(format.words, |ctx, n| {
            for ((site, vals), &kept) in sites.iter().zip(vals).zip(&kept) {
                let given: [u32; 4] = std::array::from_fn(|c| if c < site.comps { vals[c] } else { zero });
                let end = ctx.open_if(kept);
                ctx.store_words(site.elem_va, &given[..n]);
                ctx.close_if(end);
            }
        });
    }
}
