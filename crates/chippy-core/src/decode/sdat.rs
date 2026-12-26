//! Nintendo DS sound archives (SDAT, NitroComposer), in DS cartridges and
//! on their own. An SDAT holds a game's sequences (SSEQ, like MIDI files),
//! the instrument banks they play (SBNK), and the banks' samples (SWAR,
//! archives of SWAV). [`super::sseq`] plays the sequences.
//!
//! Layout as documented by the Nitro Composer specification, and read the
//! way FeOS Sound System (fincs) and Naram Qashat's SSEQ Player do.

use anyhow::{anyhow, bail, Context, Result};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use super::sseq::{self, Bank, Inst, InstEntry, Swav};
use super::timed::Timed;
use super::{DecodeOptions, FileCache, SubTrack};
use crate::image::{self, blob};
use crate::meta::TrackMeta;
use crate::vfs::Location;

fn u16le(d: &[u8], o: usize) -> Option<u16> {
    d.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]))
}

fn u32le(d: &[u8], o: usize) -> Option<u32> {
    d.get(o..o + 4)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
}

/// A sequence's entry: its file, bank, volume and player.
#[derive(Debug, Clone, Copy)]
struct SeqInfo {
    file: u32,
    bank: u16,
    vol: u8,
    player: u8,
}

#[derive(Debug, Clone, Copy)]
struct BankInfo {
    file: u32,
    wave_arcs: [u16; 4],
}

/// A wave archive's samples.
type Samples = Arc<Vec<Option<Arc<Swav>>>>;
/// A sequence's (length, fade), by (sequence, loops, fade, default length).
type Lengths = HashMap<(u32, u64, u64, u64), (u64, u64)>;

/// An SDAT, parsed as far as its tables.
pub struct Sdat {
    data: Arc<Vec<u8>>,
    seqs: Vec<Option<SeqInfo>>,
    seq_names: Vec<Option<String>>,
    banks: Vec<Option<BankInfo>>,
    wave_arcs: Vec<Option<u32>>,
    /// Each player's channels.
    players: Vec<Option<u16>>,
    /// Each file's place in the SDAT.
    fat: Vec<(u32, u32)>,
    /// Wave archives decoded so far.
    swars: Mutex<HashMap<u16, Samples>>,
    /// Sequences timed so far: (length, fade) by sequence and settings.
    lengths: Mutex<Lengths>,
}

/// Reads one of the INFO or SYMB section's records: offsets (from the
/// section's start) of each entry.
fn record(d: &[u8], section: usize, kind: usize) -> Vec<Option<usize>> {
    let Some(at) = u32le(d, section + 8 + kind * 4).filter(|&o| o != 0) else {
        return Vec::new();
    };
    let at = section + at as usize;
    let count = u32le(d, at).unwrap_or(0) as usize;
    (0..count.min(65536))
        .map(|i| {
            u32le(d, at + 4 + i * 4)
                .filter(|&o| o != 0)
                .map(|o| section + o as usize)
        })
        .collect()
}

impl Sdat {
    pub fn parse(data: Arc<Vec<u8>>) -> Result<Sdat> {
        let d = &data[..];
        if d.get(..4) != Some(b"SDAT") {
            bail!("not a DS sound archive (SDAT)");
        }
        let symb = u32le(d, 0x10).unwrap_or(0) as usize;
        let info = u32le(d, 0x18).context("damaged SDAT")? as usize;
        let fat = u32le(d, 0x20).context("damaged SDAT")? as usize;
        if d.get(info..info + 4) != Some(b"INFO") || d.get(fat..fat + 4) != Some(b"FAT ") {
            bail!("damaged SDAT");
        }
        let seqs = record(d, info, 0)
            .into_iter()
            .map(|e| {
                let e = e?;
                Some(SeqInfo {
                    file: u32le(d, e)?,
                    bank: u16le(d, e + 4)?,
                    vol: *d.get(e + 6)?,
                    player: *d.get(e + 9)?,
                })
            })
            .collect();
        let banks = record(d, info, 2)
            .into_iter()
            .map(|e| {
                let e = e?;
                let mut wave_arcs = [0xFFFF; 4];
                for (i, w) in wave_arcs.iter_mut().enumerate() {
                    *w = u16le(d, e + 4 + i * 2)?;
                }
                Some(BankInfo {
                    file: u32le(d, e)?,
                    wave_arcs,
                })
            })
            .collect();
        let wave_arcs = record(d, info, 3)
            .into_iter()
            .map(|e| u32le(d, e?))
            .collect();
        let players = record(d, info, 4)
            .into_iter()
            .map(|e| u16le(d, e? + 2))
            .collect();
        let seq_names = if symb != 0 && d.get(symb..symb + 4) == Some(b"SYMB") {
            record(d, symb, 0)
                .into_iter()
                .map(|e| {
                    let s = d.get(e?..)?;
                    let end = s.iter().position(|&b| b == 0)?;
                    Some(String::from_utf8_lossy(&s[..end]).into_owned())
                })
                .collect()
        } else {
            Vec::new()
        };
        let count = u32le(d, fat + 8).unwrap_or(0) as usize;
        let fat = (0..count.min(1 << 20))
            .map_while(|i| Some((u32le(d, fat + 12 + i * 16)?, u32le(d, fat + 16 + i * 16)?)))
            .collect();
        Ok(Sdat {
            data,
            seqs,
            seq_names,
            banks,
            wave_arcs,
            players,
            fat,
            swars: Mutex::default(),
            lengths: Mutex::default(),
        })
    }

    /// How long sequence `n` plays, and its fade, ms.
    pub fn length(&self, n: u32, opts: &DecodeOptions) -> Result<(u64, u64)> {
        let key = (
            n,
            opts.loops.to_bits(),
            opts.fade_ms,
            opts.default_length_ms,
        );
        if let Some(&l) = self.lengths.lock().unwrap().get(&key) {
            return Ok(l);
        }
        let l = sseq::length_ms(&self.song(n)?, opts);
        self.lengths.lock().unwrap().insert(key, l);
        Ok(l)
    }

    fn file(&self, id: u32) -> Result<&[u8]> {
        let &(off, size) = self
            .fat
            .get(id as usize)
            .ok_or_else(|| anyhow!("SDAT file {id} is missing"))?;
        self.data
            .get(off as usize..off as usize + size as usize)
            .ok_or_else(|| anyhow!("SDAT file {id} is damaged"))
    }

    /// The sequences there are: (number, name).
    pub fn sequences(&self) -> Vec<(u32, Option<String>)> {
        self.seqs
            .iter()
            .enumerate()
            .filter(|(_, s)| s.is_some_and(|s| self.file(s.file).is_ok()))
            .map(|(i, _)| (i as u32, self.seq_names.get(i).cloned().flatten()))
            .collect()
    }

    /// Everything needed to play sequence `n`.
    pub fn song(&self, n: u32) -> Result<sseq::Song> {
        let info = self
            .seqs
            .get(n as usize)
            .copied()
            .flatten()
            .ok_or_else(|| anyhow!("no sequence {n}"))?;
        let seq = data_block(self.file(info.file)?, b"SSEQ")?;
        let binfo = self
            .banks
            .get(info.bank as usize)
            .copied()
            .flatten()
            .ok_or_else(|| anyhow!("sequence {n}'s bank is missing"))?;
        let mut bank = parse_bank(self.file(binfo.file)?)?;
        for (i, &w) in binfo.wave_arcs.iter().enumerate() {
            if w == 0xFFFF {
                continue;
            }
            if let Some(s) = self.swars.lock().unwrap().get(&w) {
                bank.wave_arcs[i] = s.clone();
                continue;
            }
            let file = self.wave_arcs.get(w as usize).copied().flatten();
            if let Some(Ok(swar)) = file.map(|f| self.file(f)) {
                let s = Arc::new(parse_swar(swar));
                self.swars.lock().unwrap().insert(w, s.clone());
                bank.wave_arcs[i] = s;
            }
        }
        let channels = self
            .players
            .get(info.player as usize)
            .copied()
            .flatten()
            .filter(|&m| m != 0)
            .unwrap_or(0xFFFF);
        Ok(sseq::Song {
            data: Arc::new(seq.to_vec()),
            bank: Arc::new(bank),
            volume: if info.vol == 0 { 0x7F } else { info.vol },
            channels,
        })
    }
}

/// The DATA block of an SSEQ: the sequence, from where the header says.
fn data_block<'a>(f: &'a [u8], magic: &[u8]) -> Result<&'a [u8]> {
    if f.get(..4) != Some(magic) || f.get(16..20) != Some(b"DATA") {
        bail!("damaged {}", String::from_utf8_lossy(magic));
    }
    let size = u32le(f, 20).unwrap_or(0) as usize;
    let off = u32le(f, 24).unwrap_or(28) as usize;
    let end = (16 + size).min(f.len());
    f.get(off..end.max(off))
        .ok_or_else(|| anyhow!("damaged {}", String::from_utf8_lossy(magic)))
}

fn parse_inst(d: &[u8], at: usize, low: u8, high: u8, record: u16) -> Option<Inst> {
    let b = d.get(at..at + 10)?;
    Some(Inst {
        low,
        high,
        record,
        swav: u16::from_le_bytes([b[0], b[1]]),
        swar: u16::from_le_bytes([b[2], b[3]]),
        note: b[4],
        attack: b[5],
        decay: b[6],
        sustain: b[7],
        release: b[8],
        pan: b[9],
    })
}

/// An SBNK: for each program, an instrument, or one per key (record 16)
/// or per key range (record 17).
fn parse_bank(f: &[u8]) -> Result<Bank> {
    if f.get(..4) != Some(b"SBNK") || f.get(16..20) != Some(b"DATA") {
        bail!("damaged SBNK");
    }
    let count = (u32le(f, 0x38).unwrap_or(0) as usize).min(65536);
    let mut entries = Vec::with_capacity(count);
    for i in 0..count {
        let at = 0x3C + i * 4;
        let (Some(&record), Some(off)) = (f.get(at), u16le(f, at + 1)) else {
            break;
        };
        let off = off as usize;
        let mut insts = Vec::new();
        match record {
            0 => {}
            16 => {
                if let (Some(&lo), Some(&hi)) = (f.get(off), f.get(off + 1)) {
                    for k in 0..=(hi.saturating_sub(lo)) as usize {
                        let p = off + 2 + k * 12;
                        let Some(rec) = u16le(f, p) else { break };
                        let key = lo + k as u8;
                        if let Some(i) = parse_inst(f, p + 2, key, key, rec) {
                            insts.push(i);
                        }
                    }
                }
            }
            17 => {
                let ranges = f.get(off..off + 8).unwrap_or_default();
                let mut p = off + 8;
                for (k, &hi) in ranges.iter().enumerate().take_while(|(_, &h)| h != 0) {
                    let lo = if k == 0 {
                        0
                    } else {
                        ranges[k - 1].saturating_add(1)
                    };
                    let Some(rec) = u16le(f, p) else { break };
                    if let Some(i) = parse_inst(f, p + 2, lo, hi, rec) {
                        insts.push(i);
                    }
                    p += 12;
                }
            }
            r => {
                if let Some(i) = parse_inst(f, off, 0, 127, r as u16) {
                    insts.push(i);
                }
            }
        }
        entries.push(InstEntry { record, insts });
    }
    Ok(Bank {
        entries,
        wave_arcs: Default::default(),
    })
}

/// An SWAR's samples (None where one is missing or damaged).
fn parse_swar(f: &[u8]) -> Vec<Option<Arc<Swav>>> {
    if f.get(..4) != Some(b"SWAR") {
        return Vec::new();
    }
    let count = u32le(f, 0x38).unwrap_or(0) as usize;
    (0..count.min(65536))
        .map(|i| {
            let off = u32le(f, 0x3C + i * 4)? as usize;
            (off != 0)
                .then(|| f.get(off..).and_then(parse_swav))
                .flatten()
                .map(Arc::new)
        })
        .collect()
}

const IMA_INDEX: [i32; 16] = [-1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8];
const IMA_STEP: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];

/// A sample: its type (8-bit, 16-bit PCM or IMA ADPCM), loop, and timer;
/// decoded to 16-bit.
pub(crate) fn parse_swav(d: &[u8]) -> Option<Swav> {
    let (kind, looped) = (*d.first()?, *d.get(1)? != 0);
    let timer = u16le(d, 4)?;
    let loop_words = u16le(d, 6)? as usize;
    let rest_words = u32le(d, 8)? as usize;
    let size = (loop_words + rest_words) * 4;
    let raw = d.get(12..12 + size)?;
    let (data, loop_start, length) = match kind {
        0 => (
            raw.iter().map(|&b| (b as i8 as i16) << 8).collect(),
            loop_words * 4,
            rest_words * 4,
        ),
        1 => (
            raw.as_chunks::<2>()
                .0
                .iter()
                .map(|c| i16::from_le_bytes([c[0], c[1]]))
                .collect(),
            loop_words * 2,
            rest_words * 2,
        ),
        2 => {
            if raw.len() < 4 {
                return None;
            }
            let mut pred = i16::from_le_bytes([raw[0], raw[1]]) as i32;
            let mut idx = (u16::from_le_bytes([raw[2], raw[3]]) as i32).clamp(0, 88);
            let mut out = Vec::with_capacity((raw.len() - 4) * 2);
            for &b in &raw[4..] {
                for nib in [b & 0xF, b >> 4] {
                    let nib = nib as i32;
                    let step = IMA_STEP[idx as usize];
                    idx = (idx + IMA_INDEX[nib as usize]).clamp(0, 88);
                    let mut diff = step >> 3;
                    if nib & 4 != 0 {
                        diff += step;
                    }
                    if nib & 2 != 0 {
                        diff += step >> 1;
                    }
                    if nib & 1 != 0 {
                        diff += step >> 2;
                    }
                    pred = if nib & 8 != 0 {
                        pred - diff
                    } else {
                        pred + diff
                    }
                    .clamp(-0x8000, 0x7FFF);
                    out.push(pred as i16);
                }
            }
            // The loop counts the 4-byte header.
            (out, loop_words.saturating_sub(1) * 8, rest_words * 8)
        }
        _ => return None,
    };
    if data.is_empty() {
        return None;
    }
    let total = (loop_start + length).min(data.len());
    Some(Swav {
        data,
        looped,
        timer,
        loop_start: loop_start.min(total),
        length: total - loop_start.min(total),
    })
}

// ------------------------------------------------------------- the files

/// The SDATs of a file: the file itself, or those in a DS cartridge.
fn sdats(loc: &Location) -> Result<Arc<Vec<Sdat>>> {
    static CACHE: FileCache<Arc<Vec<Sdat>>> = FileCache::new(2);
    CACHE.get(loc, || find_sdats(loc).map(Arc::new))
}

fn find_sdats(loc: &Location) -> Result<Vec<Sdat>> {
    // A cartridge on disk is read only as far as its SDATs; one in an
    // archive is unpacked.
    let files: Vec<blob::BlobRef> = match loc {
        Location::Fs(p) if loc.extension() == "nds" => {
            let entries = image::list(p)?;
            entries
                .iter()
                .filter(|e| !e.is_dir)
                .filter_map(|e| image::blob(p, &e.path).ok())
                .collect()
        }
        _ => {
            let data = loc.read()?;
            if data.get(..4) == Some(b"SDAT") {
                return Ok(vec![Sdat::parse(data)?]);
            }
            let rom: blob::BlobRef = Arc::new(blob::Mem(data));
            image::nitro::read(&rom)?
                .into_iter()
                .filter_map(|f| f.blob)
                .collect()
        }
    };
    let mut out = Vec::new();
    for b in files {
        if blob::read_exact(&*b, 0, 4).is_ok_and(|m| m == b"SDAT") {
            if let Ok(s) = Sdat::parse(Arc::new(blob::read_all(&*b)?)) {
                out.push(s);
            }
        }
    }
    if out.is_empty() {
        bail!("no DS sound archive (SDAT) found in {}", loc.name());
    }
    Ok(out)
}

/// The cartridge's title.
fn cartridge_title(loc: &Location) -> Option<String> {
    match loc {
        Location::Fs(p) => image::open(p).ok()?.title.clone(),
        _ => image::nitro::title(&blob::Mem(loc.read().ok()?)),
    }
}

/// A track number: the SDAT (in a cartridge holding several) and the
/// sequence.
fn split(sub: u32) -> (usize, u32) {
    ((sub >> 16) as usize, sub & 0xFFFF)
}

/// Track `sub` of a file (or its first), ready to play.
pub fn song(loc: &Location, sub: Option<u32>) -> Result<sseq::Song> {
    Ok(song_of(loc, sub, &DecodeOptions::default())?.0)
}

type Found = (sseq::Song, Option<String>, (u64, u64));

/// The song, its name, and its length and fade.
fn song_of(loc: &Location, sub: Option<u32>, opts: &DecodeOptions) -> Result<Found> {
    let sdats = sdats(loc)?;
    let (i, n) = match sub {
        Some(s) => split(s),
        None => {
            let first = sdats
                .iter()
                .enumerate()
                .find_map(|(i, s)| s.sequences().first().map(|(n, _)| (i, *n)));
            first.ok_or_else(|| anyhow!("no sequences in {}", loc.name()))?
        }
    };
    let s = sdats.get(i).ok_or_else(|| anyhow!("no such sequence"))?;
    let name = s.seq_names.get(n as usize).cloned().flatten();
    Ok((s.song(n)?, name, s.length(n, opts)?))
}

pub fn track_list(loc: &Location, opts: &DecodeOptions) -> Result<Vec<SubTrack>> {
    let mut out = Vec::new();
    for (i, s) in sdats(loc)?.iter().enumerate() {
        for (n, name) in s.sequences() {
            let len = s.length(n, opts).ok().map(|(l, f)| l + f);
            out.push(SubTrack {
                index: ((i as u32) << 16) | n,
                title: name.unwrap_or_default(),
                length_ms: len,
            });
        }
    }
    if out.is_empty() {
        bail!("no sequences in {}", loc.name());
    }
    Ok(out)
}

pub fn open(loc: &Location, sub: Option<u32>, opts: &DecodeOptions) -> Result<Timed<sseq::Engine>> {
    let (song, _, (len, fade)) = song_of(loc, sub, opts)?;
    Ok(Timed::new(
        sseq::Engine::new(song, opts.sample_rate),
        len,
        fade,
    ))
}

pub fn meta(loc: &Location, sub: Option<u32>, opts: &DecodeOptions) -> Result<TrackMeta> {
    let (_, name, (len, fade)) = song_of(loc, sub, opts)?;
    let album = (loc.extension() == "nds")
        .then(|| cartridge_title(loc))
        .flatten()
        .unwrap_or_else(|| crate::formats::split_name(&loc.name()).0.to_string());
    let n = sub.map(|s| split(s).1);
    Ok(TrackMeta {
        title: name.unwrap_or_else(|| format!("Sequence {}", n.unwrap_or(0))),
        album,
        track_no: n.map(|n| n + 1),
        length_ms: Some(len + fade),
        system: "Nintendo DS".into(),
        format: "SDAT (SSEQ)".into(),
        channels: Some(2),
        ..Default::default()
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::decode::testing::pitch;
    use crate::decode::Decoder;

    fn header(magic: &[u8], body: &[u8], blocks: u16) -> Vec<u8> {
        let mut f = magic.to_vec();
        f.extend(0x0100_FEFFu32.to_le_bytes());
        f.extend(((16 + body.len()) as u32).to_le_bytes());
        f.extend(16u16.to_le_bytes());
        f.extend(blocks.to_le_bytes());
        f.extend(body);
        f
    }

    fn sseq(data: &[u8]) -> Vec<u8> {
        let mut b = b"DATA".to_vec();
        b.extend(((12 + data.len()) as u32).to_le_bytes());
        b.extend(0x1Cu32.to_le_bytes());
        b.extend(data);
        header(b"SSEQ", &b, 1)
    }

    /// A DATA block with a count and a table of entries after 32 bytes.
    fn table(magic: &[u8], entries: &[Vec<u8>], entry_size: usize) -> Vec<u8> {
        let head = 16 + 8 + 32 + 4 + entries.len() * entry_size;
        let mut table: Vec<u8> = Vec::new();
        let mut data: Vec<u8> = Vec::new();
        for e in entries {
            let at = (head + data.len()) as u32;
            if entry_size == 4 && magic == b"SBNK" {
                table.push(e[0]);
                table.extend((at as u16).to_le_bytes());
                table.push(0);
                data.extend(&e[1..]);
            } else {
                table.extend(at.to_le_bytes());
                data.extend(e);
            }
        }
        let mut b = b"DATA".to_vec();
        b.extend(((8 + 32 + 4 + table.len() + data.len()) as u32).to_le_bytes());
        b.extend([0u8; 32]);
        b.extend((entries.len() as u32).to_le_bytes());
        b.extend(table);
        b.extend(data);
        header(magic, &b, 1)
    }

    /// An instrument: record, then sample (or duty), archive, key, ADSR, pan.
    fn inst(record: u8, swav: u16, key: u8) -> Vec<u8> {
        let mut v = vec![record];
        v.extend(swav.to_le_bytes());
        v.extend(0u16.to_le_bytes());
        v.extend([key, 127, 127, 127, 127, 64]);
        v
    }

    /// An SDAT with two sequences: "SEQ_SQUARE" plays A4 on a square wave
    /// every half second, forever; "SEQ_SAMPLE" plays a sample (a 500 Hz
    /// square at its own key) for a second and ends.
    pub fn sdat() -> Vec<u8> {
        let seq0 = sseq(&[
            0xE1, 0x78, 0x00, 0x81, 0x00, 0x45, 0x7F, 0x30, 0x94, 0x05, 0x00, 0x00,
        ]);
        let seq1 = sseq(&[0xE1, 0x78, 0x00, 0x81, 0x01, 0x45, 0x7F, 0x60, 0xFF]);
        let bank = table(b"SBNK", &[inst(2, 3, 60), inst(1, 0, 69)], 4);
        let mut swav = vec![1u8, 1];
        swav.extend(16_004u16.to_le_bytes());
        swav.extend(1047u16.to_le_bytes());
        swav.extend(0u16.to_le_bytes());
        swav.extend(16u32.to_le_bytes());
        for i in 0..32 {
            let v: i16 = if i < 16 { 12000 } else { -12000 };
            swav.extend(v.to_le_bytes());
        }
        let swar = table(b"SWAR", &[swav], 4);
        let files = [seq0, seq1, bank, swar];

        // SYMB: the sequences' names.
        let mut symb = b"SYMB".to_vec();
        symb.extend(0u32.to_le_bytes());
        symb.extend(0x28u32.to_le_bytes());
        symb.extend([0u8; 28]);
        symb.extend(2u32.to_le_bytes());
        symb.extend(0x34u32.to_le_bytes());
        symb.extend(0x3Fu32.to_le_bytes());
        symb.extend(b"SEQ_SQUARE\0SEQ_SAMPLE\0");
        // INFO: sequences, a bank, a wave archive.
        let mut info = b"INFO".to_vec();
        info.extend(0u32.to_le_bytes());
        let recs = [0x28u32, 0, 0x48, 0x58, 0, 0, 0, 0];
        for r in recs {
            info.extend(r.to_le_bytes());
        }
        // 0x28: SEQ record, entries at 0x34 and 0x3E.
        info.extend(2u32.to_le_bytes());
        info.extend(0x34u32.to_le_bytes());
        info.extend(0x3Eu32.to_le_bytes());
        for file in [0u32, 1] {
            info.extend(file.to_le_bytes());
            info.extend(0u16.to_le_bytes());
            info.extend([127, 64, 64, 0]);
        }
        // 0x48: BANK record, entry at 0x50: file 2, wave archive 0.
        info.extend(1u32.to_le_bytes());
        info.extend(0x50u32.to_le_bytes());
        info.extend(2u32.to_le_bytes());
        for w in [0u16, 0xFFFF, 0xFFFF, 0xFFFF] {
            info.extend(w.to_le_bytes());
        }
        // 0x58... the bank entry ran to 0x5C: WAVEARC record there.
        info.truncate(0x5C);
        let wa = info.len() as u32;
        info[0x14..0x18].copy_from_slice(&wa.to_le_bytes());
        info.extend(1u32.to_le_bytes());
        info.extend((wa + 8).to_le_bytes());
        info.extend(3u32.to_le_bytes());

        let fat_len = 12 + files.len() * 16;
        let base = 0x40 + symb.len() + info.len() + fat_len;
        let mut fat = b"FAT ".to_vec();
        fat.extend((fat_len as u32).to_le_bytes());
        fat.extend((files.len() as u32).to_le_bytes());
        let mut at = base;
        for f in &files {
            fat.extend((at as u32).to_le_bytes());
            fat.extend((f.len() as u32).to_le_bytes());
            fat.extend([0u8; 8]);
            at += f.len();
        }
        let mut d = b"SDAT".to_vec();
        d.extend(0x0100_FEFFu32.to_le_bytes());
        d.extend((at as u32).to_le_bytes());
        d.extend(0x40u16.to_le_bytes());
        d.extend(4u16.to_le_bytes());
        let mut off = 0x40u32;
        for len in [symb.len(), info.len(), fat_len] {
            d.extend(off.to_le_bytes());
            d.extend((len as u32).to_le_bytes());
            off += len as u32;
        }
        d.resize(0x40, 0);
        d.extend(symb);
        d.extend(info);
        d.extend(fat);
        for f in files {
            d.extend(f);
        }
        d
    }

    #[test]
    fn plays_sequences() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("sound_data.sdat");
        std::fs::write(&p, sdat()).unwrap();
        let loc = Location::Fs(p);
        let opts = DecodeOptions::default();
        let list = track_list(&loc, &opts).unwrap();
        let names: Vec<_> = list.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(names, ["SEQ_SQUARE", "SEQ_SAMPLE"]);
        // Twice round the half-second loop, then the fade.
        let l0 = list[0].length_ms.unwrap() - opts.fade_ms;
        assert!((990..=1010).contains(&l0), "{l0}");
        // A second, then the release.
        let l1 = list[1].length_ms.unwrap();
        assert!((1990..=2010).contains(&l1), "{l1}");
        let m = meta(&loc, Some(1), &opts).unwrap();
        assert_eq!((m.title.as_str(), m.track_no), ("SEQ_SAMPLE", Some(2)));

        for (sub, hz) in [(0, 440.0), (1, 500.0)] {
            let mut d = open(&loc, Some(sub), &opts).unwrap();
            let mut buf = vec![0f32; 2 * 19_200];
            let n = d.read(&mut buf).unwrap();
            assert!(buf.iter().any(|&s| s.abs() > 0.1));
            let f = pitch(&buf[2000..n * 2], 48_000);
            assert!((f - hz).abs() < 10.0, "sequence {sub}: {f} Hz");
        }
    }

    #[test]
    fn finds_the_sdat_in_a_cartridge() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("game.nds");
        let rom = crate::image::nitro::build::rom(&[("data/sound.sdat", &sdat())]);
        std::fs::write(&p, rom).unwrap();
        let loc = Location::Fs(p.clone());
        let opts = DecodeOptions::default();
        assert_eq!(track_list(&loc, &opts).unwrap().len(), 2);
        assert_eq!(meta(&loc, Some(0), &opts).unwrap().album, "GAME");
        // The browser lists the songs, then the cartridge's files.
        let entries = crate::vfs::list(&crate::vfs::Node::Tracks(loc), false, &opts).unwrap();
        let names: Vec<_> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["01  SEQ_SQUARE", "02  SEQ_SAMPLE", "Files"]);
    }

    #[test]
    fn finds_the_notes() {
        let t = crate::notes::transcribe_bytes("s.sdat", &sdat(), Some(0), 1200);
        let p = crate::notes::part(&t, "Track 1");
        let keys: Vec<_> = p
            .notes
            .iter()
            .map(|n| (n.key, (n.start_ms / 100.0).round() as i64))
            .collect();
        // A4 every half second.
        assert_eq!(keys, [(69, 0), (69, 5), (69, 10)]);
        assert_eq!(p.program, 80);
    }
}
