//! Decoding any supported track to interleaved stereo `f32` PCM.

pub mod adlib;
pub mod ao;
pub mod disc;
pub mod dosmidi;
pub mod gbarom;
pub mod gme;
pub mod gsf;
pub mod midi;
pub mod reglog;
pub mod s98;
pub mod sdat;
pub mod sgc;
pub mod sid;
pub mod speex;
pub mod sseq;
pub mod sym;
pub mod tabfile;
pub mod timed;
pub mod twosf;
pub mod usf;
#[cfg(feature = "vgmstream")]
pub mod vgm;
/// Without vgmstream: its formats aren't opened.
#[cfg(not(feature = "vgmstream"))]
#[path = "vgm_off.rs"]
pub mod vgm;
pub mod vgmchips;
pub mod wsr;
pub mod xmp;
pub mod ymchips;

use anyhow::Result;

use crate::formats::{Codec, FileKind};
use crate::meta::TrackMeta;
use crate::vfs::{Location, TrackRef};

/// How tracks that loop forever (most chiptunes) are played.
#[derive(Debug, Clone)]
pub struct DecodeOptions {
    /// The rate emulated formats render at (the output device's rate).
    pub sample_rate: u32,
    /// Length of tracks that do not say how long they are.
    pub default_length_ms: u64,
    /// Fade-out at the end of looping tracks.
    pub fade_ms: u64,
    /// How many times vgmstream plays a looping section.
    pub loops: f64,
    /// USF: high-level audio emulation (much faster, rarely less accurate).
    pub usf_hle: bool,
    /// GME: more accurate (slower) sound emulation.
    pub gme_accuracy: bool,
}

impl Default for DecodeOptions {
    fn default() -> Self {
        DecodeOptions {
            sample_rate: 48_000,
            default_length_ms: 150_000,
            fade_ms: 8_000,
            loops: 2.0,
            usf_hle: true,
            gme_accuracy: true,
        }
    }
}

/// A track being decoded.
pub trait Decoder: Send {
    /// The rate of the samples `read` returns.
    fn sample_rate(&self) -> u32;
    /// How long the track plays (including any fade), when known.
    fn duration_ms(&self) -> Option<u64>;
    /// Fills `out` with interleaved stereo frames; returns how many frames
    /// were written (0 at the end of the track).
    fn read(&mut self, out: &mut [f32]) -> Result<usize>;
    fn seek(&mut self, ms: u64) -> Result<()>;
    /// Moves part of the way to `ms` and says whether it got there.
    /// Emulators can only seek by playing up to the place (from the start,
    /// to go back), which takes seconds on a phone: they go at most
    /// [`SEEK_STEP_MS`] of the song per call, so the player can stop in
    /// between for a newer request. The others seek all at once.
    fn seek_step(&mut self, ms: u64) -> Result<bool> {
        self.seek(ms)?;
        Ok(true)
    }
    /// Silences the MIDI channels whose bits are set in `channels` (bit 0
    /// is channel 1), and lets the others play: for decoders that play
    /// notes through the SoundFont. The others play everything.
    fn set_muted(&mut self, _channels: u16) {}
    /// Silences the sound chip's voices whose bits are set in `voices`,
    /// numbered as [`crate::notes::voices`] numbers them, and lets the
    /// others play: for the emulators that can (Game Music Emu, libxmp,
    /// libsidplayfp). The others play everything.
    fn set_muted_voices(&mut self, _voices: u64) {}
    /// Silences samples voice by voice (see
    /// [`crate::notes::voices::Voices::samples`]): for the SPC, whose drums
    /// play on any voice between other notes. `table` is 8 voices × 33
    /// bytes, a bit per sample number (bit 256 the noise); empty lets every
    /// sample play. The others play everything.
    fn set_muted_samples(&mut self, _table: &[u8]) {}
}

/// How much of the song a [`Decoder::seek_step`] plays through at most.
pub const SEEK_STEP_MS: u64 = 250;

/// A track inside a multi-track file.
#[derive(Debug, Clone)]
pub struct SubTrack {
    pub index: u32,
    pub title: String,
    pub length_ms: Option<u64>,
}

/// What a cache of something read from a file is keyed by: where the file
/// is, and its (or its archive's) time and size, so a changed file is read
/// again.
pub(crate) type Stamp = (std::path::PathBuf, Option<std::time::SystemTime>, u64);

pub(crate) fn stamp(loc: &Location) -> Stamp {
    let on_disk = match loc {
        Location::Fs(p) => p,
        Location::Archive { archive, .. } => archive,
    };
    let md = std::fs::metadata(on_disk).ok();
    (
        loc.vpath(),
        md.as_ref().and_then(|m| m.modified().ok()),
        md.map(|m| m.len()).unwrap_or(0),
    )
}

/// A small cache of values worked out from files, the newest kept.
pub(crate) struct FileCache<T: Clone> {
    items: std::sync::Mutex<Vec<(Stamp, T)>>,
    keep: usize,
}

impl<T: Clone> FileCache<T> {
    pub const fn new(keep: usize) -> Self {
        FileCache {
            items: std::sync::Mutex::new(Vec::new()),
            keep,
        }
    }

    /// The value for `loc`, made with `make` if it isn't kept.
    pub fn get(&self, loc: &Location, make: impl FnOnce() -> Result<T>) -> Result<T> {
        let key = stamp(loc);
        if let Some((_, v)) = self.items.lock().unwrap().iter().find(|(k, _)| *k == key) {
            return Ok(v.clone());
        }
        let v = make()?;
        let mut items = self.items.lock().unwrap();
        items.push((key, v.clone()));
        if items.len() > self.keep {
            items.remove(0);
        }
        Ok(v)
    }
}

fn ffmpeg_first(loc: &Location) -> bool {
    crate::formats::FFMPEG_FIRST.contains(&loc.extension().as_str())
}

/// Refuses a file far bigger than any of its format (see
/// [`crate::formats::size_limit`]) before anything reads it: a decoder that
/// takes its files whole would read all of it into memory, to then find it
/// isn't music.
pub fn check_size(loc: &Location) -> Result<()> {
    let ext = loc.extension();
    if let Some(n) = loc.size().filter(|&n| crate::formats::too_big(&ext, n)) {
        anyhow::bail!(
            "{} is {}: far too big to be a .{ext} file, so it is not music Chippy can play",
            loc.name(),
            crate::formats::size_text(n)
        );
    }
    Ok(())
}

/// The decoder for a file: its extension's, unless the file's first bytes
/// say an extension shared by two formats means the other one (AdLib
/// MUS and IMF files, and VGMs of the AdLib's chips, go to AdPlug).
fn codec_of(loc: &Location) -> Option<Codec> {
    let codec = match loc.kind() {
        FileKind::Audio(c) => c,
        _ => return None,
    };
    let ext = loc.extension();
    let read = std::cell::OnceCell::new();
    let data = || read.get_or_init(|| loc.read().ok()).clone();
    let adlib = match (codec, ext.as_str()) {
        (Codec::Gme, "vgm" | "vgz") => data().is_some_and(|d| adlib::is_opl_vgm(&d)),
        // DMX MUS starts "MUS\x1a"; AdLib's MUS doesn't.
        (Codec::Midi, "mus") => data().is_some_and(|d| dosmidi::kind(&d).is_none()),
        // Imago Orpheus modules say "IM10" at 0x3c; id's IMF has no header.
        (Codec::Module, "imf") => data().is_some_and(|d| d.get(0x3c..0x40) != Some(b"IM10")),
        (Codec::Module, "s3m") => data().is_some_and(|d| adlib::is_adlib_s3m(&d)),
        _ => false,
    };
    if adlib {
        return Some(Codec::Adlib);
    }
    // VGMs of the PC-98's, Neo Geo's... chips, which GME doesn't have.
    if codec == Codec::Gme
        && matches!(ext.as_str(), "vgm" | "vgz")
        && data().is_some_and(|d| vgmchips::is_ours(&d))
    {
        return Some(Codec::YmVgm);
    }
    Some(codec)
}

/// The decoder that plays the file at `loc` (see [`codec_of`]).
pub(crate) fn codec_for(loc: &Location) -> Option<Codec> {
    codec_of(loc)
}

/// Whether the file at `loc` plays through the SoundFont: MIDI files, and
/// tab files without the original game music in them.
pub fn plays_through_soundfont(loc: &Location) -> bool {
    match loc.kind() {
        FileKind::Audio(Codec::Midi) => true,
        FileKind::Audio(Codec::Tab) => tabfile::original(loc).is_none(),
        _ => false,
    }
}

/// Opens a track with the decoder its extension calls for; common formats
/// that Symphonia refuses get a second try with vgmstream, and the other way
/// round.
pub fn open_decoder(t: &TrackRef, opts: &DecodeOptions) -> Result<Box<dyn Decoder>> {
    let moved;
    let t = if crate::smb::is_remote(&t.loc.vpath()) {
        moved = TrackRef {
            loc: t.loc.remounted(),
            sub: t.sub,
        };
        &moved
    } else {
        t
    };
    check_size(&t.loc)?;
    let opened = open_primary(t, opts);
    match opened {
        Err(e) if adlib_too(&t.loc) => adlib::open(&t.loc, t.sub, opts)
            .map(|d| Box::new(d) as Box<dyn Decoder>)
            .map_err(|_| e),
        other => other,
    }
}

/// Whether AdPlug gets a file its own decoder can't read.
fn adlib_too(loc: &Location) -> bool {
    crate::formats::ADLIB_TOO.contains(&loc.extension().as_str())
        && codec_of(loc) != Some(Codec::Adlib)
}

fn open_primary(t: &TrackRef, opts: &DecodeOptions) -> Result<Box<dyn Decoder>> {
    let codec = codec_of(&t.loc);
    match open_by(codec, t, opts) {
        // Common audio no one else opened: FFmpeg itself.
        Err(e) if matches!(codec, Some(Codec::Common) | None) => vgm::FfDecoder::open(&t.loc)
            .map(|d| Box::new(d) as Box<dyn Decoder>)
            .map_err(|_| e),
        other => other,
    }
}

fn open_by(codec: Option<Codec>, t: &TrackRef, opts: &DecodeOptions) -> Result<Box<dyn Decoder>> {
    match codec {
        Some(Codec::Gme) => Ok(Box::new(gme::GmeDecoder::open(
            &t.loc,
            t.sub.unwrap_or(0),
            opts,
        )?)),
        Some(Codec::Usf) => Ok(Box::new(usf::UsfDecoder::open(&t.loc, opts)?)),
        Some(Codec::Midi) => Ok(Box::new(midi::MidiDecoder::open(&t.loc, t.sub, opts)?)),
        Some(Codec::Tab) => tabfile::open(&t.loc, opts),
        Some(Codec::Ao) => Ok(Box::new(ao::open(&t.loc, opts)?)),
        Some(Codec::Sid) => Ok(Box::new(sid::open(&t.loc, t.sub, opts)?)),
        Some(Codec::Sgc) => Ok(Box::new(sgc::open(&t.loc, t.sub, opts)?)),
        Some(Codec::Gsf) => Ok(Box::new(gsf::open(&t.loc, opts)?)),
        Some(Codec::Twosf) => Ok(Box::new(twosf::open(&t.loc, opts)?)),
        Some(Codec::Wsr) => Ok(Box::new(wsr::open(&t.loc, t.sub, opts)?)),
        Some(Codec::Module) => Ok(Box::new(xmp::XmpDecoder::open(&t.loc, opts)?)),
        Some(Codec::Disc) => Ok(Box::new(disc::open(&t.loc, t.sub)?)),
        Some(Codec::GbaRom) => Ok(Box::new(gbarom::open(&t.loc, t.sub, opts)?)),
        Some(Codec::Sdat) => Ok(Box::new(sdat::open(&t.loc, t.sub, opts)?)),
        Some(Codec::S98) => Ok(Box::new(s98::open(&t.loc, opts)?)),
        Some(Codec::Speex) => Ok(Box::new(speex::open(&t.loc)?)),
        Some(Codec::YmVgm) => Ok(Box::new(vgmchips::open(&t.loc, opts)?)),
        // Extensions AdPlug shares (RAW, SNG...) get a second try.
        Some(Codec::Adlib) => match adlib::open(&t.loc, t.sub, opts) {
            Ok(d) => Ok(Box::new(d)),
            Err(e) => vgm::VgmDecoder::open(&t.loc, t.sub, opts)
                .map(|d| Box::new(d) as Box<dyn Decoder>)
                .map_err(|_| e),
        },
        Some(Codec::Common) if ffmpeg_first(&t.loc) => {
            match vgm::VgmDecoder::open(&t.loc, t.sub, opts) {
                Ok(d) => Ok(Box::new(d)),
                Err(e) => sym::SymDecoder::open(&t.loc)
                    .map(|d| Box::new(d) as Box<dyn Decoder>)
                    .map_err(|_| e),
            }
        }
        Some(Codec::Common) => match sym::SymDecoder::open(&t.loc) {
            Ok(d) => Ok(Box::new(d)),
            Err(e) => vgm::VgmDecoder::open(&t.loc, t.sub, opts)
                .map(|d| Box::new(d) as Box<dyn Decoder>)
                .map_err(|_| e),
        },
        Some(Codec::Vgmstream) | None => match vgm::VgmDecoder::open(&t.loc, t.sub, opts) {
            Ok(d) => Ok(Box::new(d)),
            Err(e) => sym::SymDecoder::open(&t.loc)
                .map(|d| Box::new(d) as Box<dyn Decoder>)
                .map_err(|_| e),
        },
    }
}

/// The tracks inside a file. Files with a single track list one.
pub fn track_list(loc: &Location, opts: &DecodeOptions) -> Result<Vec<SubTrack>> {
    check_size(loc)?;
    match codec_of(loc) {
        Some(Codec::Gme) => gme::track_list(loc, opts),
        Some(Codec::Vgmstream) => vgm::track_list(loc, opts),
        Some(Codec::Sid) => sid::track_list(loc, opts),
        Some(Codec::Sgc) => sgc::track_list(loc, opts),
        Some(Codec::Wsr) => wsr::track_list(loc, opts),
        Some(Codec::Disc) => disc::track_list(loc),
        Some(Codec::Midi) => midi::track_list(loc),
        Some(Codec::GbaRom) => gbarom::track_list(loc, opts),
        Some(Codec::Sdat) => sdat::track_list(loc, opts),
        Some(Codec::Adlib) => {
            adlib::track_list(loc, opts).or_else(|e| vgm::track_list(loc, opts).map_err(|_| e))
        }
        _ => Ok(vec![SubTrack {
            index: 0,
            title: loc.name(),
            length_ms: None,
        }]),
    }
}

/// Reads a track's tags and properties with the decoder's own knowledge.
pub fn read_meta(t: &TrackRef, opts: &DecodeOptions) -> Result<TrackMeta> {
    check_size(&t.loc)?;
    match meta_primary(t, opts) {
        Err(e) if adlib_too(&t.loc) => adlib::meta(&t.loc, t.sub, opts).map_err(|_| e),
        other => other,
    }
}

fn meta_primary(t: &TrackRef, opts: &DecodeOptions) -> Result<TrackMeta> {
    match codec_of(&t.loc) {
        Some(Codec::Gme) => gme::meta(&t.loc, t.sub.unwrap_or(0), opts),
        Some(Codec::Usf) => usf::meta(&t.loc, opts),
        Some(Codec::Midi) => midi::meta(&t.loc, t.sub),
        Some(Codec::Tab) => tabfile::meta(&t.loc, opts),
        Some(Codec::Ao) => ao::meta(&t.loc, opts),
        Some(Codec::Sid) => sid::meta(&t.loc, t.sub, opts),
        Some(Codec::Sgc) => sgc::meta(&t.loc, t.sub, opts),
        Some(Codec::Gsf) => gsf::meta(&t.loc, opts),
        Some(Codec::Twosf) => twosf::meta(&t.loc, opts),
        Some(Codec::Wsr) => wsr::meta(&t.loc, t.sub, opts),
        Some(Codec::Module) => xmp::meta(&t.loc),
        Some(Codec::Disc) => disc::meta(&t.loc, t.sub),
        Some(Codec::GbaRom) => gbarom::meta(&t.loc, t.sub, opts),
        Some(Codec::Sdat) => sdat::meta(&t.loc, t.sub, opts),
        Some(Codec::S98) => s98::meta(&t.loc, opts),
        Some(Codec::Speex) => speex::meta(&t.loc),
        Some(Codec::YmVgm) => vgmchips::meta(&t.loc, opts),
        Some(Codec::Adlib) => adlib::meta(&t.loc, t.sub, opts)
            .or_else(|e| vgm::meta(&t.loc, t.sub, opts).map_err(|_| e)),
        Some(Codec::Common) => sym::meta(&t.loc)
            .or_else(|_| vgm::meta(&t.loc, t.sub, opts))
            .or_else(|e| vgm::ff_meta(&t.loc).map_err(|_| e)),
        Some(Codec::Vgmstream) => vgm::meta(&t.loc, t.sub, opts),
        None => vgm::meta(&t.loc, t.sub, opts).or_else(|e| vgm::ff_meta(&t.loc).map_err(|_| e)),
    }
}

/// Mixes interleaved `channels`-channel samples down (or up) to stereo,
/// appending to `out`.
pub fn to_stereo(src: &[f32], channels: usize, out: &mut Vec<f32>) {
    match channels {
        0 => {}
        1 => {
            for &s in src {
                out.push(s);
                out.push(s);
            }
        }
        2 => out.extend_from_slice(src),
        n => {
            // Odd channels lean left, even right, centre-ish ones both.
            for f in src.chunks_exact(n) {
                let (mut l, mut r) = (f[0], f[1]);
                for (i, &s) in f.iter().enumerate().skip(2) {
                    if i % 2 == 0 {
                        l += s * 0.7;
                    } else {
                        r += s * 0.7;
                    }
                }
                let g = 1.0 / (1.0 + 0.7 * ((n - 2) as f32 / 2.0));
                out.push(l * g);
                out.push(r * g);
            }
        }
    }
}

/// Applies a linear fade to stereo frames: `pos` is the frame index of the
/// first frame, fading from `start` to `end` (frame indices).
pub fn apply_fade(buf: &mut [f32], pos: u64, start: u64, end: u64) {
    if end <= start {
        return;
    }
    for (i, f) in buf.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        let p = pos + i as u64;
        if p >= start {
            let g = if p >= end {
                0.0
            } else {
                1.0 - (p - start) as f32 / (end - start) as f32
            };
            f[0] *= g;
            f[1] *= g;
        }
    }
}

/// Helpers for the decoders' tests.
#[cfg(test)]
pub(crate) mod testing {
    use std::io::Write;

    pub fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    /// A PSF-family file: version `v`, the program section, tags.
    pub fn psf(v: u8, program: &[u8], tags: &str) -> Vec<u8> {
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(program).unwrap();
        let z = z.finish().unwrap();
        let mut h = flate2::Crc::new();
        h.update(&z);
        let mut f = b"PSF".to_vec();
        f.push(v);
        f.extend(0u32.to_le_bytes());
        f.extend((z.len() as u32).to_le_bytes());
        f.extend(h.sum().to_le_bytes());
        f.extend(z);
        f.extend(b"[TAG]");
        f.extend(tags.as_bytes());
        f
    }

    /// The frequency (Hz) of the left channel's rising zero crossings.
    pub fn pitch(frames: &[f32], rate: u32) -> f64 {
        let left: Vec<f32> = frames.as_chunks::<2>().0.iter().map(|f| f[0]).collect();
        let mean = left.iter().sum::<f32>() / left.len() as f32;
        let n = left
            .windows(2)
            .filter(|w| w[0] < mean && w[1] >= mean)
            .count();
        n as f64 / left.len() as f64 * rate as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stereo_mixing() {
        let mut out = Vec::new();
        to_stereo(&[0.5, -0.5], 1, &mut out);
        assert_eq!(out, vec![0.5, 0.5, -0.5, -0.5]);
        out.clear();
        to_stereo(&[0.1, 0.2, 0.0, 0.0, 0.0, 0.0], 6, &mut out);
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn fading() {
        let mut b = vec![1.0; 8];
        apply_fade(&mut b, 0, 2, 4);
        assert_eq!(b, vec![1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 0.5, 0.5]);
    }
}
