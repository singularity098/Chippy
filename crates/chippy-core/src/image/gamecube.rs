//! Nintendo GameCube discs: the plain image (ISO, GCM), and Dolphin's
//! compressed GCZ and the block-skipping CISO. Their file system is one
//! table (the FST) of folders and files with names in a string table.
//! Wii discs (see [`super::wii`]) keep the same file system in their game
//! partition, with offsets divided by 4.

use anyhow::{bail, Context, Result};
use std::io::Read;
use std::sync::Arc;

use super::blob::{read_exact, u32be, u32le, u64le, Blob, BlobRef, Blocked, Blocks, Slice};
use super::FsFile;

const GC_MAGIC: u32 = 0xC233_9F3D;

/// Whether the disc is a GameCube disc.
pub fn detect(vol: &dyn Blob) -> bool {
    read_exact(vol, 0, 0x20).is_ok_and(|h| u32be(&h, 0x1C) == GC_MAGIC)
}

/// The game's title in the disc header.
pub fn title(vol: &dyn Blob) -> Option<String> {
    let h = read_exact(vol, 0x20, 0x60).ok()?;
    let end = h.iter().position(|&b| b == 0).unwrap_or(h.len());
    let s = String::from_utf8_lossy(&h[..end]).trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// The disc's files, from its FST. `shift`: how far its offsets are
/// shifted left (0 on a GameCube disc, 2 in a Wii partition).
pub fn read(vol: &BlobRef, shift: u32) -> Result<Vec<FsFile>> {
    let h = read_exact(&**vol, 0x420, 12)?;
    let (fst, size) = (
        (u32be(&h, 4) as u64) << shift,
        (u32be(&h, 8) as usize) << shift,
    );
    if !(12..=64 << 20).contains(&size) {
        bail!("the disc's file table is damaged");
    }
    let t = read_exact(&**vol, fst, size)?;
    let count = u32be(&t, 8) as usize;
    if count == 0 || count * 12 > t.len() {
        bail!("the disc's file table is damaged");
    }
    let strings = &t[count * 12..];
    let name_at = |off: usize| -> String {
        let s = strings.get(off..).unwrap_or_default();
        let end = s.iter().position(|&b| b == 0).unwrap_or(s.len());
        String::from_utf8_lossy(&s[..end]).replace(['/', '\\'], "_")
    };
    let mut out = Vec::new();
    // Open folders: (the entry after their last, their path).
    let mut stack: Vec<(usize, String)> = vec![(count, String::new())];
    for i in 1..count {
        while stack.len() > 1 && i >= stack.last().unwrap().0 {
            stack.pop();
        }
        let e = &t[i * 12..i * 12 + 12];
        let is_dir = e[0] & 1 != 0;
        let name = name_at((u32be(e, 0) & 0x00FF_FFFF) as usize);
        let parent = &stack.last().unwrap().1;
        let path = if parent.is_empty() {
            name
        } else {
            format!("{parent}/{name}")
        };
        if is_dir {
            out.push(FsFile::dir(&path));
            let end = (u32be(e, 8) as usize).min(count);
            stack.push((end, path));
        } else {
            let (off, len) = ((u32be(e, 4) as u64) << shift, u32be(e, 8) as u64);
            if off + len <= vol.len() {
                out.push(FsFile::file(
                    &path,
                    Arc::new(Slice {
                        inner: vol.clone(),
                        off,
                        len,
                    }),
                ));
            }
        }
    }
    Ok(out)
}

// -------------------------------------------------------------------- GCZ

const GCZ_MAGIC: u32 = 0xB10B_C001;

struct Gcz {
    file: BlobRef,
    block_size: usize,
    data_size: u64,
    /// Each block's place after the header, the top bit set when stored
    /// uncompressed; and where the next one starts.
    pointers: Vec<u64>,
    data_start: u64,
    compressed_size: u64,
}

pub fn is_gcz(file: &dyn Blob) -> bool {
    read_exact(file, 0, 4).is_ok_and(|h| u32le(&h, 0) == GCZ_MAGIC)
}

pub fn open_gcz(file: BlobRef) -> Result<BlobRef> {
    let h = read_exact(&*file, 0, 32)?;
    let compressed_size = u64le(&h, 8);
    let data_size = u64le(&h, 16);
    let block_size = u32le(&h, 24) as usize;
    let blocks = u32le(&h, 28) as usize;
    if block_size == 0 || block_size > 1 << 28 || blocks > 1 << 24 {
        bail!("damaged GCZ header");
    }
    let p = read_exact(&*file, 32, blocks * 8)?;
    let pointers = (0..blocks).map(|i| u64le(&p, i * 8)).collect();
    Ok(Arc::new(Blocked::new(Gcz {
        data_start: 32 + blocks as u64 * 12,
        file,
        block_size,
        data_size,
        pointers,
        compressed_size,
    })))
}

impl Blocks for Gcz {
    fn block_size(&self) -> usize {
        self.block_size
    }
    fn len(&self) -> u64 {
        self.data_size
    }
    fn block(&self, i: u64) -> Result<Vec<u8>> {
        const RAW: u64 = 1 << 63;
        let i = i as usize;
        let p = *self.pointers.get(i).context("GCZ block out of range")?;
        let start = p & !RAW;
        let end = self
            .pointers
            .get(i + 1)
            .map(|n| n & !RAW)
            .unwrap_or(self.compressed_size);
        let stored = read_exact(
            &*self.file,
            self.data_start + start,
            end.saturating_sub(start) as usize,
        )?;
        if p & RAW != 0 {
            return Ok(stored);
        }
        let mut out = Vec::with_capacity(self.block_size);
        flate2::read::ZlibDecoder::new(&stored[..])
            .take(self.block_size as u64)
            .read_to_end(&mut out)?;
        Ok(out)
    }
}

// ------------------------------------------------------------------- CISO

/// A CISO (GameCube): a map of which blocks are stored, then those blocks.
struct Ciso {
    file: BlobRef,
    block_size: usize,
    /// Each block's place among the stored ones, or None (zeros).
    index: Vec<Option<u64>>,
}

/// A GameCube CISO (not the PSP's CSO, which also starts "CISO").
pub fn is_ciso(file: &dyn Blob) -> bool {
    read_exact(file, 0, 8).is_ok_and(|h| &h[..4] == b"CISO" && u32le(&h, 4) > 0x18)
}

pub fn open_ciso(file: BlobRef) -> Result<BlobRef> {
    let h = read_exact(&*file, 0, 0x8000)?;
    let block_size = u32le(&h, 4) as usize;
    if block_size == 0 || block_size > 1 << 28 {
        bail!("damaged CISO header");
    }
    let mut n = 0u64;
    let mut index: Vec<Option<u64>> = h[8..]
        .iter()
        .map(|&present| {
            (present == 1).then(|| {
                n += 1;
                n - 1
            })
        })
        .collect();
    while index.last() == Some(&None) {
        index.pop();
    }
    Ok(Arc::new(Blocked::new(Ciso {
        file,
        block_size,
        index,
    })))
}

impl Blocks for Ciso {
    fn block_size(&self) -> usize {
        self.block_size
    }
    fn len(&self) -> u64 {
        self.index.len() as u64 * self.block_size as u64
    }
    fn block(&self, i: u64) -> Result<Vec<u8>> {
        match self.index.get(i as usize).copied().flatten() {
            Some(k) => {
                let mut b = vec![0; self.block_size];
                self.file
                    .read_at(0x8000 + k * self.block_size as u64, &mut b)?;
                Ok(b)
            }
            None => Ok(vec![0; self.block_size]),
        }
    }
}

#[cfg(test)]
pub(crate) mod build {
    /// A GameCube disc with these files (path, data).
    pub fn image(files: &[(&str, &[u8])]) -> Vec<u8> {
        disc(files, false)
    }

    /// A GameCube disc, or a Wii game partition's data (offsets divided
    /// by 4), with these files.
    pub fn disc(files: &[(&str, &[u8])], wii: bool) -> Vec<u8> {
        let shift = if wii { 2 } else { 0 };
        use std::collections::BTreeSet;
        // Entries in order: a folder before what's in it.
        let mut dirs = BTreeSet::new();
        for (p, _) in files {
            let parts: Vec<&str> = p.split('/').collect();
            for k in 1..parts.len() {
                dirs.insert(parts[..k].join("/"));
            }
        }
        let mut all: Vec<(String, Option<usize>)> =
            dirs.iter().map(|d| (d.clone(), None)).collect();
        all.extend(
            files
                .iter()
                .enumerate()
                .map(|(i, (p, _))| (p.to_string(), Some(i))),
        );
        all.sort_by(|a, b| a.0.cmp(&b.0));
        let count = all.len() + 1;
        let mut strings = Vec::new();
        let mut entries = vec![0u8; count * 12];
        entries[0] = 1;
        entries[8..12].copy_from_slice(&(count as u32).to_be_bytes());
        let fst = 0x2440usize;
        let mut data_at = 0x10000usize;
        let mut img = vec![0u8; 0x10000];
        if wii {
            img[0x18..0x1C].copy_from_slice(&crate::image::wii::MAGIC.to_be_bytes());
        } else {
            img[0x1C..0x20].copy_from_slice(&super::GC_MAGIC.to_be_bytes());
        }
        img[0x20..0x24].copy_from_slice(b"GAME");
        for (k, (path, file)) in all.iter().enumerate() {
            let e = &mut entries[(k + 1) * 12..(k + 2) * 12];
            let name = path.rsplit('/').next().unwrap();
            let off = strings.len() as u32;
            strings.extend(name.as_bytes());
            strings.push(0);
            e[0..4].copy_from_slice(&off.to_be_bytes());
            match file {
                None => {
                    e[0] = 1;
                    // The entry after everything inside it.
                    let end = all
                        .iter()
                        .position(|(p, _)| {
                            p.as_str() > path.as_str() && !p.starts_with(&format!("{path}/"))
                        })
                        .map(|i| i + 1)
                        .unwrap_or(count);
                    e[8..12].copy_from_slice(&(end as u32).to_be_bytes());
                }
                Some(i) => {
                    let d = files[*i].1;
                    e[4..8].copy_from_slice(&((data_at >> shift) as u32).to_be_bytes());
                    e[8..12].copy_from_slice(&(d.len() as u32).to_be_bytes());
                    img.resize(data_at, 0);
                    img.extend_from_slice(d);
                    data_at = img.len().div_ceil(4) * 4;
                }
            }
        }
        let mut table = entries;
        table.extend(strings);
        table.resize(table.len().div_ceil(4) * 4, 0);
        img[0x424..0x428].copy_from_slice(&((fst >> shift) as u32).to_be_bytes());
        img[0x428..0x42C].copy_from_slice(&((table.len() >> shift) as u32).to_be_bytes());
        img[fst..fst + table.len()].copy_from_slice(&table);
        img
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::blob::{read_all, Mem};

    #[test]
    fn reads_the_fst() {
        let img = build::image(&[
            ("audio/bgm/title.dsp", b"DSPDATA"),
            ("audio/jingle.hps", b"HPS"),
            ("opening.bnr", b"BNR"),
        ]);
        let vol: BlobRef = Arc::new(Mem(Arc::new(img)));
        assert!(detect(&*vol));
        assert_eq!(title(&*vol).as_deref(), Some("GAME"));
        let files = read(&vol, 0).unwrap();
        let names: Vec<_> = files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            names,
            [
                "audio",
                "audio/bgm",
                "audio/bgm/title.dsp",
                "audio/jingle.hps",
                "opening.bnr"
            ]
        );
        assert_eq!(
            read_all(&**files[2].blob.as_ref().unwrap()).unwrap(),
            b"DSPDATA"
        );
    }

    #[test]
    fn gcz_and_ciso() {
        use std::io::Write;
        let data: Vec<u8> = (0..10_000u32).map(|i| (i % 251) as u8).collect();
        // GCZ: blocks of 4096, the second stored raw.
        let bs = 4096;
        let mut stored: Vec<Vec<u8>> = Vec::new();
        let mut ptrs = Vec::new();
        let mut at = 0u64;
        for (i, c) in data.chunks(bs).enumerate() {
            let s = if i == 1 {
                ptrs.push(at | 1 << 63);
                c.to_vec()
            } else {
                ptrs.push(at);
                let mut z = flate2::write::ZlibEncoder::new(Vec::new(), Default::default());
                z.write_all(c).unwrap();
                z.finish().unwrap()
            };
            at += s.len() as u64;
            stored.push(s);
        }
        let mut f = Vec::new();
        f.extend(GCZ_MAGIC.to_le_bytes());
        f.extend(0u32.to_le_bytes());
        f.extend(at.to_le_bytes());
        f.extend((data.len() as u64).to_le_bytes());
        f.extend((bs as u32).to_le_bytes());
        f.extend((ptrs.len() as u32).to_le_bytes());
        for p in &ptrs {
            f.extend(p.to_le_bytes());
        }
        f.extend(vec![0u8; ptrs.len() * 4]);
        f.extend(stored.concat());
        let file: BlobRef = Arc::new(Mem(Arc::new(f)));
        assert!(is_gcz(&*file));
        let b = open_gcz(file).unwrap();
        assert_eq!(read_all(&*b).unwrap(), data);

        // CISO: blocks of 0x100; the second left out (zeros).
        let mut f = b"CISO".to_vec();
        f.extend(0x100u32.to_le_bytes());
        let mut map = vec![0u8; 0x8000 - 8];
        map[0] = 1;
        map[2] = 1;
        f.extend(map);
        f.extend([1u8; 0x100]);
        f.extend([3u8; 0x100]);
        let file: BlobRef = Arc::new(Mem(Arc::new(f)));
        assert!(is_ciso(&*file));
        let b = open_ciso(file).unwrap();
        let all = read_all(&*b).unwrap();
        assert_eq!(all.len(), 0x300);
        assert_eq!((all[0], all[0x100], all[0x200]), (1, 0, 3));
    }
}
