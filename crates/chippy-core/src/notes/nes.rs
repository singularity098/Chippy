//! NES (NSF, NSFE): the 2A03's two pulse channels, triangle, noise and
//! sample (DPCM) channel, read from the APU writes the tune's driver makes.
//! Drivers update the APU once per frame, so the channels' state is looked
//! at after each call of the play routine; the envelope, length and linear
//! counters the hardware runs between calls are modelled too.
//!
//! The drums can be ripped as samples ([`super::rip`]): the DPCM samples
//! here, the noise and the PCM a program plays itself in
//! [`super::nesdrums`].
//!
//! Cartridge sound chips are read too: the MMC5's two pulses here (they are
//! the 2A03's), the others in [`super::nesx`].

use anyhow::Result;
use std::collections::HashMap;

use super::nesdrums::{self, NoiseHit, Pcm, CPU_HZ};
use super::nesx::{self, Expansion};
use super::{hz_to_key, Drums, Part, SampleInfo, Transcription, Voice};
use crate::decode::gme::{capture, ChipWrite};
use crate::vfs::Location;

const LENGTHS: [u8; 32] = [
    10, 254, 20, 2, 40, 4, 80, 6, 160, 8, 60, 10, 14, 12, 26, 14, 12, 16, 24, 18, 48, 20, 96, 22,
    192, 24, 72, 26, 16, 28, 32, 30,
];

/// Keys for DPCM samples that aren't taken for drums, in order of first use
/// (General MIDI drums).
const SAMPLE_KEYS: [u8; 10] = [36, 38, 40, 41, 43, 45, 47, 48, 50, 39];

#[derive(Default)]
struct Apu {
    regs: [u8; 0x18],
    /// Length counters: pulse 1, pulse 2, triangle, noise.
    len: [u32; 4],
    /// Envelope levels (pulse 1, pulse 2, -, noise).
    env: [f64; 4],
    linear: u32,
    linear_reload: bool,
    /// Which of the length registers ($4003, $4007, $400B, $400F) were
    /// written since the last tick (they restart the envelope).
    restarted: [bool; 4],
    last_vol: [u8; 4],
    rising: [bool; 4],
    /// The volume has gone down since the note started: a rise now is a
    /// new note, not the note's own envelope swelling (drivers often start
    /// a note soft for a few frames, then raise it).
    fell: [bool; 4],
    noise_on: bool,
}

impl Apu {
    fn write(&mut self, addr: usize, data: u8) {
        if addr >= self.regs.len() {
            return;
        }
        self.regs[addr] = data;
        match addr {
            3 | 7 | 0xB | 0xF => {
                let c = addr / 4;
                if self.regs[0x15] & (1 << c) != 0 {
                    self.len[c] = LENGTHS[data as usize >> 3] as u32;
                }
                self.restarted[c] = true;
                if c == 2 {
                    self.linear_reload = true;
                } else {
                    self.env[c] = 15.0;
                }
            }
            0x15 => {
                for (c, len) in self.len.iter_mut().enumerate().take(4) {
                    if data & (1 << c) == 0 {
                        *len = 0;
                    }
                }
            }
            _ => {}
        }
    }

    fn halted(&self, c: usize) -> bool {
        let flag = if c == 2 { 0x80 } else { 0x20 };
        self.regs[c * 4] & flag != 0
    }

    /// The hardware's own counters over one frame: four quarter frames,
    /// two half frames.
    fn clock_frame(&mut self) {
        for c in [0, 1, 3] {
            let r = self.regs[c * 4];
            if r & 0x10 == 0 {
                self.env[c] -= 4.0 / ((r & 15) as f64 + 1.0);
                if self.env[c] < 0.0 {
                    self.env[c] = if self.halted(c) {
                        self.env[c] + 16.0
                    } else {
                        0.0
                    };
                }
            }
        }
        for c in 0..4 {
            if !self.halted(c) {
                self.len[c] = self.len[c].saturating_sub(2);
            }
        }
        let r = self.regs[8];
        for _ in 0..4 {
            if self.linear_reload {
                self.linear = (r & 0x7F) as u32;
            } else {
                self.linear = self.linear.saturating_sub(1);
            }
            if r & 0x80 == 0 {
                self.linear_reload = false;
            }
        }
    }

    fn volume(&self, c: usize) -> u8 {
        let r = self.regs[c * 4];
        if r & 0x10 != 0 {
            r & 15
        } else {
            self.env[c].round() as u8
        }
    }

    fn timer(&self, c: usize) -> u32 {
        self.regs[c * 4 + 2] as u32 | ((self.regs[c * 4 + 3] & 7) as u32) << 8
    }

    /// Whether channel `c`'s volume went up just now, and not as part of a
    /// rise already under way (a new note's attack, not a swell).
    fn attack_of(&mut self, c: usize, vol: u8) -> bool {
        let rising = vol > self.last_vol[c];
        if vol < self.last_vol[c] {
            self.fell[c] = true;
        }
        let attack = rising && !self.rising[c] && self.fell[c];
        self.rising[c] = rising;
        self.last_vol[c] = vol;
        attack
    }

    /// A new note started on channel `c`.
    fn started(&mut self, c: usize) {
        self.fell[c] = false;
    }
}

fn velocity(vol: u8) -> u8 {
    (40 + vol.min(15) as u32 * 87 / 15) as u8
}

/// The 2A03 and any cartridge chips, turned into notes from their writes
/// and the driver's ticks (when it would update them, once a frame).
pub(crate) struct Nes {
    flags: u8,
    apu: Apu,
    voices: [Voice; 3],
    /// Each time the DMC was started: ms, and the sample's address.
    dmc_starts: Vec<(f64, u8)>,
    /// The DPCM samples' data, as the DMC fetched it.
    dpcm: Dpcm,
    /// The PCM the program plays itself.
    pcm: Pcm,
    noise: Vec<NoiseHit>,
    /// The ticks so far: the first one's time, the last's, how many.
    ticks: (f64, f64, usize),
    /// The drum part, once the samples are worked out ([`Nes::samples`]).
    drums: Option<Drums>,
    mmc5: Apu,
    mmc5_voices: [Voice; 2],
    expansion: Expansion,
}

impl Nes {
    /// With the cartridge chips in `flags` ([`nesx`]'s bits).
    pub fn new(flags: u8) -> Nes {
        // An NSF player turns the four channels on before the tune's init
        // routine runs (as the NSF spec has it), and some drivers rely on
        // it, never writing $4015 themselves (Rare's, in Snake Rattle 'n
        // Roll).
        let mut apu = Apu::default();
        apu.regs[0x15] = 0x0F;
        Nes {
            flags,
            apu,
            voices: Default::default(),
            dmc_starts: Vec::new(),
            dpcm: Dpcm::default(),
            pcm: Pcm::default(),
            noise: Vec::new(),
            ticks: (0.0, 0.0, 0),
            drums: None,
            mmc5: Apu::default(),
            mmc5_voices: Default::default(),
            expansion: Expansion::new(flags),
        }
    }

    /// A write to `addr` (a CPU address: $4000-$4017 for the 2A03), at `t`
    /// (ms; the tick's it belongs to) and, to the cycle, at `exact`.
    pub fn write(&mut self, t: f64, exact: f64, addr: u16, data: u8) {
        let mmc5 = self.flags & nesx::MMC5 != 0;
        match addr {
            0x4000..=0x4017 => {
                let a = (addr - 0x4000) as usize;
                self.apu.write(a, data);
                match a {
                    0x11 => self.pcm.write(exact, data),
                    0x15 if data & 0x10 != 0 => {
                        self.dmc_starts.push((t, self.apu.regs[0x12]));
                    }
                    _ => {}
                }
            }
            0x5000..=0x5007 if mmc5 => self.mmc5.write((addr - 0x5000) as usize, data),
            0x5015 if mmc5 => self.mmc5.write(0x15, data & 3),
            _ => self.expansion.write(t, addr, data),
        }
    }

    /// A byte the DMC fetched from `addr` for its sample.
    pub fn dmc_read(&mut self, addr: u16, data: u8) {
        let start = self.dmc_starts.len().checked_sub(1);
        self.dpcm.read(&self.apu.regs, start, addr, data);
    }

    /// A frame's end: the channels' state as the driver left it.
    pub fn tick(&mut self, t: f64) {
        if self.ticks.2 == 0 {
            self.ticks.0 = t;
        }
        self.ticks = (self.ticks.0, t, self.ticks.2 + 1);
        let apu = &mut self.apu;
        // The noise sounds for the frame its length counter runs out in, too:
        // some drivers' hi-hats are that short.
        let noise_len = apu.len[3];
        apu.clock_frame();
        pulses(apu, &mut self.voices[..2], t);
        if self.flags & nesx::MMC5 != 0 {
            self.mmc5.clock_frame();
            pulses(&mut self.mmc5, &mut self.mmc5_voices, t);
            self.mmc5.restarted = [false; 4];
        }
        let timer = apu.timer(2);
        let v = &mut self.voices[2];
        if apu.len[2] > 0 && apu.linear > 0 && timer >= 2 {
            let pitch = hz_to_key(CPU_HZ / (32.0 * (timer + 1) as f64));
            if v.sounding() {
                v.pitch(t, pitch);
            } else {
                v.attack(t, pitch, 100);
            }
        } else {
            v.release(t);
        }
        let vol = apu.volume(3);
        let attack = apu.attack_of(3, vol);
        let on = noise_len > 0 && vol > 0;
        let now = (vol, apu.regs[0xE] & 0x8F);
        if on && (!apu.noise_on || attack || apu.restarted[3]) {
            self.noise.push(NoiseHit::new(t, velocity(vol), now));
            apu.started(3);
        } else if on {
            if let Some(hit) = self.noise.last_mut() {
                hit.go_on(now);
            }
        }
        apu.noise_on = on;
        apu.restarted = [false; 4];
    }

    /// The drums and samples it played, as samples: the DPCM's, those with
    /// the noise that belongs to them, the program's own PCM, and the noise
    /// channel's. The drum part plays the same drums.
    pub fn samples(&mut self) -> Vec<SampleInfo> {
        let tick_ms = match self.ticks {
            (from, to, n) if n > 1 => ((to - from) / (n - 1) as f64).clamp(1.0, 100.0),
            _ => 1000.0 / 60.0988,
        };
        let mut drums = Drums::default();
        let mut used = Vec::new();
        let (noises, which) = nesdrums::noises(&self.noise, tick_ms);
        // The noise that starts with each start of the DMC.
        let mut at = 0;
        let over: Vec<Option<usize>> = self
            .dmc_starts
            .iter()
            .map(|&(t, _)| {
                while at < self.noise.len() && self.noise[at].t < t - 1.2 * tick_ms {
                    at += 1;
                }
                self.noise[at..]
                    .iter()
                    .take_while(|h| h.t <= t + 1.2 * tick_ms)
                    .enumerate()
                    .min_by(|a, b| (a.1.t - t).abs().total_cmp(&(b.1.t - t).abs()))
                    .map(|(i, _)| which[at + i])
            })
            .collect();
        let (mut samples, keys) = self.dpcm.finish(&over, &noises, tick_ms, &mut used);
        // Its DPCM hits, by the drums they were taken for.
        let mut others: Vec<u8> = Vec::new();
        for (i, &(t, address)) in self.dmc_starts.iter().enumerate() {
            let key = keys.get(&i).copied().unwrap_or_else(|| {
                let n = others.iter().position(|&a| a == address);
                SAMPLE_KEYS[n.unwrap_or_else(|| {
                    others.push(address);
                    others.len() - 1
                }) % SAMPLE_KEYS.len()]
            });
            drums.hit(t, key, 110);
        }
        for (s, times) in self.pcm.finish(&mut used) {
            for t in times {
                drums.hit(t, s.drum_key.unwrap_or(38), 110);
            }
            samples.push(s);
        }
        for (hit, &n) in self.noise.iter().zip(&which) {
            drums.hit(hit.t, noises[n].drum_key, hit.velocity);
        }
        for i in nesdrums::busiest(&noises) {
            samples.push(noises[i].sample(tick_ms));
        }
        for (i, s) in samples.iter_mut().enumerate() {
            s.srcn = i.min(255) as u8;
        }
        self.drums = Some(drums);
        samples
    }

    pub fn finish(mut self, end: f64) -> Vec<Part> {
        if self.drums.is_none() {
            self.samples();
        }
        let [p1, p2, tri] = self.voices;
        let mut parts = vec![
            part("Pulse 1", 80, p1.finish(end)),
            part("Pulse 2", 80, p2.finish(end)),
            part("Triangle", 33, tri.finish(end)),
        ];
        if self.flags & nesx::MMC5 != 0 {
            let [m1, m2] = self.mmc5_voices;
            parts.push(part("MMC5 Pulse 1", 80, m1.finish(end)));
            parts.push(part("MMC5 Pulse 2", 80, m2.finish(end)));
        }
        parts.extend(self.expansion.finish(end));
        parts.push(Part::drums(
            "Drums (noise, samples)",
            self.drums.unwrap_or_default().finish(),
        ));
        parts
    }
}

pub fn transcribe(loc: &Location, track: u32, max_ms: Option<u64>) -> Result<Transcription> {
    const RATE: u32 = 44_100;
    let mut writes: Vec<ChipWrite> = Vec::new();
    let cap = capture(loc, track, RATE, max_ms, 2048, |_, w| {
        writes.extend_from_slice(w)
    })?;
    let ticks = writes.iter().filter(|w| w.kind == 1).count().max(1);
    let played_ms = cap.frames as f64 * 1000.0 / RATE as f64;
    // The play routine's rate, as it ran (NTSC, PAL or the tune's own), for
    // calls that came without their time.
    let tick_ms = (played_ms / ticks as f64).clamp(1.0, 100.0);

    let flags = nesx::flags(&loc.read()?);
    let mut nes = Nes::new(flags);
    // When the play routine was last called: a program busy playing PCM
    // skips calls, so they aren't evenly apart.
    let mut t = 0.0;
    for w in &writes {
        match w.kind {
            0 => nes.write(t, w.ms, 0x4000 + w.addr as u16, w.data as u8),
            3 => nes.write(t, w.ms, w.addr as u16, w.data as u8),
            5 => nes.dmc_read(w.addr as u16, w.data as u8),
            1 => {
                nes.tick(t);
                t = if w.ms >= t { w.ms } else { t + tick_ms };
            }
            _ => {}
        }
    }
    let end = t;
    // What the emulator ran for, by its blocks.
    nes.pcm.cut = Some(
        writes
            .iter()
            .filter(|w| w.kind == 4)
            .map(|w| w.time as f64 * 1000.0 / w.addr.max(1) as f64)
            .sum(),
    );
    let samples = nes.samples();
    let mut t = Transcription {
        system: cap.system,
        parts: nes.finish(end),
        samples,
        ..Default::default()
    };
    if flags & nesx::FDS != 0 {
        t.notes
            .push("The FDS channel's pitch modulation (its vibrato) isn't followed.".into());
    }
    Ok(t)
}

/// The DMC's rates (NTSC), in CPU cycles a bit.
const DMC_PERIODS: [u16; 16] = [
    428, 380, 340, 320, 286, 254, 226, 214, 190, 160, 142, 128, 106, 84, 72, 54,
];

/// A DPCM sample as the DMC played it.
struct DpcmSample {
    bytes: Vec<u8>,
    /// The output level it started from ($4011).
    level: u8,
    /// Each play: its rate, and the start of the DMC it came from.
    plays: Vec<(f64, Option<usize>)>,
}

/// The sample being fetched.
struct Fetch {
    /// Its address and length in bytes.
    at: u16,
    len: usize,
    level: u8,
    rate: f64,
    start: Option<usize>,
    bytes: Vec<u8>,
}

/// The DPCM samples a tune plays, from the bytes the DMC fetches (so as
/// the cartridge's banks were when it played them).
#[derive(Default)]
pub(crate) struct Dpcm {
    current: Option<Fetch>,
    found: Vec<DpcmSample>,
}

impl Dpcm {
    /// The DMC fetched `data` from `addr`, after its `start`th start.
    fn read(&mut self, regs: &[u8; 0x18], start: Option<usize>, addr: u16, data: u8) {
        let at = 0xC000 + regs[0x12] as u16 * 64;
        // The sample's next byte ($FFFF is followed by $8000), or the start
        // of one: another, or the same one again before it ended.
        let goes_on = self.current.as_ref().is_some_and(|c| {
            c.bytes.len() < c.len
                && addr & 0x7FFF == (c.at as usize + c.bytes.len()) as u16 & 0x7FFF
        });
        if addr == at && !goes_on {
            self.close();
            let len = regs[0x13] as usize * 16 + 1;
            self.current = Some(Fetch {
                at,
                len,
                level: regs[0x11] & 0x7F,
                rate: CPU_HZ / DMC_PERIODS[(regs[0x10] & 15) as usize] as f64,
                start,
                bytes: Vec::with_capacity(len),
            });
        }
        if let Some(c) = &mut self.current {
            if goes_on || c.bytes.is_empty() {
                c.bytes.push(data);
            }
        }
    }

    /// Files away the sample being fetched.
    fn close(&mut self) {
        let Some(c) = self.current.take() else {
            return;
        };
        if c.bytes.len() < 2 {
            return;
        }
        let play = (c.rate, c.start);
        match self.found.iter_mut().find(|s| s.bytes == c.bytes) {
            Some(s) => s.plays.push(play),
            None => self.found.push(DpcmSample {
                bytes: c.bytes,
                level: c.level,
                plays: vec![play],
            }),
        }
    }

    /// The samples, decoded and measured: drums (one for each rate they are
    /// played at, so a snare played slower is a tom, and with the noise that
    /// belongs to them) or instruments. With `over`, the noise each start of
    /// the DMC came with. Also the drum each start is, for those that are.
    fn finish(
        &mut self,
        over: &[Option<usize>],
        noises: &[nesdrums::Noise],
        tick_ms: f64,
        used: &mut Vec<u8>,
    ) -> (Vec<SampleInfo>, HashMap<usize, u8>) {
        use super::instrument;
        self.close();
        // A sample cut short by the next is the whole one, if that was also
        // heard.
        let mut found: Vec<Option<DpcmSample>> = std::mem::take(&mut self.found)
            .into_iter()
            .map(Some)
            .collect();
        let mut order: Vec<usize> = (0..found.len()).collect();
        order.sort_by_key(|&i| found[i].as_ref().map_or(0, |s| s.bytes.len()));
        for (n, &i) in order.iter().enumerate() {
            let whole = order[n + 1..].iter().rev().copied().find(|&o| {
                let (Some(a), Some(b)) = (&found[i], &found[o]) else {
                    return false;
                };
                b.bytes.len() > a.bytes.len() && b.bytes.starts_with(&a.bytes)
            });
            if let Some(o) = whole {
                let cut = found[i].take();
                if let (Some(cut), Some(o)) = (cut, &mut found[o]) {
                    o.plays.extend(cut.plays);
                }
            }
        }
        struct Measured {
            s: DpcmSample,
            pcm: Vec<f32>,
            /// Its commonest rate.
            rate: f64,
            pitch: Option<instrument::Pitch>,
            held: bool,
        }
        let list: Vec<Measured> = found
            .into_iter()
            .flatten()
            .map(|s| {
                let mut rates: Vec<f64> = s.plays.iter().map(|p| p.0).collect();
                let rate = super::sampled::typical_rate(&mut rates).unwrap_or(33_144.0);
                let mut pcm = decode_dpcm(&s.bytes, s.level);
                Measured {
                    pitch: instrument::pitch(&pcm, None, rate),
                    held: instrument::sample_envelope(&pcm, None, rate).sustained,
                    s,
                    pcm: {
                        if pcm.last().is_some_and(|x| x.abs() > 0.02) {
                            nesdrums::settle(&mut pcm, rate);
                        }
                        pcm
                    },
                    rate,
                }
            })
            .collect();
        // Which noise came with which sample, how often; and all in all.
        let mut total = vec![0usize; noises.len()];
        noises.iter().zip(&mut total).for_each(|(n, t)| *t = n.uses);
        let noise_of = |start: &Option<usize>| start.and_then(|i| over.get(i).copied().flatten());
        let belongs: Vec<Vec<usize>> = list
            .iter()
            .map(|m| {
                let mut with = vec![0usize; noises.len()];
                let mut seen: Vec<usize> = m.s.plays.iter().filter_map(|p| p.1).collect();
                seen.dedup();
                for i in seen {
                    if let Some(n) = noise_of(&Some(i)) {
                        with[n] += 1;
                    }
                }
                // Hardly ever heard without it: a part of its sound (not a
                // hi-hat that happens to fall on a kick).
                (0..noises.len())
                    .filter(|&n| with[n] >= 2 && with[n] * 4 >= total[n] * 3)
                    .collect()
            })
            .collect();
        // A few short samples that die away are drums, though they have a
        // pitch (a snare's or a tom's body); many are a bass.
        let pitched = list.iter().filter(|m| m.pitch.is_some()).count();
        let is_drum = |m: &Measured| {
            m.pitch.is_none() || (pitched <= 3 && !m.held && m.pcm.len() as f64 / m.rate <= 0.4)
        };
        // The busiest have first pick of the drums' keys.
        let mut by_uses: Vec<usize> = (0..list.len()).collect();
        by_uses.sort_by_key(|&i| std::cmp::Reverse(list[i].s.plays.len()));
        let mut out: Vec<(usize, Vec<SampleInfo>)> = Vec::new();
        let mut keys = HashMap::new();
        for i in by_uses {
            let m = &list[i];
            if !is_drum(m) {
                let hz = m.pitch.as_ref().map(|p| p.hz);
                let f = instrument::measure(&m.pcm, None, m.rate, hz);
                let mut info = nesdrums::drum(m.pcm.clone(), m.rate, 0, m.s.plays.len());
                info.hz = hz;
                info.clarity = m.pitch.as_ref().map_or(0.0, |p| p.clarity);
                info.drum_key = None;
                info.program = Some(instrument::program_for(&f, None));
                out.push((i, vec![info]));
                continue;
            }
            let mut rates: Vec<(f64, usize)> = Vec::new();
            for p in &m.s.plays {
                match rates.iter_mut().find(|r| r.0 == p.0) {
                    Some(r) => r.1 += 1,
                    None => rates.push((p.0, 1)),
                }
            }
            rates.sort_by(|a, b| b.1.cmp(&a.1).then(b.0.total_cmp(&a.0)));
            let main = rates[0].0;
            let kind = match nesdrums::kind_of(&m.pcm, m.rate, used) {
                // A low tone played at several pitches: toms.
                36 if rates.len() >= 3 => 45,
                k => k,
            };
            let mut infos = Vec::new();
            for (rate, uses) in rates {
                let key = nesdrums::claim(
                    used,
                    match rate {
                        r if r == main => kind,
                        r if r < main => 45,
                        _ => 48,
                    },
                );
                infos.push(nesdrums::drum(m.pcm.clone(), rate, key, uses));
                // The noise of its own it comes with most at this rate.
                let mut with = vec![0usize; noises.len()];
                for p in m.s.plays.iter().filter(|p| p.0 == rate) {
                    if let Some(start) = p.1 {
                        keys.insert(start, key);
                    }
                    if let Some(n) = noise_of(&p.1) {
                        with[n] += 1;
                    }
                }
                let own = belongs[i].iter().copied().max_by_key(|&n| with[n]);
                if let Some(n) = own.filter(|&n| with[n] > 0) {
                    infos.push(noises[n].over(&m.pcm, rate, tick_ms, key, with[n]));
                }
            }
            out.push((i, infos));
        }
        out.sort_by_key(|x| x.0);
        (out.into_iter().flat_map(|x| x.1).collect(), keys)
    }
}

/// DPCM: each bit moves the 7-bit output level up or down 2, from `level`.
/// Centred on where it starts, the DAC's whole range (128 levels) to the
/// whole of the output's.
fn decode_dpcm(bytes: &[u8], level: u8) -> Vec<f32> {
    let mut l = level as i32;
    let mut out = Vec::with_capacity(bytes.len() * 8);
    for &b in bytes {
        for bit in 0..8 {
            if b >> bit & 1 != 0 {
                if l <= 125 {
                    l += 2;
                }
            } else if l >= 2 {
                l -= 2;
            }
            out.push((l - level as i32) as f32 / 128.0);
        }
    }
    out
}

/// The pulse channels' state after a tick of the play routine.
fn pulses(apu: &mut Apu, voices: &mut [Voice], t: f64) {
    for (c, v) in voices.iter_mut().enumerate().take(2) {
        let vol = apu.volume(c);
        let timer = apu.timer(c);
        let attack = apu.attack_of(c, vol);
        let restarted = apu.restarted[c] && apu.regs[c * 4] & 0x10 == 0;
        if apu.len[c] > 0 && vol > 0 && timer >= 8 {
            let pitch = hz_to_key(CPU_HZ / (16.0 * (timer + 1) as f64));
            if !v.sounding() || attack || restarted {
                v.attack(t, pitch, velocity(vol));
                apu.started(c);
            } else {
                v.pitch(t, pitch);
                // Swelling: as loud as it gets.
                v.velocity(velocity(vol));
            }
        } else {
            v.release(t);
        }
    }
}

fn part(name: &str, program: u8, notes: Vec<super::Note>) -> Part {
    Part::new(name, program, notes)
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_the_bundled_test_nsf() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../third_party/game-music-emu/test.nsf");
        let loc = match crate::vfs::resolve(&path).unwrap() {
            crate::vfs::Node::Tracks(l) => l,
            n => panic!("{n:?}"),
        };
        let t = super::transcribe(&loc, 0, Some(10_000)).unwrap();
        let p1 = &t.parts[0].notes;
        // Checked against the spectrum of the rendered audio.
        let first: Vec<u8> = p1.iter().take(6).map(|n| n.key).collect();
        assert_eq!(first, [69, 73, 78, 73, 68, 73]);
        assert!(p1.len() > 30);
        assert!(!t.parts[1].notes.is_empty());
    }

    /// An NSF whose play routine (60 Hz) writes each frame's (address,
    /// value) pairs, using the cartridge chips `chips`.
    fn synth_nsf(chips: u8, frames: &[&[(u16, u8)]]) -> Vec<u8> {
        #[rustfmt::skip]
        let play = [
            0xA2, 0x00, 0xA0, 0x00,       // LDX #0; LDY #0
            0xB1, 0x00, 0x85, 0x02, 0xC8, // loop: LDA ($00),Y; STA $02; INY
            0xB1, 0x00, 0xF0, 0x0B,       // LDA ($00),Y; BEQ done
            0x85, 0x03, 0xC8, 0xB1, 0x00, // STA $03; INY; LDA ($00),Y
            0xC8, 0x81, 0x02,             // INY; STA ($02,X)
            0x4C, 0x04, 0x80,             // JMP loop
            0xC8, 0x98, 0x18, 0x65, 0x00, // done: INY; TYA; CLC; ADC $00
            0x85, 0x00, 0x90, 0x02,       // STA $00; BCC +2
            0xE6, 0x01, 0x60,             // INC $01; RTS
        ];
        let mut rom = vec![0u8; 0x100];
        rom[..play.len()].copy_from_slice(&play);
        // init: point $00 at the frames.
        rom[0x30..0x39].copy_from_slice(&[0xA9, 0x00, 0x85, 0x00, 0xA9, 0x81, 0x85, 0x01, 0x60]);
        for f in frames {
            for &(a, v) in *f {
                rom.extend([a as u8, (a >> 8) as u8, v]);
            }
            rom.extend([0, 0]);
        }
        rom.extend(std::iter::repeat_n(0, 2000));
        let mut h = vec![0u8; 0x80];
        h[..5].copy_from_slice(b"NESM\x1a");
        h[5] = 1;
        h[6] = 1;
        h[7] = 1;
        h[8..10].copy_from_slice(&0x8000u16.to_le_bytes());
        h[10..12].copy_from_slice(&0x8030u16.to_le_bytes());
        h[12..14].copy_from_slice(&0x8000u16.to_le_bytes());
        h[0x6E..0x70].copy_from_slice(&16_639u16.to_le_bytes());
        h[0x7B] = chips;
        h.extend(rom);
        h
    }

    #[test]
    fn channels_start_on() {
        // A driver that never writes $4015 (the NSF player turns the
        // channels on before the tune starts).
        let rest: &[(u16, u8)] = &[];
        let mut frames: Vec<&[(u16, u8)]> = vec![&[(0x4000, 0x3F), (0x4002, 253), (0x4003, 0x08)]];
        frames.extend([rest; 29]);
        frames.push(&[(0x4000, 0x30)]);
        frames.extend([rest; 10]);
        let t = crate::notes::transcribe_bytes("t.nsf", &synth_nsf(0, &frames), None, 1000);
        assert_eq!(
            crate::notes::keys_at(crate::notes::part(&t, "Pulse 1")),
            vec![(69, 2)]
        );
    }

    #[test]
    fn rips_dpcm_samples_as_fetched() {
        // A 17-byte sample at $C000, rate 15, played twice.
        let start: &[(u16, u8)] = &[(0x4010, 0x0F), (0x4012, 0), (0x4013, 1), (0x4015, 0x1F)];
        let rest: &[(u16, u8)] = &[];
        let mut frames: Vec<&[(u16, u8)]> = vec![start];
        frames.extend([rest; 20]);
        frames.push(start);
        frames.extend([rest; 20]);
        let mut nsf = synth_nsf(0, &frames);
        nsf.resize(0x80 + 0x4000, 0);
        let sample: Vec<u8> = (0..17).map(|i| if i < 4 { 0xFF } else { 0x55 }).collect();
        nsf.extend(&sample);
        nsf.extend([0u8; 256]);
        let t = crate::notes::transcribe_bytes("t.nsf", &nsf, None, 1000);
        assert_eq!(t.samples.len(), 1, "{:?}", t.samples);
        let s = &t.samples[0];
        assert_eq!(s.uses, 2);
        let pcm = s.pcm.as_ref().unwrap();
        // (Then a quick fade, from the level it ends at.)
        assert_eq!(pcm.pcm.len(), 17 * 8 + (pcm.rate / 200.0) as usize);
        assert!((pcm.rate - super::CPU_HZ / 54.0).abs() < 1.0);
        // Four bytes of rises (32 steps of 2), then alternating.
        assert!((pcm.pcm[31] - 64.0 / 128.0).abs() < 1e-6, "{}", pcm.pcm[31]);
        assert!((pcm.pcm[33] - pcm.pcm[31]).abs() < 1e-6);
    }

    #[test]
    fn rips_a_sample_restarted_before_its_end() {
        // Started again each frame, long before its 4081 bytes are over:
        // one sample cut short, not a mix of its pieces.
        let start: &[(u16, u8)] = &[
            (0x4010, 0x0F),
            (0x4013, 255),
            (0x4015, 0x0F),
            (0x4015, 0x1F),
        ];
        let mut nsf = synth_nsf(0, &[start; 20]);
        nsf.resize(0x80 + 0x4000, 0);
        nsf.extend((0..4096u32).map(|i| ((i * 37) >> 3) as u8));
        let t = crate::notes::transcribe_bytes("t.nsf", &nsf, None, 300);
        assert_eq!(t.samples.len(), 1, "{:?}", t.samples);
        assert!(t.samples[0].uses >= 15, "{:?}", t.samples);
    }

    /// Frames of a drum on the noise channel alone, and with a DPCM sample.
    #[test]
    fn rips_the_noise_and_what_it_is_layered_with() {
        let rest: &[(u16, u8)] = &[];
        let vol = |v: u8| (0x400C, 0x30 | v);
        let hat = [
            vec![vol(6), (0x400E, 2), (0x400F, 8)],
            vec![vol(2)],
            vec![vol(0)],
        ];
        let snare = [
            vec![
                vol(12),
                (0x400E, 7),
                (0x400F, 8),
                (0x4010, 0x0F),
                (0x4013, 8),
                (0x4015, 0x0F),
                (0x4015, 0x1F),
            ],
            vec![vol(9)],
            vec![vol(5)],
            vec![vol(0)],
        ];
        let mut frames: Vec<&[(u16, u8)]> = Vec::new();
        for _ in 0..4 {
            frames.extend(hat.iter().map(|f| &f[..]));
            frames.extend([rest; 5]);
            frames.extend(snare.iter().map(|f| &f[..]));
            frames.extend([rest; 5]);
        }
        let mut nsf = synth_nsf(0, &frames);
        nsf.resize(0x80 + 0x4000, 0);
        nsf.extend([0xF0u8; 256]);
        let t = crate::notes::transcribe_bytes("t.nsf", &nsf, None, 1200);
        let got: Vec<(bool, Option<u8>, usize)> = t
            .samples
            .iter()
            .map(|s| (s.layered, s.drum_key, s.uses))
            .collect();
        // The DPCM alone, with the noise only it has, then each noise.
        assert_eq!(got.len(), 4, "{got:?}");
        assert!(!got[0].0 && got[1].0, "{got:?}");
        assert_eq!(got[1].2, 4);
        assert_eq!(got[2], (false, Some(42), 4));
        assert_eq!(got[3], (false, Some(38), 4));
        // The hi-hat: two ticks, as long as they are.
        assert!(t.samples[2].len.abs_diff(1468) <= 4, "{}", t.samples[2].len);
        let drums = &crate::notes::part(&t, "Drums (noise, samples)").notes;
        assert_eq!(drums.iter().filter(|n| n.key == 42).count(), 4);
    }

    #[test]
    fn rips_pcm_the_program_plays() {
        // 80 writes of the DAC's level a hit: a falling thump.
        let hit: Vec<(u16, u8)> = (0..80)
            .map(|i| {
                let x = i as f64 / 80.0;
                (0x4011, (64.0 + 60.0 * (1.0 - x) * (4.0 * x).sin()) as u8)
            })
            .collect();
        let rest: &[(u16, u8)] = &[];
        let mut frames: Vec<&[(u16, u8)]> = Vec::new();
        for _ in 0..3 {
            frames.push(&hit);
            frames.extend([rest; 9]);
        }
        // (Each write takes the synthetic driver some 50 cycles.)
        let t = crate::notes::transcribe_bytes("t.nsf", &synth_nsf(0, &frames), None, 700);
        assert_eq!(t.samples.len(), 1, "{:?}", t.samples);
        assert_eq!(t.samples[0].uses, 3);
        let ms = t.samples[0].len as f64 / 44.1;
        assert!((6.0..10.0).contains(&ms), "{ms}");
        let drums = &crate::notes::part(&t, "Drums (noise, samples)").notes;
        let at: Vec<i64> = drums
            .iter()
            .map(|n| (n.start_ms / 10.0).round() as i64)
            .collect();
        assert_eq!(at, [2, 18, 35]);
    }

    #[test]
    fn cartridge_chips_through_libgme() {
        use crate::notes::nesx;
        let rest: &[(u16, u8)] = &[];
        let mut frames: Vec<&[(u16, u8)]> = vec![&[
            // VRC6 pulse 1: 440 Hz.
            (0x9000, 0x0F),
            (0x9001, 253),
            (0x9002, 0x80),
            // MMC5 pulse 1: 440 Hz, constant volume.
            (0x5015, 0x01),
            (0x5000, 0x3F),
            (0x5002, 253),
            (0x5003, 0x08),
        ]];
        frames.extend([rest; 29]);
        frames.push(&[(0x9002, 0x00), (0x5015, 0x00)]);
        frames.extend([rest; 10]);
        let nsf = synth_nsf(nesx::VRC6 | nesx::MMC5, &frames);
        let t = crate::notes::transcribe_bytes("t.nsf", &nsf, None, 1000);
        for name in ["VRC6 Pulse 1", "MMC5 Pulse 1"] {
            let p = crate::notes::part(&t, name);
            // The first play call is a frame in.
            assert_eq!(crate::notes::keys_at(p), vec![(69, 2)], "{name}");
            assert!(
                (p.notes[0].dur_ms - 500.0).abs() < 20.0,
                "{name}: {:?}",
                p.notes
            );
        }
    }
}
