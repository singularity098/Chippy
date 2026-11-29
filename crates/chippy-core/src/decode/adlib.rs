//! AdLib music (the OPL2 and OPL3 FM chips of the AdLib and Sound Blaster
//! cards) through AdPlug, played on Nuked OPL3: DOSBox captures (DRO), id
//! Software's IMF, the AdLib trackers (RAD, HSC, A2M, D00...), Creative's
//! CMF, AdLib Visual Composer (ROL with its bank, MUS with its SND), Sierra,
//! LucasArts and Westwood music, and dozens more.
//!
//! Companion files (a ROL's `standard.bnk`, an AdLib MUS's `.snd`, Sierra's
//! `patch.003`) are read from beside the song, inside archives too.
//!
//! Players don't say how long a song is, nor whether it loops: a second,
//! silent player runs the song to where it says it has ended, then a few
//! seconds more. If notes keep starting, the song loops, and plays as many
//! times as *Loops* says before fading; if not, it stops there.

use anyhow::{bail, Result};
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};
use std::sync::Arc;

use super::timed::{Engine, Timed};
use super::{DecodeOptions, SubTrack};
use crate::meta::TrackMeta;
use crate::vfs::Location;
use adplug_sys as ffi;

/// Longest a song is run for to find its end.
const MAX_PROBE_MS: u64 = 30 * 60 * 1000;
/// How long after its end a song is watched for new notes.
const LOOP_WATCH_MS: u64 = 4000;
/// A song that ends is let ring this long, fading.
const TAIL_MS: u64 = 1000;

/// What AdPlug asks for by name: the song itself, or a file beside it.
struct Files {
    loc: Location,
    name: String,
    data: Arc<Vec<u8>>,
}

unsafe extern "C" fn read_file(user: *mut c_void, name: *const c_char, sink: *mut c_void) -> c_int {
    let files = &*(user as *const Files);
    let name = CStr::from_ptr(name).to_string_lossy().replace('\\', "/");
    let bytes = if name == files.name {
        Some(files.data.clone())
    } else {
        files.loc.sibling(&name).and_then(|l| l.read().ok())
    };
    match bytes {
        Some(b) => {
            ffi::chippy_adplug_sink_put(sink, b.as_ptr(), b.len());
            1
        }
        None => 0,
    }
}

/// An open song.
struct Song {
    ptr: *mut ffi::chippy_adplug,
    /// Kept for AdPlug's file requests (the prober opens the song later).
    _files: Box<Files>,
}

// The player is only ever used from one thread at a time.
unsafe impl Send for Song {}

impl Drop for Song {
    fn drop(&mut self) {
        unsafe { ffi::chippy_adplug_close(self.ptr) };
    }
}

impl Song {
    fn open(loc: &Location, rate: u32) -> Result<Song> {
        let files = Box::new(Files {
            loc: loc.clone(),
            name: loc.name(),
            data: loc.read()?,
        });
        // The players go by the name: its extension picks who tries first,
        // and companions are asked for beside it.
        let name = CString::new(files.name.as_bytes())?;
        let ptr = unsafe {
            ffi::chippy_adplug_open(
                name.as_ptr(),
                rate,
                Some(read_file),
                &*files as *const Files as *mut c_void,
            )
        };
        if ptr.is_null() {
            bail!("not a format AdPlug knows");
        }
        Ok(Song { ptr, _files: files })
    }

    fn subsongs(&self) -> u32 {
        unsafe { ffi::chippy_adplug_subsongs(self.ptr) }
    }

    fn text(&self, what: c_int) -> String {
        let mut buf = vec![0 as c_char; 1024];
        unsafe { ffi::chippy_adplug_text(self.ptr, what, buf.as_mut_ptr(), buf.len() as c_int) };
        let bytes = unsafe { CStr::from_ptr(buf.as_ptr()) }.to_bytes();
        match std::str::from_utf8(bytes) {
            Ok(s) => s.to_string(),
            // DOS-era text: Latin-1 at a guess.
            Err(_) => bytes.iter().map(|&c| c as char).collect(),
        }
        .trim()
        .to_string()
    }

    /// The subsong a file plays when none is chosen: the player's own
    /// choice.
    fn default_subsong(&self) -> u32 {
        unsafe { ffi::chippy_adplug_default_subsong(self.ptr) }
    }

    /// Subsong `sub`, or the player's default.
    fn pick(&self, sub: Option<u32>) -> u32 {
        sub.unwrap_or_else(|| self.default_subsong())
            .min(self.subsongs().saturating_sub(1))
    }

    /// How long subsong `sub` runs to its end (None if it never says),
    /// whether it then loops, and whether it plays any notes at all.
    fn probe(&self, sub: u32) -> Probe {
        let (mut loops, mut notes): (c_int, c_int) = (0, 0);
        let ms = unsafe {
            ffi::chippy_adplug_probe(
                self.ptr,
                sub as c_int,
                MAX_PROBE_MS as _,
                LOOP_WATCH_MS as _,
                &mut loops,
                &mut notes,
            )
        } as u64;
        Probe {
            length_ms: (ms > 0).then_some(ms),
            loops: loops != 0,
            notes: notes != 0,
        }
    }
}

struct Probe {
    length_ms: Option<u64>,
    loops: bool,
    notes: bool,
}

impl Probe {
    /// How long the subsong plays, and its fade, as the options say.
    fn timing(&self, opts: &DecodeOptions) -> (u64, u64) {
        match (self.length_ms, self.loops) {
            (Some(ms), true) => ((ms as f64 * opts.loops.max(1.0)) as u64, opts.fade_ms),
            (Some(ms), false) => (ms, TAIL_MS),
            (None, _) => (opts.default_length_ms, opts.fade_ms),
        }
    }
}

pub struct AdlibEngine {
    song: Song,
    sub: u32,
    rate: u32,
    /// Frames until the player's next tick, and the fraction left over.
    until_tick: f64,
}

impl AdlibEngine {
    /// Runs the player for one tick; returns the frames until the next.
    fn tick(&mut self) {
        unsafe { ffi::chippy_adplug_update(self.song.ptr) };
        let refresh = unsafe { ffi::chippy_adplug_refresh(self.song.ptr) } as f64;
        self.until_tick += self.rate as f64 / refresh.max(1.0);
    }
}

impl Engine for AdlibEngine {
    fn rate(&self) -> u32 {
        self.rate
    }

    fn render(&mut self, out: &mut [i16]) -> Result<()> {
        let mut done = 0;
        let frames = out.len() / 2;
        while done < frames {
            if self.until_tick < 1.0 {
                self.tick();
            }
            let n = (self.until_tick as usize).clamp(1, frames - done);
            unsafe {
                ffi::chippy_adplug_render(self.song.ptr, out[done * 2..].as_mut_ptr(), n as c_int)
            };
            self.until_tick -= n as f64;
            done += n;
        }
        Ok(())
    }

    fn restart(&mut self) -> Result<()> {
        unsafe { ffi::chippy_adplug_rewind(self.song.ptr, self.sub as c_int) };
        self.until_tick = 0.0;
        Ok(())
    }

    /// Runs the player's ticks without the chip making sound: far faster,
    /// and the chip's registers end up as they would have.
    fn skip(&mut self, frames: usize, _scratch: &mut Vec<i16>) -> Result<()> {
        let mut left = frames as f64;
        while left > 0.0 {
            if self.until_tick < 1.0 {
                self.tick();
            }
            let n = self.until_tick.min(left);
            self.until_tick -= n;
            left -= n;
        }
        Ok(())
    }
}

pub fn open(loc: &Location, sub: Option<u32>, opts: &DecodeOptions) -> Result<Timed<AdlibEngine>> {
    let song = Song::open(loc, opts.sample_rate)?;
    let sub = song.pick(sub);
    let (length, fade) = song.probe(sub).timing(opts);
    let mut engine = AdlibEngine {
        song,
        sub,
        rate: opts.sample_rate,
        until_tick: 0.0,
    };
    engine.restart()?;
    Ok(Timed::new(engine, length, fade))
}

/// Subsongs past this many are listed as they are, without their lengths
/// (and the silent ones not left out).
const PROBE_LIMIT: u32 = 256;

pub fn track_list(loc: &Location, opts: &DecodeOptions) -> Result<Vec<SubTrack>> {
    let song = Song::open(loc, opts.sample_rate)?;
    let count = song.subsongs();
    if count <= 1 {
        return Ok(vec![SubTrack {
            index: 0,
            title: loc.name(),
            length_ms: None,
        }]);
    }
    if count > PROBE_LIMIT {
        return Ok((0..count)
            .map(|index| SubTrack {
                index,
                title: String::new(),
                length_ms: None,
            })
            .collect());
    }
    // Games keep their sound effects among the songs, and leave some
    // empty: those that start no notes are left out.
    Ok((0..count)
        .filter_map(|index| {
            let p = song.probe(index);
            p.notes.then(|| {
                let (l, f) = p.timing(opts);
                SubTrack {
                    index,
                    title: String::new(),
                    length_ms: Some(l + f),
                }
            })
        })
        .collect())
}

pub fn meta(loc: &Location, sub: Option<u32>, opts: &DecodeOptions) -> Result<TrackMeta> {
    let song = Song::open(loc, opts.sample_rate)?;
    let sub = song.pick(sub);
    let (length, fade) = song.probe(sub).timing(opts);
    let kind = song.text(0);
    Ok(TrackMeta {
        title: song.text(1),
        artist: song.text(2),
        comment: song.text(3),
        length_ms: Some(length + fade),
        sample_rate: Some(opts.sample_rate),
        channels: Some(2),
        format: if kind.is_empty() {
            "AdLib".into()
        } else {
            format!("AdLib ({kind})")
        },
        system: "AdLib / Sound Blaster (OPL)".into(),
        ..Default::default()
    })
}

/// Whether a VGM (or gzipped VGZ) logs only the AdLib's chips (YM3812,
/// YMF262, YM3526, Y8950), none of those Game Music Emu plays: DOS game
/// rips, which go to AdPlug.
pub fn is_opl_vgm(data: &[u8]) -> bool {
    use std::io::Read;
    let mut head = [0u8; 0x60];
    let n = if data.starts_with(&[0x1f, 0x8b]) {
        let mut z = flate2::read::GzDecoder::new(data);
        let mut got = 0;
        while got < head.len() {
            match z.read(&mut head[got..]) {
                Ok(0) | Err(_) => break,
                Ok(k) => got += k,
            }
        }
        got
    } else {
        let n = data.len().min(head.len());
        head[..n].copy_from_slice(&data[..n]);
        n
    };
    if n < 0x60 || &head[..4] != b"Vgm " {
        return false;
    }
    let le = |at: usize| u32::from_le_bytes(head[at..at + 4].try_into().unwrap()) & 0x3fff_ffff;
    let version = le(0x08);
    if version < 0x151 {
        return false;
    }
    // SN76489, YM2413, YM2612, YM2151: what GME plays.
    let gme = [0x0c, 0x10, 0x2c, 0x30].iter().any(|&a| le(a) != 0);
    let opl = [0x50, 0x54, 0x58, 0x5c].iter().any(|&a| le(a) != 0);
    opl && !gme
}

/// Whether a Scream Tracker 3 module's instruments are all AdLib ones (no
/// samples): libxmp would play it silent.
pub fn is_adlib_s3m(d: &[u8]) -> bool {
    if d.get(0x2c..0x30) != Some(b"SCRM") {
        return false;
    }
    let le16 = |at: usize| {
        d.get(at..at + 2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]) as usize)
    };
    let (Some(orders), Some(instruments)) = (le16(0x20), le16(0x22)) else {
        return false;
    };
    let (mut adlib, mut samples) = (0, 0);
    for i in 0..instruments {
        let Some(para) = le16(0x60 + orders + i * 2) else {
            return false;
        };
        match d.get(para * 16) {
            Some(1) => samples += 1,
            Some(2..=7) => adlib += 1,
            _ => {}
        }
    }
    adlib > 0 && samples == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::Decoder;

    /// An IMF (id Software): a 440 Hz note on channel 0 for half a second.
    fn imf() -> Vec<u8> {
        let mut cmds: Vec<(u8, u8, u16)> = vec![
            (0x01, 0x20, 0), // waveform select on
            (0x20, 0x21, 0), // modulator: sustained, multiple 1
            (0x23, 0x21, 0), // carrier
            (0x40, 0x3f, 0), // modulator silent
            (0x43, 0x00, 0), // carrier loud
            (0x60, 0xf0, 0), // fast attack
            (0x63, 0xf0, 0),
            (0x80, 0x0f, 0),
            (0x83, 0x0f, 0),
            (0xc0, 0x01, 0),
            (0xa0, 0x41, 0), // F-number low
        ];
        cmds.push((0xb0, 0x32, 280)); // key on, block 4; wait 280 ticks
        cmds.push((0xb0, 0x12, 0)); // key off
                                    // Type 1 IMF: the length of the commands, then 4 bytes a command.
        let mut d = ((cmds.len() * 4) as u16).to_le_bytes().to_vec();
        for (r, v, wait) in cmds {
            d.push(r);
            d.push(v);
            d.extend(wait.to_le_bytes());
        }
        d
    }

    #[test]
    fn plays_an_imf() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("tone.imf");
        std::fs::write(&p, imf()).unwrap();
        let loc = Location::Fs(p);
        let opts = DecodeOptions::default();
        let mut d = open(&loc, None, &opts).unwrap();
        let ms = d.duration_ms().unwrap();
        // 280 ticks at 560 Hz; IMF songs loop (as in the games), so twice
        // through, then the fade.
        assert!((8990..=9010).contains(&ms), "{ms} ms");
        let mut buf = vec![0f32; 9600];
        let n = d.read(&mut buf).unwrap();
        assert_eq!(n, 4800);
        let rms = (buf.iter().map(|s| s * s).sum::<f32>() / buf.len() as f32).sqrt();
        assert!(rms > 0.01, "silent: {rms}");
        let pitch = crate::decode::testing::pitch(&buf[2000..], 48_000);
        assert!((pitch - 440.0).abs() < 25.0, "{pitch} Hz");
        let m = meta(&loc, None, &opts).unwrap();
        assert!(m.format.starts_with("AdLib"), "{}", m.format);
    }

    #[test]
    fn knows_opl_vgms() {
        let mut h = vec![0u8; 0x100];
        h[..4].copy_from_slice(b"Vgm ");
        h[8..12].copy_from_slice(&0x151u32.to_le_bytes());
        h[0x50..0x54].copy_from_slice(&3_579_545u32.to_le_bytes());
        assert!(is_opl_vgm(&h));
        h[0x0c..0x10].copy_from_slice(&3_579_545u32.to_le_bytes());
        assert!(!is_opl_vgm(&h));
    }
}
