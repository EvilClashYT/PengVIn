//! A softer film of water on skin.
//!
//! The title turns the wetness of a pixel into a film of water over it. For skin that film is complete from 70 % wetness
//! on, as smooth as a puddle: sweat ends in hard, shiny islands with dark patches between them. Here the film keeps
//! growing up to 80 % wetness and stays thinner, so its outline shows without a hard edge.
//!
//! Every program of the title's wetness pass has the curve twice, once for skin and once for another material. Only
//! skin's changes. The two differ in where the first factor is loaded, ahead of the scaled wetness for skin.

pengvin_core::switch!(
    SOFT = "dev.gpu.soft_wet_skin",
    Always,
    Launch,
    "Draws sweat and water on skin with softer edges."
);

/// How far the film goes from the title's (0) to one without any outline left (1).
const SOFTNESS: f32 = 0.4;

/// The title's factors with the ones of the softest film: wetness is scaled and held at 1, then cubed, squared and taken
/// as it is.
const SCALE: (u32, f32) = (0x3fb6_db6a, 1.0); // 1 / 0.7
const CUBIC: (u32, f32) = (0x3eb8_51ec, 0.62); // 0.36
const SQUARE: (u32, f32) = (0xbf66_6666, -1.86); // -0.9
const LINEAR: (u32, f32) = (0x3fc0_0000, 1.86); // 1.5

pub(super) fn shader_key() -> [u8; 1] {
    [u8::from(SOFT.on())]
}

pub(super) fn apply(code: &mut [u8]) {
    if SOFT.on() {
        soften(code);
    }
}

fn soften(code: &mut [u8]) {
    let words = code.as_chunks_mut::<4>().0;
    let Some((cubic, scale)) = skin_curve(words) else {
        return;
    };
    for (at, factor) in [
        (scale, SCALE),
        (cubic, CUBIC),
        (scale + 2, SQUARE),
        (scale + 4, LINEAR),
    ] {
        words[at] = softer(factor).to_le_bytes();
    }
}

fn softer((title, softest): (u32, f32)) -> f32 {
    let title = f32::from_bits(title);
    title + (softest - title) * SOFTNESS
}

/// Where the skin's curve has its first factor and its scale, the other two follow the scale.
fn skin_curve(words: &[[u8; 4]]) -> Option<(usize, usize)> {
    let is = |at: usize, value: u32| words.get(at) == Some(&value.to_le_bytes());
    (4..words.len())
        .filter(|&at| is(at, SCALE.0) && is(at + 2, SQUARE.0) && is(at + 4, LINEAR.0))
        .find_map(|at| {
            [at - 3, at - 4]
                .into_iter()
                .find(|&k| is(k, CUBIC.0))
                .map(|k| (k, at))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn film(wetness: f32, [scale, cubic, square, linear]: [f32; 4]) -> f32 {
        let x = (wetness * scale).clamp(0.0, 1.0);
        x * (linear + x * (square + x * cubic))
    }

    #[test]
    fn only_the_curve_of_skin_gets_softer() {
        // The other material loads its first factor after the scaled wetness.
        let other = [SCALE.0, 7, SQUARE.0, 7, LINEAR.0, 7, CUBIC.0, 7];
        let skin = [CUBIC.0, 7, 7, SCALE.0, 7, SQUARE.0, 7, LINEAR.0];
        let mut code: Vec<u8> = other
            .iter()
            .chain(&skin)
            .flat_map(|w| w.to_le_bytes())
            .collect();
        let before = code.clone();
        soften(&mut code);
        assert_eq!(code[..32], before[..32]);
        let word = |at: usize| f32::from_le_bytes(code[32 + at * 4..][..4].try_into().unwrap());
        assert_eq!(
            [word(3), word(0), word(5), word(7)],
            [SCALE, CUBIC, SQUARE, LINEAR].map(softer)
        );
        assert_eq!(code[36..44], before[36..44]);
    }

    #[test]
    fn the_film_grows_evenly_and_stays_thinner_than_the_title_s() {
        let title = [SCALE, CUBIC, SQUARE, LINEAR].map(|(own, _)| f32::from_bits(own));
        let soft = [SCALE, CUBIC, SQUARE, LINEAR].map(softer);
        let mut last = 0.0;
        for step in 1..=100 {
            let wetness = step as f32 / 100.0;
            let now = film(wetness, soft);
            assert!(now >= last && now < film(wetness, title), "at {wetness}");
            last = now;
        }
        assert!((0.8..0.85).contains(&last), "{last}");
    }
}
