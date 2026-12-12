//! The sample chips VGM logs hold, for ripping their samples: the
//! Genesis's YM2612 DAC (fed from the file's PCM bank, by DAC streams, or
//! byte by byte), Sega's SegaPCM (Out Run, After Burner...), OKI's MSM6295
//! (arcade boards of the '90s), Ricoh's RF5C68 and RF5C164 (FM Towns, Sega
//! CD), and the delta-T ADPCM of Yamaha's YM2608 and YM2610 (ADPCM-B).
//!
//! As for the YM2610's ADPCM-A ([`super::chips`]), only samples the tune
//! plays are taken, each once, from the sample ROM or RAM the file fills,
//! at the rate the tune plays each at most.

use std::collections::HashMap;
use std::sync::Arc;

use super::chips::Chip;
use super::{instrument, Drums, Part, SampleInfo, SamplePcm};

/// Drum keys given to samples in the order they are first played, for the
/// drum part (the samples themselves are classified when ripped).
const KEYS: [u8; 10] = [36, 38, 42, 46, 49, 45, 41, 39, 37, 51];

/// A sample's sound, measured and classified as a drum or an instrument.
pub(crate) fn info(
    i: usize,
    pcm: Vec<f32>,
    rate: f64,
    loop_start: Option<usize>,
    uses: usize,
) -> Option<SampleInfo> {
    if pcm.len() < 16 || rate <= 0.0 {
        return None;
    }
    let loop_start = loop_start.filter(|&l| l < pcm.len());
    let p = instrument::pitch(&pcm, loop_start, rate);
    let hz = p.as_ref().map(|p| p.hz);
    let f = instrument::measure(&pcm, loop_start, rate, hz);
    let kind = instrument::classify("", &f, hz.is_some(), None);
    Some(SampleInfo {
        srcn: i.min(255) as u8,
        start: 0,
        len: pcm.len(),
        looped: loop_start.is_some(),
        hz,
        clarity: p.as_ref().map_or(0.0, |p| p.clarity),
        program: match kind {
            instrument::Kind::Melodic(p) => Some(p),
            _ => None,
        },
        drum_key: match kind {
            instrument::Kind::Drum(k) => Some(k),
            _ => None,
        },
        uses,
        pcm: Some(Arc::new(SamplePcm {
            pcm,
            loop_start,
            rate,
        })),
        ..Default::default()
    })
}

/// The kick among samples a chip plays at one rate each (as drums are): a
/// low thump the pitch detector took for a bass ([`instrument::hidden_kick`]),
/// made a drum.
pub(crate) fn find_kick(samples: &mut [SampleInfo]) {
    let keys: Vec<Vec<u8>> = samples
        .iter()
        .map(|s| {
            let key =
                s.hz.map_or(0, |hz| super::hz_to_key(hz).round().clamp(0.0, 127.0) as u8);
            vec![key; s.uses.min(64)]
        })
        .collect();
    let clues: Vec<instrument::KickClue> = samples
        .iter()
        .zip(&keys)
        .map(|(s, keys)| instrument::KickClue {
            kind: match (s.drum_key, s.program) {
                (Some(k), _) => Some(instrument::Kind::Drum(k)),
                (None, Some(p)) => Some(instrument::Kind::Melodic(p)),
                _ => None,
            },
            looped: s.looped,
            keys,
            length_ms: s
                .pcm
                .as_ref()
                .map_or(0.0, |p| p.pcm.len() as f64 * 1000.0 / p.rate.max(1.0)),
        })
        .collect();
    if let Some(i) = instrument::hidden_kick(&clues) {
        let s = &mut samples[i];
        s.drum_key = Some(36);
        s.program = None;
        s.hz = None;
    }
}

/// A sample a chip played: where it is in the chip's memory, and how.
#[derive(Clone, Default)]
pub(crate) struct Play {
    pub start: usize,
    /// Its end (exclusive), the furthest it was played to.
    pub end: usize,
    /// Where its loop starts, if it loops.
    pub loop_at: Option<usize>,
    pub uses: usize,
    rates: Vec<f64>,
    /// Its sound, taken when first played (from RAM, which changes).
    pub pcm: Option<Vec<f32>>,
}

impl Play {
    /// The rate it was played at most.
    pub fn rate(&self) -> f64 {
        let mut r = self.rates.clone();
        super::sampled::typical_rate(&mut r).unwrap_or(0.0)
    }
}

/// The samples a chip played, in order of first play, one entry a start
/// address.
#[derive(Clone, Default)]
pub(crate) struct Played {
    pub list: Vec<Play>,
}

impl Played {
    /// A play of the sample at `start`; returns its index.
    pub fn play(&mut self, start: usize, end: usize, loop_at: Option<usize>, rate: f64) -> usize {
        let i = match self.list.iter().position(|p| p.start == start) {
            Some(i) => i,
            None => {
                self.list.push(Play {
                    start,
                    end,
                    ..Default::default()
                });
                self.list.len() - 1
            }
        };
        let p = &mut self.list[i];
        p.end = p.end.max(end);
        if p.loop_at.is_none() {
            p.loop_at = loop_at;
        }
        p.uses += 1;
        if rate > 0.0 {
            p.rates.push(rate);
        }
        i
    }

    /// A play of a sample taken from RAM as it is now: a new entry when the
    /// RAM at `start` holds another sound than before.
    pub fn play_pcm(
        &mut self,
        start: usize,
        pcm: Vec<f32>,
        loop_at: Option<usize>,
        rate: f64,
    ) -> usize {
        let i = match self
            .list
            .iter()
            .position(|p| p.start == start && p.pcm.as_ref() == Some(&pcm))
        {
            Some(i) => i,
            None => {
                self.list.push(Play {
                    start,
                    end: start + pcm.len(),
                    loop_at,
                    pcm: Some(pcm),
                    ..Default::default()
                });
                self.list.len() - 1
            }
        };
        let p = &mut self.list[i];
        p.uses += 1;
        if rate > 0.0 {
            p.rates.push(rate);
        }
        i
    }

    /// Each sample, decoded by `decode` from its start and end (unless it
    /// was taken when played), measured.
    pub fn infos(&self, decode: impl Fn(&Play) -> Vec<f32>) -> Vec<SampleInfo> {
        self.indexed(decode).into_iter().map(|(_, s)| s).collect()
    }

    /// [`Played::infos`], each with its index in the list.
    fn indexed(&self, decode: impl Fn(&Play) -> Vec<f32>) -> Vec<(usize, SampleInfo)> {
        self.list
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let pcm = p.pcm.clone().unwrap_or_else(|| decode(p));
                let loop_start = p.loop_at.and_then(|l| l.checked_sub(p.start));
                info(i, pcm, p.rate(), loop_start, p.uses).map(|s| (i, s))
            })
            .collect()
    }
}

/// Unsigned 8-bit PCM.
fn unsigned8(data: &[u8]) -> Vec<f32> {
    data.iter().map(|&b| (b as f32 - 128.0) / 128.0).collect()
}

/// OKI (Dialogic) ADPCM, as the MSM6295 and MSM6258 play it: high nibble
/// first, into a 12-bit signal.
pub(crate) fn decode_oki(data: &[u8]) -> Vec<f32> {
    const STEPS: [i32; 49] = [
        16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66, 73, 80, 88, 97, 107, 118,
        130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494, 544, 598, 658,
        724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552,
    ];
    const MOVES: [i32; 8] = [-1, -1, -1, -1, 2, 4, 6, 8];
    let (mut signal, mut step) = (-2i32, 0usize);
    let mut out = Vec::with_capacity(data.len() * 2);
    for &b in data {
        for nib in [b >> 4, b & 15] {
            let s = STEPS[step];
            let mut diff = s / 8;
            if nib & 1 != 0 {
                diff += s / 4;
            }
            if nib & 2 != 0 {
                diff += s / 2;
            }
            if nib & 4 != 0 {
                diff += s;
            }
            signal = if nib & 8 != 0 {
                signal - diff
            } else {
                signal + diff
            }
            .clamp(-2048, 2047);
            step = (step as i32 + MOVES[(nib & 7) as usize]).clamp(0, 48) as usize;
            out.push(signal as f32 / 2048.0);
        }
    }
    out
}

/// Yamaha's delta-T ADPCM (the YM2608's ADPCM, the YM2610's ADPCM-B, the
/// Y8950's): high nibble first, into a 16-bit accumulator (as ymfm has it).
pub(crate) fn decode_delta_t(data: &[u8]) -> Vec<f32> {
    const SCALE: [i32; 8] = [57, 57, 57, 57, 77, 102, 128, 153];
    let (mut acc, mut step) = (0i32, 127i32);
    let mut out = Vec::with_capacity(data.len() * 2);
    for &b in data {
        for nib in [b >> 4, b & 15] {
            let mut delta = (2 * (nib & 7) as i32 + 1) * step / 8;
            if nib & 8 != 0 {
                delta = -delta;
            }
            acc = (acc + delta).clamp(-32768, 32767);
            step = (step * SCALE[(nib & 7) as usize] / 64).clamp(127, 24576);
            out.push(acc as f32 / 32768.0);
        }
    }
    out
}

// ------------------------------------------------------------ delta-T

/// The delta-T ADPCM unit of the YM2608 (its registers at port 1's $00-$10)
/// and the YM2610 (ADPCM-B, port 0's $10-$1C), with the RAM a YM2608's
/// tune can fill through its registers.
#[derive(Clone)]
pub(crate) struct DeltaT {
    /// The YM2610's: addresses in 256-byte units, from its ROM.
    ym2610: bool,
    /// The FM sample rate, which delta-N divides.
    fs: f64,
    regs: [u8; 0x11],
    ram: Vec<u8>,
    write_at: usize,
    played: Played,
}

impl DeltaT {
    pub fn new(fs: f64, ym2610: bool) -> DeltaT {
        DeltaT {
            ym2610,
            fs,
            regs: [0; 0x11],
            ram: Vec::new(),
            write_at: 0,
            played: Played::default(),
        }
    }

    /// The shift from a register address to a byte address.
    fn shift(&self) -> u32 {
        match () {
            _ if self.ym2610 => 8,
            // ROM or 8-bit DRAM: 32-byte units; 1-bit DRAM: 4-byte units.
            _ if self.regs[1] & 3 != 0 => 5,
            _ => 2,
        }
    }

    fn addr(&self, lo: usize) -> usize {
        (self.regs[lo] as usize | (self.regs[lo + 1] as usize) << 8) << self.shift()
    }

    /// A write to register `reg` (numbered as the YM2608's).
    pub fn write(&mut self, reg: u8, data: u8) {
        let Some(r) = self.regs.get_mut(reg as usize) else {
            return;
        };
        *r = data;
        match reg {
            0x00 if data & 0x01 != 0 => {}
            // To memory: from the start address on.
            0x00 if data & 0x60 == 0x60 => self.write_at = self.addr(2),
            0x00 if data & 0x80 != 0 && data & 0x40 == 0 => {
                let start = self.addr(2);
                let end = self.addr(4) + (1 << self.shift());
                let delta = self.regs[9] as f64 + self.regs[10] as f64 * 256.0;
                let looped = (data & 0x10 != 0).then_some(start);
                if end > start {
                    self.played
                        .play(start, end, looped, self.fs * delta / 65536.0);
                }
            }
            0x08 if self.regs[0] & 0x60 == 0x60 && self.write_at < 1 << 24 => {
                if self.ram.len() <= self.write_at {
                    self.ram.resize(self.write_at + 1, 0);
                }
                self.ram[self.write_at] = data;
                self.write_at += 1;
            }
            _ => {}
        }
    }

    /// The samples it played, from `rom` (the file's delta-T data), else
    /// from what the tune wrote to its RAM.
    pub fn samples(&self, rom: Option<&Vec<u8>>) -> Vec<SampleInfo> {
        let mem = rom.filter(|r| !r.is_empty()).unwrap_or(&self.ram);
        self.played.infos(|p| {
            let end = p.end.min(mem.len());
            mem.get(p.start..end).map_or(Vec::new(), decode_delta_t)
        })
    }
}

// ------------------------------------------------------------ SegaPCM

/// Sega's 16-channel PCM chip (315-5218): unsigned 8-bit samples from a
/// banked ROM (data block $80), each channel with a start, a loop and an
/// end (in 256-byte pages), and a rate.
pub(crate) struct SegaPcm {
    clock: f64,
    bank_shift: u32,
    bank_mask: usize,
    regs: [u8; 0x100],
    /// Channels keyed on at a time, whose sample is taken once the writes
    /// at that time are over (the address may follow the key-on).
    pending: Vec<(usize, f64)>,
    played: Played,
    drums: Drums,
}

impl SegaPcm {
    /// `interface`: the VGM header's interface register (the bank shift in
    /// its low byte, the bank mask in bits 16-23).
    pub fn new(clock: f64, interface: u32) -> SegaPcm {
        let shift = interface & 0xFF;
        let mask = (interface >> 16) & 0xFF;
        SegaPcm {
            clock,
            bank_shift: if shift == 0 { 12 } else { shift },
            bank_mask: if mask == 0 { 0x70 } else { mask as usize },
            regs: [0; 0x100],
            pending: Vec::new(),
            played: Played::default(),
            drums: Drums::default(),
        }
    }

    fn reg(&self, ch: usize, r: usize) -> usize {
        self.regs[(ch * 8 + (r & 7)) | (r & 0x80)] as usize
    }

    /// Takes the samples of the channels keyed on before `t`.
    fn flush(&mut self, t: f64) {
        let mut i = 0;
        while i < self.pending.len() {
            let (ch, at) = self.pending[i];
            if at >= t {
                i += 1;
                continue;
            }
            self.pending.remove(i);
            let ctrl = self.reg(ch, 0x86);
            let bank = (ctrl & self.bank_mask) << self.bank_shift;
            let start = self.reg(ch, 0x84) | self.reg(ch, 0x85) << 8;
            let mut end = (self.reg(ch, 0x06) + 1) << 8;
            if end <= start {
                end = 0x10000;
            }
            let lp = self.reg(ch, 0x04) | self.reg(ch, 0x05) << 8;
            let looped = (ctrl & 2 == 0 && (start..end).contains(&lp)).then_some(bank + lp);
            let rate = self.clock / 128.0 * self.reg(ch, 0x07) as f64 / 256.0;
            let n = self.played.play(bank + start, bank + end, looped, rate);
            let vol = (self.reg(ch, 0x02) + self.reg(ch, 0x03)).min(127);
            self.drums.hit(
                at,
                KEYS[n % KEYS.len()],
                super::chips::velocity(vol as u8, 127),
            );
        }
    }
}

impl Chip for SegaPcm {
    fn write(&mut self, t: f64, addr: u16, data: u8) {
        self.flush(t);
        let a = addr as usize & 0xFF;
        let ch = (a >> 3) & 15;
        let was = self.regs[a];
        self.regs[a] = data;
        let key_on = a & 0x87 == 0x86 && data & 1 == 0 && was & 1 != 0;
        // A new address while it plays starts the sample again.
        let jump = a & 0x87 == 0x85 && self.reg(ch, 0x86) & 1 == 0;
        if (key_on || jump) && !self.pending.iter().any(|&(c, _)| c == ch) {
            self.pending.push((ch, t));
        }
    }

    fn finish(mut self: Box<Self>, _end: f64) -> Vec<Part> {
        self.flush(f64::INFINITY);
        vec![Part::drums("Drums (SegaPCM)", self.drums.finish())]
    }

    fn samples(&mut self, roms: &HashMap<u8, Vec<u8>>) -> Vec<SampleInfo> {
        self.flush(f64::INFINITY);
        let Some(rom) = roms.get(&0x80) else {
            return Vec::new();
        };
        let mut v = self.played.infos(|p| {
            let end = p.end.min(rom.len());
            rom.get(p.start..end).map_or(Vec::new(), unsigned8)
        });
        find_kick(&mut v);
        v
    }
}

// ------------------------------------------------------------ OKIM6295

/// OKI's MSM6295: four channels of ADPCM phrases, listed in a table at the
/// start of its ROM (data block $8B), at the clock / 132 or / 165.
pub(crate) struct Okim6295 {
    clock: f64,
    pin7: bool,
    bank: usize,
    /// The phrase chosen by the first byte of a two-byte command.
    phrase: Option<usize>,
    /// Phrases played (by number), with the bank they played from.
    hits: Vec<(f64, usize, usize, u8)>,
    drums: Drums,
}

impl Okim6295 {
    /// `raw`: the VGM header's clock field, whose bit 31 is pin 7.
    pub fn new(clock: f64, raw: u32) -> Okim6295 {
        Okim6295 {
            clock,
            pin7: raw & 0x8000_0000 != 0,
            bank: 0,
            phrase: None,
            hits: Vec::new(),
            drums: Drums::default(),
        }
    }

    fn rate(&self) -> f64 {
        self.clock / if self.pin7 { 132.0 } else { 165.0 }
    }

    /// Phrase `n`'s start and end (inclusive) in `rom`, from bank `bank`.
    fn phrase(rom: &[u8], bank: usize, n: usize) -> Option<(usize, usize)> {
        let at = |i: usize| rom.get(bank + n * 8 + i).copied().unwrap_or(0) as usize;
        let start = (at(0) << 16 | at(1) << 8 | at(2)) & 0x3FFFF;
        let stop = (at(3) << 16 | at(4) << 8 | at(5)) & 0x3FFFF;
        (start < stop).then_some((bank + start, bank + stop))
    }
}

impl Chip for Okim6295 {
    fn write(&mut self, t: f64, addr: u16, data: u8) {
        match addr & 0x7F {
            0x00 => match self.phrase.take() {
                // Which channels play it (bits 4-7), and how loud.
                Some(n) if data >> 4 != 0 => self.hits.push((t, n, self.bank, data & 15)),
                Some(_) => {}
                None if data & 0x80 != 0 => self.phrase = Some((data & 0x7F) as usize),
                None => {}
            },
            0x0C => self.pin7 = data != 0,
            0x0F => self.bank = (data as usize) << 18,
            _ => {}
        }
    }

    fn finish(mut self: Box<Self>, _end: f64) -> Vec<Part> {
        let mut order: Vec<(usize, usize)> = Vec::new();
        for &(t, n, bank, atten) in &self.hits {
            let i = order
                .iter()
                .position(|&o| o == (n, bank))
                .unwrap_or_else(|| {
                    order.push((n, bank));
                    order.len() - 1
                });
            // Attenuation in 3 dB steps, 0 the loudest.
            let vel = 127u8.saturating_sub(atten.min(8) * 10);
            self.drums.hit(t, KEYS[i % KEYS.len()], vel);
        }
        vec![Part::drums("Drums (OKIM6295)", self.drums.finish())]
    }

    fn samples(&mut self, roms: &HashMap<u8, Vec<u8>>) -> Vec<SampleInfo> {
        let Some(rom) = roms.get(&0x8B) else {
            return Vec::new();
        };
        let mut played = Played::default();
        let rate = self.rate();
        for &(_, n, bank, _) in &self.hits {
            if let Some((start, stop)) = Okim6295::phrase(rom, bank, n) {
                played.play(start, stop + 1, None, rate);
            }
        }
        let mut v = played.infos(|p| {
            let end = p.end.min(rom.len());
            rom.get(p.start..end).map_or(Vec::new(), decode_oki)
        });
        find_kick(&mut v);
        v
    }
}

// ------------------------------------------------------- RF5C68 / RF5C164

/// Ricoh's RF5C68 (FM Towns, Marty) and RF5C164 (Sega CD): eight channels
/// of sign-magnitude 8-bit samples from 64 KB of wave RAM, each ending at
/// a $FF byte, which loops it.
pub(crate) struct Rf5c {
    name: &'static str,
    clock: f64,
    ram: Vec<u8>,
    /// The channel the registers write to, and the RAM bank written.
    channel: usize,
    bank: usize,
    regs: [[u8; 7]; 8],
    on: u8,
    played: Played,
    drums: Drums,
}

/// A write to the wave RAM, not a register: the address (in the bank)
/// with this bit set.
pub(crate) const RF5C_MEM: u16 = 0x1000;

impl Rf5c {
    pub fn new(name: &'static str, clock: f64) -> Rf5c {
        Rf5c {
            name,
            clock,
            ram: vec![0; 0x10000],
            channel: 0,
            bank: 0,
            regs: [[0; 7]; 8],
            on: 0xFF,
            played: Played::default(),
            drums: Drums::default(),
        }
    }

    fn key_on(&mut self, t: f64, ch: usize) {
        let r = &self.regs[ch];
        let start = (r[6] as usize) << 8;
        let lp = r[4] as usize | (r[5] as usize) << 8;
        let fd = r[2] as f64 + r[3] as f64 * 256.0;
        let rate = self.clock / 384.0 * fd / 2048.0;
        let mut pcm = Vec::new();
        let mut at = start;
        while pcm.len() < 0x10000 {
            let b = self.ram[at & 0xFFFF];
            if b == 0xFF {
                break;
            }
            let m = (b & 0x7F) as f32 / 127.0;
            pcm.push(if b & 0x80 != 0 { m } else { -m });
            at += 1;
        }
        let end = start + pcm.len();
        let looped = ((start..end).contains(&lp)).then_some(lp);
        if pcm.len() >= 16 {
            let n = self.played.play_pcm(start, pcm, looped, rate);
            let vel = super::chips::velocity(r[0] >> 1, 127);
            self.drums.hit(t, KEYS[n % KEYS.len()], vel);
        }
    }
}

impl Chip for Rf5c {
    fn write(&mut self, t: f64, addr: u16, data: u8) {
        if addr & RF5C_MEM != 0 {
            let at = self.bank + (addr & 0xFFF) as usize;
            self.ram[at & 0xFFFF] = data;
            return;
        }
        match addr & 0xFF {
            r @ 0x00..=0x06 => self.regs[self.channel][r as usize] = data,
            0x07 if data & 0x40 != 0 => self.channel = (data & 7) as usize,
            0x07 => self.bank = ((data & 15) as usize) << 12,
            0x08 => {
                // A channel is on while its bit is clear.
                let started = self.on & !data;
                self.on = data;
                for ch in (0..8).filter(|c| started & (1 << c) != 0) {
                    self.key_on(t, ch);
                }
            }
            _ => {}
        }
    }

    fn ram(&mut self, at: usize, data: &[u8]) {
        let at = at | self.bank;
        for (i, &b) in data.iter().enumerate() {
            if let Some(m) = self.ram.get_mut(at + i) {
                *m = b;
            }
        }
    }

    fn finish(self: Box<Self>, _end: f64) -> Vec<Part> {
        vec![Part::drums(
            format!("Drums ({})", self.name),
            self.drums.finish(),
        )]
    }

    fn samples(&mut self, _roms: &HashMap<u8, Vec<u8>>) -> Vec<SampleInfo> {
        let mut v = self.played.infos(|_| Vec::new());
        find_kick(&mut v);
        v
    }
}

// ------------------------------------------------------- the YM2612's DAC

/// A stretch of PCM the YM2612's DAC was fed from the file's PCM bank.
struct Run {
    start: usize,
    end: usize,
    t0: f64,
    t1: f64,
    writes: usize,
    /// The rate it was streamed at, if a DAC stream (else measured).
    rate: Option<f64>,
}

/// A DAC stream (commands $90-$95) feeding the YM2612.
#[derive(Default, Clone, Copy)]
struct Stream {
    to_dac: bool,
    bank: u8,
    step: usize,
    freq: f64,
    /// Where it is playing from, since when, and how many bytes it is
    /// (`usize::MAX` for as many as play until it is stopped).
    playing: Option<(usize, f64, usize)>,
}

/// What the YM2612's DAC played: the file's PCM bank (data block type 0)
/// read through seeks and $8n writes or DAC streams, or bytes written to
/// the DAC one by one (as GYM files and unoptimised VGMs have them).
#[derive(Default)]
pub(crate) struct Dac {
    bank: Vec<u8>,
    /// The bank's data blocks: where each starts, and its length.
    blocks: Vec<(usize, usize)>,
    pos: usize,
    run: Option<Run>,
    runs: Vec<Run>,
    streams: HashMap<u8, Stream>,
    /// Bytes written to the DAC directly: the stretch so far, from when to
    /// when; and the stretches.
    direct: Option<Direct>,
    stretches: Vec<(Vec<u8>, f64, f64)>,
    /// The time a GYM frame takes, ms (writes within one aren't timed);
    /// 0 for VGM.
    pub frame_ms: f64,
}

/// A stretch of bytes written to the DAC one by one.
struct Direct {
    bytes: Vec<u8>,
    /// When its first byte was written, its last, and its last loud one.
    t0: f64,
    last_t: f64,
    loud_t: f64,
    /// How many quiet bytes it ends with.
    quiet: usize,
}

/// Bytes within this of the middle (0x80) are silence between samples.
const QUIET: i32 = 2;
/// A stretch of silence this long, or a pause this long (ms), ends a
/// sample written byte by byte.
const QUIET_RUN: usize = 200;
const PAUSE_MS: f64 = 40.0;

impl Dac {
    /// A data block of type `kind` ($00-$3F: uncompressed PCM).
    pub fn block(&mut self, kind: u8, data: &[u8]) {
        if kind == 0 {
            self.blocks.push((self.bank.len(), data.len()));
            self.bank.extend_from_slice(data);
        }
    }

    /// $E0: where the next $8n write reads the bank.
    pub fn seek(&mut self, t: f64, at: usize) {
        if self.run.is_some() && at == self.pos {
            return;
        }
        self.close(t);
        self.pos = at;
    }

    /// $8n: a byte from the bank to the DAC.
    pub fn bank_write(&mut self, t: f64) {
        if let Some(r) = &self.run {
            if t - r.t1 > PAUSE_MS {
                self.close(t);
            }
        }
        let pos = self.pos;
        let run = self.run.get_or_insert(Run {
            start: pos,
            end: pos,
            t0: t,
            t1: t,
            writes: 0,
            rate: None,
        });
        run.writes += 1;
        run.t1 = t;
        self.pos += 1;
        run.end = self.pos;
    }

    fn close(&mut self, _t: f64) {
        if let Some(r) = self.run.take() {
            if r.writes >= 32 && r.t1 > r.t0 {
                self.runs.push(r);
            }
        }
    }

    /// A DAC stream command ($90-$95), its bytes after the command.
    pub fn stream(&mut self, t: f64, cmd: u8, a: &[u8]) {
        let arg = |i: usize| a.get(i).copied().unwrap_or(0);
        let u32_at = |i: usize| u32::from_le_bytes([arg(i), arg(i + 1), arg(i + 2), arg(i + 3)]);
        let id = arg(0);
        if cmd == 0x94 {
            let ids: Vec<u8> = if id == 0xFF {
                self.streams.keys().copied().collect()
            } else {
                vec![id]
            };
            for i in ids {
                self.stop_stream(t, i);
            }
            return;
        }
        if cmd != 0x90 && !self.streams.contains_key(&id) {
            return;
        }
        match cmd {
            // Chip type 2 (the YM2612), port 0, register $2A: the DAC.
            0x90 => {
                let s = self.streams.entry(id).or_default();
                s.to_dac = arg(1) & 0x7F == 0x02 && arg(2) == 0 && arg(3) == 0x2A;
            }
            0x91 => {
                let s = self.streams.get_mut(&id).unwrap();
                s.bank = arg(1);
                s.step = arg(2).max(1) as usize;
            }
            0x92 => self.streams.get_mut(&id).unwrap().freq = u32_at(1) as f64,
            0x93 => {
                let s = self.streams[&id];
                let at = match u32_at(1) {
                    0xFFFF_FFFF => s.playing.map_or(0, |(p, _, _)| p),
                    a => a as usize,
                };
                let len = u32_at(6) as usize;
                let max = match arg(5) & 3 {
                    1 => len * s.step,
                    2 => (len as f64 * s.freq / 1000.0) as usize * s.step,
                    // To the end of the bank.
                    3 => self.bank.len().saturating_sub(at),
                    _ => usize::MAX,
                };
                self.start_stream(t, id, at, max);
            }
            0x95 => {
                let block = u16::from_le_bytes([arg(1), arg(2)]) as usize;
                if let Some(&(at, len)) = self.blocks.get(block) {
                    self.start_stream(t, id, at, len);
                }
            }
            _ => {}
        }
    }

    fn start_stream(&mut self, t: f64, id: u8, at: usize, max: usize) {
        self.stop_stream(t, id);
        if let Some(s) = self.streams.get_mut(&id) {
            if s.to_dac && s.bank == 0 && s.freq > 0.0 {
                s.playing = Some((at, t, max));
            }
        }
    }

    fn stop_stream(&mut self, t: f64, id: u8) {
        let Some(s) = self.streams.get_mut(&id) else {
            return;
        };
        let Some((at, t0, max)) = s.playing.take() else {
            return;
        };
        // A sample of a known length is all of it, even when the next cut
        // it short.
        let len = match max {
            usize::MAX => ((t - t0) / 1000.0 * s.freq) as usize * s.step,
            n => n,
        }
        .min(self.bank.len().saturating_sub(at));
        if len >= 32 {
            self.runs.push(Run {
                start: at,
                end: at + len,
                t0,
                t1: t,
                writes: len,
                rate: Some(s.freq / s.step as f64),
            });
        }
    }

    /// A byte written to the DAC's register ($2A) directly.
    pub fn direct(&mut self, t: f64, b: u8) {
        let quiet = (b as i32 - 128).abs() <= QUIET;
        if let Some(d) = &self.direct {
            if t - d.last_t > PAUSE_MS || d.quiet >= QUIET_RUN {
                self.end_direct();
            }
        }
        match &mut self.direct {
            Some(d) => {
                d.bytes.push(b);
                d.last_t = t;
                if quiet {
                    d.quiet += 1;
                } else {
                    d.quiet = 0;
                    d.loud_t = t;
                }
            }
            None if !quiet => {
                self.direct = Some(Direct {
                    bytes: vec![b],
                    t0: t,
                    last_t: t,
                    loud_t: t,
                    quiet: 0,
                })
            }
            None => {}
        }
    }

    fn end_direct(&mut self) {
        if let Some(mut d) = self.direct.take() {
            d.bytes.truncate(d.bytes.len() - d.quiet);
            if d.bytes.len() >= 64 {
                self.stretches.push((d.bytes, d.t0, d.loud_t));
            }
        }
    }

    /// Whether it played anything.
    pub fn used(&self) -> bool {
        !self.runs.is_empty() || !self.stretches.is_empty()
    }

    /// Ends what is playing, at `end` ms.
    pub fn finish(&mut self, end: f64) {
        self.close(end);
        let ids: Vec<u8> = self.streams.keys().copied().collect();
        for id in ids {
            self.stop_stream(end, id);
        }
        self.end_direct();
    }

    /// The samples it played, and a drum part of them.
    pub fn samples(&self) -> (Vec<SampleInfo>, Vec<super::Note>) {
        let mut played = Played::default();
        let mut hits = Vec::new();
        for r in &self.runs {
            let rate = r
                .rate
                .unwrap_or_else(|| (r.writes - 1) as f64 * 1000.0 / (r.t1 - r.t0));
            let i = played.play(r.start, r.end, None, rate);
            hits.push((r.t0, i));
        }
        let indexed = played.indexed(|p| {
            let end = p.end.min(self.bank.len());
            self.bank.get(p.start..end).map_or(Vec::new(), unsigned8)
        });
        let at: HashMap<usize, usize> = indexed
            .iter()
            .enumerate()
            .map(|(n, (i, _))| (*i, n))
            .collect();
        let mut hits: Vec<(f64, usize)> = hits
            .into_iter()
            .filter_map(|(t, i)| at.get(&i).map(|&n| (t, n)))
            .collect();
        let mut infos: Vec<SampleInfo> = indexed.into_iter().map(|(_, s)| s).collect();
        // Written byte by byte: the same sample is the same bytes (or the
        // start of them, when the next cut it short).
        let mut stretches: Vec<&(Vec<u8>, f64, f64)> = self.stretches.iter().collect();
        stretches.sort_by_key(|s| std::cmp::Reverse(s.0.len()));
        let mut kept: Vec<(&[u8], Vec<f64>, usize)> = Vec::new();
        let mut direct_hits = Vec::new();
        for (bytes, t0, t1) in stretches {
            let span = t1 - t0;
            let rate = if self.frame_ms > 0.0 {
                bytes.len() as f64 * 1000.0 / (span + self.frame_ms)
            } else if span > 0.0 {
                (bytes.len() - 1) as f64 * 1000.0 / span
            } else {
                0.0
            };
            let i = match kept.iter().position(|k| k.0.starts_with(bytes)) {
                Some(i) => i,
                None => {
                    kept.push((bytes, Vec::new(), 0));
                    kept.len() - 1
                }
            };
            kept[i].2 += 1;
            if rate > 0.0 {
                kept[i].1.push(rate);
            }
            direct_hits.push((*t0, i));
        }
        // The most used first; drivers that mix their samples make too
        // many stretches to keep.
        let mut order: Vec<usize> = (0..kept.len()).collect();
        order.sort_by(|&a, &b| kept[b].2.cmp(&kept[a].2));
        order.truncate(64);
        let base = infos.len();
        let mut index_of = HashMap::new();
        for &k in &order {
            let (bytes, rates, uses) = &kept[k];
            let mut rates = rates.clone();
            let rate = super::sampled::typical_rate(&mut rates).unwrap_or(0.0);
            if let Some(info) = info(base + index_of.len(), unsigned8(bytes), rate, None, *uses) {
                index_of.insert(k, infos.len());
                infos.push(info);
            }
        }
        hits.extend(
            direct_hits
                .into_iter()
                .filter_map(|(t, k)| index_of.get(&k).map(|&i| (t, i))),
        );
        find_kick(&mut infos);
        let mut drums = Drums::default();
        for (t, i) in hits {
            if let Some(k) = infos.get(i).and_then(|s| s.drum_key) {
                drums.hit(t, k, 100);
            }
        }
        (infos, drums.finish())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(n: usize) -> Vec<u8> {
        (0..n)
            .map(|i| (128.0 + 100.0 * (i as f64 * 0.3).sin() * (1.0 - i as f64 / n as f64)) as u8)
            .collect()
    }

    #[test]
    fn dac_bank_runs_and_streams() {
        let mut dac = Dac::default();
        dac.block(0, &tone(800));
        dac.block(0, &tone(500));
        // Played twice through seeks and $8n writes at ~8 kHz (a write
        // every 5.5 samples at 44.1 kHz is 0.125 ms).
        for k in 0..2 {
            let t0 = k as f64 * 500.0;
            dac.seek(t0, 0);
            for i in 0..800 {
                dac.bank_write(t0 + i as f64 * 0.125);
            }
        }
        // The second block, by a DAC stream at 16 kHz.
        dac.stream(1000.0, 0x90, &[0, 0x02, 0, 0x2A]);
        dac.stream(1000.0, 0x91, &[0, 0, 1, 0]);
        dac.stream(1000.0, 0x92, &[0, 0x80, 0x3E, 0, 0]);
        dac.stream(1000.0, 0x95, &[0, 1, 0, 0]);
        dac.finish(2000.0);
        let (s, _) = dac.samples();
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].uses, 2);
        assert_eq!(s[0].len, 800);
        let rate = s[0].pcm.as_ref().unwrap().rate;
        assert!((rate - 8000.0).abs() < 50.0, "{rate}");
        assert_eq!(s[1].len, 500);
        assert_eq!(s[1].pcm.as_ref().unwrap().rate, 16_000.0);
    }

    #[test]
    fn dac_bytes_written_directly() {
        let mut dac = Dac::default();
        let sample = tone(600);
        let mut t = 0.0;
        for k in 0..3 {
            // The last play cut short by silence.
            let n = if k == 2 { 300 } else { 600 };
            for &b in &sample[..n] {
                dac.direct(t, b);
                t += 0.1;
            }
            for _ in 0..400 {
                dac.direct(t, 0x80);
                t += 0.1;
            }
        }
        dac.finish(t);
        let (s, _) = dac.samples();
        assert_eq!(
            s.len(),
            1,
            "{:?}",
            s.iter().map(|s| s.len).collect::<Vec<_>>()
        );
        assert_eq!(s[0].uses, 3);
        let rate = s[0].pcm.as_ref().unwrap().rate;
        assert!((rate - 10_000.0).abs() < 100.0, "{rate}");
    }

    #[test]
    fn decoders_follow_their_steps() {
        // A run of +7 nibbles climbs; a run of -7 falls back.
        let up = decode_delta_t(&[0x77; 8]);
        assert!(up.windows(2).all(|w| w[1] >= w[0]) && up[1] > up[0]);
        let oki = decode_oki(&[0x77; 8]);
        assert!(oki.windows(2).all(|w| w[1] >= w[0]));
        assert!(*oki.last().unwrap() > 0.1);
    }

    #[test]
    fn segapcm_plays_from_its_banks() {
        let mut c = SegaPcm::new(4_000_000.0, 0);
        // Channel 0: start $0100, end page $02 (to $0300), rate $80, no loop.
        for (r, v) in [
            (0x86u16, 3u8),
            (0x84, 0),
            (0x85, 1),
            (0x06, 2),
            (0x07, 0x80),
        ] {
            c.write(0.0, r, v);
        }
        c.write(0.0, 0x86, 2);
        c.write(10.0, 0x86, 3);
        let mut roms = HashMap::new();
        let mut rom = vec![0x80u8; 0x400];
        rom[0x100..0x300].copy_from_slice(&tone(0x200));
        roms.insert(0x80, rom);
        let s = c.samples(&roms);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].len, 0x200);
        assert_eq!(s[0].pcm.as_ref().unwrap().rate, 4_000_000.0 / 128.0 / 2.0);
    }

    #[test]
    fn okim6295_plays_its_phrases() {
        let mut c = Okim6295::new(1_056_000.0, 0x8000_0000);
        c.write(0.0, 0, 0x81);
        c.write(0.0, 0, 0x10);
        let mut rom = vec![0u8; 0x800];
        // Phrase 1: $400 to $5FF.
        rom[8..14].copy_from_slice(&[0, 0x04, 0x00, 0, 0x05, 0xFF]);
        for (i, b) in rom[0x400..0x600].iter_mut().enumerate() {
            *b = if i % 8 < 4 { 0x77 } else { 0xFF };
        }
        let mut roms = HashMap::new();
        roms.insert(0x8B, rom);
        let s = c.samples(&roms);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].len, 0x400);
        assert_eq!(s[0].pcm.as_ref().unwrap().rate, 8000.0);
    }

    #[test]
    fn rf5c_takes_samples_from_its_ram() {
        let mut c = Rf5c::new("RF5C164", 12_500_000.0);
        // Bank 1 ($1000): a sample ending in $FF.
        c.write(0.0, 0x07, 0x01);
        let mut data: Vec<u8> = tone(300).iter().map(|&b| b & 0xFE).collect();
        data.push(0xFF);
        c.ram(0, &data);
        // Channel 2: start $10, FD $0800 (one byte a sample).
        c.write(0.0, 0x07, 0xC2);
        c.write(0.0, 0x06, 0x10);
        c.write(0.0, 0x02, 0x00);
        c.write(0.0, 0x03, 0x08);
        c.write(0.0, 0x08, !(1 << 2));
        let s = c.samples(&HashMap::new());
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].len, 300);
        assert!((s[0].pcm.as_ref().unwrap().rate - 12_500_000.0 / 384.0).abs() < 1.0);
    }

    #[test]
    fn delta_t_plays_from_rom_and_from_ram() {
        let mut d = DeltaT::new(8_000_000.0 / 144.0, true);
        // Start $01, end $01 (256 bytes from $100), delta-N $8000, start.
        for (r, v) in [
            (2u8, 1u8),
            (3, 0),
            (4, 1),
            (5, 0),
            (9, 0),
            (10, 0x80),
            (0, 0x80),
        ] {
            d.write(r, v);
        }
        let rom = vec![0x17u8; 0x200];
        let s = d.samples(Some(&rom));
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].len, 512);
        // The YM2608 filling its RAM through its registers (1-bit DRAM:
        // 4-byte units), then playing it.
        let mut d = DeltaT::new(8_000_000.0 / 144.0, false);
        for (r, v) in [(1u8, 0u8), (2, 0), (3, 0), (4, 0x3F), (5, 0), (0, 0x60)] {
            d.write(r, v);
        }
        for i in 0..256 {
            d.write(8, i as u8);
        }
        for (r, v) in [(0u8, 0u8), (9, 0), (10, 0x40), (0, 0x80)] {
            d.write(r, v);
        }
        let s = d.samples(None);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].len, 512);
    }
}
