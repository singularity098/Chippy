//! Sega Genesis / Mega Drive and Master System (VGM, VGZ, GYM): these files
//! are logs of the writes the game made to its sound chips, so they are
//! read directly, with no emulation. The YM2612's six FM channels give
//! exact notes (frequency and key-on registers); so do the SN76489's three
//! tone channels, whose notes start on a rise in volume. Its noise channel
//! becomes drums. FM channel 6 in DAC mode plays samples and is skipped.

use anyhow::{bail, Result};

use super::chips::{self, Chip};
use super::nes::Nes;
use super::nesx;
use super::pcm;
use super::{hz_to_key, Drums, Part, Transcription, Voice};
use crate::vfs::Location;

const VGM_RATE: f64 = 44_100.0;

#[derive(Default)]
struct Ym2612 {
    clock: f64,
    /// Frequency number and block per channel.
    fnum: [u16; 6],
    block: [u8; 6],
    /// The high byte ($A4-$A6) waiting for its low byte to take effect.
    latch: [u8; 2],
    /// Operators keyed on, per channel.
    keyed: [u8; 6],
    dac: bool,
    voices: [Voice; 6],
}

impl Ym2612 {
    fn new(clock: f64) -> Ym2612 {
        Ym2612 {
            clock,
            ..Default::default()
        }
    }

    fn pitch(&self, ch: usize) -> Option<f64> {
        let f = self.fnum[ch] as f64;
        if f == 0.0 {
            return None;
        }
        let hz = f * self.clock / (144.0 * (1u32 << (21 - self.block[ch] as u32)) as f64);
        Some(hz_to_key(hz))
    }

    fn write(&mut self, t: f64, port: usize, reg: u8, data: u8) {
        match (port, reg) {
            (0, 0x28) => {
                let c = (data & 3) as usize;
                if c == 3 {
                    return;
                }
                let ch = c + if data & 4 != 0 { 3 } else { 0 };
                let ops = data >> 4;
                let was = self.keyed[ch];
                self.keyed[ch] = ops;
                if ch == 5 && self.dac {
                    return;
                }
                if ops == 0 {
                    self.voices[ch].release(t);
                } else if was == 0 {
                    match self.pitch(ch) {
                        Some(p) => self.voices[ch].attack(t, p, 100),
                        None => self.voices[ch].release(t),
                    }
                }
            }
            (0, 0x2B) => {
                self.dac = data & 0x80 != 0;
                if self.dac {
                    self.voices[5].release(t);
                }
            }
            (_, 0xA4..=0xA6) => self.latch[port] = data,
            (_, 0xA0..=0xA2) => {
                let ch = port * 3 + (reg - 0xA0) as usize;
                let hi = self.latch[port];
                self.fnum[ch] = ((hi as u16 & 7) << 8) | data as u16;
                self.block[ch] = (hi >> 3) & 7;
                if self.keyed[ch] != 0 && !(ch == 5 && self.dac) {
                    if let Some(p) = self.pitch(ch) {
                        self.voices[ch].pitch(t, p);
                    }
                }
            }
            _ => {}
        }
    }
}

#[derive(Default)]
pub(crate) struct Sn76489 {
    clock: f64,
    period: [u16; 3],
    /// Attenuation per channel (15 is silent); the 4th is noise.
    atten: [u8; 4],
    rising: [bool; 4],
    noise: u8,
    latched: usize,
    latched_volume: bool,
    pub voices: [Voice; 3],
}

impl Sn76489 {
    pub fn new(clock: f64) -> Self {
        Sn76489 {
            clock,
            atten: [15; 4],
            ..Default::default()
        }
    }

    fn pitch(&self, ch: usize) -> Option<f64> {
        let n = self.period[ch];
        // Periods this short are above hearing: drivers use them to mute.
        (n >= 4).then(|| hz_to_key(self.clock / (32.0 * n as f64)))
    }

    fn volume_of(atten: u8) -> u8 {
        (40 + (15 - atten.min(15)) as u32 * 87 / 15) as u8
    }

    pub fn write(&mut self, t: f64, data: u8, drums: &mut Drums) {
        let ch;
        if data & 0x80 != 0 {
            self.latched = ((data >> 5) & 3) as usize;
            self.latched_volume = data & 0x10 != 0;
            ch = self.latched;
            if self.latched_volume {
                return self.volume(t, ch, data & 15, drums);
            }
            if ch == 3 {
                self.noise = data & 7;
                return;
            }
            self.period[ch] = (self.period[ch] & 0x3F0) | (data & 15) as u16;
        } else {
            ch = self.latched;
            if self.latched_volume {
                return self.volume(t, ch, data & 15, drums);
            }
            if ch == 3 {
                self.noise = data & 7;
                return;
            }
            self.period[ch] = (self.period[ch] & 15) | ((data & 0x3F) as u16) << 4;
        }
        if self.atten[ch] < 15 {
            match self.pitch(ch) {
                Some(p) if self.voices[ch].sounding() => self.voices[ch].pitch(t, p),
                Some(p) => self.voices[ch].attack(t, p, Self::volume_of(self.atten[ch])),
                None => self.voices[ch].release(t),
            }
        }
    }

    fn volume(&mut self, t: f64, ch: usize, atten: u8, drums: &mut Drums) {
        let rising = atten < self.atten[ch];
        let attack = rising && !self.rising[ch];
        self.rising[ch] = rising;
        self.atten[ch] = atten;
        let vel = Self::volume_of(atten);
        if ch == 3 {
            if attack {
                drums.hit(
                    t,
                    if self.noise & 3 == 3 {
                        36
                    } else if self.noise & 4 != 0 {
                        38
                    } else {
                        42
                    },
                    vel,
                );
            }
            return;
        }
        let pitch = self.pitch(ch);
        let v = &mut self.voices[ch];
        if atten >= 15 {
            v.release(t);
        } else if let Some(p) = pitch {
            if attack || !v.sounding() {
                v.attack(t, p, vel);
            } else {
                v.velocity(vel);
            }
        }
    }
}

struct Chips {
    ym: Ym2612,
    psg: Sn76489,
    drums: Drums,
    /// The other chips a VGM can log, made when first written to, by
    /// command (with bit 8 set for the second of a pair).
    others: Vec<(u16, Box<dyn Chip>)>,
    /// The sample ROMs the file's data blocks fill, by block type ($80
    /// up: $82 the YM2610's ADPCM-A).
    roms: std::collections::HashMap<u8, Vec<u8>>,
    /// What the first YM2612's DAC played.
    dac: pcm::Dac,
}

/// The chips other than the first YM2612 and SN76489 a VGM command writes
/// to: (command, header offset of the chip's clock, default clock, maker,
/// name). The maker gets the clock, the header's whole clock field (whose
/// top bits flag variants) and the file.
type Maker = fn(f64, u32, &[u8]) -> Box<dyn Chip>;
const OTHERS: &[(u8, usize, f64, Maker, &str)] = &[
    // Second chips only (the first are `Chips`' own).
    (
        0x50,
        0x0C,
        3_579_545.0,
        |c, _, _| Box::new(chips::Psg::new(c)),
        "SN76489",
    ),
    (
        0x52,
        0x2C,
        7_670_453.0,
        |c, _, _| Box::new(Ym2612Chip(Ym2612::new(c))),
        "YM2612",
    ),
    (
        0x51,
        0x10,
        3_579_545.0,
        |c, _, _| Box::new(chips::Opll::new(c)),
        "YM2413",
    ),
    (
        0x54,
        0x30,
        3_579_545.0,
        |c, _, _| Box::new(chips::Opm::new(c)),
        "YM2151",
    ),
    (
        0x55,
        0x44,
        3_993_600.0,
        |c, _, _| Box::new(chips::Opn::ym2203(c)),
        "YM2203",
    ),
    (
        0x56,
        0x48,
        7_987_200.0,
        |c, _, _| Box::new(chips::Opn::ym2608(c)),
        "YM2608",
    ),
    (
        0x58,
        0x4C,
        8_000_000.0,
        |c, _, _| Box::new(chips::Opn::ym2610(c)),
        "YM2610",
    ),
    (
        0x5A,
        0x50,
        3_579_545.0,
        |c, _, _| Box::new(chips::Opl::new(c / 72.0, 1)),
        "YM3812",
    ),
    (
        0x5B,
        0x54,
        3_579_545.0,
        |c, _, _| Box::new(chips::Opl::new(c / 72.0, 1)),
        "YM3526",
    ),
    (
        0x5C,
        0x58,
        3_579_545.0,
        |c, _, _| Box::new(chips::Opl::named("Y8950", c / 72.0, 1)),
        "Y8950",
    ),
    (
        0x5E,
        0x5C,
        14_318_180.0,
        |c, _, _| Box::new(chips::Opl::new(c / 288.0, 2)),
        "YMF262",
    ),
    (
        0xA0,
        0x74,
        1_789_772.5,
        |c, _, _| Box::new(chips::Ay::new("AY", c)),
        "AY-3-8910",
    ),
    (
        0xB3,
        0x80,
        4_194_304.0,
        |_, _, _| Box::new(chips::Dmg::new()),
        "Game Boy",
    ),
    // Bit 31 of the clock: with the FDS.
    (
        0xB4,
        0x84,
        1_789_772.0,
        |_, raw, _| {
            Box::new(NesChip::new(if raw & 0x8000_0000 != 0 {
                nesx::FDS
            } else {
                0
            }))
        },
        "NES APU",
    ),
    (
        0xB9,
        0xA4,
        3_579_545.0,
        |c, _, _| Box::new(chips::Huc::new(c)),
        "HuC6280",
    ),
    (
        0xBB,
        0xB0,
        1_789_772.0,
        |c, _, _| Box::new(chips::Pokey::new("POKEY", c)),
        "POKEY",
    ),
    // VGM clocks the SCC at half the MSX's 3.58 MHz.
    (
        0xD2,
        0x9C,
        1_789_772.0,
        |c, _, _| Box::new(chips::Scc::new(c * 2.0)),
        "K051649",
    ),
    // The interface register after its clock: its ROM's banking.
    (
        0xC0,
        0x38,
        4_000_000.0,
        |c, _, d| Box::new(pcm::SegaPcm::new(c, u32_at(d, 0x3C))),
        "SegaPCM",
    ),
    // Bit 31 of the clock: pin 7 (the rate's divider).
    (
        0xB8,
        0x98,
        1_056_000.0,
        |c, raw, _| Box::new(pcm::Okim6295::new(c, raw)),
        "OKIM6295",
    ),
    (
        0xB0,
        0x40,
        12_500_000.0,
        |c, _, _| Box::new(pcm::Rf5c::new("RF5C68", c)),
        "RF5C68",
    ),
    (
        0xB1,
        0x6C,
        12_500_000.0,
        |c, _, _| Box::new(pcm::Rf5c::new("RF5C164", c)),
        "RF5C164",
    ),
];

/// The YM2612 as a [`Chip`] (for a second one): port 1 in bit 8.
struct Ym2612Chip(Ym2612);

impl Chip for Ym2612Chip {
    fn write(&mut self, t: f64, addr: u16, data: u8) {
        self.0.write(t, (addr >> 8) as usize & 1, addr as u8, data);
    }

    fn finish(self: Box<Self>, end: f64) -> Vec<Part> {
        self.0
            .voices
            .into_iter()
            .enumerate()
            .map(|(i, v)| Part::new(format!("FM {}", i + 1), 81, v.finish(end)))
            .collect()
    }
}

/// The NES APU (and FDS), whose writes are timed, ticked at 60 Hz for the
/// counters [`Nes`] models a frame at a time.
struct NesChip {
    nes: Nes,
    next: f64,
    /// The CPU memory the file's data blocks fill ($C2): the DPCM samples.
    ram: Vec<u8>,
    /// The DMC's registers ($4010-$4013).
    dmc_regs: [u8; 4],
}

const NES_FRAME_MS: f64 = 1000.0 / 60.0988;

impl NesChip {
    fn new(flags: u8) -> NesChip {
        NesChip {
            nes: Nes::new(flags),
            next: NES_FRAME_MS,
            ram: Vec::new(),
            dmc_regs: [0; 4],
        }
    }

    fn run_to(&mut self, t: f64) {
        while self.next <= t {
            self.nes.tick(self.next);
            self.next += NES_FRAME_MS;
        }
    }
}

impl Chip for NesChip {
    fn write(&mut self, t: f64, addr: u16, data: u8) {
        self.run_to(t);
        self.nes.write(t, t, addr, data);
        // The DMC started: the bytes it fetches, from the file's memory.
        if addr == 0x4015 && data & 0x10 != 0 && !self.ram.is_empty() {
            let regs = self.dmc_regs;
            let start = 0xC000 + regs[2] as usize * 64;
            let len = regs[3] as usize * 16 + 1;
            for a in start..start + len {
                let b = self.ram.get(a).copied().unwrap_or(0);
                self.nes.dmc_read((a & 0xFFFF) as u16, b);
            }
        }
        if (0x4010..=0x4013).contains(&addr) {
            self.dmc_regs[(addr - 0x4010) as usize] = data;
        }
    }

    fn ram(&mut self, at: usize, data: &[u8]) {
        let end = (at + data.len()).min(0x10000);
        if at >= end {
            return;
        }
        if self.ram.len() < 0x10000 {
            self.ram.resize(0x10000, 0);
        }
        self.ram[at..end].copy_from_slice(&data[..end - at]);
    }

    fn samples(
        &mut self,
        _roms: &std::collections::HashMap<u8, Vec<u8>>,
    ) -> Vec<super::SampleInfo> {
        self.nes.samples()
    }

    fn finish(mut self: Box<Self>, end: f64) -> Vec<Part> {
        self.run_to(end);
        self.nes.finish(end)
    }
}

impl Chips {
    /// The chip of command `cmd` (its second, with `second`), made when
    /// first needed.
    fn chip(&mut self, d: &[u8], cmd: u8, second: bool) -> Option<&mut Box<dyn Chip>> {
        let key = cmd as u16 | if second { 0x100 } else { 0 };
        let i = match self.others.iter().position(|(c, _)| *c == key) {
            Some(i) => i,
            None => {
                let &(_, at, default, make, _) = OTHERS.iter().find(|o| o.0 == cmd)?;
                // Clocks past the end of an older, shorter header read as 0.
                let header_end = if u32_at(d, 8) >= 0x150 && u32_at(d, 0x34) != 0 {
                    0x34 + u32_at(d, 0x34) as usize
                } else {
                    0x40
                };
                let raw = if at + 4 <= header_end {
                    u32_at(d, at)
                } else {
                    0
                };
                let clock = (raw & 0x3FFF_FFFF) as f64;
                self.others
                    .push((key, make(if clock > 0.0 { clock } else { default }, raw, d)));
                self.others.len() - 1
            }
        };
        Some(&mut self.others[i].1)
    }

    /// A write to the chip of command `cmd` (its second, with `second`).
    fn other(&mut self, d: &[u8], cmd: u8, second: bool, t: f64, addr: u16, data: u8) {
        if let Some(c) = self.chip(d, cmd, second) {
            c.write(t, addr, data);
        }
    }
}

fn u32_at(d: &[u8], at: usize) -> u32 {
    d.get(at..at + 4)
        .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// Runs a VGM's commands until its end (without looping) or `max_ms`;
/// returns the time it ended at.
fn run_vgm(d: &[u8], chips: &mut Chips, max_ms: f64) -> Result<f64> {
    if !d.starts_with(b"Vgm ") {
        bail!("not a VGM file");
    }
    let version = u32_at(d, 8);
    let psg_clock = u32_at(d, 0x0C) & 0x3FFF_FFFF;
    let ym_clock = if version >= 0x110 {
        u32_at(d, 0x2C)
    } else {
        u32_at(d, 0x10)
    } & 0x3FFF_FFFF;
    chips.ym.clock = if ym_clock > 0 {
        ym_clock as f64
    } else {
        7_670_453.0
    };
    chips.psg = Sn76489::new(if psg_clock > 0 {
        psg_clock as f64
    } else {
        3_579_545.0
    });
    let mut pos = if version >= 0x150 && u32_at(d, 0x34) != 0 {
        0x34 + u32_at(d, 0x34) as usize
    } else {
        0x40
    };
    let mut samples = 0u64;
    let ms = |s: u64| s as f64 * 1000.0 / VGM_RATE;
    while pos < d.len() && ms(samples) < max_ms {
        let t = ms(samples);
        let op = d[pos];
        let arg = |i: usize| d.get(pos + i).copied().unwrap_or(0);
        let len = match op {
            0x50 => {
                chips.psg.write(t, arg(1), &mut chips.drums);
                2
            }
            // The second SN76489.
            0x30 => {
                chips.other(d, 0x50, true, t, 0, arg(1));
                2
            }
            0x52 | 0x53 => {
                chips.ym.write(t, (op - 0x52) as usize, arg(1), arg(2));
                if op == 0x52 && arg(1) == 0x2A {
                    chips.dac.direct(t, arg(2));
                }
                3
            }
            // RF5C68, RF5C164 and OKIM6295 registers: bit 7 of the
            // register picks the second chip.
            0xB0 | 0xB1 | 0xB8 => {
                let reg = arg(1);
                chips.other(d, op, reg & 0x80 != 0, t, (reg & 0x7F) as u16, arg(2));
                3
            }
            // SegaPCM's memory: bit 15 of the address picks the second.
            0xC0 => {
                let at = u16::from_le_bytes([arg(1), arg(2)]);
                chips.other(d, op, at & 0x8000 != 0, t, at & 0x7FFF, arg(3));
                4
            }
            // RF5C68 and RF5C164 wave RAM, in the bank chosen.
            0xC1 | 0xC2 => {
                let at = u16::from_le_bytes([arg(1), arg(2)]) & 0xFFF;
                let cmd = if op == 0xC1 { 0xB0 } else { 0xB1 };
                chips.other(d, cmd, false, t, pcm::RF5C_MEM | at, arg(3));
                4
            }
            // A chip of one register bank, or two (ports 0 and 1: two
            // commands); the second chip of a pair by command $A1-$AF.
            0x51..=0x5F | 0xA1..=0xAF => {
                let second = op >= 0xA0;
                let base = op & 0x5F | 0x50;
                let (cmd, port) = match base {
                    0x52 | 0x53 => (0x52, base - 0x52),
                    0x56 | 0x57 => (0x56, base - 0x56),
                    0x58 | 0x59 => (0x58, base - 0x58),
                    0x5E | 0x5F => (0x5E, base - 0x5E),
                    b => (b, 0),
                };
                if second || cmd != 0x52 {
                    chips.other(
                        d,
                        cmd,
                        second,
                        t,
                        (port as u16) << 8 | arg(1) as u16,
                        arg(2),
                    );
                }
                3
            }
            // Register, data: bit 7 of the register picks the second chip.
            0xA0 | 0xB3 | 0xB9 | 0xBB => {
                let reg = arg(1);
                chips.other(d, op, reg & 0x80 != 0, t, (reg & 0x7F) as u16, arg(2));
                3
            }
            // NES APU: $4000-$401F, then the FDS's $4080-$409E, and $4023.
            0xB4 => {
                let reg = arg(1) & 0x7F;
                let addr = match reg {
                    0x00..=0x1F => 0x4000 + reg as u16,
                    0x20..=0x3E => 0x4080 + (reg - 0x20) as u16,
                    _ => 0x4023,
                };
                chips.other(d, op, arg(1) & 0x80 != 0, t, addr, arg(2));
                3
            }
            // K051649 (SCC): port (wave, period, volume, enable), register.
            0xD2 => {
                let (port, reg) = (arg(1) & 0x7F, arg(2) as u16);
                let addr = match port {
                    0 => Some(reg & 0x7F),
                    1 => Some(0x80 + reg.min(9)),
                    2 => Some(0x8A + reg.min(4)),
                    3 => Some(0x8F),
                    _ => None,
                };
                if let Some(a) = addr {
                    chips.other(d, op, arg(1) & 0x80 != 0, t, a, arg(3));
                }
                4
            }
            0x61 => {
                samples += u16::from_le_bytes([arg(1), arg(2)]) as u64;
                3
            }
            0x62 => {
                samples += 735;
                1
            }
            0x63 => {
                samples += 882;
                1
            }
            0x66 => break,
            0x67 => {
                let raw_size = u32_at(d, pos + 3);
                let size = (raw_size & 0x7FFF_FFFF) as usize;
                // Bit 31 of the size: for the second chip of a pair.
                let second = raw_size & 0x8000_0000 != 0;
                let kind = arg(2);
                let body = d.get(pos + 7..(pos + 7 + size).min(d.len())).unwrap_or(&[]);
                match kind {
                    // The YM2612's PCM bank.
                    0x00..=0x3F => chips.dac.block(kind, body),
                    // RAM: RF5C68, RF5C164, the NES APU's (16-bit start).
                    0xC0..=0xC2 if body.len() > 2 => {
                        let at = u16::from_le_bytes([body[0], body[1]]) as usize;
                        let cmd = [0xB0, 0xB1, 0xB4][(kind - 0xC0) as usize];
                        if let Some(c) = chips.chip(d, cmd, second) {
                            c.ram(at, &body[2..]);
                        }
                    }
                    _ => {}
                }
                // A piece of a sample ROM: its whole size, where this
                // piece goes, then the piece.
                if (0x80..0xC0).contains(&kind) && size > 8 && !second {
                    let total = (u32_at(d, pos + 7) as usize).min(1 << 25);
                    let at = u32_at(d, pos + 11) as usize;
                    let end = (pos + 7 + size).min(d.len());
                    let piece = d.get(pos + 15..end).unwrap_or(&[]);
                    let rom = chips.roms.entry(kind).or_default();
                    let need = total.max(at.saturating_add(piece.len())).min(1 << 25);
                    if rom.len() < need {
                        rom.resize(need, 0);
                    }
                    if at < rom.len() {
                        let n = piece.len().min(rom.len() - at);
                        rom[at..at + n].copy_from_slice(&piece[..n]);
                    }
                }
                7 + size
            }
            0x68 => 12,
            0x70..=0x7F => {
                samples += (op & 15) as u64 + 1;
                1
            }
            0x80..=0x8F => {
                chips.dac.bank_write(t);
                samples += (op & 15) as u64;
                1
            }
            0x90..=0x95 => {
                let len = match op {
                    0x92 => 6,
                    0x93 => 11,
                    0x94 => 2,
                    _ => 5,
                };
                let a = d.get(pos + 1..(pos + len).min(d.len())).unwrap_or(&[]);
                chips.dac.stream(t, op, a);
                len
            }
            0xE0 => {
                chips.dac.seek(t, u32_at(d, pos + 1) as usize);
                5
            }
            0x31..=0x3F | 0x4F => 2,
            0x40..=0x4E | 0xB2 | 0xB5..=0xB7 | 0xBA | 0xBC..=0xBF => 3,
            0xC3..=0xDF => 4,
            0xE1..=0xFF => 5,
            _ => 1,
        };
        pos += len;
    }
    Ok(ms(samples))
}

/// GYM: YM2612 and PSG writes, with a wait for each 60 Hz frame.
fn run_gym(d: &[u8], chips: &mut Chips, max_ms: f64) -> Result<f64> {
    let mut pos = 0;
    if d.starts_with(b"GYMX") {
        // The header's last fields: loop start, and the unpacked size of a
        // packed file.
        if u32_at(d, 0x1A8) != 0 {
            bail!("packed GYM files aren't supported");
        }
        pos = 0x1AC;
    }
    chips.ym.clock = 7_670_453.0;
    chips.psg = Sn76489::new(3_579_545.0);
    chips.dac.frame_ms = 1000.0 / 60.0;
    let mut frames = 0u64;
    let ms = |f: u64| f as f64 * 1000.0 / 60.0;
    while pos < d.len() && ms(frames) < max_ms {
        let t = ms(frames);
        let arg = |i: usize| d.get(pos + i).copied().unwrap_or(0);
        pos += match d[pos] {
            0 => {
                frames += 1;
                1
            }
            1 | 2 => {
                chips.ym.write(t, (d[pos] - 1) as usize, arg(1), arg(2));
                if d[pos] == 1 && arg(1) == 0x2A {
                    chips.dac.direct(t, arg(2));
                }
                3
            }
            3 => {
                chips.psg.write(t, arg(1), &mut chips.drums);
                2
            }
            _ => 1,
        };
    }
    Ok(ms(frames))
}

pub fn transcribe(loc: &Location, max_ms: Option<u64>) -> Result<Transcription> {
    let data = crate::decode::gme::load(loc)?;
    let mut chips = Chips {
        ym: Ym2612::default(),
        psg: Sn76489::new(3_579_545.0),
        drums: Drums::default(),
        others: Vec::new(),
        roms: Default::default(),
        dac: Default::default(),
    };
    let max = max_ms.map_or(f64::INFINITY, |m| m as f64);
    let gym = crate::formats::extension(&loc.name()) == "gym";
    let end = if gym {
        run_gym(&data, &mut chips, max)?
    } else {
        run_vgm(&data, &mut chips, max)?
    };
    let Chips {
        ym,
        psg,
        drums,
        others,
        roms,
        mut dac,
    } = chips;
    dac.finish(end);
    let (mut samples, dac_drums) = dac.samples();
    let mut parts = Vec::new();
    for (i, v) in ym.voices.into_iter().enumerate() {
        parts.push(Part::new(format!("FM {}", i + 1), 81, v.finish(end)));
    }
    let fm_used = parts.iter().any(|p| !p.notes.is_empty());
    for (i, v) in psg.voices.into_iter().enumerate() {
        parts.push(Part::new(format!("PSG {}", i + 1), 80, v.finish(end)));
    }
    parts.push(Part::drums("Drums (PSG noise)", drums.finish()));
    if !dac_drums.is_empty() {
        parts.push(Part::drums("Drums (DAC)", dac_drums));
    }
    let sega = parts.iter().any(|p| !p.notes.is_empty());
    let mut names: Vec<&str> = Vec::new();
    for (key, mut c) in others {
        let name = OTHERS
            .iter()
            .find(|o| o.0 as u16 == key & 0xFF)
            .map_or("?", |o| o.4);
        if !names.contains(&name) {
            names.push(name);
        }
        if key & 0x100 == 0 {
            let n = samples.len();
            samples.extend(c.samples(&roms).into_iter().map(|mut s| {
                s.srcn = (s.srcn as usize + n).min(255) as u8;
                s
            }));
        }
        let mut more = c.finish(end);
        if key & 0x100 != 0 {
            for p in &mut more {
                p.name += " #2";
            }
        }
        parts.extend(more);
    }
    let mut t = Transcription {
        system: if !names.is_empty() && !sega {
            format!("VGM ({})", names.join(", "))
        } else if fm_used || !names.is_empty() {
            "Sega Genesis / Mega Drive".into()
        } else {
            "Sega".into()
        },
        parts,
        samples,
        ..Default::default()
    };
    if ym.dac && !dac.used() {
        t.notes
            .push("FM 6 plays samples (DAC) at times: those aren't read as notes.".into());
    }
    Ok(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vgm(cmds: &[u8]) -> Vec<u8> {
        let mut d = vec![0u8; 0x40];
        d[..4].copy_from_slice(b"Vgm ");
        d[8..12].copy_from_slice(&0x150u32.to_le_bytes());
        d[0x0C..0x10].copy_from_slice(&3_579_545u32.to_le_bytes());
        d[0x2C..0x30].copy_from_slice(&7_670_453u32.to_le_bytes());
        d[0x34..0x38].copy_from_slice(&0x0Cu32.to_le_bytes());
        d.extend_from_slice(cmds);
        d.push(0x66);
        d
    }

    fn chips() -> Chips {
        Chips {
            ym: Ym2612::default(),
            psg: Sn76489::new(3_579_545.0),
            drums: Drums::default(),
            others: Vec::new(),
            roms: Default::default(),
            dac: Default::default(),
        }
    }

    #[test]
    fn reads_other_chips() {
        // A YM2151 note: A4 for 22050 samples.
        let d = vgm(&[
            0x54, 0x28, 0x4A, 0x54, 0x08, 0x78, 0x61, 0x22, 0x56, 0x54, 0x08, 0x00,
        ]);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.vgm");
        std::fs::write(&path, d).unwrap();
        let t = transcribe(&crate::vfs::Location::Fs(path), None).unwrap();
        assert_eq!(t.system, "VGM (YM2151)");
        let notes = &t.parts.iter().find(|p| !p.notes.is_empty()).unwrap().notes;
        assert_eq!((notes[0].key, notes[0].dur_ms.round()), (69, 500.0));
    }

    #[test]
    fn reads_fm_notes() {
        // Channel 1: A4 (block 4, fnum 1084), keyed on for 22050 samples
        // (500 ms), then C5 (fnum 1289) legato-free after a key-off.
        let d = vgm(&[
            0x52, 0xA4, 0x24, 0x52, 0xA0, 0x3C, // fnum 0x43C = 1084, block 4
            0x52, 0x28, 0xF0, // key on, all operators
            0x61, 0x22, 0x56, // wait 22050
            0x52, 0x28, 0x00, // key off
            0x52, 0xA4, 0x25, 0x52, 0xA0, 0x09, // fnum 0x509 = 1289
            0x52, 0x28, 0xF0, 0x62, 0x52, 0x28, 0x00,
        ]);
        let mut c = chips();
        let end = run_vgm(&d, &mut c, f64::INFINITY).unwrap();
        let notes = std::mem::take(&mut c.ym.voices[0]).finish(end);
        let got: Vec<_> = notes.iter().map(|n| (n.key, n.start_ms.round())).collect();
        assert_eq!(got, vec![(69, 0.0), (72, 500.0)]);
        assert!((notes[1].dur_ms - 735.0 * 1000.0 / 44100.0).abs() < 0.01);
    }

    #[test]
    fn reads_psg_notes() {
        // Tone 0 at period 254 (440.4 Hz), volume up, then down, then up.
        let d = vgm(&[
            0x50, 0x8E, 0x50, 0x0F, // period 0xFE
            0x50, 0x90, 0x62, // volume 0 (loudest)
            0x50, 0x94, 0x62, // softer: same note
            0x50, 0x90, 0x62, // a new attack
            0x50, 0x9F, 0x62, // silent
        ]);
        let mut c = chips();
        let end = run_vgm(&d, &mut c, f64::INFINITY).unwrap();
        let notes = std::mem::take(&mut c.psg.voices[0]).finish(end);
        assert_eq!(notes.len(), 2);
        assert!(notes.iter().all(|n| n.key == 69));
    }

    fn run(cmds: &[u8]) -> Transcription {
        crate::notes::transcribe_bytes("t.vgm", &vgm(cmds), None, 10_000)
    }

    fn keys(t: &Transcription, name: &str) -> Vec<u8> {
        crate::notes::part(t, name)
            .notes
            .iter()
            .map(|n| n.key)
            .collect()
    }

    #[test]
    fn reads_the_ym2610_fm_ssg_and_samples() {
        let t = run(&[
            // FM channel 2: block 4, fnum 1038 (440 Hz at 8 MHz / 144).
            0x58, 0xA5, 0x24, 0x58, 0xA1, 0x0E, 0x58, 0x28, 0xF1,
            // SSG A: period 142 at 1 MHz.
            0x58, 0x00, 142, 0x58, 0x07, 0x3E, 0x58, 0x08, 15,
            // An ADPCM-A sample on channel 1.
            0x59, 0x10, 5, 0x59, 0x18, 0, 0x59, 0x08, 0x1F, 0x59, 0x00, 0x01, 0x61, 0x22,
            0x56, // 500 ms
            0x58, 0x28, 0x01, 0x58, 0x08, 0,
        ]);
        assert_eq!(t.system, "VGM (YM2610)");
        assert_eq!(keys(&t, "FM 2"), vec![69]);
        assert_eq!(keys(&t, "SSG A"), vec![69]);
        assert_eq!(crate::notes::part(&t, "Drums (ADPCM-A)").notes.len(), 1);
    }

    #[test]
    fn rips_the_ym2610_adpcm_a_samples() {
        // A data block: 512 bytes of ADPCM-A ROM, at 0.
        let mut cmds = vec![0x67, 0x66, 0x82];
        cmds.extend((8u32 + 512).to_le_bytes());
        cmds.extend(512u32.to_le_bytes());
        cmds.extend(0u32.to_le_bytes());
        let mut x = 7u32;
        cmds.extend((0..512).map(|_| {
            x = x.wrapping_mul(1103515245).wrapping_add(12345);
            (x >> 16) as u8
        }));
        // Played twice on channel 1: from 0 to the end of the second page.
        for _ in 0..2 {
            cmds.extend([0x59, 0x10, 0, 0x59, 0x18, 0, 0x59, 0x20, 1, 0x59, 0x28, 0]);
            cmds.extend([0x59, 0x08, 0x1F, 0x59, 0x00, 0x01, 0x61, 0x22, 0x56]);
        }
        let t = run(&cmds);
        assert_eq!(t.samples.len(), 1);
        let s = &t.samples[0];
        assert_eq!(s.uses, 2);
        let pcm = s.pcm.as_ref().unwrap();
        assert_eq!(pcm.pcm.len(), 1024);
        assert!((pcm.rate - 8_000_000.0 / 432.0).abs() < 1.0, "{}", pcm.rate);
        assert!(pcm.pcm.iter().any(|x| x.abs() > 0.01));
    }

    /// A data block of `kind` holding `body`.
    fn block(kind: u8, body: &[u8]) -> Vec<u8> {
        let mut v = vec![0x67, 0x66, kind];
        v.extend((body.len() as u32).to_le_bytes());
        v.extend_from_slice(body);
        v
    }

    /// A ROM data block: its size, where the piece goes (0), the piece.
    fn rom_block(kind: u8, rom: &[u8]) -> Vec<u8> {
        let mut body = (rom.len() as u32).to_le_bytes().to_vec();
        body.extend(0u32.to_le_bytes());
        body.extend_from_slice(rom);
        block(kind, &body)
    }

    /// A decaying tone, unsigned 8-bit.
    fn tone(n: usize) -> Vec<u8> {
        (0..n)
            .map(|i| (128.0 + 100.0 * (i as f64 * 0.37).sin() * (1.0 - i as f64 / n as f64)) as u8)
            .collect()
    }

    fn only_sample(t: &Transcription) -> crate::notes::SampleInfo {
        assert_eq!(t.samples.len(), 1, "{:?}", t.samples);
        t.samples[0].clone()
    }

    #[test]
    fn rips_the_genesis_dac_from_the_pcm_bank() {
        let mut cmds = block(0x00, &tone(600));
        for _ in 0..3 {
            cmds.extend([0xE0, 0, 0, 0, 0]);
            // A byte every 4 samples: 11025 Hz.
            cmds.extend(std::iter::repeat_n(0x84, 600));
            cmds.extend([0x61, 0x44, 0x22]);
        }
        let t = run(&cmds);
        let s = only_sample(&t);
        assert_eq!((s.uses, s.len), (3, 600));
        assert!((s.pcm.as_ref().unwrap().rate - 11_025.0).abs() < 20.0);
    }

    #[test]
    fn rips_segapcm_okim6295_and_rf5c164_samples() {
        let mut rom = vec![0x80u8; 0x400];
        rom[0x100..0x300].copy_from_slice(&tone(0x200));
        let mut cmds = rom_block(0x80, &rom);
        // Channel 0: from $0100 to the end of page 2, rate $80; key on.
        for (r, v) in [
            (0x86u16, 3u8),
            (0x84, 0),
            (0x85, 1),
            (0x06, 2),
            (0x07, 0x80),
            (0x86, 2),
        ] {
            cmds.extend([0xC0, r as u8, (r >> 8) as u8, v]);
        }
        cmds.extend([0x62]);
        let s = only_sample(&run(&cmds));
        assert_eq!(s.len, 0x200);
        assert_eq!(s.pcm.as_ref().unwrap().rate, 4_000_000.0 / 256.0);

        // OKIM6295: phrase 1 ($400-$5FF) on channel 1.
        let mut rom = vec![0u8; 0x800];
        rom[8..14].copy_from_slice(&[0, 0x04, 0x00, 0, 0x05, 0xFF]);
        for (i, b) in rom[0x400..0x600].iter_mut().enumerate() {
            *b = if i % 8 < 4 { 0x75 } else { 0xFB };
        }
        let mut cmds = rom_block(0x8B, &rom);
        cmds.extend([0xB8, 0, 0x81, 0xB8, 0, 0x10, 0x62]);
        let t = run(&cmds);
        let s = only_sample(&t);
        assert_eq!(s.len, 0x400);
        assert_eq!(crate::notes::part(&t, "Drums (OKIM6295)").notes.len(), 1);

        // RF5C164: a sample written to bank 1 of its RAM, then played.
        let mut data: Vec<u8> = tone(300).iter().map(|&b| b & 0xFE).collect();
        data.push(0xFF);
        let mut cmds = vec![0xB1, 0x07, 0x01];
        let mut body = vec![0, 0];
        body.extend(&data);
        cmds.extend(block(0xC1, &body));
        for (r, v) in [
            (0x07u8, 0xC0u8),
            (0x06, 0x10),
            (0x02, 0),
            (0x03, 0x08),
            (0x08, 0xFE),
        ] {
            cmds.extend([0xB1, r, v]);
        }
        cmds.extend([0x62]);
        let s = only_sample(&run(&cmds));
        assert_eq!(s.len, 300);
    }

    #[test]
    fn rips_adpcm_b_and_nes_dpcm() {
        // YM2610 ADPCM-B: $100-$1FF of its ROM at delta-N $8000.
        let mut cmds = rom_block(0x83, &[0x17u8; 0x200]);
        for (r, v) in [
            (0x12u8, 1u8),
            (0x13, 0),
            (0x14, 1),
            (0x15, 0),
            (0x19, 0),
            (0x1A, 0x80),
            (0x10, 0x80),
        ] {
            cmds.extend([0x58, r, v]);
        }
        cmds.extend([0x62]);
        let s = only_sample(&run(&cmds));
        assert_eq!(s.len, 512);
        assert!((s.pcm.as_ref().unwrap().rate - 8_000_000.0 / 288.0).abs() < 1.0);

        // NES DPCM: 33 bytes at $C000, from the file's RAM block.
        let mut body = vec![0x00, 0xC0];
        body.extend((0..33).map(|i| if i % 4 < 2 { 0xFF } else { 0x00 }));
        let mut cmds = block(0xC2, &body);
        for (r, v) in [(0x10u8, 0x0Fu8), (0x12, 0), (0x13, 2), (0x15, 0x10)] {
            cmds.extend([0xB4, r, v]);
        }
        cmds.extend([0x62]);
        let s = only_sample(&run(&cmds));
        // (And the quick fade it ends with.)
        let fade = (s.pcm.as_ref().unwrap().rate / 200.0) as usize;
        assert_eq!(s.len, 33 * 8 + fade);
    }

    #[test]
    fn reads_second_chips() {
        let t = run(&[
            0x54, 0x28, 0x4A, 0x54, 0x08, 0x78, // YM2151 1: A4
            0xA4, 0x28, 0x4E, 0xA4, 0x08, 0x78, // YM2151 2: C5
            0x61, 0x22, 0x56,
        ]);
        assert_eq!(keys(&t, "FM 1"), vec![69]);
        assert_eq!(keys(&t, "FM 1 #2"), vec![72]);
    }

    #[test]
    fn reads_the_nes_apu_and_scc() {
        let t = run(&[
            // NES pulse 1: timer 253 (440 Hz), constant volume 15.
            0xB4, 0x15, 0x01, 0xB4, 0x00, 0x3F, 0xB4, 0x02, 253, 0xB4, 0x03, 0x08,
            // SCC channel 1: period 253.
            0xD2, 1, 0, 253, 0xD2, 1, 1, 0, 0xD2, 2, 0, 15, 0xD2, 3, 0, 1, 0x61, 0x22, 0x56, 0xB4,
            0x15, 0x00, 0xD2, 3, 0, 0, 0x61, 0x22, 0x56,
        ]);
        let pulse = crate::notes::part(&t, "Pulse 1");
        assert_eq!(
            pulse.notes.iter().map(|n| n.key).collect::<Vec<_>>(),
            vec![69]
        );
        // Seen at the first 60 Hz tick, ended at the one after the write.
        assert!(
            (pulse.notes[0].dur_ms - 500.0).abs() < 17.0,
            "{:?}",
            pulse.notes
        );
        let scc = crate::notes::part(&t, "SCC 1");
        assert_eq!(
            scc.notes.iter().map(|n| n.key).collect::<Vec<_>>(),
            vec![69]
        );
        assert_eq!(scc.notes[0].dur_ms.round(), 500.0);
    }
}
