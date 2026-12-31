//! A sound to try a network with, and what comes out of it on a processor:
//! what the graphics card makes of it has to be the same.

use super::{Model, RATE};

/// Places looked at in each stem.
const PLACES: usize = 40;

/// `frames` of a beat, a bass and a tune (interleaved stereo).
pub fn sound(frames: usize) -> Vec<f32> {
    use std::f64::consts::TAU;
    let mut noise = 1u32;
    (0..frames)
        .flat_map(|i| {
            let t = i as f64 / RATE as f64;
            noise ^= noise << 13;
            noise ^= noise >> 17;
            noise ^= noise << 5;
            let hiss = noise as f64 / u32::MAX as f64 * 2.0 - 1.0;
            let beat = t % 0.5;
            let drum = 0.3 * hiss * (-beat * 40.0).exp()
                + 0.4 * (TAU * 55.0 * beat).sin() * (-beat * 15.0).exp();
            let bass = 0.15 * (2.0 * (t * 82.4).fract() - 1.0);
            let note = 330.0 * [1.0, 1.25, 1.5, 2.0][(t * 2.0) as usize % 4];
            let tune = 0.15 * (TAU * note * t).sin() + 0.05 * (TAU * note * 2.0 * t).sin();
            [
                (drum + bass + tune) as f32,
                (drum + bass - 0.5 * tune) as f32,
            ]
        })
        .collect()
}

fn places(stems: &[Vec<f32>]) -> impl Iterator<Item = f32> + '_ {
    stems.iter().flat_map(|s| {
        // (An odd step, for both channels.)
        let step = (s.len() / PLACES) | 1;
        (0..PLACES).map(move |i| s[(step / 2 + i * step).min(s.len() - 1)])
    })
}

/// How far a model's stems of [`sound`] are from what they should be: the
/// power of the difference over that of what they should be.
pub fn off(model: Model, stems: &[Vec<f32>]) -> Option<f64> {
    let right = right(model);
    if right.len() != stems.len() * PLACES {
        return None;
    }
    let (mut wrong, mut all) = (0.0, 0.0);
    for (x, r) in places(stems).zip(right) {
        let r = *r as f64 / 1e4;
        wrong += (x as f64 - r).powi(2);
        all += r * r;
    }
    Some(wrong / all)
}

/// In ten-thousandths, stem by stem; made by the test below.
fn right(model: Model) -> &'static [i16] {
    match model {
        Model::Demucs6 => DEMUCS6,
        Model::Demucs4 => DEMUCS4,
        Model::Spleeter => SPLEETER,
    }
}

#[rustfmt::skip]
const DEMUCS6: &[i16] = &[
    686, 20, 17, 69, -8, -6, -72, 4, -320, 7, -1491, 79, 1, 499, -3, 2550, -33, -5, -418, -20,
    -2, -115, 0, -315, 58, -8, 306, -8, 1355, -70, -3, -411, -1, -2466, -4, 0, 150, 33, 2982, 142,
    -1241, -1276, -1041, -756, -587, -369, -185, 60, 232, 448, 619, 858, 1095, 1332, 1186, -1310, -1207, -958, -707, -543,
    -292, -112, 116, 285, 490, 693, 944, 1103, 1352, -1191, -1358, -1123, -863, -629, -479, -256, -51, 164, 333, 578,
    0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, -1, 0, 0, 1, 0, 0, 0, 1, 0, 0, 1, 0, -2, 0,
    1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, -1, 0, 0, 0, 0, 0,
    -1, 0, 0, 0, 0, 0, 0, 0, -1, 1, 1, 0, 0, 1, 0, 1, 0, 0, -3, 0,
    1, 1, 1, 1, 1, 1, 0, 1, 1, 1, 1, 1, 0, 1, -1, 1, 0, 1, 0, 0,
    2, 1, 1, 0, 0, 1, 0, 0, 0, -1, 1, 0, 0, 1, 1, 1, 1, 0, -1, 0,
    -946, -154, 824, -156, 294, -1450, -160, -957, 427, -735, 490, 335, -293, -1448, 3, 1744, 393, 1720, 476, -695,
    -526, -98, 769, 1310, 618, 1670, 705, 225, 436, -882, -341, 353, -301, -905, -646, -104, -897, -991, 381, -757,
];
#[rustfmt::skip]
const DEMUCS4: &[i16] = &[
    722, 29, -32, 50, -14, -43, -82, -8, -343, 10, -1417, 86, -6, 531, 12, 2600, -30, -4, -410, -43,
    -53, -135, 5, -341, 60, 6, 293, -11, 1365, -54, -5, -393, -13, -2404, -23, 5, 138, 31, 2736, 144,
    -1424, -1271, -1033, -686, -589, -324, -205, 52, 223, 466, 510, 946, 1005, 1214, 1153, -1226, -1204, -886, -682, -551,
    -217, -157, 116, 259, 467, 678, 851, 1182, 1253, -459, -1314, -1030, -956, -648, -495, -182, -70, 227, 287, 546,
    -847, -32, 924, -230, 299, -1514, -154, -982, 515, -760, 533, 229, -253, -1275, -162, 1530, 445, 1634, 395, -664,
    -444, 24, 746, 1413, 599, 1730, 772, 165, 478, -1674, -348, 307, -192, -735, -552, -199, -805, -1098, 388, -715,
    3, 2, 0, 2, 2, 3, 2, 2, 2, 1, -1, 2, 1, 2, 1, 1, 2, 3, 2, 1,
    1, 1, 2, 2, 1, 0, 1, 1, 3, 6, 0, 2, 1, 1, 2, 2, 1, 3, -2, 2,
];
#[rustfmt::skip]
const SPLEETER: &[i16] = &[
    6, 2, 5, 0, -2, 0, -1, -1, 0, 1, 0, 8, 1, 0, 0, 0, 0, 0, 0, 0,
    0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 2, 0, 0, 0,
    301, -2, 54, -2141, 6, -381, 0, -87, -716, -10, -627, -141, -148, 422, 53, 650, -10, 163, 1, 34,
    1288, 1, 355, 39, 79, -1215, 1, -329, -20, -86, -3067, -22, -726, -7, -137, -99, -25, 553, -3, 146,
    -1161, 242, 1134, -535, 239, 1300, -644, 294, 382, -604, 380, 902, -448, -180, -1250, -495, 522, -1242, -257, 925,
    -1214, -481, 1068, -1322, 174, 1021, -969, 425, 1222, -573, -51, 1008, -537, 417, 1148, -273, 466, -956, -303, 557,
    -1320, -913, -1202, 505, 1701, 30, -426, -577, 438, 702, -1331, 780, -983, 807, -1926, -712, 1337, 90, -1719, 697,
    -1347, 175, 357, -437, 357, 707, -1466, -402, -742, -74, -1142, -554, -710, 231, 153, -156, -1536, 333, 433, -316,
];

#[cfg(test)]
mod tests {
    use super::super::net;
    use super::*;

    /// With the models downloaded, on the processor: `CHIPPY_REAL_STEMS=1
    /// cargo test -p chippy-engine probe -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs the models"]
    fn what_is_right() {
        let mut fine = true;
        for m in Model::ALL {
            let stems = net::separate(m, &sound(net::segment(m))).unwrap();
            let now: Vec<i16> = places(&stems).map(|x| (x * 1e4).round() as i16).collect();
            let off = off(m, &stems);
            println!("{m:?}: {off:?}\n{now:?}");
            fine &= off.is_some_and(|off| off < 1e-3);
        }
        assert!(fine);
    }

    #[test]
    fn tells_wrong_from_right() {
        for m in Model::ALL {
            let stems = |f: &dyn Fn(f32) -> f32| -> Vec<Vec<f32>> {
                right(m)
                    .chunks(PLACES)
                    // (As long as there are places.)
                    .map(|s| s.iter().map(|x| f(*x as f32 / 1e4)).collect())
                    .collect()
            };
            assert!(off(m, &stems(&|x| x)).unwrap() < 1e-6);
            assert!(off(m, &stems(&|x| x * 1.02)).unwrap() < 0.01);
            assert!(off(m, &stems(&|x| -x)).unwrap() > 0.01);
            assert!(off(m, &stems(&|_| 0.0)).unwrap() > 0.01);
            assert!(off(m, &stems(&|_| f32::NAN)).unwrap().is_nan());
        }
    }
}
