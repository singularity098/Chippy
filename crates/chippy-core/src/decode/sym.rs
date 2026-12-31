//! Common formats through Symphonia (MP3, FLAC, WAV, OGG Vorbis, AAC/M4A,
//! ALAC, AIFF, CAF, MKV/WebM audio; Opus in them through libopus); their
//! tags and embedded pictures through lofty.

use anyhow::{anyhow, Result};
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::sync::Arc;

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL, CODEC_TYPE_OPUS};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::{Hint, Probe};
use symphonia::core::units::Time;

use super::{to_stereo, Decoder};
use crate::files::{File, Source};
use crate::meta::TrackMeta;
use crate::vfs::Location;

/// Shared bytes Symphonia can read like a file.
struct Bytes(Arc<Vec<u8>>);
impl AsRef<[u8]> for Bytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// Symphonia's formats, less raw AAC (ADTS), which FFmpeg plays instead:
/// Symphonia's ADTS reader panics on a file whose first frame is in its
/// last few bytes, estimating the length from four points in what follows
/// it (found by fuzzing).
fn probe() -> &'static Probe {
    static PROBE: std::sync::OnceLock<Probe> = std::sync::OnceLock::new();
    PROBE.get_or_init(|| {
        use symphonia::default::formats::*;
        let mut p = Probe::default();
        p.register_all::<CafReader>();
        p.register_all::<FlacReader>();
        p.register_all::<IsoMp4Reader>();
        p.register_all::<MpaReader>();
        p.register_all::<AiffReader>();
        p.register_all::<WavReader>();
        p.register_all::<OggReader>();
        p.register_all::<MkvReader>();
        p.register_all::<symphonia_metadata::id3v2::Id3v2Reader>();
        p
    })
}

/// A file on a network share.
struct OnShare(Box<dyn Source>, u64);

impl Read for OnShare {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf)
    }
}
impl Seek for OnShare {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.0.seek(to)
    }
}
impl MediaSource for OnShare {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        Some(self.1)
    }
}

fn source(loc: &Location) -> Result<Box<dyn MediaSource>> {
    let mut src: Box<dyn MediaSource> = match loc {
        Location::Fs(p) => match File::open(p)? {
            File::Disk(f) => Box::new(f),
            File::Share(f, len) => Box::new(OnShare(f, len)),
        },
        Location::Archive { .. } => Box::new(Cursor::new(Bytes(loc.read()?))),
    };
    if aiff_rate(&mut *src) == Some(0) {
        anyhow::bail!("an AIFF file with no sample rate");
    }
    src.seek(SeekFrom::Start(0))?;
    if !mp4_tables_fit(&mut *src) {
        anyhow::bail!("an MP4 file with a table larger than its box");
    }
    src.seek(SeekFrom::Start(0))?;
    Ok(src)
}

/// The sample rate in an AIFF file's COMM chunk, as Symphonia reads it (an
/// 80-bit float, cut to a whole number), or None for another kind of file.
/// Symphonia panics on a rate of 0 (found by fuzzing).
fn aiff_rate(f: &mut dyn MediaSource) -> Option<u32> {
    let mut head = [0u8; 12];
    f.read_exact(&mut head).ok()?;
    if &head[..4] != b"FORM" || !matches!(&head[8..], b"AIFF" | b"AIFC") {
        return None;
    }
    // Chunks: id, big-endian size, data padded to an even length.
    for _ in 0..1000 {
        let mut ch = [0u8; 8];
        f.read_exact(&mut ch).ok()?;
        let size = u32::from_be_bytes([ch[4], ch[5], ch[6], ch[7]]) as i64;
        if &ch[..4] == b"COMM" {
            let mut comm = [0u8; 18];
            f.read_exact(&mut comm).ok()?;
            return Some(extended_to_u32(comm[8..18].try_into().unwrap()));
        }
        f.seek(SeekFrom::Current(size + (size & 1))).ok()?;
    }
    None
}

/// Whether every sample table in an MP4 file (from its first `ftyp` box in
/// the first megabyte, where Symphonia looks) holds no more entries than
/// its box has room for. Symphonia sets aside room for as many as a table
/// says it has, before reading them: 32 GB for one file (found by
/// fuzzing). A file that is not MP4, or whose boxes stop making sense, is
/// left to Symphonia.
fn mp4_tables_fit(f: &mut dyn MediaSource) -> bool {
    let Ok(len) = f.seek(SeekFrom::End(0)) else {
        return true;
    };
    let mut head = vec![0u8; len.min((1 << 20) + 16) as usize];
    if f.seek(SeekFrom::Start(0)).is_err() || f.read_exact(&mut head).is_err() {
        return true;
    }
    let Some(at) = head.windows(4).position(|w| w == b"ftyp") else {
        return true;
    };
    if at < 4 {
        return true;
    }
    mp4_boxes_fit(f, at as u64 - 4, len, 0)
}

/// The boxes from `start` to `end` (see [`mp4_tables_fit`]).
fn mp4_boxes_fit(f: &mut dyn MediaSource, start: u64, end: u64, depth: u32) -> bool {
    let mut pos = start;
    while end.saturating_sub(pos) >= 8 && depth < 16 {
        let mut h = [0u8; 16];
        if f.seek(SeekFrom::Start(pos)).is_err() || f.read_exact(&mut h[..8]).is_err() {
            return true;
        }
        let mut size = u32::from_be_bytes(h[..4].try_into().unwrap()) as u64;
        let mut body = pos + 8;
        if size == 1 {
            if f.read_exact(&mut h[8..]).is_err() {
                return true;
            }
            size = u64::from_be_bytes(h[8..].try_into().unwrap());
            body += 8;
        } else if size == 0 {
            size = end - pos;
        }
        if size < body - pos || size > end - pos {
            return true;
        }
        let box_end = pos + size;
        let kind: [u8; 4] = h[4..8].try_into().unwrap();
        let fits = match &kind {
            b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" | b"moof" | b"traf" | b"mvex"
            | b"edts" | b"dinf" => mp4_boxes_fit(f, body, box_end, depth + 1),
            b"stts" | b"stsc" | b"stsz" | b"stco" | b"co64" | b"ctts" | b"trun" => {
                mp4_table_fits(f, &kind, body, box_end - body)
            }
            _ => true,
        };
        if !fits {
            return false;
        }
        pos = box_end;
    }
    true
}

/// One sample table box's body (`len` bytes at `body`).
fn mp4_table_fits(f: &mut dyn MediaSource, kind: &[u8; 4], body: u64, len: u64) -> bool {
    let mut h = [0u8; 12];
    let n = (len as usize).min(12);
    if f.seek(SeekFrom::Start(body)).is_err() || f.read_exact(&mut h[..n]).is_err() || n < 8 {
        // Too short for its count: Symphonia fails on it before allocating.
        return true;
    }
    let flags = u32::from_be_bytes(h[..4].try_into().unwrap()) & 0xff_ffff;
    let word = |i: usize| u32::from_be_bytes(h[i..i + 4].try_into().unwrap()) as u64;
    // (bytes before the entries, entry count, bytes per entry)
    let (before, count, each) = match kind {
        b"stts" | b"ctts" => (8, word(4), 8),
        b"stsc" => (8, word(4), 12),
        b"stco" => (8, word(4), 4),
        b"co64" => (8, word(4), 8),
        b"stsz" => {
            if n < 12 || word(4) != 0 {
                return true;
            }
            (12, word(8), 4)
        }
        // trun: a data offset and first sample's flags may come before the
        // entries, and each holds up to four optional fields.
        _ => {
            let before = 8 + 4 * ((flags & 1 != 0) as u64 + (flags & 4 != 0) as u64);
            (before, word(4), 4 * (flags & 0xf00).count_ones() as u64)
        }
    };
    if count * each > len.saturating_sub(before) {
        return false;
    }
    if kind == b"stsc" {
        // Each entry's first chunk counts from 1 (Symphonia takes 1 from it).
        let mut t = vec![0u8; (count * 12) as usize];
        if f.seek(SeekFrom::Start(body + before)).is_err() || f.read_exact(&mut t).is_err() {
            return true;
        }
        if t.chunks(12).any(|e| e[..4] == [0; 4]) {
            return false;
        }
    }
    true
}

/// An IEEE 754 80-bit extended float, as a whole number (0 for one below 1,
/// a negative one or NaN; saturated above u32's range), as Rust's `as` cast
/// of the f64 Symphonia makes from it gives.
fn extended_to_u32(b: [u8; 10]) -> u32 {
    let sign = b[0] & 0x80 != 0;
    let exp = (u16::from_be_bytes([b[0] & 0x7f, b[1]]) as i32) - 16383;
    let mant = u64::from_be_bytes(b[2..10].try_into().unwrap());
    if sign || mant == 0 || exp < 0 {
        return 0;
    }
    if exp == 16384 {
        // Infinity or NaN.
        return if mant << 1 == 0 { u32::MAX } else { 0 };
    }
    if exp >= 32 {
        return u32::MAX;
    }
    (mant >> (63 - exp)) as u32
}

/// Opus, which Symphonia demuxes but cannot decode.
struct OpusCodec {
    dec: opus::Decoder,
    channels: usize,
    /// Samples (per channel) still to drop at the start: the encoder's
    /// look-ahead (OpusHead's pre-skip).
    skip: usize,
    pre_skip: usize,
    buf: Vec<f32>,
}

impl OpusCodec {
    fn new(params: &symphonia::core::codecs::CodecParameters) -> Result<Self> {
        // OpusHead: "OpusHead", version, channels, pre-skip (LE16), ...
        let head = params.extra_data.as_deref().unwrap_or(&[]);
        let (channels, pre_skip) = if head.len() >= 12 && &head[..8] == b"OpusHead" {
            (
                head[9] as usize,
                u16::from_le_bytes([head[10], head[11]]) as usize,
            )
        } else {
            (params.channels.map_or(2, |c| c.count()), 0)
        };
        let ch = match channels {
            1 => opus::Channels::Mono,
            2 => opus::Channels::Stereo,
            n => anyhow::bail!("Opus with {n} channels is not supported"),
        };
        Ok(OpusCodec {
            dec: opus::Decoder::new(48_000, ch)?,
            channels,
            skip: pre_skip,
            pre_skip,
            buf: vec![0.0; 5760 * 2],
        })
    }

    fn decode(&mut self, data: &[u8], out: &mut Vec<f32>) -> Result<()> {
        let n = self.dec.decode_float(data, &mut self.buf, false)?;
        let drop = self.skip.min(n);
        self.skip -= drop;
        to_stereo(
            &self.buf[drop * self.channels..n * self.channels],
            self.channels,
            out,
        );
        Ok(())
    }

    fn reset(&mut self, at_start: bool) {
        let _ = self.dec.reset_state();
        self.skip = if at_start { self.pre_skip } else { 0 };
    }
}

enum Codec {
    Sym(Box<dyn symphonia::core::codecs::Decoder>),
    Opus(OpusCodec),
}

pub struct SymDecoder {
    format: Box<dyn FormatReader>,
    decoder: Codec,
    track_id: u32,
    rate: u32,
    duration: Option<u64>,
    pending: Vec<f32>,
    /// Reused between packets while the format stays the same.
    sample_buf: Option<(SampleBuffer<f32>, symphonia::core::audio::SignalSpec, u64)>,
    done: bool,
    time_base: Option<symphonia::core::units::TimeBase>,
    /// Frames still to drop after a seek that landed before its place.
    skip: u64,
}

impl SymDecoder {
    pub fn open(loc: &Location) -> Result<Self> {
        let mut d = Self::open_as_said(loc)?;
        // An MP4 in fragments (as streaming sites have them) says 0.
        if d.duration == Some(0) {
            d.duration = Some(d.measure()).filter(|&ms| ms > 0);
            // (Read to its end: from the start again.)
            d.format = Self::open_as_said(loc)?.format;
        }
        Ok(d)
    }

    /// The length by going through the packets, not decoding them.
    fn measure(&mut self) -> u64 {
        let mut end = 0;
        while let Ok(p) = self.format.next_packet() {
            if p.track_id() == self.track_id {
                end = end.max(p.ts() + p.dur());
            }
        }
        match self.time_base {
            Some(tb) => {
                let t = tb.calc_time(end);
                t.seconds * 1000 + (t.frac * 1000.0) as u64
            }
            None => end * 1000 / self.rate as u64,
        }
    }

    fn open_as_said(loc: &Location) -> Result<Self> {
        let mss = MediaSourceStream::new(source(loc)?, Default::default());
        let mut hint = Hint::new();
        hint.with_extension(&loc.extension());
        let probed = probe().format(
            &hint,
            mss,
            &FormatOptions {
                enable_gapless: true,
                ..Default::default()
            },
            &MetadataOptions::default(),
        )?;
        let format = probed.format;
        let track = format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            .ok_or_else(|| anyhow!("no audio track"))?;
        let params = track.codec_params.clone();
        let (decoder, rate) = if params.codec == CODEC_TYPE_OPUS {
            (Codec::Opus(OpusCodec::new(&params)?), 48_000)
        } else {
            let d = symphonia::default::get_codecs().make(&params, &DecoderOptions::default())?;
            let rate = params
                .sample_rate
                .ok_or_else(|| anyhow!("unknown sample rate"))?;
            (Codec::Sym(d), rate)
        };
        // The length is counted in the track's time base: samples for most
        // formats, but Matroska's timestamp units for WebM.
        let duration = params.n_frames.map(|n| match params.time_base {
            Some(tb) => {
                let t = tb.calc_time(n);
                t.seconds * 1000 + (t.frac * 1000.0) as u64
            }
            None => n * 1000 / rate as u64,
        });
        Ok(SymDecoder {
            track_id: track.id,
            format,
            decoder,
            rate,
            duration,
            pending: Vec::new(),
            sample_buf: None,
            done: false,
            time_base: params.time_base,
            skip: 0,
        })
    }

    /// Decodes the next packet into `pending`; false at the end.
    fn decode_next(&mut self) -> Result<bool> {
        loop {
            let packet = match self.format.next_packet() {
                Ok(p) => p,
                Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    return Ok(false)
                }
                Err(SymError::ResetRequired) => {
                    match &mut self.decoder {
                        Codec::Sym(d) => d.reset(),
                        Codec::Opus(o) => o.reset(false),
                    }
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            if packet.track_id() != self.track_id {
                continue;
            }
            let decoder = match &mut self.decoder {
                Codec::Sym(d) => d,
                Codec::Opus(o) => match o.decode(&packet.data, &mut self.pending) {
                    Ok(()) => return Ok(true),
                    Err(e) => {
                        log::debug!("skipping a bad packet: {e}");
                        continue;
                    }
                },
            };
            match decoder.decode(&packet) {
                Ok(buf) => {
                    let spec = *buf.spec();
                    let frames = buf.capacity() as u64;
                    let fits =
                        matches!(&self.sample_buf, Some((_, s, f)) if *s == spec && *f >= frames);
                    if !fits {
                        self.sample_buf = Some((SampleBuffer::new(frames, spec), spec, frames));
                    }
                    let (sb, _, _) = self.sample_buf.as_mut().unwrap();
                    sb.copy_interleaved_ref(buf);
                    to_stereo(sb.samples(), spec.channels.count(), &mut self.pending);
                    return Ok(true);
                }
                // A damaged packet: skip it.
                Err(SymError::DecodeError(e)) => {
                    log::debug!("skipping a bad packet: {e}");
                    continue;
                }
                Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    return Ok(false)
                }
                Err(e) => return Err(e.into()),
            }
        }
    }
}

impl Decoder for SymDecoder {
    fn sample_rate(&self) -> u32 {
        self.rate
    }
    fn duration_ms(&self) -> Option<u64> {
        self.duration
    }
    fn read(&mut self, out: &mut [f32]) -> Result<usize> {
        while (self.pending.len() < out.len() || self.skip > 0) && !self.done {
            if !self.decode_next()? {
                self.done = true;
            }
            if self.skip > 0 {
                let drop = (self.skip as usize * 2).min(self.pending.len());
                self.pending.drain(..drop);
                self.skip -= drop as u64 / 2;
            }
        }
        let n = self.pending.len().min(out.len()) & !1;
        out[..n].copy_from_slice(&self.pending[..n]);
        self.pending.drain(..n);
        Ok(n / 2)
    }
    fn seek(&mut self, ms: u64) -> Result<()> {
        let to = self.format.seek(
            SeekMode::Accurate,
            SeekTo::Time {
                time: Time::new(ms / 1000, (ms % 1000) as f64 / 1000.0),
                track_id: Some(self.track_id),
            },
        )?;
        match &mut self.decoder {
            Codec::Sym(d) => d.reset(),
            Codec::Opus(o) => o.reset(ms == 0),
        }
        self.pending.clear();
        self.done = false;
        // The reader may stop short of the place (at the packet holding
        // it): the frames up to it are decoded and dropped.
        let short = to.required_ts.saturating_sub(to.actual_ts);
        self.skip = match self.time_base {
            Some(tb) => {
                let t = tb.calc_time(short);
                t.seconds * self.rate as u64 + (t.frac * self.rate as f64).round() as u64
            }
            None => short,
        };
        Ok(())
    }
}

// ------------------------------------------------------------- tags (lofty)

fn tagged(loc: &Location) -> Result<lofty::file::TaggedFile> {
    use lofty::probe::Probe;
    Ok(match loc {
        Location::Fs(p) => Probe::open(p)?.guess_file_type()?.read()?,
        Location::Archive { .. } => {
            let data = loc.read()?;
            Probe::new(Cursor::new(&data[..]))
                .guess_file_type()?
                .read()?
        }
    })
}

/// The lyrics in a file's tags (ID3 USLT, Vorbis LYRICS or
/// UNSYNCEDLYRICS, MP4 ©lyr...), as stored.
pub fn lyrics(loc: &Location) -> Option<String> {
    use lofty::prelude::*;
    use lofty::tag::ItemKey;
    let f = tagged(loc).ok()?;
    f.tags().iter().find_map(|tag| {
        [
            ItemKey::Lyrics,
            ItemKey::Unknown("UNSYNCEDLYRICS".into()),
            ItemKey::Unknown("UNSYNCED LYRICS".into()),
            ItemKey::Unknown("SYNCEDLYRICS".into()),
        ]
        .iter()
        .find_map(|k| tag.get_string(k))
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
    })
}

/// A file's text tags by name, as stored or as the most common formats
/// name them (`REPLAYGAIN_TRACK_GAIN`).
pub fn raw_tags(loc: &Location) -> Vec<(String, String)> {
    use lofty::file::TaggedFileExt;
    use lofty::tag::{ItemKey, TagType};
    if let Ok(f) = tagged(loc) {
        let items = f.tags().iter().flat_map(|t| t.items());
        return items
            .filter_map(|i| {
                let name = match i.key() {
                    ItemKey::Unknown(k) => k,
                    k => k.map_key(TagType::VorbisComments, false)?,
                };
                // (MP4's are "----:com.apple.iTunes:NAME".)
                let name = name.rsplit(':').next().unwrap_or(name);
                Some((name.to_string(), i.value().text()?.to_string()))
            })
            .collect();
    }
    // WebM and Matroska.
    let Ok(mut d) = SymDecoder::open(loc) else {
        return Vec::new();
    };
    let meta = d.format.metadata();
    let tags = meta.current().map(|r| r.tags()).unwrap_or_default();
    tags.iter()
        .map(|t| (t.key.clone(), t.value.to_string()))
        .collect()
}

/// The gain (dB) in the header of an Opus stream, which is to be applied
/// before any in its tags; 0 for other files. The decoder doesn't.
pub fn opus_header_gain(loc: &Location) -> f32 {
    let Ok(d) = SymDecoder::open(loc) else {
        return 0.0;
    };
    let track = d.format.tracks().iter().find(|t| t.id == d.track_id);
    track
        .filter(|t| t.codec_params.codec == CODEC_TYPE_OPUS)
        .and_then(|t| t.codec_params.extra_data.as_deref())
        .filter(|h| h.starts_with(b"OpusHead"))
        .and_then(|h| h.get(16..18))
        .map_or(0.0, |b| i16::from_le_bytes([b[0], b[1]]) as f32 / 256.0)
}

pub fn meta(loc: &Location) -> Result<TrackMeta> {
    let mut m = lofty_meta(loc).or_else(|e| symphonia_meta(loc).map_err(|_| e))?;
    if m.length_ms.is_none() && matches!(loc.extension().as_str(), "m4a" | "mp4") {
        m.length_ms = SymDecoder::open(loc).ok().and_then(|d| d.duration);
    }
    Ok(m)
}

/// What Symphonia reads of a file lofty does not know (WebM, Matroska).
fn symphonia_meta(loc: &Location) -> Result<TrackMeta> {
    use symphonia::core::meta::StandardTagKey as K;
    let d = SymDecoder::open(loc)?;
    let track = d
        .format
        .tracks()
        .iter()
        .find(|t| t.id == d.track_id)
        .ok_or_else(|| anyhow!("no audio track"))?;
    let codec = symphonia::default::get_codecs()
        .get_codec(track.codec_params.codec)
        .map(|c| c.short_name.to_uppercase())
        .unwrap_or_else(|| "OPUS".into());
    let container = loc.extension().to_uppercase();
    let mut m = TrackMeta {
        length_ms: d.duration,
        sample_rate: Some(d.rate),
        channels: track.codec_params.channels.map(|c| c.count() as u32),
        format: format!("{container} ({codec})"),
        ..Default::default()
    };
    let mut format = d.format;
    if let Some(rev) = format.metadata().current() {
        for tag in rev.tags() {
            let v = tag.value.to_string().trim().to_string();
            // Matroska's tags come by name only.
            let key = tag.std_key.or(match tag.key.to_ascii_uppercase().as_str() {
                "TITLE" => Some(K::TrackTitle),
                "ARTIST" => Some(K::Artist),
                "ALBUM_ARTIST" => Some(K::AlbumArtist),
                "ALBUM" => Some(K::Album),
                "GENRE" => Some(K::Genre),
                "COMMENT" | "DESCRIPTION" => Some(K::Comment),
                "COPYRIGHT" => Some(K::Copyright),
                "DATE" | "DATE_RELEASED" | "DATE_RECORDED" | "YEAR" => Some(K::Date),
                "PART_NUMBER" | "TRACK" | "TRACKNUMBER" => Some(K::TrackNumber),
                _ => None,
            });
            match key {
                Some(K::TrackTitle) => m.title = v,
                Some(K::Artist) => m.artist = v,
                Some(K::AlbumArtist) if m.artist.is_empty() => m.artist = v,
                Some(K::Album) => m.album = v,
                Some(K::Genre) => m.genre = v,
                Some(K::Comment) => m.comment = v,
                Some(K::Copyright) => m.copyright = v,
                Some(K::Date) | Some(K::ReleaseDate) => m.year = v.chars().take(4).collect(),
                Some(K::TrackNumber) => {
                    m.track_no = v.split('/').next().and_then(|n| n.trim().parse().ok())
                }
                _ => {}
            }
        }
    }
    Ok(m)
}

fn lofty_meta(loc: &Location) -> Result<TrackMeta> {
    use lofty::prelude::*;
    use lofty::tag::ItemKey;
    let f = tagged(loc)?;
    let props = f.properties();
    let mut m = TrackMeta {
        length_ms: Some(props.duration().as_millis() as u64).filter(|&d| d > 0),
        sample_rate: props.sample_rate(),
        channels: props.channels().map(u32::from),
        bitrate_kbps: props.audio_bitrate(),
        format: format!("{:?}", f.file_type())
            .to_uppercase()
            .replace("MPEG", "MP3"),
        ..Default::default()
    };
    if let Some(tag) = f.primary_tag().or_else(|| f.first_tag()) {
        let s = |v: Option<std::borrow::Cow<'_, str>>| {
            v.map(|v| v.trim().to_string()).unwrap_or_default()
        };
        m.title = s(tag.title());
        m.artist = s(tag.artist());
        m.album = s(tag.album());
        m.genre = s(tag.genre());
        m.comment = s(tag.comment());
        m.track_no = tag.track();
        m.year = [
            ItemKey::Year,
            ItemKey::RecordingDate,
            ItemKey::OriginalReleaseDate,
        ]
        .iter()
        .find_map(|k| tag.get_string(k))
        .map(|y| y.chars().take(4).collect())
        .unwrap_or_default();
        m.copyright = tag
            .get_string(&ItemKey::CopyrightMessage)
            .unwrap_or("")
            .to_string();
        if m.artist.is_empty() {
            m.artist = tag
                .get_string(&ItemKey::AlbumArtist)
                .unwrap_or("")
                .to_string();
        }
    }
    Ok(m)
}

/// The picture embedded in a file's tags: the front cover if marked, else
/// the first one.
pub fn embedded_picture(loc: &Location) -> Option<Vec<u8>> {
    use lofty::picture::PictureType;
    use lofty::prelude::*;
    let f = tagged(loc).ok()?;
    let pics: Vec<_> = f.tags().iter().flat_map(|t| t.pictures().iter()).collect();
    pics.iter()
        .find(|p| p.pic_type() == PictureType::CoverFront)
        .or_else(|| pics.first())
        .map(|p| p.data().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aiff(rate: [u8; 10]) -> Vec<u8> {
        let mut comm = vec![0, 1, 0, 0, 0, 4, 0, 16];
        comm.extend_from_slice(&rate);
        let mut body = b"AIFF".to_vec();
        body.extend_from_slice(b"COMT\0\0\0\x03abc\0");
        body.extend_from_slice(b"COMM");
        body.extend_from_slice(&(comm.len() as u32).to_be_bytes());
        body.extend_from_slice(&comm);
        body.extend_from_slice(b"SSND\0\0\0\x10");
        body.extend_from_slice(&[0; 16]);
        let mut d = b"FORM".to_vec();
        d.extend_from_slice(&(body.len() as u32).to_be_bytes());
        d.extend_from_slice(&body);
        d
    }

    #[test]
    fn measures_a_fragmented_mp4() {
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/fragmented.m4a");
        let loc = Location::Fs(file.into());
        let about_3s = |ms: Option<u64>| ms.is_some_and(|ms| (2950..3200).contains(&ms));
        assert!(about_3s(meta(&loc).unwrap().length_ms));
        let mut d = SymDecoder::open(&loc).unwrap();
        assert!(about_3s(d.duration_ms()), "{:?}", d.duration_ms());
        let left = |d: &mut SymDecoder| {
            let (mut buf, mut n) = (vec![0.0; 4096], 0);
            loop {
                match d.read(&mut buf).unwrap() {
                    0 => break n * 1000 / d.sample_rate() as usize,
                    got => n += got,
                }
            }
        };
        assert!((2950..3200).contains(&left(&mut d)));
        d.seek(2000).unwrap();
        assert!((950..1200).contains(&left(&mut d)));
    }

    #[test]
    fn reads_aiff_rates() {
        let rate = |b: [u8; 10]| aiff_rate(&mut Cursor::new(aiff(b)));
        // 44100 Hz.
        assert_eq!(
            rate([0x40, 0x0e, 0xac, 0x44, 0, 0, 0, 0, 0, 0]),
            Some(44100)
        );
        assert_eq!(rate([0; 10]), Some(0));
        // 0.5 Hz.
        assert_eq!(rate([0x3f, 0xfe, 0x80, 0, 0, 0, 0, 0, 0, 0]), Some(0));
        assert_eq!(aiff_rate(&mut Cursor::new(b"RIFF....WAVE".to_vec())), None);
    }

    #[test]
    fn refuses_an_aiff_with_no_rate() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.aiff");
        std::fs::write(&path, aiff([0; 10])).unwrap();
        assert!(SymDecoder::open(&Location::Fs(path)).is_err());
    }

    fn mp4_box(kind: &[u8], body: &[u8]) -> Vec<u8> {
        let mut b = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        b.extend_from_slice(kind);
        b.extend_from_slice(body);
        b
    }

    fn mp4(stts_count: u32) -> Vec<u8> {
        let mut stts = vec![0, 0, 0, 0];
        stts.extend_from_slice(&stts_count.to_be_bytes());
        stts.extend_from_slice(&[0, 0, 0, 1, 0, 0, 4, 0]);
        let stbl = mp4_box(b"stbl", &mp4_box(b"stts", &stts));
        let minf = mp4_box(b"minf", &stbl);
        let mdia = mp4_box(b"mdia", &minf);
        let trak = mp4_box(b"trak", &mdia);
        let mut d = mp4_box(b"ftyp", b"M4A \0\0\0\0");
        d.extend_from_slice(&mp4_box(b"moov", &trak));
        d
    }

    #[test]
    fn checks_mp4_table_sizes() {
        assert!(mp4_tables_fit(&mut Cursor::new(mp4(1))));
        assert!(!mp4_tables_fit(&mut Cursor::new(mp4(0x0fff_fff0))));
        assert!(mp4_tables_fit(&mut Cursor::new(
            b"not an mp4 file".to_vec()
        )));
        let seed = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fuzz/seeds/tone.m4a"
        ))
        .unwrap();
        let start = seed.iter().position(|&b| b == 0).unwrap() + 1;
        assert!(mp4_tables_fit(&mut Cursor::new(seed[start..].to_vec())));
    }
}
