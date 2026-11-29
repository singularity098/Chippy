//! Game Boy Advance ROMs: the songs of games using Nintendo's m4a sound
//! engine (MusicPlayer2000, known as Sappy), which most GBA games do.
//!
//! The engine is found the way saptapper (Caitsith2's GSF ripper, redone
//! by loveemu) finds it: `m4aSongNumStart` by its code, which names the
//! song table; `m4aSoundMain` and `m4aSoundInit` just before it; and
//! `m4aSoundVSync` some way before those. A small driver of Chippy's own
//! then replaces the game's start: it starts the engine and the song asked
//! for, and runs the engine every frame, as the game would. mGBA plays the
//! result, so the songs sound as they do in the game.
//!
//! Songs don't say how long they are, so their sequences are walked: a
//! song that loops plays twice through its loop (as set for vgmstream's
//! formats) and fades; one that ends stops there.

use super::gsf::GsfEngine;
use super::timed::Timed;
use super::{DecodeOptions, SubTrack};
use crate::meta::TrackMeta;
use crate::vfs::Location;
use anyhow::{anyhow, bail, Result};

const ROM_BASE: u32 = 0x0800_0000;
const ROM_MAX: usize = 32 << 20;

/// The m4a engine's functions and song table in a ROM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Engine {
    pub init: u32,
    pub select: u32,
    pub main: u32,
    pub vsync: u32,
    pub songs: u32,
    pub song_count: usize,
}

fn le32(rom: &[u8], o: usize) -> Option<u32> {
    rom.get(o..o + 4)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
}

fn le16(rom: &[u8], o: usize) -> Option<u16> {
    rom.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]))
}

/// The ROM offset a pointer into the cartridge names, if it is in `rom`.
fn offset(rom: &[u8], p: u32) -> Option<usize> {
    (ROM_BASE..ROM_BASE + ROM_MAX as u32)
        .contains(&p)
        .then(|| (p - ROM_BASE) as usize)
        .filter(|&o| o < rom.len())
}

/// `m4aSongNumStart`: shifts the song number, loads the song table and
/// player table, and calls MPlayStart. A few bytes may differ (the
/// registers and offsets the compiler chose).
const SELECT: &[u8] = &[
    0x00, 0xb5, 0x00, 0x04, 0x07, 0x4a, 0x08, 0x49, 0x40, 0x0b, 0x40, 0x18, 0x83, 0x88, 0x59, 0x00,
    0xc9, 0x18, 0x89, 0x00, 0x89, 0x18, 0x0a, 0x68, 0x01, 0x68, 0x10, 0x1c, 0x00, 0xf0,
];
/// `m4aSoundInit`'s start, in its two versions.
const INIT: &[&[u8]] = &[&[0x70, 0xb5, 0x14, 0x48], &[0xf0, 0xb5, 0x47, 0x46]];

fn find_select(rom: &[u8]) -> Option<usize> {
    (0..rom.len().saturating_sub(SELECT.len()))
        .step_by(4)
        .find(|&o| {
            let mut diff = 0;
            for (a, b) in rom[o..o + SELECT.len()].iter().zip(SELECT) {
                if a != b {
                    diff += 1;
                    if diff >= 8 {
                        return false;
                    }
                }
            }
            true
        })
}

/// The nearest place before `pos` (within `within` bytes, 4-aligned)
/// where one of `patterns` starts.
fn find_back(rom: &[u8], patterns: &[&[u8]], pos: usize, within: usize) -> Option<usize> {
    (pos.saturating_sub(within)..pos)
        .rev()
        .filter(|o| o % 4 == 0)
        .find(|&o| patterns.iter().any(|p| rom[o..].starts_with(p)))
}

fn find_vsync(rom: &[u8], init: usize) -> Option<usize> {
    // ldr r0, =0x03007FF0; ldr r0, [r0]; ldr r2, =0x68736D53; ldr r3, [r0]
    let first = |o: usize| {
        rom.get(o..o + 8).is_some_and(|b| {
            b[1] == 0x48 && b[2..4] == [0x00, 0x68] && b[5] == 0x4a && b[6..8] == [0x03, 0x68]
        }) && le16(rom, o + 0x0c) != Some(0x4770)
    };
    let back = (init.saturating_sub(0x1800)..init)
        .rev()
        .filter(|o| o % 4 == 0)
        .find(|&o| first(o));
    // Later versions (Puyo Pop Fever, Precure...): push {lr}; ldr r0,
    // =0x03007FF0; ldr r2, [r0]; ldr r0, [r2]; ldr r1, =0x978C92AD; after.
    back.or_else(|| {
        (init + 4..(init + 0x1800).min(rom.len()))
            .step_by(4)
            .find(|&o| {
                rom.get(o..o + 10).is_some_and(|b| {
                    b[..2] == [0x00, 0xb5]
                        && b[3..8] == [0x48, 0x02, 0x68, 0x10, 0x68]
                        && b[9] == 0x49
                })
            })
    })
}

/// Finds the m4a engine in a ROM.
pub fn inspect(rom: &[u8]) -> Result<Engine> {
    let missing = |what: &str| anyhow!("doesn't use Nintendo's m4a sound engine (no {what} found)");
    let select = find_select(rom).ok_or_else(|| missing("m4aSongNumStart"))?;
    let songs = le32(rom, select + 40)
        .filter(|&p| offset(rom, p).is_some())
        .ok_or_else(|| missing("song table"))?;
    let main =
        find_back(rom, &[&[0x00, 0xb5]], select, 0x20).ok_or_else(|| missing("m4aSoundMain"))?;
    let init = find_back(rom, INIT, main, 0x100).ok_or_else(|| missing("m4aSoundInit"))?;
    let vsync = find_vsync(rom, init).ok_or_else(|| missing("m4aSoundVSync"))?;
    let at = offset(rom, songs).unwrap();
    let song_count = (0..)
        .take_while(|i| le32(rom, at + i * 8).is_some_and(|p| offset(rom, p).is_some()))
        .count();
    if song_count == 0 {
        bail!("the game's song table is empty");
    }
    let ptr = |o: usize| ROM_BASE + o as u32;
    Ok(Engine {
        init: ptr(init),
        select: ptr(select),
        main: ptr(main),
        vsync: ptr(vsync),
        songs,
        song_count,
    })
}

/// The game's title in the cartridge header.
pub fn title(rom: &[u8]) -> String {
    let t = rom.get(0xA0..0xAC).unwrap_or_default();
    let end = t.iter().position(|&b| b == 0).unwrap_or(t.len());
    String::from_utf8_lossy(&t[..end]).trim().to_string()
}

// ----------------------------------------------------------------- driver

/// Chippy's driver (ARMv4T; its source is `gbarom_driver.s`). Its last
/// five words are the init, select, main and vsync functions and the song.
const DRIVER: [u8; 144] = [
    0x01, 0x00, 0x8F, 0xE2, 0x10, 0xFF, 0x2F, 0xE1, 0x1C, 0x4B, 0x00, 0xF0, 0x13, 0xF8, 0x18, 0x48,
    0x09, 0xA1, 0x01, 0x60, 0x17, 0x48, 0x08, 0x21, 0x81, 0x80, 0x17, 0x48, 0x01, 0x21, 0x01, 0x80,
    0x01, 0x81, 0x1A, 0x48, 0x16, 0x4B, 0x00, 0xF0, 0x05, 0xF8, 0x05, 0xDF, 0x15, 0x4B, 0x00, 0xF0,
    0x01, 0xF8, 0xFA, 0xE7, 0x18, 0x47, 0x00, 0x00, 0x38, 0x30, 0x9F, 0xE5, 0x00, 0x10, 0x93, 0xE5,
    0x21, 0x08, 0x01, 0xE0, 0x09, 0x40, 0x2D, 0xE9, 0x01, 0x00, 0x10, 0xE3, 0x02, 0x00, 0x00, 0x0A,
    0x30, 0x20, 0x9F, 0xE5, 0x00, 0xE0, 0x8F, 0xE2, 0x12, 0xFF, 0x2F, 0xE1, 0x09, 0x40, 0xBD, 0xE8,
    0xB2, 0x00, 0xC3, 0xE1, 0x04, 0x30, 0x9F, 0xE5, 0xB4, 0x00, 0x43, 0xE1, 0x1E, 0xFF, 0x2F, 0xE1,
    0xFC, 0x7F, 0x00, 0x03, 0x00, 0x00, 0x00, 0x04, 0x00, 0x02, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];
const DRIVER_INIT: usize = 0x7C;
const DRIVER_SONG: usize = 0x8C;

/// Where the driver goes: after the game, or in a stretch of padding when
/// the cartridge is full.
fn driver_place(rom: &[u8]) -> Option<usize> {
    let end = rom.len().div_ceil(4) * 4;
    if end + DRIVER.len() <= ROM_MAX {
        return Some(end);
    }
    for fill in [0xFFu8, 0x00] {
        let mut o = 0x200;
        while o + DRIVER.len() <= rom.len() {
            if rom[o..o + DRIVER.len()].iter().all(|&b| b == fill) {
                return Some(o);
            }
            o += 4;
        }
    }
    None
}

/// The ROM with the driver installed (song 0); returns the image and
/// where the song number is.
pub fn install(rom: &[u8], e: &Engine) -> Result<(Vec<u8>, usize)> {
    let at = driver_place(rom).ok_or_else(|| anyhow!("no room for the driver in this ROM"))?;
    let mut image = rom.to_vec();
    if image.len() < at + DRIVER.len() {
        image.resize(at + DRIVER.len(), 0);
    }
    image[at..at + DRIVER.len()].copy_from_slice(&DRIVER);
    for (i, f) in [e.init, e.select, e.main, e.vsync].into_iter().enumerate() {
        let o = at + DRIVER_INIT + i * 4;
        image[o..o + 4].copy_from_slice(&(f | 1).to_le_bytes());
    }
    // The first instruction branches to the driver.
    let b = 0xEA00_0000 | (((at as u32).wrapping_sub(8) >> 2) & 0x00FF_FFFF);
    image[..4].copy_from_slice(&b.to_le_bytes());
    Ok((image, at + DRIVER_SONG))
}

// ------------------------------------------------------------------ songs

/// Whether two songs are the same entry (games list songs again).
fn same_as_earlier(rom: &[u8], e: &Engine, song: usize) -> bool {
    let at = offset(rom, e.songs).unwrap();
    let entry = |i: usize| rom.get(at + i * 8..at + i * 8 + 8);
    (0..song).any(|i| entry(i) == entry(song))
}

/// How a song plays: its length to the end, and where its loop starts,
/// in seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Timing {
    pub end: f64,
    pub loop_start: Option<f64>,
}

/// Wait lengths of the commands 0x80-0xB0 (and of notes 0xD0-0xFF, from
/// the second entry), in ticks (24 a beat).
const LENGTHS: [u32; 49] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 28,
    30, 32, 36, 40, 42, 44, 48, 52, 54, 56, 60, 64, 66, 68, 72, 76, 78, 80, 84, 88, 90, 92, 96,
];

/// Walks the song's tracks for their length: ticks to the end, the tick
/// the loop goes back to, and tempo changes (tick, beats a minute).
pub fn timing(rom: &[u8], song: u32) -> Option<Timing> {
    let h = offset(rom, song)?;
    let tracks = *rom.get(h)? as usize;
    if tracks == 0 || tracks > 16 {
        return None;
    }
    let mut end = 0u64;
    let mut loop_tick: Option<u64> = None;
    let mut tempos: Vec<(u64, u32)> = Vec::new();
    for t in 0..tracks {
        let start = offset(rom, le32(rom, h + 8 + t * 4)?)?;
        let (tend, tloop) = walk(rom, start, &mut tempos)?;
        end = end.max(tend);
        if let Some(l) = tloop {
            loop_tick = Some(loop_tick.map_or(l, |x: u64| x.min(l)));
        }
    }
    tempos.sort();
    // Seconds at a tick: the engine counts the tempo (beats a minute) each
    // frame, and plays a tick per 150 counted.
    let secs = |tick: u64| -> f64 {
        let (mut s, mut at, mut bpm) = (0.0, 0u64, 150.0);
        for &(t, b) in &tempos {
            if t >= tick {
                break;
            }
            s += (t - at) as f64 * 60.0 / (24.0 * bpm);
            at = t;
            bpm = b.max(1) as f64;
        }
        s + (tick - at) as f64 * 60.0 / (24.0 * bpm)
    };
    Some(Timing {
        end: secs(end),
        loop_start: loop_tick.filter(|&l| l < end).map(secs),
    })
}

/// One track: (ticks to its end, the tick its loop goes back to).
fn walk(rom: &[u8], start: usize, tempos: &mut Vec<(u64, u32)>) -> Option<(u64, Option<u64>)> {
    let mut pos = start;
    let mut tick = 0u64;
    // The tick each place was first reached at.
    let mut reached = std::collections::HashMap::new();
    let mut stack: Vec<usize> = Vec::new();
    let mut last = 0u8;
    let byte = |p: usize| rom.get(p).copied();
    for _ in 0..1_000_000 {
        reached.entry(pos).or_insert(tick);
        let mut c = byte(pos)?;
        if c < 0x80 {
            // Running status: the last command again with this argument.
            c = last;
        } else {
            pos += 1;
        }
        match c {
            0x80..=0xB0 => tick += LENGTHS[(c - 0x80) as usize] as u64,
            0xB1 => return Some((tick, None)),
            0xB2 => {
                let to = offset(rom, le32(rom, pos)?)?;
                return Some((tick, reached.get(&to).copied()));
            }
            0xB3 => {
                let to = offset(rom, le32(rom, pos)?)?;
                if stack.len() < 3 {
                    stack.push(pos + 4);
                    pos = to;
                } else {
                    pos += 4;
                }
            }
            0xB4 => {
                if let Some(p) = stack.pop() {
                    pos = p;
                }
            }
            // REPT count, address: taken as played once.
            0xB5 => pos += 5,
            0xB9 => pos += 3,
            0xBB => {
                let v = byte(pos)?;
                pos += 1;
                tempos.push((tick, v as u32 * 2));
            }
            0xBA | 0xBC..=0xC8 => {
                pos += 1;
            }
            0xCD => pos += 2,
            0xCE..=0xFF => {
                // Notes and ties: up to three arguments (key, velocity,
                // extra length).
                for _ in 0..3 {
                    if byte(pos)? < 0x80 {
                        pos += 1;
                    } else {
                        break;
                    }
                }
            }
            _ => return None,
        }
        if c >= 0xBD {
            last = c;
        }
    }
    None
}

/// The song's length with its fade, ms, and the fade.
fn length_ms(t: Option<Timing>, opts: &DecodeOptions) -> (u64, u64) {
    match t {
        Some(Timing {
            end,
            loop_start: Some(l),
        }) => {
            let lp = end - l;
            let len = end + lp * (opts.loops - 1.0).max(0.0);
            ((len * 1000.0) as u64, opts.fade_ms)
        }
        // The last notes' release.
        Some(Timing { end, .. }) => ((end * 1000.0) as u64 + 1000, 0),
        None => (opts.default_length_ms, opts.fade_ms),
    }
}

fn song_ptr(rom: &[u8], e: &Engine, song: usize) -> Option<u32> {
    le32(rom, offset(rom, e.songs)? + song * 8)
}

/// Whether a song plays anything (games pad their tables with a song of
/// no tracks).
fn has_tracks(rom: &[u8], p: u32) -> bool {
    offset(rom, p)
        .and_then(|h| rom.get(h))
        .is_some_and(|&n| (1..=16).contains(&n))
}

/// The ROM and its engine (kept for the few ROMs used lately: a list of
/// songs reads each).
fn load(loc: &Location) -> Result<(std::sync::Arc<Vec<u8>>, Engine)> {
    static CACHE: super::FileCache<(std::sync::Arc<Vec<u8>>, Engine)> = super::FileCache::new(2);
    CACHE.get(loc, || {
        let rom = loc.read()?;
        let e = inspect(&rom)?;
        Ok((rom, e))
    })
}

pub fn track_list(loc: &Location, opts: &DecodeOptions) -> Result<Vec<SubTrack>> {
    let (rom, e) = load(loc)?;
    let mut out = Vec::new();
    for s in 0..e.song_count {
        let Some(p) = song_ptr(&rom, &e, s) else {
            continue;
        };
        if same_as_earlier(&rom, &e, s) || !has_tracks(&rom, p) {
            continue;
        }
        let (len, fade) = length_ms(timing(&rom, p), opts);
        out.push(SubTrack {
            index: s as u32,
            title: String::new(),
            length_ms: Some(len + fade),
        });
    }
    if out.is_empty() {
        bail!("no songs found in {}", loc.name());
    }
    Ok(out)
}

/// The ROM ready to play song `song`, and its timing.
pub(crate) fn image(
    loc: &Location,
    song: u32,
    opts: &DecodeOptions,
) -> Result<(Vec<u8>, u64, u64)> {
    let rom = loc.read()?;
    let e = inspect(&rom)?;
    if song as usize >= e.song_count {
        bail!("no song {song} in this game");
    }
    let (mut image, at) = install(&rom, &e)?;
    image[at..at + 4].copy_from_slice(&song.to_le_bytes());
    let p = song_ptr(&rom, &e, song as usize).unwrap_or(0);
    let (len, fade) = length_ms(timing(&rom, p), opts);
    Ok((image, len, fade))
}

pub fn open(loc: &Location, sub: Option<u32>, opts: &DecodeOptions) -> Result<Timed<GsfEngine>> {
    let song = match sub {
        Some(s) => s,
        None => track_list(loc, opts)?[0].index,
    };
    let (image, len, fade) = image(loc, song, opts)?;
    super::gsf::open_rom(image, len, fade, opts)
}

pub fn meta(loc: &Location, sub: Option<u32>, opts: &DecodeOptions) -> Result<TrackMeta> {
    let (rom, e) = load(loc)?;
    let song = sub.unwrap_or(0);
    let p = song_ptr(&rom, &e, song as usize).unwrap_or(0);
    let (len, fade) = length_ms(timing(&rom, p), opts);
    let album = match title(&rom) {
        t if t.is_empty() => crate::formats::split_name(&loc.name()).0.to_string(),
        t => t,
    };
    Ok(TrackMeta {
        title: format!("Song {}", song + 1),
        album,
        track_no: Some(song + 1),
        length_ms: Some(len + fade),
        system: "Game Boy Advance".into(),
        format: "GBA ROM (m4a)".into(),
        channels: Some(2),
        ..Default::default()
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::decode::testing::{hex, pitch};
    use crate::decode::Decoder;

    /// A ROM with a stand-in for m4a (`gbarom_test.s`): functions that
    /// start as m4a's do, and two songs that play a square wave, at 440
    /// and 880 Hz. The first loops after two bars, the second ends.
    pub fn rom() -> Vec<u8> {
        let mut r = vec![0u8; 0x560];
        for (at, h) in [
            (0x0, "2e0000ea"),
            (0xa0, "4d34412054455354"),
            (0xc0, "feffffea"),
            (0x200, "03480068034a0368c046c046c0467047f07f0003536d7368"),
            (
                0x300,
                "70b51448064807498180074901800221418006492038418070bc01bc0047c046\
                 80000004800000007711000080f0",
            ),
            (0x381, "b500f0bdf801bc0047"),
            (
                0x3a1,
                "b50004074a0849400b401883885900c918890089180a680168101c00f020f801bc0047\
                 5804000840040008",
            ),
            (0x400, "c868014a1060704700000002"),
            (0x440, "800400080000000090040008"),
            (0x459, "010003"),
            (
                0x480,
                "0100000000000000a0040008d60600000100000000000000a90400086b070000\
                 bb4bb0b0b2a2040008bb4bb0b0b1c046",
            ),
            (
                0x500,
                "06490868013008600a2805d1044a1268044b1a43044b9a807047c046040000020000\
                 00020080000060000004",
            ),
        ] {
            let b = hex(h);
            r[at..at + b.len()].copy_from_slice(&b);
        }
        r
    }

    #[test]
    fn finds_the_engine() {
        let r = rom();
        let e = inspect(&r).unwrap();
        assert_eq!(
            e,
            Engine {
                init: 0x0800_0300,
                select: 0x0800_03A0,
                main: 0x0800_0380,
                vsync: 0x0800_0200,
                songs: 0x0800_0440,
                song_count: 2,
            }
        );
        assert_eq!(title(&r), "M4A TEST");
        assert!(inspect(&vec![0u8; 4096]).is_err());
    }

    #[test]
    fn times_songs() {
        let r = rom();
        // 150 bpm: 60 ticks a second; two bars of 96 ticks.
        let t = timing(&r, 0x0800_0480).unwrap();
        assert!(
            (t.end - 3.2).abs() < 1e-9 && t.loop_start == Some(0.0),
            "{t:?}"
        );
        let t = timing(&r, 0x0800_0490).unwrap();
        assert!(
            (t.end - 3.2).abs() < 1e-9 && t.loop_start.is_none(),
            "{t:?}"
        );
    }

    #[test]
    fn plays_the_songs() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("test.gba");
        std::fs::write(&p, rom()).unwrap();
        let loc = Location::Fs(p);
        let opts = DecodeOptions::default();
        let list = track_list(&loc, &opts).unwrap();
        assert_eq!(list.len(), 2);
        // Twice through the loop, then the fade; the other to its end.
        assert_eq!(list[0].length_ms, Some(6400 + opts.fade_ms));
        assert_eq!(list[1].length_ms, Some(4200));
        let m = meta(&loc, Some(1), &opts).unwrap();
        assert_eq!((m.album.as_str(), m.track_no), ("M4A TEST", Some(2)));
        for (song, hz) in [(0, 440.0), (1, 880.0)] {
            let mut d = open(&loc, Some(song), &opts).unwrap();
            // The note starts on the tenth frame.
            let mut buf = vec![0f32; 48_000];
            d.read(&mut buf).unwrap();
            let n = d.read(&mut buf).unwrap();
            let f = pitch(&buf[..n * 2], 48_000);
            assert!((f - hz).abs() < 20.0, "song {song}: {f} Hz");
        }
        // The notes, from the Game Boy channel the stand-in plays.
        let t = crate::notes::transcribe(&loc, Some(1), Some(1000)).unwrap();
        let p = crate::notes::part(&t, "Pulse 1");
        assert_eq!(p.notes.iter().map(|n| n.key).collect::<Vec<_>>(), vec![81]);
    }

    #[test]
    fn a_full_cartridge_takes_the_driver_in_its_padding() {
        let mut r = rom();
        r.resize(ROM_MAX, 0xFF);
        let e = inspect(&r).unwrap();
        let (image, song) = install(&r, &e).unwrap();
        assert_eq!(image.len(), ROM_MAX);
        assert_eq!(song, 0x560 + DRIVER_SONG);
    }
}
