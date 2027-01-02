//! Fine Hair, adapted from LarpSandwich Native (c7ed371, tools/pack/src/changes/{strands,hair}.rs).
//! Replace the post-upscaling Gaussian with the geometry-guided filter in external::steady.
use std::sync::atomic::{AtomicU32, Ordering};

// Launch-only. Zero leaves both the geometry and the blur untouched.
static WIDTH: AtomicU32 = AtomicU32::new(0);

pub fn set(width: Option<f32>) {
    WIDTH.store(width.unwrap_or_default().to_bits(), Ordering::Relaxed);
}

pub(crate) fn width() -> Option<f32> {
    let width = f32::from_bits(WIDTH.load(Ordering::Relaxed));
    (0.5..=1.0).contains(&width).then_some(width)
}

pub(super) fn apply(id: u32, code: &[u8]) -> Option<Vec<u8>> {
    let width = width()?;
    let geometry = match (id, code.len()) {
        (0x256e_a351, 1880) | (0xd1e7_53de, 1816) if width < 1.0 => true,
        (0x3fc0_2a17 | 0xd9d7_592b, 1368)
        | (0xc56a_5044, 1432)
        | (0x010a_ec7e | 0xb8f3_a170, 2392)
        | (0xabb1_662d | 0x5c7f_6d4b, 3672) => false,
        _ => return None,
    };
    let mut words = code
        .as_chunks::<4>()
        .0
        .iter()
        .map(|w| u32::from_le_bytes(*w))
        .collect();
    if geometry {
        strands(&mut words, width)?;
    } else {
        blur(&mut words)?;
    }
    tracing::debug!(
        program = format_args!("{id:08x}"),
        width,
        "improved hair definition"
    );
    Some(words.into_iter().flat_map(u32::to_le_bytes).collect())
}

// VS_HairStrandGeometry. v1 is the ribbon width, v15 the two-pixel minimum (at most a centimetre),
// and v20 the fraction left after dithering. All branches end before the ribbon is expanded.
fn strands(words: &mut Vec<u32>, width: f32) -> Option<()> {
    if words[0x58c / 4..0x598 / 4] != [0xd508_8014, 0x0002_2901, 0x2002_1f01] {
        return None;
    }
    let at = 0x598 / 4;
    // Keep the covered width constant. A dense strand can still be wider than one drawn pixel.
    let narrow = [
        0x1028_0314, // v20 = width * fraction
        0x101e_1eff,
        width.to_bits(), // v15 = minimum * width
        0x2002_290f,     // v1 = max(v15, v20)
        0x7e1e_5501,     // v15 = rcp(v1)
        0xd508_8014,
        0x0002_290f, // v20 = saturate(v15 * v20)
    ];
    if words.len() == 1880 / 4 {
        // This variant adds coverage for strands behind this one. Move that calculation ahead of
        // the expansion, using the free v6 in place of v10 (still part of the position here).
        if words[0x68c / 4] != 0x8080_800a {
            return None;
        }
        words[0x68c / 4] = 0x8080_8014; // export the new fraction from v20
        for (offset, pair) in [
            (0x65c, [0xd508_800a, 0x0002_290a]),
            (0x648, [0xd54b_000a, 0x03ca_170a]),
            (0x634, [0x1014_14ff, 0x4034_b4b5]),
            (0x614, [0x7e14_541a, 0x7e16_241b]),
        ] {
            let range = offset / 4..offset / 4 + 2;
            if words[range.clone()] != pair {
                return None;
            }
            words.drain(range);
        }
        let coverage = [
            0x7e0c_541a,
            0x7e16_241b, // v6 = rcp(s26), v11 = byte 1 of s27
            0x100c_0cff,
            0x4034_b4b5, // scale v6
            0xd54b_0006,
            0x03ca_1706, // v6 = v6 * v11 + 1
            0xd508_8014,
            0x0002_2906, // v20 = saturate(v6 * v20)
        ];
        words.splice(at..at, coverage.into_iter().chain(narrow));
    } else {
        words.splice(at..at, narrow);
    }
    Some(())
}

// Set the weight to zero before the early-out comparison in PS_SingleDrawBlurLow and its
// masked and upscaled variants. Earlier exits must still reach the execution mask restore.
fn blur(words: &mut Vec<u32>) -> Option<()> {
    let (compare, end, exits, w) = match words.len() * 4 {
        1368 => (0x324, 0x478, &[0x274][..], 13),
        1432 => (0x380, 0x4d4, &[0xa8, 0x2d0][..], 13),
        2392 => (0x3b8, 0x8a8, &[0xf4, 0x30c][..], 9),
        3672 => (0x3b8, 0xd74, &[0xf4, 0x30c][..], 9),
        _ => return None,
    };
    if words[compare / 4] != 0x7c36_00ff | w << 9 {
        return None;
    }
    for &offset in exits {
        if words[offset / 4] != 0xbf88_0000 | ((end - offset) / 4 - 1) as u32 {
            return None;
        }
        words[offset / 4] += 1;
    }
    words.insert(compare / 4, 0x7e00_0280 | w << 17);
    Some(())
}
