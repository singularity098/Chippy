//! Speex (`.spx`): speech in an Ogg stream, decoded by libspeex. The Ogg
//! pages are read here; the packets go to libspeex frame by frame.

use anyhow::{anyhow, bail, Result};
use std::os::raw::{c_int, c_void};

use super::Decoder;
use crate::meta::TrackMeta;
use crate::vfs::Location;
use speex_sys as ffi;

/// The Speex header (the stream's first packet).
#[derive(Debug, Clone, PartialEq)]
struct Header {
    rate: u32,
    /// 0 narrowband, 1 wideband, 2 ultra-wideband.
    mode: i32,
    channels: u32,
    bitrate: i32,
    frames_per_packet: u32,
    extra_headers: u32,
}

fn le32(d: &[u8], at: usize) -> i32 {
    i32::from_le_bytes(d[at..at + 4].try_into().unwrap())
}

fn parse_header(p: &[u8]) -> Result<Header> {
    if p.len() < 80 || &p[..8] != b"Speex   " {
        bail!("not a Speex stream");
    }
    let h = Header {
        rate: le32(p, 36).max(0) as u32,
        mode: le32(p, 40),
        channels: le32(p, 48).max(0) as u32,
        bitrate: le32(p, 52),
        frames_per_packet: le32(p, 64).max(1) as u32,
        extra_headers: le32(p, 68).max(0) as u32,
    };
    if !(0..ffi::SPEEX_NB_MODES).contains(&h.mode) {
        bail!("unknown Speex mode {}", h.mode);
    }
    if !(1..=2).contains(&h.channels) || !(1000..=192_000).contains(&h.rate) {
        bail!("unsupported Speex stream");
    }
    Ok(h)
}

/// The packets of an Ogg file's first logical stream, with the granule
/// position of the page each one ends on (-1 when no packet ends there).
fn ogg_packets(d: &[u8]) -> Result<Vec<(Vec<u8>, i64)>> {
    let mut out = Vec::new();
    let mut partial: Vec<u8> = Vec::new();
    let mut serial = None;
    let mut pos = 0;
    while pos + 27 <= d.len() {
        if &d[pos..pos + 4] != b"OggS" {
            // Resynchronise on the next page.
            match d[pos + 1..].windows(4).position(|w| w == b"OggS") {
                Some(i) => {
                    pos += 1 + i;
                    continue;
                }
                None => break,
            }
        }
        let granule = i64::from_le_bytes(d[pos + 6..pos + 14].try_into().unwrap());
        let page_serial = u32::from_le_bytes(d[pos + 14..pos + 18].try_into().unwrap());
        let nsegs = d[pos + 26] as usize;
        let lacing_end = pos + 27 + nsegs;
        if lacing_end > d.len() {
            break;
        }
        let lacing = &d[pos + 27..lacing_end];
        let body_len: usize = lacing.iter().map(|&l| l as usize).sum();
        if lacing_end + body_len > d.len() {
            break;
        }
        if *serial.get_or_insert(page_serial) == page_serial {
            let mut at = lacing_end;
            let mut ended = Vec::new();
            for &l in lacing {
                partial.extend_from_slice(&d[at..at + l as usize]);
                at += l as usize;
                if l < 255 {
                    ended.push(std::mem::take(&mut partial));
                }
            }
            let n = ended.len();
            for (i, p) in ended.into_iter().enumerate() {
                out.push((p, if i + 1 == n { granule } else { -1 }));
            }
        }
        pos = lacing_end + body_len;
    }
    if out.is_empty() {
        bail!("not an Ogg file");
    }
    Ok(out)
}

/// The tags of a Vorbis-style comment packet: (lowercase key, value).
fn comments(p: &[u8]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let read32 = |at: usize| -> Option<usize> {
        Some(u32::from_le_bytes(p.get(at..at + 4)?.try_into().ok()?) as usize)
    };
    let Some(vendor) = read32(0) else { return out };
    let mut at = 4 + vendor;
    let Some(n) = read32(at) else { return out };
    at += 4;
    for _ in 0..n.min(1024) {
        let Some(len) = read32(at) else { break };
        at += 4;
        let Some(c) = p.get(at..at + len) else { break };
        at += len;
        if let Some((k, v)) = String::from_utf8_lossy(c).split_once('=') {
            out.push((k.to_ascii_lowercase(), v.to_string()));
        }
    }
    out
}

/// A Speex stream read from its file: header, tags and audio packets.
struct Stream {
    header: Header,
    tags: Vec<(String, String)>,
    packets: Vec<Vec<u8>>,
    /// Samples (per channel) the stream holds, by its last granule.
    total: Option<u64>,
}

fn read_stream(loc: &Location) -> Result<Stream> {
    let data = loc.read()?;
    let mut packets = ogg_packets(&data)?.into_iter();
    let (first, _) = packets.next().ok_or_else(|| anyhow!("empty stream"))?;
    let header = parse_header(&first)?;
    let tags = packets
        .next()
        .map(|(p, _)| comments(&p))
        .unwrap_or_default();
    let audio: Vec<(Vec<u8>, i64)> = packets.skip(header.extra_headers as usize).collect();
    let total = audio
        .iter()
        .rev()
        .find(|(_, g)| *g > 0)
        .map(|(_, g)| *g as u64);
    Ok(Stream {
        header,
        tags,
        packets: audio.into_iter().map(|(p, _)| p).collect(),
        total,
    })
}

/// The stream's tags: (lowercase name, value).
pub fn raw_tags(loc: &Location) -> Vec<(String, String)> {
    read_stream(loc).map(|s| s.tags).unwrap_or_default()
}

pub struct SpeexDecoder {
    state: *mut c_void,
    stereo: *mut c_void,
    bits: Box<ffi::SpeexBits>,
    /// Owned by libspeex through the handler: kept alive and in place.
    _callback: Box<ffi::SpeexCallback>,
    stream: Stream,
    frame_size: usize,
    /// The next packet to decode.
    packet: usize,
    /// Frames of the packet loaded in `bits` still to decode.
    frames_left: u32,
    /// Samples (per channel) decoded so far.
    pos: u64,
    /// Samples (per channel) still to drop: the decoder's look-ahead at the
    /// start, the rest of a packet after a seek.
    skip: u64,
    lookahead: u64,
    buf: Vec<f32>,
    pending: Vec<f32>,
    pending_at: usize,
}

// The decoder states belong to this value alone.
unsafe impl Send for SpeexDecoder {}

impl Drop for SpeexDecoder {
    fn drop(&mut self) {
        unsafe {
            ffi::speex_bits_destroy(&mut *self.bits);
            ffi::speex_decoder_destroy(self.state);
            ffi::speex_stereo_state_destroy(self.stereo);
        }
    }
}

impl SpeexDecoder {
    pub fn open(loc: &Location) -> Result<Self> {
        let stream = read_stream(loc)?;
        let h = &stream.header;
        unsafe {
            let mode = ffi::speex_lib_get_mode(h.mode);
            if mode.is_null() {
                bail!("unknown Speex mode {}", h.mode);
            }
            let state = ffi::speex_decoder_init(mode);
            if state.is_null() {
                bail!("cannot start the Speex decoder");
            }
            let stereo = ffi::speex_stereo_state_init();
            let mut on: c_int = 1;
            ffi::speex_decoder_ctl(state, ffi::SPEEX_SET_ENH, (&mut on as *mut c_int).cast());
            let mut rate = h.rate as c_int;
            ffi::speex_decoder_ctl(
                state,
                ffi::SPEEX_SET_SAMPLING_RATE,
                (&mut rate as *mut c_int).cast(),
            );
            let mut frame_size: c_int = 0;
            ffi::speex_decoder_ctl(
                state,
                ffi::SPEEX_GET_FRAME_SIZE,
                (&mut frame_size as *mut c_int).cast(),
            );
            let mut lookahead: c_int = 0;
            ffi::speex_decoder_ctl(
                state,
                ffi::SPEEX_GET_LOOKAHEAD,
                (&mut lookahead as *mut c_int).cast(),
            );
            // Stereo streams carry the balance in-band, for this handler.
            let mut callback = Box::new(ffi::SpeexCallback {
                callback_id: ffi::SPEEX_INBAND_STEREO,
                func: Some(ffi::speex_std_stereo_request_handler),
                data: stereo,
                reserved1: std::ptr::null_mut(),
                reserved2: 0,
            });
            ffi::speex_decoder_ctl(
                state,
                ffi::SPEEX_SET_HANDLER,
                (&mut *callback as *mut ffi::SpeexCallback).cast(),
            );
            let mut bits: Box<ffi::SpeexBits> = Box::new(std::mem::zeroed());
            ffi::speex_bits_init(&mut *bits);
            let frame_size = frame_size.max(1) as usize;
            let lookahead = lookahead.max(0) as u64;
            Ok(SpeexDecoder {
                state,
                stereo,
                bits,
                _callback: callback,
                stream,
                frame_size,
                packet: 0,
                frames_left: 0,
                pos: 0,
                skip: lookahead,
                lookahead,
                buf: vec![0.0; frame_size * 2],
                pending: Vec::new(),
                pending_at: 0,
            })
        }
    }

    fn samples_per_packet(&self) -> u64 {
        self.frame_size as u64 * self.stream.header.frames_per_packet as u64
    }

    /// The samples that play (the decoder's look-ahead left out).
    fn length(&self) -> u64 {
        let by_packets = self.stream.packets.len() as u64 * self.samples_per_packet();
        // The granule counts what plays, without the look-ahead.
        let decoded = by_packets.saturating_sub(self.lookahead);
        self.stream.total.map_or(decoded, |t| t.min(decoded))
    }

    /// Decodes the next frame into `pending` (stereo); false at the end.
    fn decode_frame(&mut self) -> bool {
        loop {
            if self.frames_left == 0 {
                let Some(p) = self.stream.packets.get(self.packet) else {
                    return false;
                };
                self.packet += 1;
                unsafe {
                    ffi::speex_bits_read_from(&mut *self.bits, p.as_ptr().cast(), p.len() as c_int)
                };
                self.frames_left = self.stream.header.frames_per_packet;
            }
            self.frames_left -= 1;
            let r =
                unsafe { ffi::speex_decode(self.state, &mut *self.bits, self.buf.as_mut_ptr()) };
            if r == -1 {
                // The end of the stream, or of this packet's frames.
                self.frames_left = 0;
                continue;
            }
            if r != 0 || unsafe { ffi::speex_bits_remaining(&mut *self.bits) } < 0 {
                // Corrupt: on to the next packet.
                self.frames_left = 0;
                continue;
            }
            let n = self.frame_size;
            if self.stream.header.channels == 2 {
                unsafe { ffi::speex_decode_stereo(self.buf.as_mut_ptr(), n as c_int, self.stereo) };
            }
            let drop = self.skip.min(n as u64) as usize;
            self.skip -= drop as u64;
            self.pending.clear();
            self.pending_at = 0;
            let scale = 1.0 / 32768.0;
            for i in drop..n {
                let (l, r) = if self.stream.header.channels == 2 {
                    (self.buf[2 * i], self.buf[2 * i + 1])
                } else {
                    (self.buf[i], self.buf[i])
                };
                self.pending.push(l * scale);
                self.pending.push(r * scale);
            }
            return true;
        }
    }
}

impl Decoder for SpeexDecoder {
    fn sample_rate(&self) -> u32 {
        self.stream.header.rate
    }

    fn duration_ms(&self) -> Option<u64> {
        Some(self.length() * 1000 / self.stream.header.rate as u64)
    }

    fn read(&mut self, out: &mut [f32]) -> Result<usize> {
        let want = out.len() / 2;
        let end = self.length();
        let mut done = 0;
        while done < want && self.pos < end {
            if self.pending_at >= self.pending.len() && !self.decode_frame() {
                break;
            }
            let have = (self.pending.len() - self.pending_at) / 2;
            let n = have.min(want - done).min((end - self.pos) as usize);
            out[done * 2..(done + n) * 2]
                .copy_from_slice(&self.pending[self.pending_at..self.pending_at + n * 2]);
            self.pending_at += n * 2;
            done += n;
            self.pos += n as u64;
        }
        Ok(done)
    }

    fn seek(&mut self, ms: u64) -> Result<()> {
        let target = (ms * self.stream.header.rate as u64 / 1000).min(self.length());
        // From two packets early, so the decoder's state has settled by
        // the place.
        let spp = self.samples_per_packet();
        let at = target + self.lookahead;
        let packet = (at / spp).saturating_sub(2);
        unsafe { ffi::speex_decoder_ctl(self.state, ffi::SPEEX_RESET_STATE, std::ptr::null_mut()) };
        self.packet = packet as usize;
        self.frames_left = 0;
        self.skip = at - packet * spp;
        self.pos = target;
        self.pending.clear();
        self.pending_at = 0;
        Ok(())
    }
}

pub fn open(loc: &Location) -> Result<SpeexDecoder> {
    SpeexDecoder::open(loc)
}

pub fn meta(loc: &Location) -> Result<TrackMeta> {
    let s = read_stream(loc)?;
    let h = &s.header;
    let mut m = TrackMeta {
        format: format!(
            "Speex ({})",
            ["narrowband", "wideband", "ultra-wideband"][h.mode as usize]
        ),
        sample_rate: Some(h.rate),
        channels: Some(h.channels),
        ..Default::default()
    };
    if let Some(total) = s.total {
        m.length_ms = Some(total * 1000 / h.rate as u64);
        let bytes: usize = s.packets.iter().map(Vec::len).sum();
        m.bitrate_kbps = (bytes as u64 * 8 * h.rate as u64)
            .checked_div(total)
            .map(|b| (b / 1000) as u32);
    }
    if m.bitrate_kbps.is_none() && h.bitrate > 0 {
        m.bitrate_kbps = Some(h.bitrate as u32 / 1000);
    }
    for (k, v) in s.tags {
        let field = match k.as_str() {
            "title" => &mut m.title,
            "artist" => &mut m.artist,
            "album" => &mut m.album,
            "genre" => &mut m.genre,
            "date" | "year" => &mut m.year,
            "comment" | "description" => &mut m.comment,
            "copyright" => &mut m.copyright,
            "tracknumber" => {
                m.track_no = v.split('/').next().and_then(|n| n.trim().parse().ok());
                continue;
            }
            _ => continue,
        };
        if field.is_empty() {
            *field = v;
        }
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_vorbis_comments() {
        let mut p = Vec::new();
        p.extend(4u32.to_le_bytes());
        p.extend(b"test");
        p.extend(2u32.to_le_bytes());
        for c in ["TITLE=Hello", "artist=Me"] {
            p.extend((c.len() as u32).to_le_bytes());
            p.extend(c.as_bytes());
        }
        assert_eq!(
            comments(&p),
            [
                ("title".to_string(), "Hello".to_string()),
                ("artist".to_string(), "Me".to_string())
            ]
        );
    }

    /// An Ogg page holding whole packets.
    fn page(packets: &[Vec<u8>], granule: i64, seq: u32, flags: u8) -> Vec<u8> {
        let mut lacing = Vec::new();
        for p in packets {
            lacing.extend(std::iter::repeat_n(255u8, p.len() / 255));
            lacing.push((p.len() % 255) as u8);
        }
        let mut v = b"OggS\0".to_vec();
        v.push(flags);
        v.extend(granule.to_le_bytes());
        v.extend(7u32.to_le_bytes());
        v.extend(seq.to_le_bytes());
        v.extend(0u32.to_le_bytes()); // CRC: not checked
        v.push(lacing.len() as u8);
        v.extend(lacing);
        for p in packets {
            v.extend(p);
        }
        v
    }

    /// A wideband Speex file of `secs` seconds of a 440 Hz tone (mono or
    /// stereo), made with libspeex's encoder.
    fn speex_file(secs: u32, channels: u32) -> Vec<u8> {
        let rate = 16_000u32;
        let mut head = b"Speex   ".to_vec();
        head.extend(b"1.2.1\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0");
        for v in [
            1i32,
            80,
            rate as i32,
            1,
            4,
            channels as i32,
            -1,
            320,
            0,
            1,
            0,
            0,
            0,
        ] {
            head.extend(v.to_le_bytes());
        }
        let mut tags = Vec::new();
        tags.extend(4u32.to_le_bytes());
        tags.extend(b"test");
        tags.extend(1u32.to_le_bytes());
        tags.extend(11u32.to_le_bytes());
        tags.extend(b"TITLE=Tone!");
        let mut file = page(&[head], 0, 0, 2);
        file.extend(page(&[tags], 0, 1, 0));
        unsafe {
            let enc = ffi::speex_encoder_init(ffi::speex_lib_get_mode(1));
            let mut bits: ffi::SpeexBits = std::mem::zeroed();
            ffi::speex_bits_init(&mut bits);
            let frames = secs * rate / 320;
            let mut t = 0u32;
            for f in 0..frames {
                let mut buf = vec![0f32; 640];
                for i in 0..320 {
                    let s =
                        (t as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin() * 12000.0;
                    if channels == 2 {
                        buf[2 * i] = s;
                        buf[2 * i + 1] = s * 0.5;
                    } else {
                        buf[i] = s;
                    }
                    t += 1;
                }
                ffi::speex_bits_reset(&mut bits);
                if channels == 2 {
                    ffi::speex_encode_stereo(buf.as_mut_ptr(), 320, &mut bits);
                }
                ffi::speex_encode(enc, buf.as_mut_ptr(), &mut bits);
                let mut out = vec![0u8; 400];
                let n = ffi::speex_bits_write(&mut bits, out.as_mut_ptr().cast(), 400);
                out.truncate(n as usize);
                let granule = ((f + 1) * 320) as i64;
                let last = if f + 1 == frames { 4 } else { 0 };
                file.extend(page(&[out], granule, f + 2, last));
            }
            ffi::speex_bits_destroy(&mut bits);
            ffi::speex_encoder_destroy(enc);
        }
        file
    }

    fn decode_all(d: &mut SpeexDecoder) -> Vec<f32> {
        let mut all = Vec::new();
        let mut buf = vec![0f32; 4096];
        loop {
            let n = d.read(&mut buf).unwrap();
            if n == 0 {
                break all;
            }
            all.extend_from_slice(&buf[..n * 2]);
        }
    }

    #[test]
    fn decodes_and_seeks() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("tone.spx");
        std::fs::write(&p, speex_file(2, 1)).unwrap();
        let loc = Location::Fs(p);
        let m = meta(&loc).unwrap();
        assert_eq!(m.title, "Tone!");
        assert_eq!(m.sample_rate, Some(16_000));
        assert_eq!(m.length_ms, Some(2000));
        assert_eq!(m.format, "Speex (wideband)");
        let mut d = open(&loc).unwrap();
        assert_eq!(d.sample_rate(), 16_000);
        let all = decode_all(&mut d);
        let len = d.duration_ms().unwrap();
        assert!((1950..=2000).contains(&len), "{len}");
        assert_eq!(all.len() as u64 / 2, len * 16);
        let tail = &all[8000..all.len() - 2000];
        let pitch = crate::decode::testing::pitch(tail, 16_000);
        assert!((pitch - 440.0).abs() < 10.0, "{pitch}");
        let loud = tail.iter().map(|s| s.abs()).fold(0f32, f32::max);
        assert!(loud > 0.2, "{loud}");
        d.seek(1500).unwrap();
        let rest = decode_all(&mut d);
        assert_eq!(rest.len() as u64 / 2, (len - 1500) * 16);
        let pitch = crate::decode::testing::pitch(&rest[2000..], 16_000);
        assert!((pitch - 440.0).abs() < 10.0, "{pitch}");
    }

    #[test]
    fn decodes_stereo() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("tone.spx");
        std::fs::write(&p, speex_file(1, 2)).unwrap();
        let mut d = open(&Location::Fs(p)).unwrap();
        let all = decode_all(&mut d);
        let (l, r) = all[8000..].chunks(2).fold((0f32, 0f32), |(l, r), f| {
            (l.max(f[0].abs()), r.max(f[1].abs()))
        });
        assert!(l > 0.2 && r > 0.1 && r < l, "{l} {r}");
    }

    #[test]
    fn rejects_other_streams() {
        assert!(parse_header(b"OpusHead").is_err());
        assert!(ogg_packets(b"not ogg at all, not at all, no").is_err());
    }
}
