//! The pictures on a TV: where a program's goes, and how it is scaled there.

use std::ops::Range;

use pengvin_vk::screens::{self, Memory, Paint, Rect};
use pengvin_mod::tv::{TV_HEIGHT, TV_WIDTH, TvProgram};

pub(super) const WHOLE: Rect = Rect { x: 0, y: 0, width: TV_WIDTH, height: TV_HEIGHT };

/// The shape a program's pictures are shown in.
pub(super) fn shape(p: &TvProgram) -> (u32, u32) {
    if p.shape_width == 0 || p.shape_height == 0 { (p.width, p.height) } else { (p.shape_width, p.shape_height) }
}

/// The largest `shape` that fits `whole`, in the middle: left, top, width and height.
pub(super) fn fit((w, h): (u32, u32), whole: (f32, f32)) -> [f32; 4] {
    let scale = (whole.0 / w as f32).min(whole.1 / h as f32);
    let (width, height) = (w as f32 * scale, h as f32 * scale);
    [(whole.0 - width) / 2.0, (whole.1 - height) / 2.0, width, height]
}

/// A mod's artwork, its own copy.
pub(super) struct Image {
    pub size: (u32, u32),
    rgba: Box<[u8]>,
}

/// The source pixels each of `count` pixels covers, `step` source pixels wide, from `from` on: the
/// first, and how much of the pixel each is.
fn spans(from: f32, step: f32, count: usize, most: u32) -> Vec<(usize, Vec<f32>)> {
    let end = most as f32;
    let span = |i: usize| {
        let (a, b) = (from + i as f32 * step, from + (i + 1) as f32 * step);
        let (a, b) = (a.clamp(0.0, end - 0.001), b.clamp(0.001, end));
        let first = a as usize;
        let parts: Vec<f32> = (first..(b.ceil() as usize).max(first + 1))
            .map(|at| (b.min(at as f32 + 1.0) - a.max(at as f32)).max(0.0))
            .collect();
        let sum: f32 = parts.iter().sum();
        (first, parts.into_iter().map(|part| if sum > 0.0 { part / sum } else { 1.0 }).collect())
    };
    (0..count).map(span).collect()
}

impl Image {
    /// `rgba` holds `size`'s rows, packed.
    pub fn new(size: (u32, u32), rgba: &[u8]) -> Self {
        Self { size, rgba: rgba.into() }
    }

    /// The part `[left, top, width, height]` of it drawn at `to`, handed to `put` by pixel in the
    /// rows `within`: each is the mean of what it covers, so small pictures keep sharp pixels and
    /// large ones stay whole.
    fn part(&self, [x, y, w, h]: [f32; 4], to: [f32; 4], within: Range<usize>, mut put: impl FnMut(usize, usize, [u8; 4])) {
        let [left, top, width, height] = to.map(|v| v.round().max(0.0) as usize);
        if width == 0 || height == 0 {
            return;
        }
        let columns = spans(x, w / width as f32, width, self.size.0);
        let rows = spans(y, h / height as f32, height, self.size.1);
        let pixels = self.rgba.as_chunks::<4>().0;
        let mut line = vec![[0f32; 4]; self.size.0 as usize];
        for (row, (first, parts)) in rows.iter().enumerate() {
            if !within.contains(&(top + row)) {
                continue;
            }
            line.fill([0.0; 4]);
            for (source, part) in pixels.chunks_exact(line.len()).skip(*first).zip(parts) {
                for (sum, &[r, g, b, a]) in line.iter_mut().zip(source) {
                    let alpha = f32::from(a) * part;
                    sum[3] += alpha;
                    for (sum, c) in sum.iter_mut().zip([r, g, b]) {
                        *sum += f32::from(c) * alpha;
                    }
                }
            }
            for (column, (first, parts)) in columns.iter().enumerate() {
                let mut sum = [0f32; 4];
                for (from, part) in line[*first..].iter().zip(parts) {
                    sum.iter_mut().zip(from).for_each(|(sum, c)| *sum += c * part);
                }
                let [r, g, b, a] = sum;
                if a > 0.0 {
                    put(left + column, top + row, [r / a, g / a, b / a, a].map(|c| (c + 0.5) as u8));
                }
            }
        }
    }

    pub fn draw(&self, to: [f32; 4], put: impl FnMut(usize, usize, [u8; 4])) {
        self.part([0.0, 0.0, self.size.0 as f32, self.size.1 as f32], to, 0..usize::MAX, put);
    }

    /// Its middle, as much as fills `to` without changing its shape, where a pixel is `stretch`
    /// times as wide as it is tall; the rows `within`.
    pub fn cover(&self, to: [f32; 4], within: Range<usize>, stretch: f32, mut put: impl FnMut(usize, usize, [u8; 3])) {
        let (width, height) = (self.size.0 as f32, self.size.1 as f32);
        let (to_width, to_height) = (to[2], to[3] / stretch);
        let scale = (to_width / width).max(to_height / height);
        let (w, h) = (to_width / scale, to_height / scale);
        self.part([(width - w) / 2.0, (height - h) / 2.0, w, h], to, within, |x, y, [r, g, b, _]| put(x, y, [r, g, b]));
    }
}

/// Where a program's picture goes on a TV: as large as fits in its shape, in the middle.
pub(super) fn place(p: &TvProgram) -> Rect {
    let (w, h) = shape(p);
    let (w, h) = (u64::from(w), u64::from(h));
    let (tv_w, tv_h) = (u64::from(TV_WIDTH), u64::from(TV_HEIGHT));
    let (width, height) = if w * tv_h <= h * tv_w { (w * tv_h / h, tv_h) } else { (tv_w, h * tv_w / w) };
    let (width, height) = (width.max(1) as u32, height.max(1) as u32);
    Rect { x: (TV_WIDTH - width) / 2, y: (TV_HEIGHT - height) / 2, width, height }
}

/// Fills `out`, `to` pixels packed, with the `from` picture whose rows `row` gives, each pixel the
/// nearest one, opaque.
pub(super) fn scale<'a>(out: &mut [u8], to: (u32, u32), from: (u32, u32), row: impl Fn(u32) -> &'a [u8]) {
    let nearest = |at: u32, to: u32, from: u32| ((2 * u64::from(at) + 1) * u64::from(from) / (2 * u64::from(to))) as u32;
    if to == from {
        let line = to.0 as usize * 4;
        for (y, out) in (0..to.1).zip(out.chunks_exact_mut(line)) {
            for (to, &from) in out.as_chunks_mut::<4>().0.iter_mut().zip(row(y).as_chunks::<4>().0) {
                *to = (u32::from_le_bytes(from) | 0xff00_0000).to_le_bytes();
            }
        }
        return;
    }
    let columns: Vec<usize> = (0..to.0).map(|x| nearest(x, to.0, from.0) as usize).collect();
    let mut line = vec![255u8; to.0 as usize * 4];
    let mut have = None;
    for (y, out) in (0..to.1).zip(out.chunks_exact_mut(line.len())) {
        let wanted = nearest(y, to.1, from.1);
        if have != Some(wanted) {
            let pixels = row(wanted).as_chunks::<4>().0;
            for (to, &column) in line.as_chunks_mut::<4>().0.iter_mut().zip(&columns) {
                let [r, g, b, _] = pixels[column];
                *to = [r, g, b, 255];
            }
            have = Some(wanted);
        }
        // Whole rows: `out` may be memory that is slow to write piecemeal.
        out.copy_from_slice(&line);
    }
}

/// Black for a paint of `rect`.
pub(super) fn black(rect: Rect) -> Box<dyn Memory> {
    let mut black = screens::memory(Paint::bytes(rect, 0));
    for pixel in black.bytes_mut().as_chunks_mut::<4>().0 {
        *pixel = [0, 0, 0, 255];
    }
    black
}
