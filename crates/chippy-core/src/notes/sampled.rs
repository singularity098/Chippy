//! Notes from sound chips that play samples (the PlayStation's SPUs, the
//! Nintendo DS): a voice is keyed on with a sample and a playback rate,
//! which is a ratio, not a pitch. As for the SNES ([`super::spc`]), each
//! sample's own pitch is measured once, and gives the notes' pitches;
//! samples without a clear pitch play as drums.

use std::collections::HashMap;
use std::sync::Arc;

use super::{hz_to_key, instrument, Drums, Part, SampleInfo, Voice};

/// A sample, decoded: `rate` is the rate it plays at when the voice's
/// rate ratio is 1.
pub(crate) use super::SamplePcm as Pcm;

struct Sample {
    info: SampleInfo,
    features: instrument::Features,
    keys: Vec<u8>,
    /// The rates it was played at, Hz.
    rates: Vec<f64>,
}

/// The voices of a sample-playing chip, turned into notes.
pub(crate) struct Sampler {
    by_id: HashMap<u64, usize>,
    list: Vec<Sample>,
    voices: Vec<Voice>,
    /// The root key of the sample each voice plays, while it sounds.
    playing: Vec<Option<f64>>,
    /// Each voice's key-ons: (ms, sample).
    uses: Vec<Vec<(f64, usize)>>,
    /// Unpitched hits: (ms, sample, or None for the chip's noise, velocity).
    hits: Vec<(f64, Option<usize>, u8)>,
}

impl Sampler {
    pub fn new(voices: usize) -> Sampler {
        Sampler {
            by_id: HashMap::new(),
            list: Vec::new(),
            voices: (0..voices).map(|_| Voice::default()).collect(),
            playing: vec![None; voices],
            uses: vec![Vec::new(); voices],
            hits: Vec::new(),
        }
    }

    /// The sample known as `id` (by its address and contents, say),
    /// decoded and measured by `decode` the first time.
    pub fn sample(&mut self, id: u64, decode: impl FnOnce() -> Pcm) -> usize {
        if let Some(&i) = self.by_id.get(&id) {
            return i;
        }
        let s = decode();
        let p = instrument::pitch(&s.pcm, s.loop_start, s.rate);
        let hz = p.as_ref().map(|p| p.hz);
        let features = instrument::measure(&s.pcm, s.loop_start, s.rate, hz);
        self.list.push(Sample {
            info: SampleInfo {
                srcn: self.list.len().min(255) as u8,
                start: id as u16,
                len: s.pcm.len(),
                looped: s.loop_start.is_some(),
                hz,
                clarity: p.as_ref().map_or(0.0, |p| p.clarity),
                pcm: Some(Arc::new(s)),
                ..Default::default()
            },
            features,
            keys: Vec::new(),
            rates: Vec::new(),
        });
        let i = self.list.len() - 1;
        self.by_id.insert(id, i);
        i
    }

    /// Voice `v` starts `sample` at `ratio` times its rate.
    pub fn key_on(&mut self, t: f64, v: usize, sample: usize, ratio: f64, velocity: u8) {
        let s = &mut self.list[sample];
        s.info.uses += 1;
        if let Some(pcm) = &s.info.pcm {
            if ratio > 0.0 {
                s.rates.push(pcm.rate * ratio);
            }
        }
        match s.info.hz {
            Some(hz) if ratio > 0.0 => {
                let base = hz_to_key(hz);
                let key = base + 12.0 * ratio.log2();
                s.keys.push(key.round().clamp(0.0, 127.0) as u8);
                self.voices[v].attack(t, key, velocity);
                self.playing[v] = Some(base);
                self.uses[v].push((t, sample));
            }
            _ => {
                self.key_off(t, v);
                self.hits.push((t, Some(sample), velocity));
            }
        }
    }

    /// Voice `v` starts the chip's noise: a drum.
    pub fn noise(&mut self, t: f64, v: usize, velocity: u8) {
        self.key_off(t, v);
        self.hits.push((t, None, velocity));
    }

    pub fn key_off(&mut self, t: f64, v: usize) {
        self.voices[v].release(t);
        self.playing[v] = None;
    }

    /// Voice `v`'s rate is now `ratio` times its sample's.
    pub fn pitch(&mut self, t: f64, v: usize, ratio: f64) {
        if let Some(base) = self.playing[v] {
            if ratio > 0.0 {
                self.voices[v].pitch(t, base + 12.0 * ratio.log2());
            }
        }
    }

    /// A kick hidden among the instruments (see
    /// [`instrument::hidden_kick`]), made a drum: its index.
    fn hidden_kick(&mut self) -> Option<usize> {
        let clues: Vec<instrument::KickClue> = self
            .list
            .iter()
            .map(|s| instrument::KickClue {
                kind: match (s.info.program, s.info.drum_key) {
                    (_, Some(k)) => Some(instrument::Kind::Drum(k)),
                    (Some(p), _) => Some(instrument::Kind::Melodic(p)),
                    _ => None,
                },
                looped: s.info.looped,
                keys: &s.keys,
                length_ms: match (&s.info.pcm, s.info.play_rate) {
                    (Some(pcm), Some(r)) if r > 0.0 => pcm.pcm.len() as f64 * 1000.0 / r,
                    (Some(pcm), _) if pcm.rate > 0.0 => pcm.pcm.len() as f64 * 1000.0 / pcm.rate,
                    _ => 0.0,
                },
            })
            .collect();
        let k = instrument::hidden_kick(&clues)?;
        let s = &mut self.list[k].info;
        s.program = None;
        s.drum_key = Some(36);
        Some(k)
    }

    pub fn sounding(&self, v: usize) -> bool {
        self.playing[v].is_some()
    }

    /// The parts (voices named `name` 1, 2...) and the samples.
    pub fn finish(mut self, name: &str, end: f64) -> (Vec<Part>, Vec<SampleInfo>) {
        for s in &mut self.list {
            s.info.play_rate = typical_rate(&mut s.rates);
            let median = instrument::median(&mut s.keys);
            match instrument::classify("", &s.features, s.info.hz.is_some(), median) {
                instrument::Kind::Melodic(p) => s.info.program = Some(p),
                instrument::Kind::Drum(k) => s.info.drum_key = Some(k),
            }
        }
        let kick = self.hidden_kick();
        let list = &self.list;
        let hits = &mut self.hits;
        let mut parts: Vec<Part> =
            self.voices
                .into_iter()
                .zip(self.uses)
                .enumerate()
                .map(|(i, (v, mut uses))| {
                    let mut notes = v.finish(end);
                    if let Some(k) = kick {
                        // Its notes are drum hits.
                        let times: Vec<f64> =
                            uses.iter().filter(|u| u.1 == k).map(|u| u.0).collect();
                        let velocities = super::take_notes_at(&mut notes, &times);
                        hits.extend(times.iter().enumerate().map(|(j, &t)| {
                            (t, Some(k), velocities.get(j).copied().unwrap_or(100))
                        }));
                        uses.retain(|u| u.1 != k);
                    }
                    let progs: Vec<(f64, u8)> = uses
                        .iter()
                        .map(|&(t, s)| (t, list[s].info.program.unwrap_or(0)))
                        .collect();
                    let mut p = Part::new("", 0, notes).with_programs(&progs);
                    p.name = format!("{name} {} · {}", i + 1, super::gm::program_name(p.program));
                    p
                })
                .collect();
        let mut drums = Drums::default();
        for (t, s, vel) in std::mem::take(hits) {
            let key = match s {
                Some(s) => list[s].info.drum_key.unwrap_or(38),
                None => 42,
            };
            drums.hit(t, key, vel);
        }
        parts.push(Part::drums("Drums (unpitched samples)", drums.finish()));
        (parts, self.list.into_iter().map(|s| s.info).collect())
    }
}

/// The rate a sample is played at most often (to the nearest Hz), from
/// the rates of its notes; `None` if it was never played.
pub(crate) fn typical_rate(rates: &mut [f64]) -> Option<f64> {
    let mut counts: HashMap<i64, usize> = HashMap::new();
    for r in rates.iter() {
        *counts.entry(r.round() as i64).or_default() += 1;
    }
    // The commonest; between equals, the lowest.
    counts
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
        .map(|(r, _)| r as f64)
        .filter(|&r| r > 0.0)
}

/// A sample's identity: where it starts and a hash of its first bytes (a
/// driver may load other samples to the same place later).
pub(crate) fn sample_id(addr: usize, mem: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ addr as u64;
    for &b in mem.iter().skip(addr).take(64) {
        h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
    }
    h
}

/// A velocity from a level out of `max`.
pub(crate) fn velocity(level: f64, max: f64) -> u8 {
    (40.0 + (level / max).clamp(0.0, 1.0) * 87.0) as u8
}
