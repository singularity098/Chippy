//! SNES (SPC): the S-DSP's eight voices, read from the writes the sound
//! driver makes to the DSP's registers.
//!
//! Key-on and key-off give exact note timing. The pitch register only gives
//! a playback rate (a ratio), so a note's pitch also needs the pitch its
//! sample was recorded at. That is measured from the sample itself: decoded
//! from the snapshot's RAM through the sample directory, and run through a
//! pitch detector. Samples with no clear pitch are taken as drums.

use anyhow::{bail, Result};
use std::collections::HashMap;
use std::sync::Arc;

use super::{brr, instrument, Drums, Part, Transcription, Voice};
use crate::decode::gme::capture;
use crate::vfs::Location;

const RATE: u32 = 32_000;
/// SPC clocks per millisecond (1.024 MHz).
const CLOCKS_PER_MS: f64 = 1024.0;
const CLOCKS_PER_FRAME: i64 = 32;

const KON: usize = 0x4C;
const KOFF: usize = 0x5C;
const NON: usize = 0x3D;
const DIR: usize = 0x5D;
/// A voice's volume set this soon after it is keyed on is the note's:
/// drivers often key a voice on and set its volume a moment apart.
const VOL_SETTLE_MS: f64 = 4.0;

/// The MIDI pan (0 left, 64 the middle, 127 right) that sounds as a voice
/// at these left and right volumes does: a SoundFont pans keeping the
/// power (its sides cos and sin of the angle), so the sides keep their
/// ratio. None when it is silent.
fn pan_of(l: f64, r: f64) -> Option<u8> {
    (l > 0.0 || r > 0.0).then(|| {
        let angle = r.atan2(l) / std::f64::consts::FRAC_PI_2;
        (angle * 127.0).round().clamp(0.0, 127.0) as u8
    })
}

/// Adds a voice's pan at `t` to its pans, when it changes: a change just
/// after another (its two sides set one after the other) replaces it.
fn pan_to(pans: &mut Vec<(f64, u8)>, t: f64, l: f64, r: f64) {
    let Some(pan) = pan_of(l, r) else { return };
    if let Some(last) = pans.last_mut().filter(|p| t - p.0 < 1.0) {
        last.1 = pan;
    } else if pans.last().is_none_or(|p| p.1 != pan) {
        pans.push((t, pan));
    }
    // Replaced back to the one before it: no change after all.
    let n = pans.len();
    if n >= 2 && pans[n - 1].1 == pans[n - 2].1 {
        pans.pop();
    }
}

/// A velocity as loud as a voice volume (0..127, an amplitude): a
/// SoundFont's notes are about as loud as their velocity squared (40 dB
/// over the range), so a voice at half the volume of another gets 0.71
/// of its velocity and plays at half its loudness, as on the SNES.
fn velocity(level: f64) -> u8 {
    (127.0 * (level / 127.0).clamp(0.0, 1.0).sqrt())
        .round()
        .max(1.0) as u8
}

/// One of the tune's instrument samples (SNES), or a module's.
#[derive(Clone, Debug, Default)]
pub struct SampleInfo {
    /// Its number in the sample directory (the voices' SRCN), or the
    /// module's sample number.
    pub srcn: u8,
    /// The module's name for it ("" on the SNES).
    pub name: String,
    pub start: u16,
    /// Length in samples, up to the end or the loop.
    pub len: usize,
    pub looped: bool,
    /// The measured pitch (at 32 kHz on the SNES), `None` if unpitched
    /// (played as drums).
    pub hz: Option<f64>,
    /// How sure that measure is, 0 to 1.
    pub clarity: f64,
    /// The General MIDI program chosen for it, if pitched.
    pub program: Option<u8>,
    /// The drum key it was given, if unpitched.
    pub drum_key: Option<u8>,
    /// How many notes play it.
    pub uses: usize,
    /// The sample itself, as the chip holds it, for ripping ([`super::rip`]).
    pub pcm: Option<Arc<SamplePcm>>,
    /// The rate the tune plays it at most often, Hz, where that isn't
    /// `pcm`'s own rate (the SNES's and PlayStation's pitch registers).
    pub play_rate: Option<f64>,
    /// The envelope the tune's voices give its notes, if the chip has one
    /// Chippy reads (the SNES's), for samplers.
    pub adsr: Option<super::instrument::Adsr>,
    /// A sample together with the noise the chip plays over it (the NES's).
    pub layered: bool,
}

/// A sample's sound: what [`SampleInfo::hz`] was measured on, played at
/// `rate` (a ratio of 1).
#[derive(Clone, Default)]
pub struct SamplePcm {
    pub pcm: Vec<f32>,
    /// Where its loop starts (an index into `pcm`), if it loops.
    pub loop_start: Option<usize>,
    pub rate: f64,
}

impl std::fmt::Debug for SamplePcm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "SamplePcm({} samples at {:.0} Hz, loop {:?})",
            self.pcm.len(),
            self.rate,
            self.loop_start
        )
    }
}

struct Spc {
    ram: Vec<u8>,
    dsp: [u8; 128],
}

fn parse(data: &[u8]) -> Result<Spc> {
    if !data.starts_with(b"SNES-SPC700 Sound File Data") || data.len() < 0x10180 {
        bail!("not an SPC file");
    }
    let mut dsp = [0u8; 128];
    dsp.copy_from_slice(&data[0x10100..0x10180]);
    Ok(Spc {
        ram: data[0x100..0x10100].to_vec(),
        dsp,
    })
}

/// A sample as decoded and measured, with what was seen of its use.
struct Sample {
    info: SampleInfo,
    features: instrument::Features,
    /// The envelope (ADSR1, ADSR2, GAIN) of the voice that first played it.
    adsr: Option<(u8, u8, u8)>,
    /// The keys it was played at.
    keys: Vec<u8>,
    /// The rates it was played at, Hz.
    rates: Vec<f64>,
}

/// The samples the tune plays, measured once each.
struct Samples<'a> {
    ram: &'a [u8],
    by_entry: HashMap<(u8, u8), usize>,
    list: Vec<Sample>,
}

impl Samples<'_> {
    /// The sample `srcn` in the directory at page `dir` (its index).
    fn get(&mut self, dir: u8, srcn: u8) -> usize {
        *self.by_entry.entry((dir, srcn)).or_insert_with(|| {
            let e = (dir as usize) * 0x100 + srcn as usize * 4;
            let word =
                |a: usize| u16::from_le_bytes([self.ram[a & 0xFFFF], self.ram[(a + 1) & 0xFFFF]]);
            let (start, loop_addr) = (word(e), word(e + 2));
            let s = brr::decode(self.ram, start, loop_addr);
            let p = brr::pitch(&s);
            let len = s.pcm.len();
            let looped = s.loop_start.is_some();
            let hz = p.as_ref().map(|p| p.hz);
            let features = instrument::measure(&s.pcm, s.loop_start, brr::RATE, hz);
            self.list.push(Sample {
                info: SampleInfo {
                    srcn,
                    start,
                    len,
                    looped,
                    hz,
                    clarity: p.as_ref().map_or(0.0, |p| p.clarity),
                    pcm: Some(Arc::new(SamplePcm {
                        pcm: s.pcm,
                        loop_start: s.loop_start,
                        rate: brr::RATE,
                    })),
                    ..Default::default()
                },
                features,
                adsr: None,
                keys: Vec::new(),
                rates: Vec::new(),
            });
            self.list.len() - 1
        })
    }
}

/// Decides each sample's instrument, from what it sounds like, how the
/// voices' envelopes shape it, and where it is played.
fn classify(list: &mut [Sample]) {
    for s in list {
        let own = s.features.envelope;
        if let (Some((a1, a2, g)), Some(own)) = (s.adsr, own) {
            let env = instrument::snes_envelope(a1, a2, g);
            // A one-shot sample stops when it ends, whatever the envelope.
            s.features.envelope = Some(if s.info.looped {
                env
            } else {
                instrument::Envelope {
                    attack_ms: env.attack_ms.max(own.attack_ms),
                    sustained: env.sustained && own.sustained,
                    decay_ms: env.decay_ms.min(own.decay_ms),
                }
            });
        }
        s.info.play_rate = super::sampled::typical_rate(&mut s.rates);
        s.info.adsr = s.adsr.map(|(a1, a2, g)| instrument::snes_adsr(a1, a2, g));
        let median = instrument::median(&mut s.keys);
        match instrument::classify("", &s.features, s.info.hz.is_some(), median) {
            instrument::Kind::Melodic(p) => s.info.program = Some(p),
            instrument::Kind::Drum(k) => s.info.drum_key = Some(k),
        }
    }
}

/// A kick hidden among the instruments (see [`instrument::hidden_kick`]),
/// made a drum: its index.
fn find_hidden_kick(list: &mut [Sample]) -> Option<usize> {
    let clues: Vec<instrument::KickClue> = list
        .iter()
        .map(|s| instrument::KickClue {
            kind: match (s.info.program, s.info.drum_key) {
                (_, Some(k)) => Some(instrument::Kind::Drum(k)),
                (Some(p), _) => Some(instrument::Kind::Melodic(p)),
                _ => None,
            },
            looped: s.info.looped,
            keys: &s.keys,
            length_ms: s.info.len as f64 * 1000.0 / s.info.play_rate.unwrap_or(brr::RATE),
        })
        .collect();
    let k = instrument::hidden_kick(&clues)?;
    let s = &mut list[k].info;
    s.program = None;
    s.drum_key = Some(36);
    Some(k)
}

pub fn transcribe(loc: &Location, max_ms: Option<u64>) -> Result<Transcription> {
    let data = crate::decode::gme::load(loc)?;
    let spc = parse(&data)?;
    let mut regs = spc.dsp;
    let mut samples = Samples {
        ram: &spc.ram,
        by_entry: HashMap::new(),
        list: Vec::new(),
    };
    let mut voices: [Voice; 8] = Default::default();
    // The sample each voice was keyed on with, and its root key, while it
    // sounds.
    let mut playing: [Option<f64>; 8] = [None; 8];
    // Each voice's key-ons: (ms, sample).
    let mut uses: [Vec<(f64, usize)>; 8] = Default::default();
    // Unpitched hits: (ms, sample, or None for the DSP's noise, velocity).
    let mut hits: Vec<(f64, Option<usize>, u8)> = Vec::new();
    // Each pitched voice's pans, as they change: (ms, MIDI pan).
    let mut pans: [Vec<(f64, u8)>; 8] = Default::default();
    // Each voice's last key-on: (ms, the hit it was, if a drum).
    let mut keyed: [Option<(f64, Option<usize>)>; 8] = [None; 8];
    let mut last_t = 0.0;

    let cap = capture(loc, 0, RATE, max_ms, 512, |frame, writes| {
        for w in writes.iter().filter(|w| w.kind == 2) {
            let addr = w.addr as usize;
            if addr >= 0x80 {
                continue;
            }
            let data = w.data as u8;
            regs[addr] = data;
            let t = (frame as i64 * CLOCKS_PER_FRAME + w.time).max(0) as f64 / CLOCKS_PER_MS;
            last_t = t;
            let rate_of = |regs: &[u8; 128], v: usize| {
                (regs[v * 16 + 2] as u32 | ((regs[v * 16 + 3] & 0x3F) as u32) << 8) as f64
            };
            let key_of = |base: f64, rate: f64| base + 12.0 * (rate / 4096.0).log2();
            // A voice's left and right volumes (signed: a negative one
            // inverts the wave, as loud).
            let sides = |regs: &[u8; 128], v: usize| {
                let side = |r: u8| (r as i8 as i32).unsigned_abs().min(127) as f64;
                (side(regs[v * 16]), side(regs[v * 16 + 1]))
            };
            // How loud it is: as loud as a voice in the middle at this
            // volume on both sides (its power).
            let level_of = |regs: &[u8; 128], v: usize| {
                let (l, r) = sides(regs, v);
                ((l * l + r * r) / 2.0).sqrt()
            };
            match addr {
                KON => {
                    for v in (0..8).filter(|v| data & (1 << v) != 0) {
                        let i = samples.get(regs[DIR], regs[v * 16 + 4]);
                        let s = &mut samples.list[i];
                        s.info.uses += 1;
                        s.adsr.get_or_insert((
                            regs[v * 16 + 5],
                            regs[v * 16 + 6],
                            regs[v * 16 + 7],
                        ));
                        let rate = rate_of(&regs, v);
                        let noise = regs[NON] & (1 << v) != 0;
                        let vel = velocity(level_of(&regs, v));
                        if !noise && rate > 0.0 {
                            s.rates.push(brr::RATE * rate / 4096.0);
                        }
                        match s.info.hz {
                            Some(hz) if !noise && rate > 0.0 => {
                                let base = super::hz_to_key(hz);
                                let key = key_of(base, rate);
                                s.keys.push(key.round().clamp(0.0, 127.0) as u8);
                                voices[v].attack(t, key, vel);
                                let (l, r) = sides(&regs, v);
                                pan_to(&mut pans[v], t, l, r);
                                playing[v] = Some(base);
                                uses[v].push((t, i));
                                keyed[v] = Some((t, None));
                            }
                            _ => {
                                voices[v].release(t);
                                playing[v] = None;
                                hits.push((t, (!noise).then_some(i), vel));
                                keyed[v] = Some((t, Some(hits.len() - 1)));
                            }
                        }
                    }
                }
                KOFF => {
                    for v in (0..8).filter(|v| data & (1 << v) != 0) {
                        voices[v].release(t);
                        playing[v] = None;
                    }
                }
                a if a & 0x0F <= 1 => {
                    let v = a >> 4;
                    // Panning while it plays.
                    if playing[v].is_some() {
                        let (l, r) = sides(&regs, v);
                        pan_to(&mut pans[v], t, l, r);
                    }
                    // The volume, set just after the key-on: the note's.
                    if let Some((on, hit)) = keyed[v].filter(|k| t - k.0 <= VOL_SETTLE_MS) {
                        let vel = velocity(level_of(&regs, v));
                        match hit {
                            Some(h) => hits[h].2 = vel,
                            None if playing[v].is_some() => voices[v].set_velocity(on, vel),
                            None => {}
                        }
                    }
                }
                a if a & 0x0F == 2 || a & 0x0F == 3 => {
                    let v = a >> 4;
                    if let Some(base) = playing[v] {
                        let rate = rate_of(&regs, v);
                        if rate > 0.0 {
                            voices[v].pitch(t, key_of(base, rate));
                        }
                    }
                }
                _ => {}
            }
        }
    })?;
    let end = (cap.frames as f64 * 1000.0 / RATE as f64).max(last_t);
    classify(&mut samples.list);
    let kick = find_hidden_kick(&mut samples.list);
    let list = &samples.list;
    let mut parts: Vec<Part> = voices
        .into_iter()
        .zip(uses)
        .zip(pans)
        .enumerate()
        .map(|(i, ((v, mut uses), pans))| {
            let mut notes = v.finish(end);
            if let Some(k) = kick {
                // Its notes are drum hits.
                let times: Vec<f64> = uses.iter().filter(|u| u.1 == k).map(|u| u.0).collect();
                // Each hit as loud as the note it was taken for.
                let vel_at = |t: f64| {
                    notes
                        .iter()
                        .find(|n| (n.start_ms - t).abs() < 0.5)
                        .map_or(100, |n| n.velocity)
                };
                let vels: Vec<u8> = times.iter().map(|&t| vel_at(t)).collect();
                super::take_notes_at(&mut notes, &times);
                hits.extend(times.iter().zip(vels).map(|(&t, vel)| (t, Some(k), vel)));
                uses.retain(|u| u.1 != k);
            }
            let progs: Vec<(f64, u8)> = uses
                .iter()
                .map(|&(t, s)| (t, list[s].info.program.unwrap_or(0)))
                .collect();
            let mut p = Part::new(format!("Voice {}", i + 1), 0, notes).with_programs(&progs);
            p.name = format!("Voice {} · {}", i + 1, super::gm::program_name(p.program));
            // In the middle all through: no pans.
            if pans.iter().any(|&(_, pan)| pan != 64) {
                p.pans = pans;
            }
            p
        })
        .collect();
    let mut drums = Drums::default();
    for (t, s, vel) in hits {
        let key = match s {
            Some(s) => list[s].info.drum_key.unwrap_or(38),
            None => 42,
        };
        drums.hit(t, key, vel);
    }
    parts.push(Part::drums("Drums (unpitched samples)", drums.finish()));
    let mut list: Vec<SampleInfo> = samples.list.into_iter().map(|s| s.info).collect();
    list.sort_by_key(|s| s.srcn);
    Ok(Transcription {
        system: cap.system,
        parts,
        notes: vec![
            "SNES pitches depend on each sample's measured root note: a part \
             playing an octave (or a fifth) off means its sample was misjudged. \
             Instruments are guessed from how each sample sounds."
                .into(),
        ],
        samples: list,
        meter: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tiny SPC: an SPC700 program playing a looped sine instrument
    /// (root 500 Hz, so B4 +21 cents) on voice 0, and a noise drum on
    /// voice 1. Each step is (keys to key on, voice 0's note, 10 ms units to
    /// wait, whether to key off after).
    fn synth_spc(steps: &[(u8, Option<f64>, u8, bool)]) -> Vec<u8> {
        synth_spc_at(steps, [(0x60, 0x60); 2])
    }

    /// As [`synth_spc`], each voice at its volumes (left, right).
    fn synth_spc_at(steps: &[(u8, Option<f64>, u8, bool)], vols: [(u8, u8); 2]) -> Vec<u8> {
        let mut code: Vec<u8> = vec![0x8F, 80, 0xFA, 0x8F, 0x01, 0xF1]; // timer 0: 10 ms
        let w =
            |code: &mut Vec<u8>, reg: u8, val: u8| code.extend([0x8F, reg, 0xF2, 0x8F, val, 0xF3]);
        for (r, v) in [(0x6C, 0x20), (0x0C, 0x7F), (0x1C, 0x7F), (0x5D, 0x10)] {
            w(&mut code, r, v);
        }
        for v in 0..2u8 {
            let (l, r) = vols[v as usize];
            for (r, x) in [(0, l), (1, r), (4, v), (5, 0x8F), (6, 0xE0)] {
                w(&mut code, v * 16 + r, x);
            }
        }
        w(&mut code, 0x13, 0x10);
        let root = crate::notes::hz_to_key(500.0);
        for &(kon, key, wait, koff) in steps {
            if let Some(key) = key {
                let p = (4096.0 * 2f64.powf((key - root) / 12.0)).round() as u16;
                w(&mut code, 0x02, p as u8);
                w(&mut code, 0x03, (p >> 8) as u8);
            }
            if kon != 0 {
                w(&mut code, KOFF as u8, 0);
                w(&mut code, KON as u8, kon);
            }
            // MOV Y,#wait; loop: MOV A,$FD; BEQ loop; DBNZ Y,loop
            code.extend([0x8D, wait, 0xE4, 0xFD, 0xF0, 0xFC, 0xFE, 0xFA]);
            if koff {
                w(&mut code, KOFF as u8, 0x03);
            }
        }
        code.extend([0x2F, 0xFE]); // BRA $
        let brr = |pcm: &[i32], looped: bool| {
            let mut out = Vec::new();
            let blocks = pcm.len() / 16;
            for (b, ch) in pcm.chunks(16).enumerate() {
                let peak = ch.iter().map(|s| s.abs()).max().unwrap();
                let mut shift = 0;
                while shift < 12 && peak * 2 > 7 << shift {
                    shift += 1;
                }
                let end = if b + 1 == blocks {
                    1 | if looped { 2 } else { 0 }
                } else {
                    0
                };
                out.push((shift << 4) as u8 | end);
                let nib = |s: i32| (((s * 2) >> shift).clamp(-8, 7) & 15) as u8;
                out.extend(ch.chunks(2).map(|p| nib(p[0]) << 4 | nib(p[1])));
            }
            out
        };
        let sine: Vec<i32> = (0..64)
            .map(|i| ((i as f64 * std::f64::consts::TAU / 64.0).sin() * 12000.0) as i32)
            .collect();
        let mut x = 1u32;
        let noise: Vec<i32> = (0..4000)
            .map(|i| {
                x = x.wrapping_mul(1103515245).wrapping_add(12345);
                ((x >> 16) as i32 - 32768) * (4000 - i) / 4000 / 3
            })
            .collect();
        let mut f = vec![0u8; 0x10200];
        f[..33].copy_from_slice(b"SNES-SPC700 Sound File Data v0.30");
        f[0x21..0x25].copy_from_slice(&[26, 26, 27, 30]);
        f[0x25..0x27].copy_from_slice(&0x200u16.to_le_bytes());
        f[0x2B] = 0xEF;
        let ram = &mut f[0x100..0x10100];
        ram[0x200..0x200 + code.len()].copy_from_slice(&code);
        ram[0x1000..0x1008].copy_from_slice(&[0x00, 0x11, 0x00, 0x11, 0x00, 0x12, 0x00, 0x12]);
        let s = brr(&sine, true);
        ram[0x1100..0x1100 + s.len()].copy_from_slice(&s);
        let n = brr(&noise, false);
        ram[0x1200..0x1200 + n.len()].copy_from_slice(&n);
        f[0x10100 + 0x6C] = 0x60;
        f
    }

    #[test]
    fn rips_the_samples_it_plays() {
        let spc = synth_spc(&[(3, Some(72.0), 30, true), (3, Some(84.0), 30, true)]);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synth.spc");
        std::fs::write(&path, spc).unwrap();
        let loc = match crate::vfs::resolve(&path).unwrap() {
            crate::vfs::Node::Tracks(l) => l,
            n => panic!("{n:?}"),
        };
        let r = crate::notes::rip::rip(&loc, None).unwrap();
        assert_eq!(r.len(), 2, "{r:?}");
        // The sine: 64 samples, looped, played an octave apart (so its
        // native rate is the lower, the first of equals).
        let sine = &r[0];
        assert!(!sine.drum);
        assert_eq!(sine.sound.pcm.len(), 64);
        assert_eq!(sine.sound.loop_start, Some(0));
        assert!(sine.name.starts_with("01 Instrument - "), "{}", sine.name);
        // At the rate it plays C5 at, it sounds C5.
        assert!(
            (sine.root_key.unwrap() - 72.0).abs() < 0.05,
            "{:?}",
            sine.root_key
        );
        // The noise drum, at 32 kHz.
        let drum = &r[1];
        assert!(drum.drum && drum.root_key.is_none());
        assert_eq!(drum.rate, 32_000.0);
        assert!(drum.name.starts_with("02 Drum - "), "{}", drum.name);
        let out = dir.path().join("drum.wav");
        crate::notes::rip::write_wav(&out, drum, Some(44_100)).unwrap();
        let f = std::fs::read(&out).unwrap();
        assert_eq!(u32::from_le_bytes(f[24..28].try_into().unwrap()), 44_100);
    }

    #[test]
    fn notes_are_as_loud_as_their_voices() {
        // The sine at a quarter of the volume (inverted: the same), the
        // drum at full.
        let spc = synth_spc_at(
            &[(3, Some(72.0), 30, true), (3, Some(84.0), 30, true)],
            [(0xE0, 0xE0), (0x7F, 0x7F)],
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("loud.spc");
        std::fs::write(&path, spc).unwrap();
        let t = transcribe(&Location::Fs(path), Some(1000)).unwrap();
        let vels = |drums: bool| -> Vec<u8> {
            (t.parts.iter().filter(|p| p.drums == drums))
                .flat_map(|p| p.notes.iter().map(|n| n.velocity))
                .collect()
        };
        assert_eq!(vels(false), [velocity(32.0); 2]);
        assert_eq!(vels(true), [127; 2]);
        // A quarter of the amplitude: a quarter of the loudness through
        // a SoundFont, (64 / 127)² of it.
        assert_eq!(velocity(32.0), 64);
        assert_eq!(velocity(0.0), 1);
    }

    #[test]
    fn notes_are_where_their_voices_are() {
        // The sine on the left only, as loud as one in the middle at
        // 0x40 on both sides.
        let spc = synth_spc_at(
            &[(3, Some(72.0), 30, true), (3, Some(84.0), 30, true)],
            [(0x5A, 0), (0x60, 0x60)],
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pan.spc");
        std::fs::write(&path, spc).unwrap();
        let t = transcribe(&Location::Fs(path), Some(1000)).unwrap();
        let sine = t
            .parts
            .iter()
            .find(|p| !p.notes.is_empty() && !p.drums)
            .unwrap();
        assert_eq!(sine.pans.len(), 1);
        assert_eq!(sine.pans[0].1, 0);
        assert!(sine.notes.iter().all(|n| n.velocity == velocity(63.6)));
        // Voices in the middle have none.
        assert!(t
            .parts
            .iter()
            .filter(|p| p.drums)
            .all(|p| p.pans.is_empty()));
    }

    #[test]
    fn pans_as_the_snes_does() {
        assert_eq!(pan_of(10.0, 10.0), Some(64));
        assert_eq!(pan_of(0.0, 40.0), Some(127));
        assert_eq!(pan_of(0.0, 0.0), None);
        // A third as loud on the right: the angle whose tangent is 1/3.
        let p = pan_of(30.0, 10.0).unwrap() as f64 / 127.0 * std::f64::consts::FRAC_PI_2;
        assert!((p.tan() - 1.0 / 3.0).abs() < 0.02, "{}", p.tan());
        let mut pans = Vec::new();
        pan_to(&mut pans, 0.0, 10.0, 10.0);
        // Its sides set a moment apart: one change.
        pan_to(&mut pans, 100.0, 20.0, 10.0);
        pan_to(&mut pans, 100.2, 20.0, 20.0);
        pan_to(&mut pans, 200.0, 0.0, 9.0);
        pan_to(&mut pans, 300.0, 0.0, 30.0);
        assert_eq!(pans, [(0.0, 64), (200.0, 127)]);
    }

    #[test]
    fn mutes_samples_voice_by_voice() {
        // Voice 0 holds the sine (sample 0), voice 1 hits the noise drum
        // (sample 1).
        let spc = synth_spc(&[(3, Some(72.0), 40, false)]);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mutes.spc");
        std::fs::write(&path, spc).unwrap();
        let track = crate::TrackRef::file(Location::Fs(path));
        let play = |voices: u64, table: &[u8]| -> Vec<f32> {
            let mut d = crate::open_decoder(&track, &crate::DecodeOptions::default()).unwrap();
            d.set_muted_voices(voices);
            d.set_muted_samples(table);
            let mut out = vec![0f32; 2 * 9600];
            let n = d.read(&mut out).unwrap();
            out.truncate(n * 2);
            out
        };
        let energy = |v: &[f32]| v.iter().map(|x| (*x as f64).powi(2)).sum::<f64>();
        let all = play(0, &[]);
        let without_voice_1 = play(0b10, &[]);
        // Sample 1 muted on every voice.
        let mut table = vec![0u8; 8 * 33];
        for v in 0..8 {
            table[v * 33] = 0b10;
        }
        let without_drum = play(0, &table);
        assert!(energy(&without_drum) < energy(&all) * 0.995);
        let diff: f64 = without_drum
            .iter()
            .zip(&without_voice_1)
            .map(|(a, b)| (a - b).abs() as f64)
            .fold(0.0, f64::max);
        assert!(diff < 1e-3, "{diff}");
        // Muted on another voice only: still heard.
        let mut table = vec![0u8; 8 * 33];
        table[0] = 0b10;
        assert_eq!(play(0, &table), all);
    }

    #[test]
    fn finds_the_notes_and_the_samples_pitch() {
        let spc = synth_spc(&[
            (3, Some(72.0), 30, true),
            (0, None, 5, false),
            (3, Some(76.0), 30, true),
            (0, None, 5, false),
            (1, Some(79.0), 30, false),
            (0, Some(81.0), 30, true), // a slide up, no new key-on
            (0, None, 5, false),
            (3, Some(84.0), 60, true),
        ]);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synth.spc");
        std::fs::write(&path, spc).unwrap();
        let loc = match crate::vfs::resolve(&path).unwrap() {
            crate::vfs::Node::Tracks(l) => l,
            n => panic!("{n:?}"),
        };
        let t = transcribe(&loc, Some(3000)).unwrap();

        let sine = &t.samples[0];
        assert!((sine.hz.unwrap() - 500.0).abs() < 1.0, "{:?}", sine.hz);
        assert_eq!(
            t.samples[0].program,
            Some(80),
            "a looped sine wave: a synth"
        );
        assert!(t.samples[1].drum_key.is_some());

        let v = &t.parts[0].notes;
        let got: Vec<_> = v
            .iter()
            .map(|n| (n.key, n.legato, (n.start_ms / 10.0).round() as i32 * 10))
            .collect();
        assert_eq!(
            got,
            vec![
                (72, false, 0),
                (76, false, 350),
                (79, false, 700),
                (81, true, 1000),
                (84, false, 1350)
            ]
        );
        assert!((v[4].dur_ms - 600.0).abs() < 15.0, "{}", v[4].dur_ms);
        let drums = &t.parts.last().unwrap().notes;
        assert_eq!(drums.len(), 3);
    }
}
