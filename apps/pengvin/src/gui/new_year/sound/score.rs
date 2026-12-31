//! What is heard when: the picture's own noises, and a quiet "Auld Lang Syne" under them.

use super::super::{COUNTDOWN, SHOTS, Style, bursts, chance};
use super::voice::Kind;

pub struct Cue {
    pub at: f32,
    pub kind: Kind,
    pub gain: f32,
    /// 0 on the left to 1 on the right.
    pub side: f32,
}

/// The show's score, in the order it is played.
pub fn score() -> Vec<Cue> {
    let mut cues = Vec::new();
    noises(&mut |at, kind, gain, side| cues.push(Cue { at, kind, gain: gain * 1.12, side }));
    music(&mut |at, kind, gain, side| cues.push(Cue { at, kind, gain: gain * 0.8, side }));
    cues.sort_by(|a, b| a.at.total_cmp(&b.at));
    cues
}

type Add<'a> = &'a mut dyn FnMut(f32, Kind, f32, f32);

/// The pitch of a key, 69 for the A above middle C.
fn pitch(key: i32) -> f32 {
    440.0 * 2f32.powf((key - 69) as f32 / 12.0)
}

fn bells(add: Add<'_>, at: f32, every: f32, keys: &[i32], gain: f32, side: f32) {
    for (i, &key) in keys.iter().enumerate() {
        add(at + every * i as f32, Kind::Bell(pitch(key)), gain, side + 0.05 * i as f32);
    }
}

fn noises(add: Add<'_>) {
    for second in 1..=COUNTDOWN as i32 {
        let last = second <= 3;
        add(-second as f32, Kind::Tick, if last { 0.34 } else { 0.22 }, 0.38);
        if last {
            add(-second as f32, Kind::Bell(pitch(67)), 0.07, 0.38);
        }
    }
    for (i, shot) in SHOTS.iter().enumerate() {
        let climb = shot.opens - shot.at;
        if i == 0 {
            add(shot.at, Kind::Cannon, 0.4, 0.52);
            add(shot.at + 0.05, Kind::Whistle(climb - 0.05), 0.07, shot.to[0]);
            add(shot.opens, Kind::Boom(1.7), 0.42, shot.to[0]);
        } else {
            add(shot.at, Kind::Cannon, 0.25, 0.52);
            add(shot.at, Kind::Rush(2.4, 260.0, 3200.0), 0.19, 0.52);
            // Each comes up from below before it opens.
            add(shot.opens - 1.3, Kind::Rush(1.4, 300.0, 2600.0), 0.2, shot.to[0]);
            add(shot.opens, Kind::Boom(1.2), 0.27, shot.to[0]);
            add(shot.opens + 0.15, Kind::Crackle(1.6), 0.09, shot.to[0]);
        }
    }
    // The year in sparks, as the cannon's shell opens and as the phoenix becomes it.
    for (at, keys) in [(0.05, [72, 76, 79, 84]), (30.75, [67, 74, 79, 83])] {
        add(at, Kind::Crackle(5.0), 0.2, 0.27);
        bells(add, at, 0.07, &keys, 0.08, 0.2);
    }
    // The three constellations, and the thanks under each.
    for (i, keys) in [[72, 79, 84], [76, 84, 88], [74, 79, 86]].iter().enumerate() {
        bells(add, SHOTS[i + 1].opens + 0.08, 0.11, keys, 0.07, SHOTS[i + 1].to[0] - 0.05);
    }
    for (i, keys) in [[77, 81, 84], [72, 81, 89], [76, 79, 88]].iter().enumerate() {
        bells(add, SHOTS[i + 1].opens + 0.9, 0.13, keys, 0.04, SHOTS[i + 1].to[0] - 0.05);
    }
    // The phoenix: its birth, the beat of its wings and the dive back to the bay.
    add(18.9, Kind::Rush(1.7, 180.0, 1900.0), 0.36, 0.5);
    add(20.75, Kind::Boom(1.7), 0.3, 0.5);
    bells(add, 20.9, 0.16, &[65, 69, 72, 77, 81, 84], 0.06, 0.35);
    for i in 0..7 {
        add(21.7 + 0.72 * i as f32, Kind::Rush(0.66, 520.0, 210.0), 0.26, 0.5);
    }
    add(26.2, Kind::Rush(2.8, 2300.0, 260.0), 0.42, 0.65);
    for (n, burst) in bursts() {
        let size = burst.radius / 0.13;
        // The far ones are heard a moment after they are seen.
        let far = chance(n + 71);
        add(burst.at + 0.02 + 0.06 * far, Kind::Boom(0.8 * size), 0.2 * size * (1.0 - 0.45 * far), burst.to[0]);
        if burst.style == Style::Willow || burst.style == Style::Double {
            add(burst.at + 0.3, Kind::Crackle(1.8), 0.17 * (1.0 - 0.4 * far), burst.to[0]);
        }
        if n % 4 == 0 {
            add(burst.at - 0.75, Kind::Whistle(0.75), 0.035, burst.to[0]);
        }
    }
}

/// How the music plays a stretch of the show.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    /// The countdown, a little fuller with every chord.
    Waiting,
    Singing,
    /// Slow and high, above the Earth.
    Floating,
}

/// A beat is half a second, so that midnight falls on the first beat of the song and each second of the countdown on one.
const BEAT: f32 = 0.5;

fn music(add: Add<'_>) {
    use Way::{Floating, Singing, Waiting};
    // From, for how long, the bass, the chord above it and how it is played.
    const CHORDS: [(f32, f32, i32, [i32; 4], Way); 23] = [
        (-10.0, 2.0, 45, [57, 60, 64, 69], Waiting),
        (-8.0, 2.0, 41, [57, 60, 65, 69], Waiting),
        (-6.0, 2.0, 48, [55, 60, 64, 67], Waiting),
        (-4.0, 2.0, 43, [55, 60, 62, 67], Waiting),
        (-2.0, 2.0, 43, [55, 59, 62, 67], Waiting),
        (0.0, 2.0, 48, [55, 60, 64, 67], Singing),
        (2.0, 2.0, 43, [55, 59, 62, 67], Singing),
        (4.0, 2.0, 45, [57, 60, 64, 69], Singing),
        (6.0, 2.0, 41, [57, 60, 65, 69], Singing),
        (8.0, 2.0, 48, [55, 60, 64, 67], Floating),
        (10.0, 2.0, 45, [57, 60, 64, 69], Floating),
        (12.0, 2.0, 41, [57, 60, 64, 69], Floating),
        (14.0, 2.0, 40, [55, 60, 64, 67], Floating),
        (16.0, 2.0, 38, [57, 60, 65, 69], Floating),
        (18.0, 2.0, 43, [55, 60, 62, 67], Floating),
        (20.0, 2.0, 41, [57, 60, 65, 69], Floating),
        (22.0, 2.0, 45, [57, 60, 64, 69], Floating),
        (24.0, 2.0, 38, [57, 60, 65, 69], Floating),
        (26.0, 2.0, 43, [55, 59, 62, 67], Waiting),
        (28.0, 2.0, 48, [55, 60, 64, 67], Singing),
        (30.0, 2.0, 43, [55, 59, 62, 67], Singing),
        (32.0, 1.0, 41, [57, 60, 65, 69], Singing),
        (33.0, 1.0, 43, [55, 59, 62, 67], Singing),
    ];
    for (at, long, bass, chord, way) in CHORDS {
        // Closer to midnight, and closer to the bay again, it grows.
        let near = if at < 0.0 { 1.0 + at / COUNTDOWN } else { 0.7 };
        let (strings, bright) = match way {
            Waiting => (0.016 + 0.016 * near, 260.0 + 900.0 * near),
            Singing => (0.03, 1150.0),
            Floating => (0.034, 800.0),
        };
        for (i, key) in chord.into_iter().enumerate() {
            add(at, Kind::Strings(pitch(key), long + 1.1, bright), strings, 0.3 + 0.13 * i as f32);
        }
        add(at, Kind::Bass(pitch(bass), long + 0.3), if way == Waiting { 0.05 + 0.06 * near } else { 0.11 }, 0.5);
        let steps = (long / BEAT) as usize;
        match way {
            Waiting => {
                for i in 0..steps {
                    add(at + BEAT * i as f32, Kind::Key(pitch(chord[i % 4] + 12)), 0.04 + 0.05 * near, 0.4 + 0.06 * i as f32);
                }
            }
            Singing => {
                for i in 0..steps * 2 {
                    let key = chord[[0, 2, 1, 3][i % 4]];
                    add(at + BEAT * 0.5 * i as f32 + 0.004 * chance(i + at as usize), Kind::Key(pitch(key)), if i % 4 == 0 { 0.06 } else { 0.042 }, 0.62 + 0.05 * (i % 4) as f32);
                }
            }
            Floating => {
                for (i, key) in [chord[1] + 12, chord[3] + 12, chord[2] + 24].into_iter().enumerate() {
                    add(at + BEAT * i as f32, Kind::Key(pitch(key)), 0.05, 0.35 + 0.15 * i as f32);
                }
            }
        }
    }
    // The last chord rings until the show is gone.
    for (i, key) in [48, 55, 60, 64, 67, 72].into_iter().enumerate() {
        add(34.0 + 0.045 * i as f32, Kind::Key(pitch(key)), 0.08, 0.3 + 0.08 * i as f32);
        add(34.0, Kind::Strings(pitch(key), 4.0, 900.0), 0.024, 0.3 + 0.08 * i as f32);
    }
    add(34.0, Kind::Bass(pitch(36), 3.8), 0.12, 0.5);
    // The song: a key and for how many beats. Its first half begins on the beat before midnight, and the second brings the camera home.
    const SONG: [(i32, f32); 28] = [
        (67, 1.0),
        (72, 1.5), (72, 0.5), (72, 1.0), (76, 1.0),
        (74, 1.5), (72, 0.5), (74, 1.0), (76, 1.0),
        (72, 1.5), (72, 0.5), (76, 1.0), (79, 1.0),
        (81, 3.0), (81, 1.0),
        (79, 1.5), (76, 0.5), (76, 1.0), (72, 1.0),
        (74, 1.5), (72, 0.5), (74, 1.0), (76, 1.0),
        (72, 1.5), (69, 0.5), (69, 1.0), (67, 1.0),
        (72, 3.0),
    ];
    const SECOND_HALF: usize = 14;
    for (from, notes) in [(-BEAT, &SONG[..SECOND_HALF]), (28.0 - BEAT, &SONG[SECOND_HALF..])] {
        let mut at = from;
        for &(key, beats) in notes {
            add(at, Kind::Key(pitch(key)), 0.13, 0.46);
            add(at, Kind::Bell(pitch(key + 12)), 0.016, 0.56);
            at += beats * BEAT;
        }
    }
}
