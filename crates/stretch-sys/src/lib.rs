//! Signalsmith Stretch: changes how fast sound plays without changing its
//! pitch, and shifts pitch without changing speed. Streams interleaved
//! samples.

use std::os::raw::{c_double, c_float, c_int};

#[repr(C)]
struct Raw {
    _private: [u8; 0],
}

extern "C" {
    fn chippy_stretch_new(channels: c_int, rate: c_float) -> *mut Raw;
    fn chippy_stretch_free(h: *mut Raw);
    fn chippy_stretch_reset(h: *mut Raw);
    fn chippy_stretch_set_transpose(h: *mut Raw, semitones: c_double, tonality_limit: c_double);
    fn chippy_stretch_set_formant_compensation(h: *mut Raw, on: c_int);
    fn chippy_stretch_input_latency(h: *const Raw) -> c_int;
    fn chippy_stretch_output_latency(h: *const Raw) -> c_int;
    fn chippy_stretch_seek(h: *mut Raw, input: *mut c_float, frames: c_int, rate: c_double);
    fn chippy_stretch_process(
        h: *mut Raw,
        input: *mut c_float,
        in_frames: c_int,
        output: *mut c_float,
        out_frames: c_int,
    );
}

pub struct Stretch {
    raw: *mut Raw,
    channels: usize,
    rate: f64,
}

// The instance is only ever used by one thread at a time (`&mut self`).
unsafe impl Send for Stretch {}

impl Stretch {
    /// `channels` interleaved channels at `rate` Hz.
    pub fn new(channels: usize, rate: u32) -> Stretch {
        assert!(channels > 0);
        let raw = unsafe { chippy_stretch_new(channels as c_int, rate.max(8_000) as c_float) };
        assert!(!raw.is_null());
        Stretch {
            raw,
            channels,
            rate: rate.max(8_000) as f64,
        }
    }

    /// Forgets everything it has been given.
    pub fn reset(&mut self) {
        unsafe { chippy_stretch_reset(self.raw) }
    }

    /// Shifts the pitch by `semitones` (0 as it is), heard from the next
    /// block on. With a `tonality_limit_hz`, what is above it is moved by
    /// as many hertz as the limit is rather than scaled, keeping more of
    /// the sound's brightness.
    pub fn set_transpose(&mut self, semitones: f64, tonality_limit_hz: Option<f64>) {
        let limit = tonality_limit_hz.map_or(0.0, |hz| (hz / self.rate).clamp(0.0, 0.5));
        unsafe { chippy_stretch_set_transpose(self.raw, semitones, limit) }
    }

    /// Keeps the formants (the resonances that give voices and
    /// instruments their character) where they were through a pitch
    /// shift, rather than moving them with it.
    pub fn set_formant_compensation(&mut self, on: bool) {
        unsafe { chippy_stretch_set_formant_compensation(self.raw, on as c_int) }
    }

    /// Frames of input it holds before they are heard (at speed 1).
    pub fn input_latency(&self) -> usize {
        unsafe { chippy_stretch_input_latency(self.raw) }.max(0) as usize
    }

    /// Frames of output it holds back.
    pub fn output_latency(&self) -> usize {
        unsafe { chippy_stretch_output_latency(self.raw) }.max(0) as usize
    }

    /// Primes it with the sound just before where playing starts (ideally
    /// `input_latency` frames), so the first output is already that sound
    /// rather than a fade in from silence.
    pub fn seek(&mut self, input: &mut [f32], speed: f64) {
        let frames = input.len() / self.channels;
        unsafe { chippy_stretch_seek(self.raw, input.as_mut_ptr(), frames as c_int, speed) }
    }

    /// Takes all of `input` and fills all of `output`: their lengths set
    /// the speed.
    pub fn process(&mut self, input: &mut [f32], output: &mut [f32]) {
        let (i, o) = (input.len() / self.channels, output.len() / self.channels);
        unsafe {
            chippy_stretch_process(
                self.raw,
                input.as_mut_ptr(),
                i as c_int,
                output.as_mut_ptr(),
                o as c_int,
            )
        }
    }
}

impl Drop for Stretch {
    fn drop(&mut self) {
        unsafe { chippy_stretch_free(self.raw) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The strongest frequency, found by trying each (slow and simple).
    fn pitch(mono: &[f32], rate: f32) -> f32 {
        let mut best = (0.0, 0.0);
        for hz in (200..=2000).step_by(5) {
            let w = std::f32::consts::TAU * hz as f32 / rate;
            let (mut re, mut im) = (0.0, 0.0);
            for (i, x) in mono.iter().enumerate() {
                re += x * (w * i as f32).cos();
                im += x * (w * i as f32).sin();
            }
            let p = re * re + im * im;
            if p > best.1 {
                best = (hz as f32, p);
            }
        }
        best.0
    }

    #[test]
    fn slows_down_keeping_pitch() {
        let rate = 48_000;
        let mut st = Stretch::new(2, rate);
        let tone: Vec<f32> = (0..rate as usize * 2)
            .flat_map(|i| {
                let x = (std::f32::consts::TAU * 440.0 * i as f32 / rate as f32).sin() * 0.5;
                [x, x]
            })
            .collect();
        let mut out = Vec::new();
        // Half speed: 256 frames out for every 128 in.
        for chunk in tone.chunks(256) {
            let mut input = chunk.to_vec();
            let mut o = vec![0f32; input.len() * 2];
            st.process(&mut input, &mut o);
            out.extend(o);
        }
        assert_eq!(out.len(), tone.len() * 2);
        let mono: Vec<f32> = out[rate as usize..]
            .iter()
            .step_by(2)
            .take(8_000)
            .copied()
            .collect();
        let hz = pitch(&mono, rate as f32);
        assert!((hz - 440.0).abs() <= 10.0, "{hz} Hz");
        assert!(mono.iter().any(|x| x.abs() > 0.2));
    }

    /// The strongest frequency of `hz` played through `st` for two
    /// seconds, after the first.
    fn shifted(st: &mut Stretch, hz: f32) -> f32 {
        let rate = 48_000;
        let tone: Vec<f32> = (0..rate as usize * 2)
            .flat_map(|i| {
                let x = (std::f32::consts::TAU * hz * i as f32 / rate as f32).sin() * 0.5;
                [x, x]
            })
            .collect();
        let mut out = Vec::new();
        for chunk in tone.chunks(256) {
            let mut input = chunk.to_vec();
            let mut o = vec![0f32; input.len()];
            st.process(&mut input, &mut o);
            out.extend(o);
        }
        assert_eq!(out.len(), tone.len());
        let mono: Vec<f32> = out[rate as usize..]
            .iter()
            .step_by(2)
            .take(8_000)
            .copied()
            .collect();
        assert!(mono.iter().any(|x| x.abs() > 0.1));
        pitch(&mono, rate as f32)
    }

    #[test]
    fn shifts_pitch_keeping_speed() {
        let mut st = Stretch::new(2, 48_000);
        st.set_transpose(12.0, None);
        let hz = shifted(&mut st, 440.0);
        assert!((hz - 880.0).abs() <= 15.0, "{hz} Hz");
    }

    #[test]
    fn keeps_the_pitch_shift_with_formants_kept() {
        let mut st = Stretch::new(2, 48_000);
        st.set_formant_compensation(true);
        st.set_transpose(12.0, None);
        let hz = shifted(&mut st, 440.0);
        assert!((hz - 880.0).abs() <= 15.0, "{hz} Hz");
    }

    #[test]
    fn moves_rather_than_scales_above_the_tonality_limit() {
        // Above the limit (300 Hz, about 212 at an octave up) a tone is
        // moved up by that much rather than doubled: 880 Hz to about 1092.
        let mut st = Stretch::new(2, 48_000);
        st.set_transpose(12.0, Some(300.0));
        let hz = shifted(&mut st, 880.0);
        assert!((hz - 1092.0).abs() <= 20.0, "{hz} Hz");
        // Below it, scaled as ever.
        let mut st = Stretch::new(2, 48_000);
        st.set_transpose(12.0, Some(8_000.0));
        let hz = shifted(&mut st, 440.0);
        assert!((hz - 880.0).abs() <= 15.0, "{hz} Hz");
    }
}
