//! The NES's drum sounds, ripped as samples: the noise channel's hits
//! (hi-hats, snares, made by the chip, not stored anywhere), rendered from
//! the volumes and periods the driver gives them; PCM the program itself
//! plays, writing the DAC's level ($4011) thousands of times a second
//! (Rare's drums in Battletoads); and DPCM samples together with the noise
//! that only ever plays over them (a snare's body and its rattle).

use std::sync::Arc;

use super::{instrument, SampleInfo, SamplePcm};

pub(crate) const CPU_HZ: f64 = 1_789_773.0;
/// The rate sounds that have none of their own are rendered at.
const RATE: u32 = 44_100;
/// Rendered this many times finer, then filtered down.
const OVER: usize = 4;

/// The noise channel's periods (NTSC), in CPU cycles a step.
const NOISE_PERIODS: [u16; 16] = [
    4, 8, 16, 32, 64, 96, 128, 160, 202, 254, 380, 508, 762, 1016, 2034, 4068,
];

/// The most a noise sound is followed, in ticks (about two seconds).
const MAX_TICKS: usize = 120;
/// The most noise sounds taken from a tune: the busiest.
const MAX_NOISES: usize = 16;
/// The most PCM sounds taken from a tune.
const MAX_PCMS: usize = 48;

/// A sound whose level moves in steps, as a DAC's does, turned into
/// samples: each step averaged into bins finer than the output, which are
/// then low-passed and thinned out.
#[derive(Default)]
struct Stepped {
    bins: Vec<f32>,
    /// CPU cycles so far.
    at: f64,
}

impl Stepped {
    /// The level is `level` for `cycles` more CPU cycles.
    fn hold(&mut self, cycles: f64, level: f32) {
        let per_bin = CPU_HZ / (RATE as usize * OVER) as f64;
        let end = self.at + cycles.max(0.0);
        while self.at < end {
            let bin = (self.at / per_bin + 1e-9) as usize;
            let upto = ((bin + 1) as f64 * per_bin).min(end);
            if self.bins.len() <= bin {
                self.bins.resize(bin + 1, 0.0);
            }
            self.bins[bin] += level * ((upto - self.at) / per_bin) as f32;
            if upto <= self.at {
                break;
            }
            self.at = upto;
        }
    }

    fn finish(self) -> Vec<f32> {
        const HALF: i64 = 64;
        let cutoff = 0.92 / OVER as f64;
        let mut taps: Vec<f64> = (-HALF..=HALF)
            .map(|k| {
                let t = std::f64::consts::PI * k as f64 / HALF as f64;
                let window = 0.42 + 0.5 * t.cos() + 0.08 * (2.0 * t).cos();
                let a = std::f64::consts::PI * cutoff * k as f64;
                window * if k == 0 { 1.0 } else { a.sin() / a }
            })
            .collect();
        let sum: f64 = taps.iter().sum();
        taps.iter_mut().for_each(|t| *t /= sum);
        (0..self.bins.len().div_ceil(OVER))
            .map(|i| {
                let mid = (i * OVER) as i64;
                taps.iter()
                    .zip(mid - HALF..)
                    .filter(|&(_, at)| at >= 0)
                    .filter_map(|(t, at)| self.bins.get(at as usize).map(|&x| t * x as f64))
                    .sum::<f64>() as f32
            })
            .collect()
    }
}

/// The DAC stays where a sound leaves it; a sample must end at rest, or it
/// clicks: a quick fade from its last level (5 ms, at `rate`).
pub(crate) fn settle(pcm: &mut Vec<f32>, rate: f64) {
    let n = (rate / 200.0) as usize;
    let last = pcm.last().copied().unwrap_or(0.0);
    pcm.extend((1..=n).map(|i| {
        let x = i as f32 / n as f32 * std::f32::consts::PI;
        last * 0.5 * (1.0 + x.cos())
    }));
}

// ------------------------------------------------------------- the noise

/// The noise channel over one tick: its volume, and its period register
/// (the period, and bit 7 for the short, metallic sequence).
pub(crate) type NoiseTick = (u8, u8);

/// A noise hit: when, how hard, and what the channel did.
pub(crate) struct NoiseHit {
    pub t: f64,
    pub velocity: u8,
    ticks: Vec<NoiseTick>,
}

impl NoiseHit {
    pub fn new(t: f64, velocity: u8, tick: NoiseTick) -> NoiseHit {
        NoiseHit {
            t,
            velocity,
            ticks: vec![tick],
        }
    }

    pub fn go_on(&mut self, tick: NoiseTick) {
        if self.ticks.len() < MAX_TICKS {
            self.ticks.push(tick);
        }
    }
}

/// One of the tune's noise sounds.
pub(crate) struct Noise {
    ticks: Vec<NoiseTick>,
    pub uses: usize,
    pub drum_key: u8,
}

/// The same sound at two volumes (not a longer or shorter one).
fn same_but_louder(a: &[NoiseTick], b: &[NoiseTick]) -> bool {
    let max = |x: &[NoiseTick]| x.iter().map(|t| t.0).max().unwrap_or(0).max(1) as f64;
    let (ma, mb) = (max(a), max(b));
    if a.len() != b.len() || a.iter().zip(b).any(|(x, y)| x.1 != y.1) {
        return false;
    }
    let (mut apart, mut all) = (0.0, 0.0);
    for (x, y) in a.iter().zip(b) {
        let (x, y) = (x.0 as f64 / ma, y.0 as f64 / mb);
        apart += (x - y).abs();
        all += x.max(y);
    }
    apart <= 0.1 * all
}

/// The drum a noise sound is: by the period most of it is at, and how long
/// it lasts.
fn noise_drum(ticks: &[NoiseTick], tick_ms: f64) -> u8 {
    let mut weight = [0u32; 16];
    for &(v, p) in ticks {
        weight[(p & 15) as usize] += v as u32;
    }
    let period = (0..16).rev().max_by_key(|&p| weight[p]).unwrap_or(0);
    let peak = ticks.iter().map(|t| t.0).max().unwrap_or(0) as f64;
    // Until it has died away to a fifth.
    let heard = ticks
        .iter()
        .rposition(|t| t.0 as f64 > 0.2 * peak)
        .map_or(0, |i| i + 1);
    let ms = heard as f64 * tick_ms;
    match period {
        0..=4 if ms > 700.0 => 49,
        0..=4 if ms > 150.0 => 46,
        0..=4 => 42,
        5..=9 => 38,
        _ => 36,
    }
}

/// The distinct sounds among `hits`, in the order they are first heard, and
/// which of them each hit is. A hit cut short by the next one is the whole
/// sound, and one played softer is the loud one.
pub(crate) fn noises(hits: &[NoiseHit], tick_ms: f64) -> (Vec<Noise>, Vec<usize>) {
    let mut found: Vec<(&[NoiseTick], usize)> = Vec::new();
    let mut index = std::collections::HashMap::new();
    let mut which: Vec<usize> = hits
        .iter()
        .map(|h| {
            let i = *index.entry(&h.ticks[..]).or_insert_with(|| {
                found.push((&h.ticks, 0));
                found.len() - 1
            });
            found[i].1 += 1;
            i
        })
        .collect();
    // Longest first, then the loudest: each sound either is one already
    // kept, or is kept itself.
    let peak = |i: usize| found[i].0.iter().map(|t| t.0).max();
    let mut order: Vec<usize> = (0..found.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse((found[i].0.len(), peak(i))));
    let mut kept: Vec<(usize, usize)> = Vec::new();
    let mut into = vec![0usize; found.len()];
    for i in order {
        let (ticks, uses) = found[i];
        let same = kept
            .iter_mut()
            .filter(|(k, _)| found[*k].0.starts_with(ticks) || same_but_louder(found[*k].0, ticks))
            .max_by_key(|(k, _)| found[*k].1);
        match same {
            Some((k, n)) => {
                *n += uses;
                into[i] = *k;
            }
            None => {
                kept.push((i, uses));
                into[i] = i;
            }
        }
    }
    kept.sort_by_key(|&(i, _)| i);
    let place: std::collections::HashMap<usize, usize> =
        kept.iter().enumerate().map(|(n, k)| (k.0, n)).collect();
    for w in &mut which {
        *w = place[&into[*w]];
    }
    let list = kept
        .iter()
        .map(|&(i, uses)| Noise {
            ticks: found[i].0.to_vec(),
            uses,
            drum_key: noise_drum(found[i].0, tick_ms),
        })
        .collect();
    (list, which)
}

/// The noises worth a sample each, in their order: of many, those heard
/// more than once, and of those the busiest.
pub(crate) fn busiest(list: &[Noise]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..list.len())
        .filter(|&i| list.len() <= 8 || list[i].uses > 1)
        .collect();
    order.sort_by_key(|&i| std::cmp::Reverse(list[i].uses));
    order.truncate(MAX_NOISES);
    order.sort_unstable();
    order
}

impl Noise {
    /// Its sound, with `unit` a step of its volume's height.
    fn render(&self, tick_ms: f64, unit: f32) -> Vec<f32> {
        let mut out = Stepped::default();
        // The shift register, as after some running.
        let mut bits: u16 = 0x4A35;
        let tick = tick_ms * CPU_HZ / 1000.0;
        // Cycles left before the register shifts.
        let mut left = 0.0f64;
        for &(volume, period) in &self.ticks {
            let mut time = tick;
            while time > 0.0 {
                if left <= 0.0 {
                    let tap = if period & 0x80 != 0 { 6 } else { 1 };
                    let feedback = (bits ^ (bits >> tap)) & 1;
                    bits = bits >> 1 | feedback << 14;
                    left = NOISE_PERIODS[(period & 15) as usize] as f64;
                }
                let run = left.min(time);
                // (Around zero: the chip's own bias would thump.)
                let side = if bits & 1 == 0 { 0.5 } else { -0.5 };
                out.hold(run, volume as f32 * unit * side);
                left -= run;
                time -= run;
            }
        }
        out.finish()
    }

    /// The noise alone, as loud as a sample can be when the channel is.
    pub fn sample(&self, tick_ms: f64) -> SampleInfo {
        drum(
            self.render(tick_ms, 1.6 / 15.0),
            RATE as f64,
            self.drum_key,
            self.uses,
        )
    }

    /// The noise over a DPCM sample (`levels` as decoded, at `rate`), each
    /// as loud as the other as the chip mixes them.
    pub fn over(
        &self,
        levels: &[f32],
        rate: f64,
        tick_ms: f64,
        drum_key: u8,
        uses: usize,
    ) -> SampleInfo {
        let mut out = Stepped::default();
        for &x in levels {
            out.hold(CPU_HZ / rate, x);
        }
        let mut pcm = out.finish();
        settle(&mut pcm, RATE as f64);
        // A step of the noise's volume against one of the DMC's level.
        let unit = (0.0741 / 15.0) / (0.42545 / 127.0) / 128.0;
        let noise = self.render(tick_ms, unit as f32);
        if pcm.len() < noise.len() {
            pcm.resize(noise.len(), 0.0);
        }
        for (x, n) in pcm.iter_mut().zip(noise) {
            *x += n;
        }
        // (Both at once can be louder than a file holds.)
        let peak = pcm.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        if peak > 0.98 {
            pcm.iter_mut().for_each(|x| *x *= 0.98 / peak);
        }
        let mut s = drum(pcm, RATE as f64, drum_key, uses);
        s.layered = true;
        s
    }
}

/// A drum's sample.
pub(crate) fn drum(pcm: Vec<f32>, rate: f64, key: u8, uses: usize) -> SampleInfo {
    SampleInfo {
        len: pcm.len(),
        drum_key: Some(key),
        uses,
        pcm: Some(Arc::new(SamplePcm {
            pcm,
            loop_start: None,
            rate,
        })),
        ..Default::default()
    }
}

/// The tone most of a sound is, if it is one below 400 Hz.
fn low_tone(pcm: &[f32], rate: f64) -> Option<f64> {
    let x = &pcm[..pcm.len().min((rate * 0.4) as usize)];
    let mean = x.iter().sum::<f32>() / x.len().max(1) as f32;
    // Thinned out, by averaging: enough for tones this low.
    let every = ((rate / 5000.0) as usize).max(1);
    let all = x.iter().map(|v| ((v - mean) as f64).powi(2)).sum::<f64>() / every as f64;
    let x: Vec<f64> = x
        .chunks_exact(every)
        .map(|c| (c.iter().sum::<f32>() / every as f32 - mean) as f64)
        .collect();
    let rate = rate / every as f64;
    let n = x.len() as f64;
    let all = all * n / 2.0;
    let bin = |hz: f64| (hz * n / rate).ceil() as usize;
    let mut low = 0.0;
    let mut top = (0.0, 0.0);
    for k in bin(25.0).max(1)..bin(400.0) {
        let w = std::f64::consts::TAU * k as f64 / n;
        let (re, im) = x.iter().enumerate().fold((0.0, 0.0), |(re, im), (i, v)| {
            let (s, c) = (w * i as f64).sin_cos();
            (re + v * c, im + v * s)
        });
        let power = re * re + im * im;
        low += power;
        if power > top.0 {
            top = (power, k as f64 * rate / n);
        }
    }
    (all > 0.0 && low > 0.8 * all).then_some(top.1)
}

/// The drum a sample is, given the keys taken already: a low thump is a
/// kick, a higher tone a snare's body, or a tom when there is a snare.
pub(crate) fn kind_of(pcm: &[f32], rate: f64, used: &[u8]) -> u8 {
    match low_tone(pcm, rate) {
        Some(hz) if hz < 130.0 => 36,
        Some(_) if used.contains(&38) => 45,
        Some(_) => 38,
        None => match instrument::drum_for(&instrument::measure(pcm, None, rate, None)) {
            39 => 38,
            k => k,
        },
    }
}

/// A key for a drum taken for `key`, not one in `used` if there is another
/// for the same kind of drum; added to `used`.
pub(crate) fn claim(used: &mut Vec<u8>, key: u8) -> u8 {
    const KINDS: [&[u8]; 5] = [
        &[36, 35],
        &[38, 40],
        &[42, 44],
        &[45, 43, 41, 47, 48, 50],
        &[49, 57, 55, 52],
    ];
    let kind = KINDS.iter().find(|k| k.contains(&key));
    let free = std::iter::once(key)
        .chain(kind.into_iter().flat_map(|k| k.iter().copied()))
        .find(|k| !used.contains(k))
        .unwrap_or(key);
    used.push(free);
    free
}

// ------------------------------------------------- PCM the program plays

/// Writes of the DAC's level further apart than this aren't one sound, ms.
const PCM_GAP_MS: f64 = 2.0;
/// Fewer writes than this aren't a sound: drivers set the level for a DPCM
/// sample, or to change how loud the triangle is.
const PCM_MIN: usize = 64;
/// The longest sound kept, in writes (a minute or so).
const PCM_MAX: usize = 1_000_000;

/// The writes of one sound: when (ms) and the level.
type Levels = Vec<(f64, u8)>;

/// A PCM sound the program plays.
struct PcmSound {
    writes: Levels,
    shape: Shape,
    /// When it was played, ms.
    times: Vec<f64>,
}

/// The PCM sounds a tune's program plays by itself.
#[derive(Default)]
pub(crate) struct Pcm {
    run: Levels,
    found: Vec<PcmSound>,
    /// When the tune was cut off, ms: what was playing isn't whole.
    pub cut: Option<f64>,
}

/// What a PCM sound is like, for telling it when it comes again. Rare's
/// drums are mixed with random numbers as they play, so no two hits are
/// the same, but each kind of drum is as long and as loud all along.
struct Shape {
    /// The level, and how far it swings, along the sound.
    along: Vec<(f64, f64)>,
    /// Neighbouring levels have nothing to do with each other: noise.
    noise: bool,
}

impl Shape {
    fn of(w: &Levels) -> Shape {
        const PARTS: usize = 32;
        let along = (0..PARTS)
            .map(|i| {
                let part = &w[i * w.len() / PARTS..(i + 1) * w.len() / PARTS];
                let n = part.len().max(1) as f64;
                let mean = part.iter().map(|x| x.1 as f64).sum::<f64>() / n;
                let swing = part.iter().map(|x| (x.1 as f64 - mean).abs()).sum::<f64>() / n;
                (mean, swing)
            })
            .collect();
        let mean = w.iter().map(|x| x.1 as f64).sum::<f64>() / w.len().max(1) as f64;
        let power: f64 = w.iter().map(|x| (x.1 as f64 - mean).powi(2)).sum();
        let beside: f64 = w
            .windows(2)
            .map(|p| (p[0].1 as f64 - mean) * (p[1].1 as f64 - mean))
            .sum();
        Shape {
            along,
            noise: beside < 0.6 * power,
        }
    }
}

impl PcmSound {
    fn is(&self, w: &Levels, shape: &Shape) -> bool {
        let (a, b) = (self.writes.len(), w.len());
        if a.abs_diff(b) * 100 > a {
            return false;
        }
        if a == b && self.writes.iter().zip(w).all(|(x, y)| x.1 == y.1) {
            return true;
        }
        let pairs = || self.shape.along.iter().zip(&shape.along);
        let apart: f64 = pairs().map(|(x, y)| (x.1 - y.1).abs()).sum();
        let all: f64 = pairs().map(|(x, y)| x.1.max(y.1)).sum();
        if self.shape.noise != shape.noise || apart > 0.25 * all.max(1.0) {
            return false;
        }
        // Not noise: the wave under the noise must be the same one.
        shape.noise || self.follows(w) > 0.85
    }

    /// How closely the two waves follow each other, smoothed (1: the same).
    fn follows(&self, w: &Levels) -> f64 {
        let smooth = |w: &Levels| -> Vec<f64> {
            let mean = w.iter().map(|x| x.1 as f64).sum::<f64>() / w.len() as f64;
            w.windows(8)
                .map(|p| p.iter().map(|x| x.1 as f64 - mean).sum())
                .collect()
        };
        let (a, b) = (smooth(&self.writes), smooth(w));
        let dot = |x: &[f64], y: &[f64]| x.iter().zip(y).map(|(p, q)| p * q).sum::<f64>();
        dot(&a, &b) / (dot(&a, &a) * dot(&b, &b)).sqrt().max(1e-9)
    }

    /// Its sound: the DAC's own curve (louder steps lower down), each level
    /// held until the next, as it is heard.
    fn render(&self) -> Vec<f32> {
        let curve = |level: f64| match level {
            l if l > 0.0 => 159.79 / (100.0 + 22_638.0 / l),
            _ => 0.0,
        };
        let mut sorted: Vec<u8> = self.writes.iter().map(|w| w.1).collect();
        sorted.sort_unstable();
        let rest = curve(sorted[sorted.len() / 2] as f64);
        let full = curve(127.0);
        let mut out = Stepped::default();
        let last = self.writes.last().map_or(0.0, |w| w.0);
        let step = (last - self.writes[0].0) / (self.writes.len() - 1).max(1) as f64;
        for (i, &(t, level)) in self.writes.iter().enumerate() {
            let next = self.writes.get(i + 1).map_or(t + step, |w| w.0);
            let x = (curve(level as f64) - rest) / full;
            out.hold((next - t) * CPU_HZ / 1000.0, x as f32);
        }
        let mut pcm = out.finish();
        settle(&mut pcm, RATE as f64);
        pcm
    }
}

impl Pcm {
    /// The DAC's level written at `ms`.
    pub fn write(&mut self, ms: f64, level: u8) {
        if ms < 0.0 {
            return;
        }
        if self
            .run
            .last()
            .is_some_and(|l| ms - l.0 > PCM_GAP_MS || ms < l.0)
            || self.run.len() >= PCM_MAX
        {
            self.close();
        }
        self.run.push((ms, level & 0x7F));
    }

    fn close(&mut self) {
        let w = std::mem::take(&mut self.run);
        if w.len() < PCM_MIN || w.iter().all(|x| x.1 == w[0].1) {
            return;
        }
        let shape = Shape::of(&w);
        let t = w[0].0;
        let room = self.found.len() < MAX_PCMS;
        match self.found.iter_mut().find(|s| s.is(&w, &shape)) {
            Some(s) => s.times.push(t),
            None if room => self.found.push(PcmSound {
                writes: w,
                shape,
                times: vec![t],
            }),
            None => {}
        }
    }

    /// The sounds, measured, and when each was played.
    pub fn finish(&mut self, used: &mut Vec<u8>) -> Vec<(SampleInfo, Vec<f64>)> {
        if let (Some(end), Some(last)) = (self.cut, self.run.last()) {
            if end - last.0 < PCM_GAP_MS {
                self.run.clear();
            }
        }
        self.close();
        let mut found: Vec<(usize, PcmSound)> = std::mem::take(&mut self.found)
            .into_iter()
            .enumerate()
            .collect();
        // The busiest has first pick of the keys.
        found.sort_by_key(|(_, s)| std::cmp::Reverse(s.times.len()));
        let mut out: Vec<(usize, SampleInfo, Vec<f64>)> = found
            .into_iter()
            .map(|(i, s)| {
                let pcm = s.render();
                let uses = s.times.len();
                let rate = RATE as f64;
                let long = pcm.len() > RATE as usize * 2 / 5;
                let p = long.then(|| instrument::pitch(&pcm, None, rate)).flatten();
                let info = match p {
                    // Long, and with a pitch: a note, or a voice.
                    Some(p) => {
                        let f = instrument::measure(&pcm, None, rate, Some(p.hz));
                        let mut info = drum(pcm, rate, 0, uses);
                        info.drum_key = None;
                        info.program = Some(instrument::program_for(&f, None));
                        info.hz = Some(p.hz);
                        info.clarity = p.clarity;
                        info
                    }
                    None => {
                        let kind = kind_of(&pcm, rate, used);
                        let key = claim(used, kind);
                        drum(pcm, rate, key, uses)
                    }
                };
                (i, info, s.times)
            })
            .collect();
        out.sort_by_key(|x| x.0);
        out.into_iter().map(|(_, s, t)| (s, t)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(ticks: &[NoiseTick]) -> NoiseHit {
        let mut h = NoiseHit::new(0.0, 100, ticks[0]);
        ticks[1..].iter().for_each(|&t| h.go_on(t));
        h
    }

    #[test]
    fn tells_noise_sounds_apart() {
        let hits = [
            hit(&[(10, 4), (6, 4), (2, 4)]),
            // Cut short by the next, then softer: the same sound.
            hit(&[(10, 4), (6, 4)]),
            hit(&[(5, 4), (3, 4), (1, 4)]),
            // A lower one, and one that lasts.
            hit(&[(10, 8), (6, 8), (2, 8)]),
            hit(&[(12, 4); 20]),
        ];
        let (list, which) = noises(&hits, 16.6);
        assert_eq!(which, [0, 0, 0, 1, 2]);
        let keys: Vec<u8> = list.iter().map(|n| n.drum_key).collect();
        assert_eq!(keys, [42, 38, 46]);
        assert_eq!(list[0].uses, 3);
    }

    #[test]
    fn renders_noise_as_long_and_as_loud_as_played() {
        let (list, _) = noises(&[hit(&[(15, 4), (15, 4), (3, 4), (3, 4)])], 16.0);
        let s = list[0].sample(16.0);
        let pcm = &s.pcm.as_ref().unwrap().pcm;
        assert!(pcm.len().abs_diff(44_100 * 64 / 1000) <= 2, "{}", pcm.len());
        let rms = |x: &[f32]| (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt();
        let (a, b) = (rms(&pcm[100..1300]), rms(&pcm[1500..2700]));
        assert!((a / b - 5.0).abs() < 0.8, "{a} {b}");
        assert!(a > 0.2, "{a}");
        assert!(pcm.iter().sum::<f32>().abs() / (pcm.len() as f32) < 0.03);
    }

    #[test]
    fn finds_the_programs_own_pcm() {
        let mut p = Pcm::default();
        let mut random = 1u32;
        let mut noise = |by: i32| {
            random = random.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (random >> 16) as i32 % (2 * by + 1) - by
        };
        // A falling thump under a little noise, then a burst of noise,
        // three times: never the same bytes twice.
        for beat in 0..3 {
            let t = beat as f64 * 500.0;
            for i in 0..2000 {
                let x = i as f64 / 2000.0;
                let wave = 50.0 * (1.0 - x) * (40.0 * x.sqrt()).sin();
                let level = 64 + wave as i32 + noise(6);
                p.write(t + i as f64 * 0.058, level.clamp(0, 127) as u8);
            }
            for i in 0..900 {
                let level = 64 + noise(1 + 40 * (900 - i) / 900);
                p.write(t + 250.0 + i as f64 * 0.08, level as u8);
            }
            // The level set once in a while is no sound.
            p.write(t + 400.0, 0);
        }
        let found = p.finish(&mut Vec::new());
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].0.drum_key, Some(36));
        assert_ne!(found[1].0.drum_key, Some(36));
        for (s, times) in &found {
            assert_eq!((s.uses, times.len()), (3, 3));
            // Ends at rest.
            assert!(s.pcm.as_ref().unwrap().pcm.last().unwrap().abs() < 1e-3);
        }
        assert_eq!(found[1].1, [250.0, 750.0, 1250.0]);
        let ms = found[0].0.len as f64 / 44.1;
        assert!((ms - 121.0).abs() < 2.0, "{ms}");
    }

    #[test]
    fn gives_each_drum_a_key_of_its_own() {
        let mut used = Vec::new();
        let keys = [36, 36, 36, 45, 45].map(|k| claim(&mut used, k));
        assert_eq!(keys, [36, 35, 36, 45, 43]);
    }
}
