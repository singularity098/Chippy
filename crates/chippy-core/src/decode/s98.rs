//! S98: register logs of Japanese computers' sound chips (the PC-98's and
//! PC-88's YM2608 and YM2203 above all, also the X1's YM2151, the MSX's
//! chips...), played through ymfm ([`super::ymchips`]).
//!
//! The format: a header ("S98" and a version digit, the tick length, where
//! the tags, the log and its loop start), the chips (from version 3; before,
//! one YM2608), then the log: `dd rr vv` writes `vv` to register `rr` of chip
//! `dd / 2`, port `dd & 1`; `FF` waits a tick, `FE n` waits `n + 2` ticks
//! (`n` in 7-bit groups, low first), `FD` ends (or loops).

use anyhow::{bail, Result};

use super::reglog::{lengths, Log, LogEngine, Op};
use super::timed::Timed;
use super::ymchips::{Board, Kind};
use super::{DecodeOptions, SubTrack};
use crate::meta::TrackMeta;
use crate::roms;
use crate::vfs::Location;
use ymfm_sys as ffi;

/// The PC-98's YM2608 clock, the chip a log without a list plays on.
const OPNA_CLOCK: u32 = 7_987_200;

struct Device {
    kind: Kind,
    clock: u32,
}

pub struct S98 {
    version: u8,
    /// Seconds per tick: `num / den`.
    num: u32,
    den: u32,
    tags: usize,
    data: usize,
    /// Where the log loops back to (0: it doesn't).
    looped: usize,
    devices: Vec<Device>,
}

fn u32_at(d: &[u8], at: usize) -> u32 {
    d.get(at..at + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .unwrap_or(0)
}

/// S98's chip numbers.
fn kind_of(t: u32) -> Option<Kind> {
    Some(match t {
        1 | 15 => Kind::Ym(ffi::YM2149), // YM2149, AY-3-8910
        2 => Kind::Ym(ffi::YM2203),
        3 => Kind::Ym(ffi::YM2612),
        4 => Kind::Ym(ffi::YM2608),
        5 => Kind::Ym(ffi::YM2151),
        6 => Kind::Ym(ffi::YM2413),
        7 => Kind::Ym(ffi::YM3526),
        8 => Kind::Ym(ffi::YM3812),
        9 => Kind::Ym(ffi::YMF262),
        16 => Kind::Sn76489,
        _ => return None,
    })
}

fn parse(d: &[u8]) -> Result<S98> {
    if d.len() < 0x20 || &d[..3] != b"S98" || !matches!(d[3], b'0'..=b'3') {
        bail!("not an S98 file");
    }
    let version = d[3] - b'0';
    let num = match u32_at(d, 4) {
        0 => 10,
        n => n,
    };
    let den = match u32_at(d, 8) {
        0 => 1000,
        n => n,
    };
    if u32_at(d, 0x0c) != 0 {
        bail!("compressed S98 files aren't supported");
    }
    let data = u32_at(d, 0x14) as usize;
    if data >= d.len() {
        bail!("S98 log out of the file");
    }
    let mut devices = Vec::new();
    if version >= 2 {
        // Version 3 counts its chips; version 2 lists them up to a zero.
        let count = if version == 3 {
            u32_at(d, 0x1c) as usize
        } else {
            64
        };
        for i in 0..count {
            let at = 0x20 + i * 16;
            if at + 16 > data {
                break;
            }
            let t = u32_at(d, at);
            if t == 0 && version == 2 {
                break;
            }
            match kind_of(t) {
                Some(kind) => devices.push(Device {
                    kind,
                    clock: u32_at(d, at + 4),
                }),
                None => bail!("S98 chip type {t} isn't supported"),
            }
        }
    }
    if devices.is_empty() {
        devices.push(Device {
            kind: Kind::Ym(ffi::YM2608),
            clock: OPNA_CLOCK,
        });
    }
    let looped = u32_at(d, 0x18) as usize;
    Ok(S98 {
        version,
        num,
        den,
        tags: u32_at(d, 0x10) as usize,
        data,
        looped: if looped >= data && looped < d.len() {
            looped
        } else {
            0
        },
        devices,
    })
}

/// Reads the step at `*pos`, moving past it.
fn next(d: &[u8], pos: &mut usize, chips: usize) -> Op {
    let Some(&c) = d.get(*pos) else {
        return Op::End;
    };
    *pos += 1;
    match c {
        0xff => Op::Wait(1),
        0xfe => {
            let (mut n, mut shift) = (0u64, 0);
            while let Some(&b) = d.get(*pos) {
                *pos += 1;
                n |= ((b & 0x7f) as u64) << shift;
                shift += 7;
                if b & 0x80 == 0 || shift > 56 {
                    break;
                }
            }
            Op::Wait(n + 2)
        }
        0xfd => Op::End,
        c if ((c >> 1) as usize) < chips => match d.get(*pos..*pos + 2) {
            Some(&[reg, val]) => {
                *pos += 2;
                Op::Write {
                    chip: (c >> 1) as usize,
                    port: (c & 1) as u32,
                    reg,
                    val,
                }
            }
            _ => Op::End,
        },
        _ => Op::End,
    }
}

impl Log for S98 {
    fn tick(&self) -> (u64, u64) {
        (self.num as u64, self.den as u64)
    }
    fn start(&self) -> usize {
        self.data
    }
    fn loop_start(&self) -> Option<usize> {
        (self.looped != 0).then_some(self.looped)
    }
    fn next(&mut self, d: &[u8], pos: &mut usize) -> Op {
        next(d, pos, self.devices.len())
    }
}

pub type S98Engine = LogEngine<S98>;

pub fn open(loc: &Location, opts: &DecodeOptions) -> Result<Timed<S98Engine>> {
    let data = loc.read()?;
    let mut h = parse(&data)?;
    let mut board = Board::new(opts.sample_rate);
    for dev in &h.devices {
        let i = board.add(dev.kind, dev.clock)?;
        if dev.kind == Kind::Ym(ffi::YM2608) {
            if let Some(rom) = roms::find(&roms::YM2608_RHYTHM, loc) {
                board.set_rom(i, ffi::ADPCM_A, rom);
            }
        }
    }
    let (length, fade) = lengths(&mut h, &data, opts);
    Ok(Timed::new(LogEngine::new(data, h, board), length, fade))
}

pub fn track_list(loc: &Location, opts: &DecodeOptions) -> Result<Vec<SubTrack>> {
    let m = meta(loc, opts)?;
    Ok(vec![SubTrack {
        index: 0,
        title: m.title,
        length_ms: m.length_ms,
    }])
}

/// Text in Shift-JIS (S98's own), or UTF-8 when it says so or reads as it.
fn text(b: &[u8]) -> String {
    if let Some(rest) = b.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    if let Ok(s) = std::str::from_utf8(b) {
        return s.to_string();
    }
    encoding_rs::SHIFT_JIS.decode(b).0.into_owned()
}

pub fn meta(loc: &Location, opts: &DecodeOptions) -> Result<TrackMeta> {
    let d = loc.read()?;
    let mut h = parse(&d)?;
    let mut m = TrackMeta {
        format: format!("S98 v{}", h.version),
        channels: Some(2),
        ..Default::default()
    };
    let (length, fade) = lengths(&mut h, &d, opts);
    m.length_ms = Some(length + fade);
    if h.tags != 0 && h.tags < d.len() {
        let raw = &d[h.tags..];
        let raw = &raw[..raw.iter().position(|&b| b == 0).unwrap_or(raw.len())];
        if let Some(body) = raw.strip_prefix(b"[S98]") {
            for line in text(body).split('\n') {
                let Some((k, v)) = line.split_once('=') else {
                    continue;
                };
                let v = v.trim().to_string();
                match k.trim().to_lowercase().as_str() {
                    "title" => m.title = v,
                    "artist" => m.artist = v,
                    "game" => m.album = v,
                    "year" => m.year = v,
                    "genre" => m.genre = v,
                    "comment" => m.comment = v,
                    "copyright" => m.copyright = v,
                    "s98by" => m.dumper = v,
                    "system" => m.system = v,
                    _ => {}
                }
            }
        } else {
            m.title = text(raw).trim().to_string();
        }
    }
    if m.system.is_empty() {
        m.system = h
            .devices
            .iter()
            .map(|dev| dev.kind.name())
            .collect::<Vec<_>>()
            .join(" + ");
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A version 3 S98 on one YM2203 at 3.9936 MHz: an SSG tone, a second
    /// of waits (100 ticks of 10 ms), then a loop of 50 ticks.
    fn tone_s98() -> Vec<u8> {
        let mut d = vec![0u8; 0x30];
        d[..4].copy_from_slice(b"S983");
        d[0x14..0x18].copy_from_slice(&0x30u32.to_le_bytes());
        d[0x1c..0x20].copy_from_slice(&1u32.to_le_bytes());
        d[0x20..0x24].copy_from_slice(&2u32.to_le_bytes());
        d[0x24..0x28].copy_from_slice(&3_993_600u32.to_le_bytes());
        for (r, v) in [(0x00u8, 0x1cu8), (0x01, 0x01), (0x07, 0x3e), (0x08, 0x0f)] {
            d.extend([0x00, r, v]);
        }
        d.extend([0xfe, 98]); // 100 ticks
        let looped = d.len() as u32;
        d.extend([0xfe, 48]); // 50 ticks
        d.push(0xfd);
        d[0x18..0x1c].copy_from_slice(&looped.to_le_bytes());
        let tags = d.len() as u32;
        d[0x10..0x14].copy_from_slice(&tags.to_le_bytes());
        d.extend(b"[S98]\xef\xbb\xbftitle=Opening\ngame=Test\n\0");
        d
    }

    #[test]
    fn plays_a_tone_and_loops() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.s98");
        std::fs::write(&p, tone_s98()).unwrap();
        let loc = Location::Fs(p);
        let opts = DecodeOptions {
            sample_rate: 44_100,
            loops: 2.0,
            fade_ms: 1000,
            ..Default::default()
        };
        let m = meta(&loc, &opts).unwrap();
        assert_eq!((m.title.as_str(), m.album.as_str()), ("Opening", "Test"));
        // 1 s of intro, the 0.5 s loop twice, then the fade.
        assert_eq!(m.length_ms, Some(3000));
        let mut d = open(&loc, &opts).unwrap();
        use super::super::Decoder;
        let mut out = vec![0f32; 44_100 * 2];
        assert_eq!(d.read(&mut out).unwrap(), 44_100);
        let hz = crate::decode::testing::pitch(&out, 44_100);
        assert!((hz - 440.0).abs() < 10.0, "{hz} Hz");
        let mut total = 44_100;
        while let Ok(n @ 1..) = d.read(&mut out) {
            total += n;
        }
        assert_eq!(total, 44_100 * 3);
    }

    #[test]
    fn version_1_titles_are_shift_jis() {
        let mut d = vec![0u8; 0x80];
        d[..4].copy_from_slice(b"S981");
        d[0x10..0x14].copy_from_slice(&0x40u32.to_le_bytes());
        d[0x14..0x18].copy_from_slice(&0x80u32.to_le_bytes());
        // "オープニング" in Shift-JIS.
        let title = [
            0x83, 0x49, 0x81, 0x5b, 0x83, 0x76, 0x83, 0x6a, 0x83, 0x93, 0x83, 0x4f,
        ];
        d[0x40..0x40 + title.len()].copy_from_slice(&title);
        d.extend([0xff, 0xfd]);
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.s98");
        std::fs::write(&p, d).unwrap();
        let m = meta(&Location::Fs(p), &DecodeOptions::default()).unwrap();
        assert_eq!(m.title, "オープニング");
        assert_eq!(m.system, "YM2608 (OPNA)");
    }
}
