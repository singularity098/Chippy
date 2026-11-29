//! The DOS and Windows music formats that are MIDI in other clothes, turned
//! into Standard MIDI files so they play (and export, and show as tab) like
//! any MIDI file:
//!
//! * **DMX MUS** (Doom, Heretic, Hexen, Strife, Raptor...): 140 ticks a
//!   second, drums on channel 15, its own controller numbers.
//! * **XMIDI** (`.xmi`, the Miles Sound System's): IFF chunks holding one or
//!   more songs; notes carry their length instead of a note-off, delays are
//!   runs of bytes, and the clock is 120 Hz whatever the tempo events say.
//! * **HMP** (HMI's Sound Operating System, Descent...): tracks with delays
//!   written low bits first, ticking at the file's rate.
//! * **HMI** (later SOS songs): tracks whose notes carry their length, and
//!   SOS events of their own.
//! * **MIDS** (Windows MIDI streams in RIFF): blocks of `MIDIEVENT`s.
//!
//! Standard MIDI files (and RIFF RMID) come back as they are.

use anyhow::{bail, Context, Result};
use std::borrow::Cow;

/// What kind of MIDI file `data` is, by its first bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Smf,
    Rmi,
    Mus,
    Xmi,
    Hmp,
    Hmi,
    Mids,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Smf => "MIDI",
            Kind::Rmi => "RIFF MIDI",
            Kind::Mus => "DMX MUS",
            Kind::Xmi => "XMIDI",
            Kind::Hmp => "HMI HMP",
            Kind::Hmi => "HMI SOS",
            Kind::Mids => "MIDI stream",
        }
    }
}

pub fn kind(data: &[u8]) -> Option<Kind> {
    let at = |i: usize, s: &[u8]| data.get(i..i + s.len()) == Some(s);
    if at(0, b"MUS\x1a") {
        Some(Kind::Mus)
    } else if at(0, b"HMIMIDIP") {
        Some(Kind::Hmp)
    } else if at(0, b"HMI-MIDISONG061595") {
        Some(Kind::Hmi)
    } else if at(0, b"RIFF") && at(8, b"RMID") {
        Some(Kind::Rmi)
    } else if at(0, b"RIFF") && at(8, b"MIDS") {
        Some(Kind::Mids)
    } else if at(0, b"FORM") && (at(8, b"XDIR") || at(8, b"XMID")) {
        Some(Kind::Xmi)
    } else if data.windows(4).take(4096).any(|w| w == b"MThd") {
        Some(Kind::Smf)
    } else {
        None
    }
}

/// How many songs the file holds: XMIDI files can hold several, the rest
/// one.
pub fn song_count(data: &[u8]) -> usize {
    match kind(data) {
        Some(Kind::Xmi) => xmi_songs(data).len().max(1),
        _ => 1,
    }
}

/// The Standard MIDI file of song `song` (0-based) of a MIDI-like file.
pub fn to_smf(data: &[u8], song: u32) -> Result<Cow<'_, [u8]>> {
    Ok(match kind(data) {
        Some(Kind::Smf) | Some(Kind::Rmi) => Cow::Borrowed(data),
        Some(Kind::Mus) => Cow::Owned(mus(data)?),
        Some(Kind::Xmi) => {
            let songs = xmi_songs(data);
            let evnt = songs
                .get(song as usize)
                .or(songs.first())
                .context("no song in the XMIDI file")?;
            Cow::Owned(xmi(evnt)?)
        }
        Some(Kind::Hmp) => Cow::Owned(hmp(data)?),
        Some(Kind::Hmi) => Cow::Owned(hmi(data)?),
        Some(Kind::Mids) => Cow::Owned(mids(data)?),
        None => bail!("not a MIDI file"),
    })
}

// --------------------------------------------------------- writing an SMF

/// Events gathered at absolute ticks, written out as a format 0 file.
struct Smf {
    division: u16,
    /// (tick, order, bytes): order puts note-offs first among events at
    /// the same tick (an off and a new note on the same key), except a
    /// note's own off at the tick it starts.
    events: Vec<(u64, u8, u32, Vec<u8>)>,
    seq: u32,
}

impl Smf {
    fn new(division: u16, us_per_beat: u32) -> Smf {
        let mut s = Smf {
            division,
            events: Vec::new(),
            seq: 0,
        };
        let t = us_per_beat.min(0xFF_FFFF);
        s.push(
            0,
            vec![0xff, 0x51, 3, (t >> 16) as u8, (t >> 8) as u8, t as u8],
        );
        s
    }

    fn push(&mut self, tick: u64, bytes: Vec<u8>) {
        self.events.push((tick, 1, self.seq, bytes));
        self.seq += 1;
    }

    /// A note-off `len` ticks after a note started at `tick`.
    fn off(&mut self, tick: u64, len: u64, ch: u8, key: u8) {
        let order = if len == 0 { 2 } else { 0 };
        self.events.push((
            tick + len,
            order,
            self.seq,
            vec![0x80 | ch, key & 0x7f, 0x40],
        ));
        self.seq += 1;
    }

    /// A channel message (its length from its status byte).
    fn channel(&mut self, tick: u64, status: u8, d1: u8, d2: u8) {
        let bytes = if matches!(status & 0xf0, 0xc0 | 0xd0) {
            vec![status, d1 & 0x7f]
        } else {
            vec![status, d1 & 0x7f, d2 & 0x7f]
        };
        self.push(tick, bytes);
    }

    fn meta(&mut self, tick: u64, kind: u8, body: &[u8]) {
        let mut b = vec![0xff, kind];
        put_varlen(&mut b, body.len() as u32);
        b.extend_from_slice(body);
        self.push(tick, b);
    }

    fn finish(mut self) -> Vec<u8> {
        self.events
            .sort_by_key(|&(tick, order, seq, _)| (tick, order, seq));
        let mut trk = Vec::new();
        let mut last = 0u64;
        for (tick, _, _, bytes) in &self.events {
            put_varlen(&mut trk, (tick - last).min(0x0FFF_FFFF) as u32);
            last = *tick;
            trk.extend_from_slice(bytes);
        }
        trk.extend_from_slice(&[0, 0xff, 0x2f, 0]);
        let mut f = b"MThd".to_vec();
        f.extend(6u32.to_be_bytes());
        f.extend(0u16.to_be_bytes());
        f.extend(1u16.to_be_bytes());
        f.extend(self.division.to_be_bytes());
        f.extend(b"MTrk");
        f.extend((trk.len() as u32).to_be_bytes());
        f.extend(trk);
        f
    }
}

fn put_varlen(out: &mut Vec<u8>, v: u32) {
    let mut bytes = [0u8; 5];
    let mut n = 0;
    let mut v = v;
    loop {
        bytes[n] = (v & 0x7f) as u8;
        n += 1;
        v >>= 7;
        if v == 0 {
            break;
        }
    }
    for i in (0..n).rev() {
        out.push(bytes[i] | if i > 0 { 0x80 } else { 0 });
    }
}

/// A MIDI variable-length number (high bit: more bytes follow).
fn varlen(d: &[u8], p: &mut usize) -> Option<u32> {
    let mut v = 0u32;
    for _ in 0..5 {
        let b = *d.get(*p)?;
        *p += 1;
        v = (v << 7) | (b & 0x7f) as u32;
        if b & 0x80 == 0 {
            return Some(v);
        }
    }
    Some(v)
}

fn le16(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(at..at + 2)?.try_into().ok()?))
}

fn le32(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(at..at + 4)?.try_into().ok()?))
}

fn be32(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(d.get(at..at + 4)?.try_into().ok()?))
}

/// The Miles and HMI drivers' own controllers (loops, channel locking,
/// callbacks...): not for a synthesizer.
fn driver_controller(c: u8) -> bool {
    (110..=120).contains(&c)
}

/// How many data bytes a channel message has.
fn data_len(status: u8) -> usize {
    if matches!(status & 0xf0, 0xc0 | 0xd0) {
        1
    } else {
        2
    }
}

// ------------------------------------------------------------------- MUS

fn mus(d: &[u8]) -> Result<Vec<u8>> {
    let len = le16(d, 4).context("short MUS file")? as usize;
    let start = le16(d, 6).context("short MUS file")? as usize;
    if start >= d.len() {
        bail!("the MUS file has no score");
    }
    let score = &d[start..(start + len).min(d.len()).max(start)];
    // Some files give a wrong length: read to the end of the file then.
    let score = if score.len() < 2 { &d[start..] } else { score };
    // 140 ticks a second: 70 to a 500 000 µs beat.
    let mut smf = Smf::new(70, 500_000);
    let mut volume = [127u8; 16];
    let (mut p, mut tick) = (0usize, 0u64);
    // MUS keeps drums on channel 15; MIDI on 10 (9 from 0).
    let channel = |c: u8| match c {
        15 => 9,
        9 => 15,
        c => c,
    };
    let byte = |p: &mut usize| -> Option<u8> {
        let b = score.get(*p).copied();
        *p += 1;
        b
    };
    while let Some(ev) = byte(&mut p) {
        let ch = channel(ev & 0x0f);
        match (ev >> 4) & 7 {
            0 => {
                let Some(key) = byte(&mut p) else { break };
                smf.channel(tick, 0x80 | ch, key, 0x40);
            }
            1 => {
                let Some(key) = byte(&mut p) else { break };
                if key & 0x80 != 0 {
                    let Some(v) = byte(&mut p) else { break };
                    volume[ch as usize] = v.min(127);
                }
                smf.channel(tick, 0x90 | ch, key, volume[ch as usize].max(1));
            }
            2 => {
                let Some(v) = byte(&mut p) else { break };
                let bend = v as u16 * 64;
                smf.channel(tick, 0xe0 | ch, (bend & 0x7f) as u8, (bend >> 7) as u8);
            }
            3 => {
                let Some(c) = byte(&mut p) else { break };
                let cc = match c {
                    10 => 120, // all sounds off
                    11 => 123, // all notes off
                    12 => 126, // mono
                    13 => 127, // poly
                    14 => 121, // reset all controllers
                    _ => 0,
                };
                if cc != 0 {
                    smf.channel(tick, 0xb0 | ch, cc, 0);
                }
            }
            4 => {
                let (Some(c), Some(v)) = (byte(&mut p), byte(&mut p)) else {
                    break;
                };
                let v = v.min(127);
                if c == 0 {
                    smf.channel(tick, 0xc0 | ch, v, 0);
                } else {
                    let cc = match c {
                        1 => 0,   // bank select
                        2 => 1,   // modulation
                        3 => 7,   // volume
                        4 => 10,  // pan
                        5 => 11,  // expression
                        6 => 91,  // reverb
                        7 => 93,  // chorus
                        8 => 64,  // sustain
                        9 => 67,  // soft pedal
                        _ => 255, // unknown
                    };
                    if cc != 255 {
                        smf.channel(tick, 0xb0 | ch, cc, v);
                    }
                }
            }
            // End of a measure: nothing to do.
            5 => {}
            // The end of the score (6), or something unknown (7).
            _ => break,
        }
        if ev & 0x80 != 0 {
            let Some(delay) = varlen(score, &mut p) else {
                break;
            };
            tick += delay as u64;
        }
    }
    Ok(smf.finish())
}

// ------------------------------------------------------------------ XMIDI

/// The EVNT chunk of each song, in order.
fn xmi_songs(d: &[u8]) -> Vec<&[u8]> {
    fn walk<'a>(d: &'a [u8], out: &mut Vec<&'a [u8]>, depth: u32) {
        let mut p = 0;
        while p + 8 <= d.len() && depth < 8 {
            let id = &d[p..p + 4];
            let len = be32(d, p + 4).unwrap_or(0) as usize;
            let body = &d[p + 8..(p + 8).saturating_add(len).min(d.len())];
            match id {
                b"FORM" | b"CAT " if body.len() >= 4 => walk(&body[4..], out, depth + 1),
                b"EVNT" => out.push(body),
                _ => {}
            }
            p = p.saturating_add(8 + len);
            // IFF pads chunks to an even length; not every XMIDI writer did.
            if len & 1 == 1 && d.get(p) == Some(&0) {
                p += 1;
            }
        }
    }
    let mut out = Vec::new();
    walk(d, &mut out, 0);
    out
}

fn xmi(d: &[u8]) -> Result<Vec<u8>> {
    // The Miles driver plays at 120 Hz: 60 ticks to a 500 000 µs beat.
    let mut smf = Smf::new(60, 500_000);
    let (mut p, mut tick) = (0usize, 0u64);
    let mut loop_forever = false;
    while p < d.len() {
        let status = d[p];
        p += 1;
        // Delays are runs of bytes under 0x80, added up.
        if status < 0x80 {
            tick += status as u64;
            continue;
        }
        match status {
            0xff => {
                let Some(&kind) = d.get(p) else { break };
                p += 1;
                let Some(len) = varlen(d, &mut p) else { break };
                let body = &d[p.min(d.len())..(p + len as usize).min(d.len())];
                p += len as usize;
                match kind {
                    0x2f => break,
                    // Tempo changes: the driver doesn't follow them.
                    0x51 => {}
                    0x01..=0x07 => smf.meta(tick, kind, body),
                    _ => {}
                }
            }
            0xf0 | 0xf7 => {
                let Some(len) = varlen(d, &mut p) else { break };
                p += len as usize;
            }
            0xf1..=0xfe => {}
            _ => {
                let n = data_len(status);
                if p + n > d.len() {
                    break;
                }
                let d1 = d[p];
                let d2 = if n == 2 { d[p + 1] } else { 0 };
                p += n;
                let ch = status & 0x0f;
                match status & 0xf0 {
                    0x90 => {
                        // A note says how long it lasts.
                        let Some(len) = varlen(d, &mut p) else { break };
                        if d2 > 0 {
                            smf.channel(tick, status, d1, d2);
                            smf.off(tick, len as u64, ch, d1);
                        }
                    }
                    0xb0 => {
                        // FOR/NEXT loops: an endless one's NEXT ends the
                        // song (what follows is never played).
                        if d1 == 116 && d2 == 0 {
                            loop_forever = true;
                        } else if d1 == 117 && d2 >= 64 && loop_forever {
                            break;
                        }
                        if !driver_controller(d1) {
                            smf.channel(tick, status, d1, d2);
                        }
                    }
                    _ => smf.channel(tick, status, d1, d2),
                }
            }
        }
    }
    Ok(smf.finish())
}

// -------------------------------------------------------------------- HMP

fn hmp(d: &[u8]) -> Result<Vec<u8>> {
    let hmp2 = d.get(8..14) == Some(b"013195");
    let chunks = le32(d, 0x30).context("short HMP file")? as usize;
    let bpm = le32(d, 0x38).context("short HMP file")?;
    if chunks == 0 || bpm == 0 {
        bail!("not an HMP file");
    }
    // `bpm` ticks a second: 60 ticks to a beat of 60/bpm s.
    let mut smf = Smf::new(60, 60_000_000 / bpm);
    let mut p = if hmp2 { 0x388 } else { 0x308 };
    for _ in 0..chunks.min(64) {
        let Some(len) = le32(d, p + 4) else { break };
        let len = len as usize;
        if len < 12 {
            break;
        }
        let end = (p + len).min(d.len());
        let track = d.get(p + 12..end).unwrap_or(&[]);
        hmp_track(track, &mut smf);
        p += len;
    }
    Ok(smf.finish())
}

/// HMP's delays: 7 bits a byte, low bits first, the last byte marked by
/// its high bit.
fn hmp_delay(d: &[u8], p: &mut usize) -> Option<u32> {
    let (mut v, mut shift) = (0u32, 0u32);
    loop {
        let b = *d.get(*p)?;
        *p += 1;
        if shift < 32 {
            v |= ((b & 0x7f) as u32) << shift;
        }
        shift += 7;
        if b & 0x80 != 0 {
            return Some(v);
        }
    }
}

fn hmp_track(d: &[u8], smf: &mut Smf) {
    let (mut p, mut tick, mut running) = (0usize, 0u64, 0u8);
    while p < d.len() {
        let Some(delay) = hmp_delay(d, &mut p) else {
            break;
        };
        tick += delay as u64;
        if !standard_event(d, &mut p, &mut running, tick, smf, |_, _| Some(None)) {
            break;
        }
    }
}

/// Reads one standard MIDI event at `p` (running status allowed) into
/// `smf`. `duration` reads the length HMI notes carry after a note-on.
/// Returns false at the end of the track (or of the data).
fn standard_event(
    d: &[u8],
    p: &mut usize,
    running: &mut u8,
    tick: u64,
    smf: &mut Smf,
    duration: impl Fn(&[u8], &mut usize) -> Option<Option<u32>>,
) -> bool {
    let Some(&b) = d.get(*p) else { return false };
    let status = if b & 0x80 != 0 {
        *p += 1;
        b
    } else {
        *running
    };
    match status {
        0xff => {
            let Some(&kind) = d.get(*p) else { return false };
            *p += 1;
            let Some(len) = varlen(d, p) else {
                return false;
            };
            let body = &d[(*p).min(d.len())..(*p + len as usize).min(d.len())];
            *p += len as usize;
            match kind {
                0x2f => return false,
                0x51 if body.len() == 3 => smf.meta(tick, kind, body),
                0x01..=0x07 => smf.meta(tick, kind, body),
                _ => {}
            }
        }
        0xf0 | 0xf7 => {
            *running = 0;
            let Some(len) = varlen(d, p) else {
                return false;
            };
            *p += len as usize;
        }
        0x80..=0xef => {
            *running = status;
            let n = data_len(status);
            if *p + n > d.len() {
                return false;
            }
            let d1 = d[*p];
            let d2 = if n == 2 { d[*p + 1] } else { 0 };
            *p += n;
            let ch = status & 0x0f;
            match status & 0xf0 {
                0x90 => match duration(d, p) {
                    // A note with its length (HMI).
                    Some(Some(len)) => {
                        if d2 > 0 {
                            smf.channel(tick, status, d1, d2);
                            smf.off(tick, len as u64, ch, d1);
                        }
                    }
                    Some(None) => smf.channel(tick, status, d1, d2),
                    None => return false,
                },
                0xb0 if driver_controller(d1) => {}
                _ => smf.channel(tick, status, d1, d2),
            }
        }
        // A stray data byte with no running status, or system messages.
        _ => {
            if b & 0x80 == 0 {
                *p += 1;
            }
        }
    }
    true
}

// -------------------------------------------------------------------- HMI

fn hmi(d: &[u8]) -> Result<Vec<u8>> {
    let bpm = *d.get(212).context("short HMI file")? as u32;
    let tracks = *d.get(228).context("short HMI file")? as usize;
    if bpm == 0 || tracks == 0 {
        bail!("not an HMI file");
    }
    let mut smf = Smf::new(60, 60_000_000 / bpm);
    let offsets: Vec<usize> = (0..tracks)
        .map_while(|i| le32(d, 370 + i * 4).map(|o| o as usize))
        .collect();
    for &off in &offsets {
        if d.get(off..off + 13) != Some(b"HMI-MIDITRACK") {
            continue;
        }
        let Some(header) = le32(d, off + 0x57) else {
            continue;
        };
        let start = off + header as usize;
        // To the next track, or the end of the file.
        let end = offsets
            .iter()
            .filter(|&&o| o > off)
            .min()
            .copied()
            .unwrap_or(d.len())
            .min(d.len());
        if start >= end {
            continue;
        }
        hmi_track(&d[start..end], &mut smf);
    }
    Ok(smf.finish())
}

fn hmi_track(d: &[u8], smf: &mut Smf) {
    let (mut p, mut tick, mut running) = (0usize, 0u64, 0u8);
    while p < d.len() {
        let Some(delay) = varlen(d, &mut p) else {
            break;
        };
        tick += delay as u64;
        // SOS events of HMI's own: skipped.
        if d.get(p) == Some(&0xfe) {
            let skip = match d.get(p + 1) {
                Some(0x10) => d.get(p + 4).map_or(d.len(), |&n| n as usize + 9),
                Some(0x15) => 8,
                _ => 4,
            };
            p += skip;
            continue;
        }
        let more = standard_event(d, &mut p, &mut running, tick, smf, |d, p| {
            Some(Some(varlen(d, p)?))
        });
        if !more {
            break;
        }
    }
}

// ------------------------------------------------------------------- MIDS

fn mids(d: &[u8]) -> Result<Vec<u8>> {
    let (mut division, mut flags, mut data) = (0u32, 0u32, None);
    let mut p = 12;
    while p + 8 <= d.len() {
        let len = le32(d, p + 4).unwrap_or(0) as usize;
        let body = &d[p + 8..(p + 8 + len).min(d.len())];
        match &d[p..p + 4] {
            b"fmt " => {
                division = le32(body, 0).unwrap_or(0);
                flags = le32(body, 8).unwrap_or(0);
            }
            b"data" => data = Some(body),
            _ => {}
        }
        p += 8 + len + (len & 1);
    }
    let data = data.context("no data in the MIDI stream")?;
    if division == 0 || division > 0x7fff {
        bail!("not a MIDI stream");
    }
    // MDS_F_NOSTREAMID: events are 8 bytes, not 12.
    let ids = flags & 1 == 0;
    let mut smf = Smf::new(division as u16, 500_000);
    let blocks = le32(data, 0).unwrap_or(0);
    let (mut p, mut tick) = (4usize, 0u64);
    for _ in 0..blocks {
        let (Some(_start), Some(size)) = (le32(data, p), le32(data, p + 4)) else {
            break;
        };
        p += 8;
        let end = (p + size as usize).min(data.len());
        let mut q = p;
        while q + if ids { 12 } else { 8 } <= end {
            let delta = le32(data, q).unwrap_or(0);
            q += if ids { 8 } else { 4 };
            let ev = le32(data, q).unwrap_or(0);
            q += 4;
            tick += delta as u64;
            let kind = ev >> 24;
            if kind & 0x80 != 0 {
                // A long event: its bytes follow, padded to 4.
                q += ((ev & 0xff_ffff) as usize + 3) & !3;
                continue;
            }
            match kind {
                // A short message.
                0 => {
                    let status = ev as u8;
                    if (0x80..0xf0).contains(&status) {
                        smf.channel(tick, status, (ev >> 8) as u8, (ev >> 16) as u8);
                    }
                }
                // A tempo change, in µs a beat.
                1 => {
                    let t = ev & 0xff_ffff;
                    smf.meta(tick, 0x51, &[(t >> 16) as u8, (t >> 8) as u8, t as u8]);
                }
                _ => {}
            }
        }
        p = end;
    }
    Ok(smf.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The channel messages of an SMF, with their times in ticks.
    fn messages(smf: &[u8]) -> Vec<(u64, Vec<u8>)> {
        let len = u32::from_be_bytes(smf[18..22].try_into().unwrap()) as usize;
        let t = &smf[22..22 + len];
        let (mut p, mut tick, mut out) = (0, 0u64, Vec::new());
        while p < t.len() {
            tick += varlen(t, &mut p).unwrap() as u64;
            let s = t[p];
            if s == 0xff {
                let mut q = p + 2;
                let l = varlen(t, &mut q).unwrap() as usize;
                p = q + l;
                continue;
            }
            let n = 1 + data_len(s);
            out.push((tick, t[p..p + n].to_vec()));
            p += n;
        }
        out
    }

    #[test]
    fn mus_becomes_midi() {
        let mut score = Vec::new();
        score.extend([0x40, 0x00, 30]); // channel 0: program 30
        score.extend([0x90, 0x80 | 60, 100, 70]); // note 60, volume 100, wait 70
        score.extend([0x00, 60]); // release 60
        score.extend([0x9f, 36, 140]); // drum on 15 (last vol 127), wait 140
        score.extend([0x60]); // end
        let mut f = b"MUS\x1a".to_vec();
        f.extend((score.len() as u16).to_le_bytes());
        f.extend(16u16.to_le_bytes());
        f.extend([0u8; 8]);
        f.extend(score);
        let smf = to_smf(&f, 0).unwrap();
        let m = messages(&smf);
        assert_eq!(m[0], (0, vec![0xc0, 30]));
        assert_eq!(m[1], (0, vec![0x90, 60, 100]));
        assert_eq!(m[2], (70, vec![0x80, 60, 0x40]));
        assert_eq!(m[3], (70, vec![0x99, 36, 127]));
        assert_eq!(kind(&f), Some(Kind::Mus));
    }

    fn xmi_file(songs: &[&[u8]]) -> Vec<u8> {
        let chunk = |id: &[u8], body: &[u8]| {
            let mut c = id.to_vec();
            c.extend((body.len() as u32).to_be_bytes());
            c.extend(body);
            if body.len() % 2 == 1 {
                c.push(0);
            }
            c
        };
        let mut info = b"XDIR".to_vec();
        info.extend(chunk(b"INFO", &(songs.len() as u16).to_le_bytes()));
        let mut cat = b"XMID".to_vec();
        for s in songs {
            let mut form = b"XMID".to_vec();
            form.extend(chunk(b"EVNT", s));
            cat.extend(chunk(b"FORM", &form));
        }
        let mut f = chunk(b"FORM", &info);
        f.extend(chunk(b"CAT ", &cat));
        f
    }

    #[test]
    fn xmi_songs_and_note_lengths() {
        // Note 60 for 30 ticks; a 100+20 tick delay; note 62 for 0x81 0x00
        // (128) ticks; end.
        let a: &[u8] = &[
            0xc0, 5, 0x90, 60, 100, 30, 100, 20, 0x90, 62, 90, 0x81, 0x00, 0xff, 0x2f, 0,
        ];
        let b: &[u8] = &[0x91, 64, 80, 10, 0xff, 0x2f, 0];
        let f = xmi_file(&[a, b]);
        assert_eq!(kind(&f), Some(Kind::Xmi));
        assert_eq!(song_count(&f), 2);
        let m = messages(&to_smf(&f, 0).unwrap());
        assert_eq!(
            m,
            vec![
                (0, vec![0xc0, 5]),
                (0, vec![0x90, 60, 100]),
                (30, vec![0x80, 60, 0x40]),
                (120, vec![0x90, 62, 90]),
                (248, vec![0x80, 62, 0x40]),
            ]
        );
        let m = messages(&to_smf(&f, 1).unwrap());
        assert_eq!(m[0], (0, vec![0x91, 64, 80]));
        assert_eq!(m[1], (10, vec![0x81, 64, 0x40]));
    }

    #[test]
    fn hmp_tracks_merge() {
        let mut f = b"HMIMIDIP".to_vec();
        f.resize(0x308, 0);
        f[0x30..0x34].copy_from_slice(&2u32.to_le_bytes());
        f[0x38..0x3c].copy_from_slice(&120u32.to_le_bytes());
        for events in [
            // delay 0, note on; delay 0x81 (1, low bits first, last byte
            // marked) then 0x82 → 1 + 2<<7 = 257; running-status off.
            &[
                0x80u8, 0x90, 60, 100, 0x01, 0x82, 60, 0, 0x80, 0xff, 0x2f, 0,
            ][..],
            &[0x8a, 0xc1, 7, 0x80, 0xff, 0x2f, 0][..],
        ] {
            f.extend(1u32.to_le_bytes());
            f.extend((events.len() as u32 + 12).to_le_bytes());
            f.extend(0u32.to_le_bytes());
            f.extend(events);
        }
        let m = messages(&to_smf(&f, 0).unwrap());
        assert_eq!(
            m,
            vec![
                (0, vec![0x90, 60, 100]),
                (10, vec![0xc1, 7]),
                (257, vec![0x90, 60, 0]),
            ]
        );
    }

    #[test]
    fn hmi_notes_carry_lengths() {
        let mut f = b"HMI-MIDISONG061595".to_vec();
        f.resize(400, 0);
        f[212] = 120;
        f[228] = 1;
        f[370..374].copy_from_slice(&400u32.to_le_bytes());
        let mut track = b"HMI-MIDITRACK".to_vec();
        track.resize(0x5b, 0);
        track[0x57..0x5b].copy_from_slice(&0x5bu32.to_le_bytes());
        // delay 0: an SOS event (skipped); delay 0: note 64 for 40 ticks;
        // delay 5: a running-status note 67 for 0 ticks; end.
        track.extend([0, 0xfe, 0x12, 0, 0]);
        track.extend([0, 0x92, 64, 90, 40, 5, 67, 70, 0, 0, 0xff, 0x2f, 0]);
        f.extend(track);
        let m = messages(&to_smf(&f, 0).unwrap());
        assert_eq!(
            m,
            vec![
                (0, vec![0x92, 64, 90]),
                (5, vec![0x92, 67, 70]),
                (5, vec![0x82, 67, 0x40]),
                (40, vec![0x82, 64, 0x40]),
            ]
        );
    }

    #[test]
    fn mids_stream() {
        let mut data = 1u32.to_le_bytes().to_vec();
        let mut block = Vec::new();
        for (delta, ev) in [(0u32, 0x00_64_3c_90u32), (96, 0x00_00_3c_80)] {
            block.extend(delta.to_le_bytes());
            block.extend(ev.to_le_bytes());
        }
        data.extend(0u32.to_le_bytes());
        data.extend((block.len() as u32).to_le_bytes());
        data.extend(block);
        let mut body = b"MIDS".to_vec();
        body.extend(b"fmt ");
        body.extend(12u32.to_le_bytes());
        body.extend(96u32.to_le_bytes());
        body.extend(0u32.to_le_bytes());
        body.extend(1u32.to_le_bytes()); // no stream IDs
        body.extend(b"data");
        body.extend((data.len() as u32).to_le_bytes());
        body.extend(data);
        let mut f = b"RIFF".to_vec();
        f.extend((body.len() as u32).to_le_bytes());
        f.extend(body);
        let smf = to_smf(&f, 0).unwrap();
        assert_eq!(u16::from_be_bytes([smf[12], smf[13]]), 96);
        let m = messages(&smf);
        assert_eq!(m, vec![(0, vec![0x90, 60, 100]), (96, vec![0x80, 60, 0])]);
    }
}
