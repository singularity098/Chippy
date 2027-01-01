//! The ten-band equalizer, applied at the output so a change is heard at
//! once: a peaking filter an octave wide for each band, and a limiter so
//! that what is raised does not clip.

use chippy_core::settings::EQ_BANDS;
use std::f32::consts::PI;

const BANDS: usize = EQ_BANDS.len();
/// An octave between the half-gain points.
const Q: f32 = std::f32::consts::SQRT_2;

#[derive(Clone, Copy, Default)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    /// The state of each channel.
    z: [[f32; 2]; 2],
}

impl Biquad {
    /// A peaking filter (Robert Bristow-Johnson's), keeping its state.
    fn tune(&mut self, hz: f32, db: f32, rate: f32) {
        let a = 10f32.powf(db / 40.0);
        let w = 2.0 * PI * hz / rate;
        let alpha = w.sin() / (2.0 * Q);
        let a0 = 1.0 + alpha / a;
        self.b0 = (1.0 + alpha * a) / a0;
        self.b1 = -2.0 * w.cos() / a0;
        self.b2 = (1.0 - alpha * a) / a0;
        self.a1 = self.b1;
        self.a2 = (1.0 - alpha / a) / a0;
    }

    #[inline]
    fn run(&mut self, c: usize, x: f32) -> f32 {
        let z = &mut self.z[c];
        let y = self.b0 * x + z[0];
        z[0] = self.b1 * x - self.a1 * y + z[1];
        z[1] = self.b2 * x - self.a2 * y;
        y
    }
}

pub struct Equalizer {
    rate: f32,
    /// The gains asked for, and those on the way there (dB).
    target: [f32; BANDS],
    gain: [f32; BANDS],
    filters: [Biquad; BANDS],
    /// What the limiter multiplies by, and how fast it lets go.
    limit: f32,
    release: f32,
}

impl Equalizer {
    pub fn new(rate: u32) -> Self {
        Equalizer {
            rate: rate as f32,
            target: [0.0; BANDS],
            gain: [0.0; BANDS],
            filters: [Biquad::default(); BANDS],
            limit: 1.0,
            release: 1.0 - (-1.0 / (0.2 * rate as f32)).exp(),
        }
    }

    /// Sets the gains (dB) and moves towards them as far as `frames` of
    /// sound take, so a change makes no click.
    pub fn aim(&mut self, gains: [f32; BANDS], frames: usize) {
        self.target = gains;
        let k = 1.0 - (-(frames as f32) / (0.03 * self.rate)).exp();
        for (i, &hz) in EQ_BANDS.iter().enumerate() {
            let (from, to) = (self.gain[i], self.target[i]);
            if from == to {
                continue;
            }
            let mut next = from + (to - from) * k;
            if (to - next).abs() < 0.05 {
                next = to;
            }
            self.gain[i] = next;
            // (A band above what the rate can carry stays out.)
            if next == 0.0 || hz as f32 >= self.rate * 0.45 {
                self.filters[i] = Biquad::default();
            } else {
                self.filters[i].tune(hz as f32, next, self.rate);
            }
        }
    }

    /// Whether it changes the sound at all.
    fn active(&self) -> bool {
        self.gain.iter().any(|&g| g != 0.0)
    }

    /// One stereo frame through it; flat, it passes untouched.
    #[inline]
    pub fn run(&mut self, mut l: f32, mut r: f32) -> (f32, f32) {
        if !self.active() {
            self.limit = 1.0;
            return (l, r);
        }
        for (f, &g) in self.filters.iter_mut().zip(&self.gain) {
            // (b0 is 0 in a band left out.)
            if g != 0.0 && f.b0 != 0.0 {
                l = f.run(0, l);
                r = f.run(1, r);
            }
        }
        let peak = l.abs().max(r.abs());
        let want = if peak > 1.0 { 1.0 / peak } else { 1.0 };
        if want < self.limit {
            self.limit = want;
        } else {
            self.limit += (want - self.limit) * self.release;
        }
        (l * self.limit, r * self.limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The loudest of a tone of `hz` after the equalizer, once settled.
    fn loudness(eq: &mut Equalizer, hz: f32, level: f32) -> f32 {
        (0..48_000)
            .map(|i| level * (2.0 * PI * hz * i as f32 / 48_000.0).sin())
            .map(|x| eq.run(x, x).0.abs())
            .skip(24_000)
            .fold(0.0, f32::max)
    }

    fn set(band: usize, db: f32) -> Equalizer {
        let mut eq = Equalizer::new(48_000);
        let mut gains = [0.0; BANDS];
        gains[band] = db;
        eq.aim(gains, 48_000);
        eq
    }

    #[test]
    fn flat_passes_untouched() {
        let mut eq = Equalizer::new(48_000);
        eq.aim([0.0; BANDS], 512);
        assert_eq!(eq.run(0.3, -1.5), (0.3, -1.5));
    }

    #[test]
    fn a_band_raises_and_lowers_its_own_frequencies() {
        // +6 dB doubles, -6 dB halves (near enough).
        let up = loudness(&mut set(5, 6.0), 1000.0, 0.1);
        assert!((up - 0.2).abs() < 0.01, "{up}");
        let down = loudness(&mut set(5, -6.0), 1000.0, 0.1);
        assert!((down - 0.05).abs() < 0.005, "{down}");
        let far = loudness(&mut set(5, 12.0), 31.0, 0.1);
        assert!((far - 0.1).abs() < 0.005, "{far}");
    }

    #[test]
    fn what_is_raised_does_not_clip() {
        assert!(loudness(&mut set(5, 12.0), 1000.0, 0.9) <= 1.001);
    }

    #[test]
    fn a_change_arrives_by_steps_and_ends_flat_again() {
        let mut eq = Equalizer::new(48_000);
        let mut gains = [0.0; BANDS];
        gains[0] = 12.0;
        eq.aim(gains, 480);
        assert!(eq.gain[0] > 0.0 && eq.gain[0] < 12.0);
        (0..100).for_each(|_| eq.aim(gains, 480));
        assert_eq!(eq.gain[0], 12.0);
        (0..100).for_each(|_| eq.aim([0.0; BANDS], 480));
        assert!(!eq.active());
    }
}
