//! VGMs of chips Game Music Emu doesn't have: the YM2203 (OPN), YM2608
//! (OPNA), YM2610 (OPNB) and AY-3-8910 (PC-88 and PC-98, Neo Geo, MSX,
//! arcade boards...), played through ymfm ([`super::ymchips`]) with
//! whatever else the log names (SN76489, YM2612, YM2151, YM2413, OPL).
//! VGMs only of the AdLib's chips go to AdPlug, the rest to GME.

use anyhow::{bail, Result};
use std::io::Read;
use std::sync::Arc;

use super::reglog::{lengths, Log, LogEngine, Op};
use super::timed::Timed;
use super::ymchips::{Board, Kind};
use super::DecodeOptions;
use crate::meta::TrackMeta;
use crate::roms;
use crate::vfs::Location;
use ymfm_sys as ffi;

/// The chips: header offset of the clock, and the chip.
const CHIPS: &[(usize, Kind)] = &[
    (0x0c, Kind::Sn76489),
    (0x10, Kind::Ym(ffi::YM2413)),
    (0x2c, Kind::Ym(ffi::YM2612)),
    (0x30, Kind::Ym(ffi::YM2151)),
    (0x44, Kind::Ym(ffi::YM2203)),
    (0x48, Kind::Ym(ffi::YM2608)),
    (0x4c, Kind::Ym(ffi::YM2610)),
    (0x50, Kind::Ym(ffi::YM3812)),
    (0x54, Kind::Ym(ffi::YM3526)),
    (0x58, Kind::Ym(ffi::Y8950)),
    (0x5c, Kind::Ym(ffi::YMF262)),
    (0x74, Kind::Ym(ffi::YM2149)),
];

/// The chips that send a VGM here rather than to GME.
const OURS: &[usize] = &[0x44, 0x48, 0x4c, 0x74];

/// A gzipped VGM (VGZ) unpacked.
fn unpack(d: &[u8]) -> Vec<u8> {
    if d.starts_with(&[0x1f, 0x8b]) {
        let mut out = Vec::new();
        if flate2::read::GzDecoder::new(d)
            .read_to_end(&mut out)
            .is_ok()
        {
            return out;
        }
    }
    d.to_vec()
}

/// A header field: 0 past the header's end (where the log starts).
fn field(d: &[u8], at: usize, data: usize) -> u32 {
    if at + 4 > data {
        return 0;
    }
    d.get(at..at + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .unwrap_or(0)
}

fn data_start(d: &[u8]) -> usize {
    let version = field(d, 0x08, 0x40);
    let rel = field(d, 0x34, 0x40) as usize;
    if version < 0x150 || rel == 0 {
        0x40
    } else {
        0x34 + rel
    }
}

/// Whether a VGM (or VGZ) uses a chip only this player has.
pub fn is_ours(d: &[u8]) -> bool {
    let mut head = vec![0u8; 0x100];
    let n = if d.starts_with(&[0x1f, 0x8b]) {
        let mut z = flate2::read::GzDecoder::new(d);
        let mut got = 0;
        while got < head.len() {
            match z.read(&mut head[got..]) {
                Ok(0) | Err(_) => break,
                Ok(k) => got += k,
            }
        }
        got
    } else {
        let n = d.len().min(head.len());
        head[..n].copy_from_slice(&d[..n]);
        n
    };
    let head = &head[..n];
    if n < 0x40 || !head.starts_with(b"Vgm ") {
        return false;
    }
    let data = data_start(head);
    OURS.iter()
        .any(|&at| field(head, at, data) & 0x3fff_ffff != 0)
}

pub struct Vgm {
    data: usize,
    /// Where the log loops back to.
    looped: Option<usize>,
    /// The chip index on the board of each (chip, second one) the header
    /// names.
    slots: Vec<(usize, bool, usize)>,
    /// YM2612 PCM: the data blocks of type 0 (start, size), taken as one
    /// after another, and where in them the next byte is.
    pcm: Vec<(usize, usize)>,
    pcm_pos: usize,
    /// A wait owed after a step that also writes (`8n`).
    owed: u64,
    gd3: usize,
    version: u32,
}

impl Vgm {
    /// The PCM byte at `pcm_pos`.
    fn pcm_byte(&self, d: &[u8]) -> Option<u8> {
        let mut at = self.pcm_pos;
        for &(start, size) in &self.pcm {
            if at < size {
                return d.get(start + at).copied();
            }
            at -= size;
        }
        None
    }

    fn slot(&self, at: usize, second: bool) -> Option<usize> {
        self.slots
            .iter()
            .find(|&&(a, s, _)| a == at && s == second)
            .map(|&(_, _, i)| i)
    }

    fn write(&self, at: usize, second: bool, port: u32, reg: u8, val: u8) -> Op {
        match self.slot(at, second) {
            Some(chip) => Op::Write {
                chip,
                port,
                reg,
                val,
            },
            None => Op::Wait(0),
        }
    }
}

/// The chip a `5x`/`Ax` command writes to, and its port.
fn chip_of(cmd: u8) -> Option<(usize, u32)> {
    Some(match cmd & 0x0f {
        0x1 => (0x10, 0),
        0x2 => (0x2c, 0),
        0x3 => (0x2c, 1),
        0x4 => (0x30, 0),
        0x5 => (0x44, 0),
        0x6 => (0x48, 0),
        0x7 => (0x48, 1),
        0x8 => (0x4c, 0),
        0x9 => (0x4c, 1),
        0xa => (0x50, 0),
        0xb => (0x54, 0),
        0xc => (0x58, 0),
        0xe => (0x5c, 0),
        0xf => (0x5c, 1),
        _ => return None,
    })
}

impl Log for Vgm {
    fn tick(&self) -> (u64, u64) {
        (1, 44_100)
    }
    fn start(&self) -> usize {
        self.data
    }
    fn loop_start(&self) -> Option<usize> {
        self.looped
    }
    fn restart(&mut self) {
        self.pcm.clear();
        self.pcm_pos = 0;
        self.owed = 0;
    }
    fn next(&mut self, d: &[u8], pos: &mut usize) -> Op {
        if self.owed > 0 {
            return Op::Wait(std::mem::take(&mut self.owed));
        }
        let Some(&c) = d.get(*pos) else {
            return Op::End;
        };
        let arg = |i: usize| d.get(*pos + 1 + i).copied().unwrap_or(0);
        let (op, len) = match c {
            0x66 => return Op::End,
            0x61 => (Op::Wait(arg(0) as u64 | (arg(1) as u64) << 8), 3),
            0x62 => (Op::Wait(735), 1),
            0x63 => (Op::Wait(882), 1),
            0x70..=0x7f => (Op::Wait((c & 0x0f) as u64 + 1), 1),
            0x50 => (self.write(0x0c, false, 0, 0, arg(0)), 2),
            0x30 => (self.write(0x0c, true, 0, 0, arg(0)), 2),
            0x4f | 0x3f => (Op::Wait(0), 2),
            0xa0 => {
                let reg = arg(0);
                (self.write(0x74, reg & 0x80 != 0, 0, reg & 0x7f, arg(1)), 3)
            }
            0x51..=0x5f | 0xa1..=0xaf => match chip_of(c) {
                Some((at, port)) => (self.write(at, c >= 0xa0, port, arg(0), arg(1)), 3),
                None => (Op::Wait(0), 3),
            },
            0x67 => {
                // 67 66 tt ss ss ss ss: a data block.
                let kind = arg(1);
                let size = u32::from_le_bytes([arg(2), arg(3), arg(4), arg(5)]);
                // The top bit: for the second chip of its kind.
                let second = size & 0x8000_0000 != 0;
                let size = (size & 0x7fff_ffff) as usize;
                let body = *pos + 7;
                *pos = body + size;
                let rom = |at: usize, second: bool, access| {
                    // ROM blocks: total size, start offset, the bytes.
                    let start = u32::from_le_bytes([
                        d.get(body + 4).copied().unwrap_or(0),
                        d.get(body + 5).copied().unwrap_or(0),
                        d.get(body + 6).copied().unwrap_or(0),
                        d.get(body + 7).copied().unwrap_or(0),
                    ]);
                    match self.slot(at, second) {
                        Some(chip) if size > 8 => Op::Memory {
                            chip,
                            access,
                            offset: start,
                            start: body + 8,
                            len: size - 8,
                        },
                        _ => Op::Wait(0),
                    }
                };
                return match kind {
                    0x00 => {
                        // Added to the ones before (unless the log has
                        // come round to one again).
                        if !self.pcm.contains(&(body, size)) {
                            self.pcm.push((body, size));
                        }
                        Op::Wait(0)
                    }
                    0x81 => rom(0x48, second, ffi::ADPCM_B),
                    0x82 => rom(0x4c, second, ffi::ADPCM_A),
                    0x83 => rom(0x4c, second, ffi::ADPCM_B),
                    0x88 => rom(0x58, second, ffi::ADPCM_B),
                    _ => Op::Wait(0),
                };
            }
            0x80..=0x8f => {
                // A YM2612 PCM byte from the data block, then a wait.
                self.owed = (c & 0x0f) as u64;
                let byte = self.pcm_byte(d).unwrap_or(0x80);
                self.pcm_pos += 1;
                (self.write(0x2c, false, 0, 0x2a, byte), 1)
            }
            0xe0 => {
                self.pcm_pos = u32::from_le_bytes([arg(0), arg(1), arg(2), arg(3)]) as usize;
                (Op::Wait(0), 5)
            }
            // DAC stream control: not followed (GME's chips' business).
            0x90 | 0x91 | 0x95 => (Op::Wait(0), 5),
            0x92 => (Op::Wait(0), 6),
            0x93 => (Op::Wait(0), 11),
            0x94 => (Op::Wait(0), 2),
            // Other commands, by their length.
            0x31..=0x3e => (Op::Wait(0), 2),
            0x40..=0x4e => (Op::Wait(0), 3),
            0xb0..=0xbf => (Op::Wait(0), 3),
            0xc0..=0xdf => (Op::Wait(0), 4),
            0xe1..=0xff => (Op::Wait(0), 5),
            _ => return Op::End,
        };
        *pos += len;
        op
    }
}

fn parse(d: &[u8], board: &mut Board) -> Result<Vgm> {
    if d.len() < 0x40 || !d.starts_with(b"Vgm ") {
        bail!("not a VGM file");
    }
    let data = data_start(d);
    if data >= d.len() {
        bail!("VGM log out of the file");
    }
    let mut slots = Vec::new();
    for &(at, kind) in CHIPS {
        let raw = field(d, at, data);
        let clock = raw & 0x3fff_ffff;
        if clock == 0 {
            continue;
        }
        let kind = match kind {
            Kind::Ym(ffi::YM2610) if raw & 0x8000_0000 != 0 => Kind::Ym(ffi::YM2610B),
            k => k,
        };
        let copies = if raw & 0x4000_0000 != 0 { 2 } else { 1 };
        for second in 0..copies {
            slots.push((at, second == 1, board.add(kind, clock)?));
        }
    }
    if slots.is_empty() {
        bail!("VGM names no chip");
    }
    let looped = match field(d, 0x1c, data) {
        0 => None,
        rel => Some(0x1c + rel as usize).filter(|&l| l >= data && l < d.len()),
    };
    let gd3 = match field(d, 0x14, data) {
        0 => 0,
        rel => 0x14 + rel as usize,
    };
    Ok(Vgm {
        data,
        looped,
        slots,
        pcm: Vec::new(),
        pcm_pos: 0,
        owed: 0,
        gd3,
        version: field(d, 0x08, data),
    })
}

pub fn open(loc: &Location, opts: &DecodeOptions) -> Result<Timed<LogEngine<Vgm>>> {
    let data = Arc::new(unpack(&loc.read()?));
    let mut board = Board::new(opts.sample_rate);
    let mut vgm = parse(&data, &mut board)?;
    if let Some(chip) = vgm.slot(0x48, false) {
        if let Some(rom) = roms::find(&roms::YM2608_RHYTHM, loc) {
            board.set_rom(chip, ffi::ADPCM_A, rom);
        }
    }
    let (length, fade) = lengths(&mut vgm, &data, opts);
    Ok(Timed::new(LogEngine::new(data, vgm, board), length, fade))
}

/// GD3's strings: UTF-16LE, each ended by a zero.
fn gd3(d: &[u8], at: usize) -> Vec<String> {
    if at == 0 || d.get(at..at + 4) != Some(b"Gd3 ") {
        return Vec::new();
    }
    let body = d.get(at + 12..).unwrap_or_default();
    let units: Vec<u16> = body
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    units
        .split(|&u| u == 0)
        .take(11)
        .map(|s| String::from_utf16_lossy(s).trim().to_string())
        .collect()
}

pub fn meta(loc: &Location, opts: &DecodeOptions) -> Result<TrackMeta> {
    let data = unpack(&loc.read()?);
    let mut board = Board::new(opts.sample_rate);
    let mut vgm = parse(&data, &mut board)?;
    let (length, fade) = lengths(&mut vgm, &data, opts);
    let tags = gd3(&data, vgm.gd3);
    // English, else Japanese.
    let tag = |i: usize| {
        let en = tags.get(i).cloned().unwrap_or_default();
        if en.is_empty() {
            tags.get(i + 1).cloned().unwrap_or_default()
        } else {
            en
        }
    };
    let chips = board
        .kinds()
        .map(Kind::name)
        .collect::<Vec<_>>()
        .join(" + ");
    let system = tag(4);
    Ok(TrackMeta {
        title: tag(0),
        album: tag(2),
        system: if system.is_empty() { chips } else { system },
        artist: tag(6),
        year: tags.get(8).cloned().unwrap_or_default(),
        dumper: tags.get(9).cloned().unwrap_or_default(),
        comment: tags.get(10).cloned().unwrap_or_default(),
        format: format!("VGM {}.{:02x}", vgm.version >> 8, vgm.version & 0xff),
        length_ms: Some(length + fade),
        channels: Some(2),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A VGM 1.51 of a YM2608 at 7.9872 MHz playing an SSG tone for a
    /// second, then looping half a second.
    fn opna_vgm() -> Vec<u8> {
        let mut d = vec![0u8; 0x80];
        d[..4].copy_from_slice(b"Vgm ");
        d[0x08..0x0c].copy_from_slice(&0x151u32.to_le_bytes());
        d[0x34..0x38].copy_from_slice(&(0x80u32 - 0x34).to_le_bytes());
        d[0x48..0x4c].copy_from_slice(&7_987_200u32.to_le_bytes());
        // SSG tone A, period 284 at the SSG's 1.9968 MHz: about 440 Hz.
        for (r, v) in [(0x00u8, 0x1cu8), (0x01, 0x01), (0x07, 0x3e), (0x08, 0x0f)] {
            d.extend([0x56, r, v]);
        }
        d.extend([0x61, 0x44, 0xac]); // 44100 samples
        let looped = d.len() as u32;
        d.extend([0x61, 0x22, 0x56]); // 22050
        d.push(0x66);
        d[0x1c..0x20].copy_from_slice(&(looped - 0x1c).to_le_bytes());
        d
    }

    #[test]
    fn opna_vgms_play_here() {
        let vgm = opna_vgm();
        assert!(is_ours(&vgm));
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.vgm");
        std::fs::write(&p, &vgm).unwrap();
        let loc = Location::Fs(p);
        let opts = DecodeOptions {
            sample_rate: 44_100,
            loops: 2.0,
            fade_ms: 1000,
            ..Default::default()
        };
        let m = meta(&loc, &opts).unwrap();
        assert_eq!(m.length_ms, Some(3000));
        assert_eq!(m.system, "YM2608 (OPNA)");
        // Through the usual door: the extension says GME, the header says here.
        let mut d = super::super::open_decoder(&crate::vfs::TrackRef::file(loc), &opts).unwrap();
        let mut out = vec![0f32; 44_100 * 2];
        assert_eq!(d.read(&mut out).unwrap(), 44_100);
        let hz = crate::decode::testing::pitch(&out, 44_100);
        assert!((hz - 440.0).abs() < 10.0, "{hz} Hz");
    }

    #[test]
    fn data_blocks_go_to_their_chip() {
        // Two YM2610s; a block of ADPCM-A samples for each, then two PCM
        // blocks and a byte of the second one.
        let mut d = vec![0u8; 0x80];
        d[..4].copy_from_slice(b"Vgm ");
        d[0x08..0x0c].copy_from_slice(&0x151u32.to_le_bytes());
        d[0x34..0x38].copy_from_slice(&(0x80u32 - 0x34).to_le_bytes());
        d[0x4c..0x50].copy_from_slice(&(8_000_000u32 | 0x4000_0000).to_le_bytes());
        d[0x2c..0x30].copy_from_slice(&7_670_453u32.to_le_bytes());
        for second in [0u32, 0x8000_0000] {
            d.extend([0x67, 0x66, 0x82]);
            d.extend(((8 + 4) | second).to_le_bytes());
            d.extend(4u32.to_le_bytes());
            d.extend(0u32.to_le_bytes());
            d.extend([1, 2, 3, 4]);
        }
        for bytes in [[10, 11], [12, 13]] {
            d.extend([0x67, 0x66, 0x00]);
            d.extend(2u32.to_le_bytes());
            d.extend(bytes);
        }
        d.extend([0xe0, 3, 0, 0, 0, 0x80, 0x66]);
        let mut vgm = parse(&d, &mut Board::new(44_100)).unwrap();
        let (first, second) = (vgm.slot(0x4c, false), vgm.slot(0x4c, true));
        assert!(first.is_some() && second.is_some() && first != second);
        let mut pos = vgm.start();
        let (mut memory, mut pcm) = (Vec::new(), Vec::new());
        loop {
            match vgm.next(&d, &mut pos) {
                Op::Memory { chip, len, .. } => memory.push((Some(chip), len)),
                Op::Write { reg: 0x2a, val, .. } => pcm.push(val),
                Op::End => break,
                _ => {}
            }
        }
        assert_eq!(memory, [(first, 4), (second, 4)]);
        assert_eq!(pcm, [13]);
    }

    #[test]
    fn genesis_vgms_stay_with_gme() {
        let mut vgm = opna_vgm();
        vgm[0x48..0x4c].fill(0);
        vgm[0x2c..0x30].copy_from_slice(&7_670_453u32.to_le_bytes());
        assert!(!is_ours(&vgm));
    }
}
