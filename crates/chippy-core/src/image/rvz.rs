//! Dolphin's RVZ and WIA images (GameCube and Wii): the disc cut into
//! chunks ("groups"), each compressed with zstd (RVZ's usual choice),
//! bzip2, LZMA or LZMA2, or stored. RVZ also leaves out the junk data
//! discs are padded with, keeping only the seed it is generated from.
//!
//! A Wii image holds its partitions' data decrypted, without the hashes,
//! apart from the rest of the disc; each group of it starts with lists
//! of where the hashes differ from recomputed ones (skipped here: the
//! data is all that's wanted).

use anyhow::{bail, Context, Result};
use std::io::Read;
use std::sync::Arc;

use super::blob::{read_exact, u32be, Blob, BlobRef, Blocked, Blocks};

const HEAD1: usize = 0x48;
const HEAD2: usize = 0xDC;
/// The disc's first bytes, kept in the header.
const DISC_HEAD: usize = 0x80;
/// Raw data starts at a multiple of this (a Wii disc's block).
const BLOCK: u64 = 0x8000;
/// The most hash exceptions a list holds in compressed data (Dolphin's
/// limit), and the size of each.
const MAX_EXCEPTIONS: usize = 52 * 64;
const EXCEPTION: usize = 22;

/// Whether the file is an RVZ or WIA image.
pub fn detect(file: &dyn Blob) -> bool {
    read_exact(file, 0, 4).is_ok_and(|m| m == b"RVZ\x01" || m == b"WIA\x01")
}

#[derive(Clone, Copy, PartialEq)]
enum Codec {
    None,
    Purge,
    Bzip2,
    Lzma,
    Lzma2,
    Zstd,
}

/// A stretch of the disc (or of a Wii partition's data) stored in
/// consecutive groups.
struct Raw {
    /// Where its groups start (rounded down to [`BLOCK`] on the disc).
    start: u64,
    /// Where its data starts and ends.
    from: u64,
    to: u64,
    first_group: usize,
    groups: usize,
}

#[derive(Clone, Copy)]
struct Group {
    offset: u64,
    /// Its size in the file; 0 for zeros.
    size: usize,
    /// RVZ: stored without compression.
    stored: bool,
    /// RVZ: the size of its packed data (with junk left out), or 0.
    packed: usize,
}

struct Rvz {
    file: BlobRef,
    codec: Codec,
    codec_data: Vec<u8>,
    chunk: usize,
    len: u64,
    disc_head: Vec<u8>,
    raws: Vec<Raw>,
    groups: Vec<Group>,
}

/// An opened image: the disc, and for a Wii disc its partitions' data
/// (decrypted), by where that starts on the disc. (On the disc itself,
/// the partitions' data reads as zeros.)
pub type Opened = (BlobRef, Vec<(u64, BlobRef)>);

pub fn open(file: BlobRef) -> Result<Opened> {
    let h = read_exact(&*file, 0, HEAD1 + HEAD2)?;
    let rvz = &h[..4] == b"RVZ\x01";
    let be64 = |o: usize| u64::from_be_bytes(h[o..o + 8].try_into().unwrap());
    let len = be64(0x24);
    let d = &h[HEAD1..];
    let d64 = |o: usize| u64::from_be_bytes(d[o..o + 8].try_into().unwrap());
    let wii = match u32be(d, 0) {
        1 => false,
        2 => true,
        _ => bail!("not a GameCube or Wii image"),
    };
    let codec = match u32be(d, 4) {
        0 => Codec::None,
        1 => Codec::Purge,
        2 => Codec::Bzip2,
        3 => Codec::Lzma,
        4 => Codec::Lzma2,
        5 if rvz => Codec::Zstd,
        c => bail!("unknown compression ({c}) in this image"),
    };
    let chunk = u32be(d, 0xC) as usize;
    if chunk == 0 || !chunk.is_multiple_of(BLOCK as usize) || chunk > 1 << 28 {
        bail!("damaged {} header", if rvz { "RVZ" } else { "WIA" });
    }
    let codec_data = d[0xD5..0xD5 + (d[0xD4] as usize).min(7)].to_vec();
    let mut img = Rvz {
        file,
        codec,
        codec_data,
        chunk,
        len,
        disc_head: d[0x10..0x10 + DISC_HEAD].to_vec(),
        raws: Vec::new(),
        groups: Vec::new(),
    };

    let n_raw = u32be(d, 0xB4) as usize;
    let n_groups = u32be(d, 0xC4) as usize;
    if n_raw > 1 << 16 || n_groups > 1 << 24 {
        bail!("damaged image tables");
    }
    let t = img.table(d64(0xB8), u32be(d, 0xC0) as usize, n_raw * 0x18)?;
    for e in t.as_chunks::<0x18>().0 {
        let (from, size) = (
            u64::from_be_bytes(e[..8].try_into()?),
            u64::from_be_bytes(e[8..16].try_into()?),
        );
        if size == 0 {
            continue;
        }
        img.raws.push(Raw {
            start: from - from % BLOCK,
            from,
            to: from + size,
            first_group: u32be(e, 16) as usize,
            groups: u32be(e, 20) as usize,
        });
    }
    // Wii partitions: their key, then two stretches of sectors.
    let mut parts = Vec::new();
    let (n_parts, entry) = (u32be(d, 0x90) as usize, u32be(d, 0x94) as usize);
    if wii && n_parts > 0 {
        if n_parts > 64 || entry < 0x30 {
            bail!("damaged image tables");
        }
        let t = read_exact(&*img.file, d64(0x98), n_parts * entry)?;
        for e in t.chunks_exact(entry) {
            let first = u32be(e, 0x10) as u64;
            let mut stretches = Vec::new();
            for pd in e[0x10..0x30].as_chunks::<0x10>().0 {
                let n = u32be(pd, 4) as u64;
                if n == 0 {
                    continue;
                }
                let from = (u32be(pd, 0) as u64).saturating_sub(first) * DATA;
                stretches.push(Raw {
                    start: from,
                    from,
                    to: from + n * DATA,
                    first_group: u32be(pd, 8) as usize,
                    groups: u32be(pd, 12) as usize,
                });
            }
            if !stretches.is_empty() {
                parts.push((first * BLOCK, stretches));
            }
        }
    }
    let size = if rvz { 12 } else { 8 };
    let t = img.table(d64(0xC8), u32be(d, 0xD0) as usize, n_groups * size)?;
    img.groups = t
        .chunks_exact(size)
        .map(|e| {
            let stored = u32be(e, 4);
            Group {
                offset: (u32be(e, 0) as u64) << 2,
                size: (if rvz { stored & 0x7FFF_FFFF } else { stored }) as usize,
                stored: rvz && stored & 0x8000_0000 == 0,
                packed: if rvz { u32be(e, 8) as usize } else { 0 },
            }
        })
        .collect();
    let img = Arc::new(img);
    let parts = parts
        .into_iter()
        .map(|(at, stretches)| {
            let len = stretches.iter().map(|r| r.to).max().unwrap_or(0);
            let p: BlobRef = Arc::new(Blocked::new(Part {
                img: img.clone(),
                stretches,
                len,
            }));
            (at, p)
        })
        .collect();
    Ok((Arc::new(Blocked::new(Disc(img))), parts))
}

/// A Wii partition's data, from its bytes on the disc (less the hashes).
const DATA: u64 = 0x7C00;

impl Rvz {
    /// A table, compressed as the groups are.
    fn table(&self, at: u64, stored: usize, size: usize) -> Result<Vec<u8>> {
        let data = read_exact(&*self.file, at, stored)?;
        let out = self.decompress(self.codec, &data, size)?;
        if out.len() < size {
            bail!("damaged image tables");
        }
        Ok(out)
    }

    /// `size` bytes out of compressed `data`.
    fn decompress(&self, codec: Codec, data: &[u8], size: usize) -> Result<Vec<u8>> {
        let mut out = Vec::with_capacity(size);
        let limit = size as u64;
        match codec {
            Codec::None => out.extend_from_slice(&data[..size.min(data.len())]),
            Codec::Purge => out = purge(data, size)?,
            Codec::Bzip2 => {
                bzip2::read::BzDecoder::new(data)
                    .take(limit)
                    .read_to_end(&mut out)?;
            }
            Codec::Zstd => {
                ruzstd::decoding::StreamingDecoder::new(data)
                    .map_err(|e| anyhow::anyhow!("zstd: {e}"))?
                    .take(limit)
                    .read_to_end(&mut out)?;
            }
            Codec::Lzma => {
                let p = &self.codec_data;
                if p.len() != 5 {
                    bail!("damaged LZMA settings");
                }
                let dict = u32::from_le_bytes(p[1..5].try_into()?);
                lzma_rust::LZMAReader::new_with_props(data, u64::MAX, p[0], dict, None)?
                    .take(limit)
                    .read_to_end(&mut out)?;
            }
            Codec::Lzma2 => {
                let p = *self.codec_data.first().context("damaged LZMA2 settings")?;
                let dict = match p {
                    40 => u32::MAX,
                    0..=39 => (2 | (p as u32 & 1)) << (p / 2 + 11),
                    _ => bail!("damaged LZMA2 settings"),
                };
                lzma_rust::LZMA2Reader::new(data, dict, None)
                    .take(limit)
                    .read_to_end(&mut out)?;
            }
        }
        Ok(out)
    }

    /// Group `g`'s `size` bytes, which start `at` into its stretch, after
    /// `lists` lists of hash exceptions (in a Wii partition's data).
    fn group(&self, g: usize, size: usize, at: u64, lists: usize) -> Result<Vec<u8>> {
        let gr = *self.groups.get(g).context("image group out of range")?;
        if gr.size == 0 {
            return Ok(vec![0; size]);
        }
        let data = read_exact(&*self.file, gr.offset, gr.size)?;
        let codec = if gr.stored { Codec::None } else { self.codec };
        let want = if gr.packed != 0 { gr.packed } else { size };
        let mut out = if lists == 0 {
            self.decompress(codec, &data, want)?
        } else if matches!(codec, Codec::None | Codec::Purge) {
            // The lists come first, as they are, padded to 4 bytes.
            let skip = skip_lists(&data, lists)?.next_multiple_of(4);
            self.decompress(codec, data.get(skip..).context("damaged image data")?, want)?
        } else {
            // The lists are compressed with the data.
            let most = lists * (2 + MAX_EXCEPTIONS * EXCEPTION);
            let mut all = self.decompress(codec, &data, want + most)?;
            let skip = skip_lists(&all, lists)?;
            all.drain(..skip);
            all
        };
        if gr.packed != 0 {
            out = unpack(&out, size, at)?;
        }
        out.resize(size, 0);
        Ok(out)
    }

    /// The bytes from `start` to `end` of what `stretches` (in groups of
    /// `cs` bytes, each after `lists` lists of hash exceptions) hold.
    fn read(
        &self,
        stretches: &[Raw],
        cs: u64,
        lists: usize,
        start: u64,
        end: u64,
    ) -> Result<Vec<u8>> {
        let mut out = vec![0u8; end.saturating_sub(start) as usize];
        for r in stretches {
            if r.to <= start || r.from >= end {
                continue;
            }
            let first = (start.max(r.from) - r.start) / cs;
            for k in first..r.groups as u64 {
                let (gs, ge) = (r.start + k * cs, (r.start + (k + 1) * cs).min(r.to));
                if gs >= end {
                    break;
                }
                let data = self.group(
                    r.first_group + k as usize,
                    (ge - gs) as usize,
                    k * cs,
                    lists,
                )?;
                // Where the group, clipped to its stretch and this block, lands.
                let (a, b) = (gs.max(r.from).max(start), ge.min(end));
                if a < b {
                    out[(a - start) as usize..(b - start) as usize]
                        .copy_from_slice(&data[(a - gs) as usize..(b - gs) as usize]);
                }
            }
        }
        Ok(out)
    }
}

/// The disc, less its Wii partitions' data.
struct Disc(Arc<Rvz>);

impl Blocks for Disc {
    fn block_size(&self) -> usize {
        self.0.chunk
    }
    fn len(&self) -> u64 {
        self.0.len
    }
    fn block(&self, i: u64) -> Result<Vec<u8>> {
        let img = &self.0;
        let cs = img.chunk as u64;
        let start = i * cs;
        let mut out = img.read(&img.raws, cs, 0, start, (start + cs).min(img.len))?;
        if start < DISC_HEAD as u64 {
            let n = (DISC_HEAD - start as usize).min(out.len());
            out[..n].copy_from_slice(&img.disc_head[start as usize..start as usize + n]);
        }
        Ok(out)
    }
}

/// A Wii partition's data.
struct Part {
    img: Arc<Rvz>,
    stretches: Vec<Raw>,
    len: u64,
}

impl Part {
    /// The data a group holds: a chunk of the disc, less the hashes.
    fn chunk(&self) -> u64 {
        self.img.chunk as u64 / BLOCK * DATA
    }
}

impl Blocks for Part {
    fn block_size(&self) -> usize {
        self.chunk() as usize
    }
    fn len(&self) -> u64 {
        self.len
    }
    fn block(&self, i: u64) -> Result<Vec<u8>> {
        let cs = self.chunk();
        // One list for each 2 MiB of the disc (or for a smaller chunk).
        let lists = (self.img.chunk / 0x20_0000).max(1);
        let start = i * cs;
        self.img.read(
            &self.stretches,
            cs,
            lists,
            start,
            (start + cs).min(self.len),
        )
    }
}

/// How many bytes `lists` lists of hash exceptions at the start of
/// `data` take.
fn skip_lists(data: &[u8], lists: usize) -> Result<usize> {
    let mut p = 0;
    for _ in 0..lists {
        let n = data.get(p..p + 2).context("damaged image data")?;
        p += 2 + u16::from_be_bytes([n[0], n[1]]) as usize * EXCEPTION;
    }
    if p > data.len() {
        bail!("damaged image data");
    }
    Ok(p)
}

/// WIA's "purge": the stretches that aren't zeros, each with where it
/// goes; then a SHA-1 (not checked).
fn purge(data: &[u8], size: usize) -> Result<Vec<u8>> {
    let mut out = vec![0u8; size];
    let body = &data[..data.len().saturating_sub(20)];
    let mut p = 0;
    while p + 8 <= body.len() {
        let (at, n) = (u32be(body, p) as usize, u32be(body, p + 4) as usize);
        p += 8;
        let src = body.get(p..p + n).context("damaged image data")?;
        out.get_mut(at..at + n)
            .context("damaged image data")?
            .copy_from_slice(src);
        p += n;
    }
    Ok(out)
}

/// RVZ's packed data: runs of data, and runs of junk given by a seed.
/// `at` is where the group starts in its stretch.
fn unpack(packed: &[u8], size: usize, mut at: u64) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(size);
    let mut p = 0;
    while out.len() < size {
        let head = packed.get(p..p + 4).context("damaged RVZ data")?;
        let n = u32be(head, 0);
        p += 4;
        let len = ((n & 0x7FFF_FFFF) as usize).min(size - out.len());
        if n & 0x8000_0000 != 0 {
            let seed = packed.get(p..p + SEED * 4).context("damaged RVZ data")?;
            p += SEED * 4;
            let mut lfg = Lfg::new(seed);
            lfg.skip((at % BLOCK) as usize);
            lfg.bytes(len, &mut out);
        } else {
            out.extend_from_slice(packed.get(p..p + len).context("damaged RVZ data")?);
            p += len;
        }
        at += len as u64;
    }
    Ok(out)
}

// ------------------------------------------------------------------- junk

const SEED: usize = 17;
const K: usize = 521;
const J: usize = 32;

/// The lagged Fibonacci generator GameCube discs' junk comes from.
struct Lfg {
    buf: [u32; K],
    pos: usize,
}

impl Lfg {
    fn new(seed: &[u8]) -> Lfg {
        let mut buf = [0u32; K];
        for (i, w) in buf.iter_mut().take(SEED).enumerate() {
            *w = u32be(seed, i * 4);
        }
        for i in SEED..K {
            buf[i] = (buf[i - 17] << 23) ^ (buf[i - 16] >> 9) ^ buf[i - 1];
        }
        // The output takes bits shifted by 18, not 16.
        for x in &mut buf {
            *x = (*x & 0xFF00_FFFF) | ((*x >> 2) & 0x00FF_0000);
        }
        let mut lfg = Lfg { buf, pos: 0 };
        for _ in 0..4 {
            lfg.forward();
        }
        lfg
    }

    fn forward(&mut self) {
        for i in 0..J {
            self.buf[i] ^= self.buf[i + K - J];
        }
        for i in J..K {
            self.buf[i] ^= self.buf[i - J];
        }
    }

    fn skip(&mut self, n: usize) {
        self.pos += n;
        while self.pos >= K * 4 {
            self.forward();
            self.pos -= K * 4;
        }
    }

    fn bytes(&mut self, mut n: usize, out: &mut Vec<u8>) {
        while n > 0 {
            let take = n.min(K * 4 - self.pos);
            out.extend((self.pos..self.pos + take).map(|b| self.buf[b / 4].to_be_bytes()[b % 4]));
            self.pos += take;
            n -= take;
            if self.pos == K * 4 {
                self.forward();
                self.pos = 0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::blob::{read_all, Mem};
    use std::io::Write;

    /// An RVZ (or WIA) of `iso`, in groups of `chunk`, compressed with
    /// `codec` (its number, and how).
    #[allow(clippy::type_complexity)]
    fn build(
        iso: &[u8],
        chunk: usize,
        rvz: bool,
        codec: u32,
        codec_data: &[u8],
        compress: &dyn Fn(&[u8]) -> Vec<u8>,
        pack: &dyn Fn(usize, &[u8]) -> Option<Vec<u8>>,
    ) -> Vec<u8> {
        let mut body = Vec::new();
        let base = (HEAD1 + HEAD2) as u64;
        let mut put = |b: &[u8]| {
            while !(base as usize + body.len()).is_multiple_of(4) {
                body.push(0);
            }
            let at = base + body.len() as u64;
            body.extend_from_slice(b);
            at
        };
        let mut groups = Vec::new();
        for (i, c) in iso.chunks(chunk).enumerate() {
            if c.iter().all(|&b| b == 0) {
                groups.push((0u64, 0u32, 0u32));
                continue;
            }
            let (data, packed) = match pack(i, c) {
                Some(p) => {
                    let n = p.len() as u32;
                    (p, n)
                }
                None => (c.to_vec(), 0),
            };
            let z = compress(&data);
            let at = put(&z);
            let flag = if rvz && codec != 0 { 0x8000_0000 } else { 0 };
            groups.push((at, z.len() as u32 | flag, packed));
        }
        let mut raw = Vec::new();
        raw.extend(0x80u64.to_be_bytes());
        raw.extend((iso.len() as u64 - 0x80).to_be_bytes());
        raw.extend(0u32.to_be_bytes());
        raw.extend((groups.len() as u32).to_be_bytes());
        let raw = compress(&raw);
        let raw_at = put(&raw);
        let mut gt = Vec::new();
        for (at, size, packed) in &groups {
            gt.extend(((at >> 2) as u32).to_be_bytes());
            gt.extend(size.to_be_bytes());
            if rvz {
                gt.extend(packed.to_be_bytes());
            }
        }
        let gt = compress(&gt);
        let gt_at = put(&gt);

        let mut f = Vec::new();
        f.extend(if rvz { b"RVZ\x01" } else { b"WIA\x01" });
        f.extend([0u8; 0x20]);
        f.extend((iso.len() as u64).to_be_bytes());
        f.extend([0u8; 0x1C]);
        let mut d = Vec::new();
        d.extend(1u32.to_be_bytes());
        d.extend(codec.to_be_bytes());
        d.extend(0u32.to_be_bytes());
        d.extend((chunk as u32).to_be_bytes());
        d.extend(&iso[..0x80]);
        d.extend([0u8; 0x24]);
        d.extend(1u32.to_be_bytes());
        d.extend(raw_at.to_be_bytes());
        d.extend((raw.len() as u32).to_be_bytes());
        d.extend((groups.len() as u32).to_be_bytes());
        d.extend(gt_at.to_be_bytes());
        d.extend((gt.len() as u32).to_be_bytes());
        d.push(codec_data.len() as u8);
        let mut cd = codec_data.to_vec();
        cd.resize(7, 0);
        d.extend(cd);
        assert_eq!(f.len(), HEAD1);
        assert_eq!(d.len(), HEAD2);
        f.extend(d);
        f.extend(body);
        f
    }

    fn iso() -> Vec<u8> {
        let mut iso = crate::image::gamecube::build::image(&[
            ("audio/bgm.dsp", &[7u8; 50_000]),
            ("audio/se.hps", b"HPS"),
        ]);
        // Some zeros (left out), and an odd length.
        iso.resize(0x30000, 0);
        iso.extend((0..0x9123u32).map(|i| (i * 7 % 251) as u8));
        iso
    }

    fn check(f: Vec<u8>, iso: &[u8]) {
        let file: BlobRef = Arc::new(Mem(Arc::new(f)));
        assert!(detect(&*file));
        let (b, parts) = open(file).unwrap();
        assert!(parts.is_empty());
        assert_eq!(b.len(), iso.len() as u64);
        assert!(read_all(&*b).unwrap() == iso);
    }

    #[test]
    fn rvz_zstd_and_stored() {
        let iso = iso();
        let zstd = |d: &[u8]| {
            ruzstd::encoding::compress_to_vec(d, ruzstd::encoding::CompressionLevel::Fastest)
        };
        check(build(&iso, 0x8000, true, 5, &[], &zstd, &|_, _| None), &iso);
        check(
            build(&iso, 0x10000, true, 0, &[], &|d| d.to_vec(), &|_, _| None),
            &iso,
        );
    }

    #[test]
    fn wia_bzip2_lzma2_and_purge() {
        let iso = iso();
        let bz = |d: &[u8]| {
            let mut e = bzip2::write::BzEncoder::new(Vec::new(), Default::default());
            e.write_all(d).unwrap();
            e.finish().unwrap()
        };
        check(build(&iso, 0x8000, false, 2, &[], &bz, &|_, _| None), &iso);

        let lzma2 = |d: &[u8]| {
            let mut o = lzma_rust::LZMA2Options::with_preset(1);
            o.dict_size = 1 << 20;
            let mut out = Vec::new();
            let mut w = lzma_rust::LZMA2Writer::new(lzma_rust::CountingWriter::new(&mut out), &o);
            w.write_all(d).unwrap();
            w.finish().unwrap();
            drop(w);
            out
        };
        // Dictionary of 1 MiB: (2 | 0) << (18 / 2 + 11).
        check(
            build(&iso, 0x8000, false, 4, &[18], &lzma2, &|_, _| None),
            &iso,
        );

        // Purge: each chunk as one stretch, then a (dummy) hash.
        let purge = |d: &[u8]| {
            let mut o = 0u32.to_be_bytes().to_vec();
            o.extend((d.len() as u32).to_be_bytes());
            o.extend(d);
            o.extend([0u8; 20]);
            o
        };
        check(
            build(&iso, 0x8000, false, 1, &[], &purge, &|_, _| None),
            &iso,
        );
    }

    /// An RVZ of a Wii disc whose game partition holds `data`, in groups
    /// of `chunk`, zstd-compressed or stored; each partition group starts
    /// with its hash exception lists (the first holding one exception).
    fn build_wii(data: &[u8], chunk: usize, zstd: bool) -> Vec<u8> {
        use crate::image::wii::{build, CLUSTER_DATA};
        let disc = build::disc(data, true);
        let raw_end = build::PART + build::DATA_OFF;
        let compress = |d: &[u8]| {
            ruzstd::encoding::compress_to_vec(d, ruzstd::encoding::CompressionLevel::Fastest)
        };
        let mut body = Vec::new();
        let base = HEAD1 + HEAD2;
        let mut put = |b: &[u8]| {
            while !(base + body.len()).is_multiple_of(4) {
                body.push(0);
            }
            let at = (base + body.len()) as u64;
            body.extend_from_slice(b);
            at
        };
        let flag = if zstd { 0x8000_0000u32 } else { 0 };
        let mut groups = Vec::new();
        // The disc outside the partition's data.
        for c in disc[..raw_end].chunks(chunk) {
            let z = if zstd { compress(c) } else { c.to_vec() };
            groups.push((put(&z), z.len() as u32 | flag));
        }
        let raw_groups = groups.len();
        // The partition's data.
        let lists = (chunk / 0x20_0000).max(1);
        let mut part = data.to_vec();
        part.resize(data.len().div_ceil(CLUSTER_DATA) * CLUSTER_DATA, 0);
        for c in part.chunks(chunk / 0x8000 * CLUSTER_DATA) {
            let mut g = 1u16.to_be_bytes().to_vec();
            g.extend(0x123u16.to_be_bytes());
            g.extend([0xAB; 20]);
            for _ in 1..lists {
                g.extend(0u16.to_be_bytes());
            }
            let z = if zstd {
                g.extend(c);
                compress(&g)
            } else {
                g.resize(g.len().next_multiple_of(4), 0);
                g.extend(c);
                g
            };
            groups.push((put(&z), z.len() as u32 | flag));
        }
        let mut raw = Vec::new();
        raw.extend(0x80u64.to_be_bytes());
        raw.extend((raw_end as u64 - 0x80).to_be_bytes());
        raw.extend(0u32.to_be_bytes());
        raw.extend((raw_groups as u32).to_be_bytes());
        let raw = if zstd { compress(&raw) } else { raw };
        let raw_at = put(&raw);
        let mut gt = Vec::new();
        for (at, size) in &groups {
            gt.extend(((at >> 2) as u32).to_be_bytes());
            gt.extend(size.to_be_bytes());
            gt.extend(0u32.to_be_bytes());
        }
        let gt = if zstd { compress(&gt) } else { gt };
        let gt_at = put(&gt);
        let mut pe = build::TITLE_KEY.to_vec();
        pe.extend(((raw_end / 0x8000) as u32).to_be_bytes());
        pe.extend(((part.len() / CLUSTER_DATA) as u32).to_be_bytes());
        pe.extend((raw_groups as u32).to_be_bytes());
        pe.extend(((groups.len() - raw_groups) as u32).to_be_bytes());
        pe.extend([0u8; 16]);
        let pe_at = put(&pe);

        let mut f = b"RVZ\x01".to_vec();
        f.extend([0u8; 0x20]);
        f.extend((disc.len() as u64).to_be_bytes());
        f.extend([0u8; 0x1C]);
        let mut d = Vec::new();
        d.extend(2u32.to_be_bytes());
        d.extend((if zstd { 5u32 } else { 0 }).to_be_bytes());
        d.extend(0u32.to_be_bytes());
        d.extend((chunk as u32).to_be_bytes());
        d.extend(&disc[..0x80]);
        d.extend(1u32.to_be_bytes());
        d.extend(0x30u32.to_be_bytes());
        d.extend(pe_at.to_be_bytes());
        d.extend([0u8; 20]);
        d.extend(1u32.to_be_bytes());
        d.extend(raw_at.to_be_bytes());
        d.extend((raw.len() as u32).to_be_bytes());
        d.extend((groups.len() as u32).to_be_bytes());
        d.extend(gt_at.to_be_bytes());
        d.extend((gt.len() as u32).to_be_bytes());
        d.push(0);
        d.extend([0u8; 7]);
        assert_eq!(d.len(), HEAD2);
        f.extend(d);
        f.extend(body);
        f
    }

    #[test]
    fn rvz_wii_partition_data() {
        let data = crate::image::gamecube::build::disc(
            &[
                (
                    "snd/bgm.brstm",
                    &(0..90_000u32).map(|i| i as u8).collect::<Vec<_>>(),
                ),
                ("snd/se.brwsd", b"RWSD"),
            ],
            true,
        );
        for (chunk, zstd) in [(0x8000, true), (0x20000, false), (0x400000, true)] {
            let f = build_wii(&data, chunk, zstd);
            let file: BlobRef = Arc::new(Mem(Arc::new(f)));
            let (vol, parts) = open(file).unwrap();
            assert_eq!(parts.len(), 1);
            assert_eq!(parts[0].0, 0x70000);
            assert!(read_all(&*parts[0].1).unwrap()[..data.len()] == data[..]);
            let (title, files) = crate::image::load_volume(vol, &parts).unwrap();
            assert_eq!(title.as_deref(), Some("WIIG"));
            let bgm = files.iter().find(|f| f.path == "snd/bgm.brstm").unwrap();
            let bgm = read_all(&**bgm.blob.as_ref().unwrap()).unwrap();
            assert!(bgm.iter().enumerate().all(|(i, &b)| b == i as u8));
        }
    }

    #[test]
    fn rvz_junk_is_regenerated() {
        // Junk from a seed, starting partway into a block and running
        // past the generator's buffer.
        let seed: Vec<u8> = (0..68u8).map(|i| i.wrapping_mul(37)).collect();
        let mut lfg = Lfg::new(&seed);
        let mut junk = Vec::new();
        lfg.bytes(0x8000, &mut junk);
        let mut iso = vec![0u8; 0x20000];
        iso[..0x80].copy_from_slice(&[9u8; 0x80]);
        iso[0x10000..0x10100].fill(5);
        iso[0x10100..0x18000].copy_from_slice(&junk[0x100..]);
        let zstd = |d: &[u8]| {
            ruzstd::encoding::compress_to_vec(d, ruzstd::encoding::CompressionLevel::Fastest)
        };
        let pack = |i: usize, c: &[u8]| {
            (i == 2).then(|| {
                let mut p = 0x100u32.to_be_bytes().to_vec();
                p.extend(&c[..0x100]);
                p.extend((0x8000_0000u32 | (0x8000 - 0x100)).to_be_bytes());
                p.extend(&seed);
                p
            })
        };
        check(build(&iso, 0x8000, true, 5, &[], &zstd, &pack), &iso);
    }
}
