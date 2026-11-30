//! ISO 9660, the file system of CD-ROMs and most game discs (PlayStation 1,
//! 2 and PSP, Saturn, Sega CD, Dreamcast, Neo Geo CD...). Joliet's long
//! names are used when the disc has them; CD-XA's Form 2 files (XA audio,
//! STR video) are read as raw sectors.

use anyhow::{bail, Result};
use std::collections::HashSet;
use std::sync::Arc;

use super::blob::{read_exact, u32le, Blob, BlobRef, Concat, Slice};
use super::cd;
use super::FsFile;

const SECTOR: u64 = 2048;
/// XA attributes: a Form 2 or interleaved file.
const XA_FORM2: u16 = 0x1000;
const XA_INTERLEAVED: u16 = 0x2000;

/// Whether `vol` (2048-byte sectors from the volume's start) holds an
/// ISO 9660 file system.
pub fn detect(vol: &dyn Blob) -> bool {
    read_exact(vol, 16 * SECTOR, 6).is_ok_and(|d| &d[1..6] == b"CD001")
}

struct Ctx<'a> {
    vol: &'a BlobRef,
    /// The disc address of the volume's first sector (the addresses in the
    /// file system count from the disc's start).
    base: u64,
    sectors: u64,
    /// The track, for reading Form 2 files whole.
    cd: Option<&'a Arc<cd::Track>>,
    joliet: bool,
    seen: HashSet<u64>,
    out: Vec<FsFile>,
}

/// Every file and folder of the file system in `vol`. `base` is the disc
/// address `vol` starts at; when the root folder isn't where it says, the
/// addresses are taken to count from the volume itself.
pub fn read(vol: &BlobRef, base: u64, cd: Option<&Arc<cd::Track>>) -> Result<Vec<FsFile>> {
    let sectors = vol.len() / SECTOR;
    // The primary volume descriptor, and a Joliet one if there is one.
    let mut root = None;
    let mut joliet_root = None;
    for n in 16..64 {
        let Ok(d) = read_exact(&**vol, n * SECTOR, SECTOR as usize) else {
            break;
        };
        if &d[1..6] != b"CD001" {
            break;
        }
        match d[0] {
            1 if root.is_none() => root = Some(d[156..190].to_vec()),
            2 if d[88] == 0x25 && d[89] == 0x2f && matches!(d[90], 0x40 | 0x43 | 0x45) => {
                joliet_root = Some(d[156..190].to_vec())
            }
            255 => break,
            _ => {}
        }
    }
    let joliet = joliet_root.is_some();
    let Some(root) = joliet_root.or(root) else {
        bail!("no ISO 9660 volume descriptor");
    };
    let (lba, len) = (u32le(&root, 2) as u64, u32le(&root, 10) as u64);
    // The root folder must be inside the volume, counting from `base` or
    // from the volume's start.
    let base = [base, 0]
        .into_iter()
        .find(|&b| lba >= b && lba - b < sectors)
        .unwrap_or(0);
    let mut ctx = Ctx {
        vol,
        base,
        sectors,
        cd,
        joliet,
        seen: HashSet::new(),
        out: Vec::new(),
    };
    ctx.dir(lba, len, "", 0)?;
    Ok(ctx.out)
}

impl Ctx<'_> {
    fn dir(&mut self, lba: u64, len: u64, path: &str, depth: usize) -> Result<()> {
        if depth > 32 || !self.seen.insert(lba) || lba < self.base {
            return Ok(());
        }
        let rel = lba - self.base;
        if rel >= self.sectors {
            return Ok(());
        }
        let len = len.min((self.sectors - rel) * SECTOR).min(16 << 20);
        let data = read_exact(&**self.vol, rel * SECTOR, len as usize)?;
        // A file in several extents has a record for each, flagged all but
        // the last.
        let mut extents: Vec<(u64, u64)> = Vec::new();
        let mut pos = 0usize;
        while pos < data.len() {
            let rlen = data[pos] as usize;
            if rlen == 0 {
                // Records don't cross sectors: the rest of this one is empty.
                pos = (pos / SECTOR as usize + 1) * SECTOR as usize;
                continue;
            }
            if rlen < 34 || pos + rlen > data.len() {
                break;
            }
            let r = &data[pos..pos + rlen];
            pos += rlen;
            let name_len = r[32] as usize;
            if 33 + name_len > r.len() {
                continue;
            }
            let raw_name = &r[33..33 + name_len];
            if raw_name == [0] || raw_name == [1] {
                continue;
            }
            let (elba, elen, flags) = (u32le(r, 2) as u64, u32le(r, 10) as u64, r[25]);
            let name = self.name(raw_name, flags & 2 != 0);
            if name.is_empty() {
                continue;
            }
            let full = if path.is_empty() {
                name.clone()
            } else {
                format!("{path}/{name}")
            };
            if flags & 2 != 0 {
                self.out.push(FsFile::dir(&full));
                self.dir(elba, elen, &full, depth + 1)?;
                continue;
            }
            extents.push((elba, elen));
            if flags & 0x80 != 0 {
                continue;
            }
            // The CD-XA system use area, after the name (padded to even).
            let su = 33 + name_len + (1 - name_len % 2);
            let xa = if su + 14 <= r.len() && &r[su + 6..su + 8] == b"XA" {
                u16::from_be_bytes([r[su + 4], r[su + 5]])
            } else {
                0
            };
            let parts = std::mem::take(&mut extents);
            if let Some(f) = self.file(&full, &parts, xa) {
                self.out.push(f);
            }
        }
        Ok(())
    }

    fn name(&self, raw: &[u8], dir: bool) -> String {
        let mut n = if self.joliet {
            let units: Vec<u16> = raw
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16_lossy(&units)
        } else {
            raw.iter().map(|&b| b as char).collect()
        };
        if !dir {
            if let Some(i) = n.rfind(';') {
                n.truncate(i);
            }
            if n.ends_with('.') {
                n.pop();
            }
        }
        n.replace(['/', '\\', '\0'], "_")
    }

    fn file(&self, path: &str, parts: &[(u64, u64)], xa: u16) -> Option<FsFile> {
        let mut blobs: Vec<BlobRef> = Vec::new();
        for &(lba, len) in parts {
            if lba < self.base {
                return None;
            }
            let rel = lba - self.base;
            if rel > self.sectors {
                return None;
            }
            let count = len.div_ceil(SECTOR);
            let raw = xa & (XA_FORM2 | XA_INTERLEAVED) != 0;
            match self.cd {
                Some(t) if raw && t.has_raw() => {
                    blobs.push(cd::raw_sectors(t.clone(), rel, count));
                }
                _ => blobs.push(Arc::new(Slice {
                    inner: self.vol.clone(),
                    off: rel * SECTOR,
                    len: len.min((self.sectors - rel) * SECTOR),
                })),
            }
        }
        let blob: BlobRef = if blobs.len() == 1 {
            blobs.pop().unwrap()
        } else {
            Arc::new(Concat(blobs))
        };
        Some(FsFile::file(path, blob))
    }
}

/// Builds small ISO 9660 images for tests.
#[cfg(test)]
pub(crate) mod build {
    /// A volume with the files given (path, data, XA attributes), sectors
    /// of 2048 bytes. Folders are made for the paths' parents.
    pub fn image(files: &[(&str, &[u8], u16)]) -> Vec<u8> {
        use std::collections::BTreeMap;
        const S: usize = 2048;
        // Folders, each with its children.
        let mut dirs: BTreeMap<String, Vec<(String, bool, usize)>> = BTreeMap::new();
        dirs.insert(String::new(), Vec::new());
        for (i, (p, _, _)) in files.iter().enumerate() {
            let parts: Vec<&str> = p.split('/').collect();
            for k in 1..parts.len() {
                let d = parts[..k].join("/");
                if !dirs.contains_key(&d) {
                    dirs.insert(d.clone(), Vec::new());
                    let parent = parts[..k - 1].join("/");
                    dirs.get_mut(&parent)
                        .unwrap()
                        .push((parts[k - 1].to_string(), true, 0));
                }
            }
            let parent = parts[..parts.len() - 1].join("/");
            dirs.get_mut(&parent)
                .unwrap()
                .push((parts[parts.len() - 1].to_string(), false, i));
        }
        // Folders get a sector each from 20, then the files.
        let dir_lba: BTreeMap<String, usize> = dirs
            .keys()
            .enumerate()
            .map(|(i, d)| (d.clone(), 20 + i))
            .collect();
        let mut next = 20 + dirs.len();
        let mut file_lba = Vec::new();
        for (_, d, _) in files {
            file_lba.push(next);
            next += d.len().div_ceil(S).max(1);
        }
        let mut img = vec![0u8; next * S];
        let record = |lba: usize, len: usize, dir: bool, name: &[u8], xa: u16| {
            let su = if xa != 0 { 14 } else { 0 };
            let pad = 1 - name.len() % 2;
            let mut r = vec![0u8; 33 + name.len() + pad + su];
            r[0] = r.len() as u8;
            r[2..6].copy_from_slice(&(lba as u32).to_le_bytes());
            r[6..10].copy_from_slice(&(lba as u32).to_be_bytes());
            r[10..14].copy_from_slice(&(len as u32).to_le_bytes());
            r[25] = if dir { 2 } else { 0 };
            r[32] = name.len() as u8;
            r[33..33 + name.len()].copy_from_slice(name);
            if xa != 0 {
                let at = 33 + name.len() + pad;
                r[at + 4..at + 6].copy_from_slice(&xa.to_be_bytes());
                r[at + 6..at + 8].copy_from_slice(b"XA");
            }
            r
        };
        for (d, children) in &dirs {
            let at = dir_lba[d] * S;
            let mut pos = at;
            for r in [
                record(dir_lba[d], S, true, &[0], 0),
                record(dir_lba[d], S, true, &[1], 0),
            ] {
                img[pos..pos + r.len()].copy_from_slice(&r);
                pos += r.len();
            }
            for (name, is_dir, i) in children {
                let r = if *is_dir {
                    let full = if d.is_empty() {
                        name.clone()
                    } else {
                        format!("{d}/{name}")
                    };
                    record(dir_lba[&full], S, true, name.as_bytes(), 0)
                } else {
                    let (_, data, xa) = files[*i];
                    record(
                        file_lba[*i],
                        data.len(),
                        false,
                        format!("{name};1").as_bytes(),
                        xa,
                    )
                };
                img[pos..pos + r.len()].copy_from_slice(&r);
                pos += r.len();
            }
        }
        for (i, (_, data, _)) in files.iter().enumerate() {
            let at = file_lba[i] * S;
            img[at..at + data.len()].copy_from_slice(data);
        }
        let pvd = 16 * S;
        img[pvd] = 1;
        img[pvd + 1..pvd + 6].copy_from_slice(b"CD001");
        let root = record(dir_lba[""], S, true, &[0], 0);
        img[pvd + 156..pvd + 156 + 34].copy_from_slice(&root[..34]);
        img[17 * S] = 255;
        img[17 * S + 1..17 * S + 6].copy_from_slice(b"CD001");
        img
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::blob::{read_all, Mem};

    #[test]
    fn reads_folders_and_files() {
        let img = build::image(&[
            ("README.TXT", b"hello", 0),
            ("SOUND/BGM/TITLE.ADX", &[7u8; 3000], 0),
            ("SOUND/SE.VAG", b"vag", 0),
        ]);
        let vol: BlobRef = Arc::new(Mem(Arc::new(img)));
        assert!(detect(&*vol));
        let files = read(&vol, 0, None).unwrap();
        let mut names: Vec<_> = files.iter().map(|f| f.path.as_str()).collect();
        names.sort();
        assert_eq!(
            names,
            [
                "README.TXT",
                "SOUND",
                "SOUND/BGM",
                "SOUND/BGM/TITLE.ADX",
                "SOUND/SE.VAG"
            ]
        );
        let adx = files.iter().find(|f| f.path.ends_with("ADX")).unwrap();
        assert_eq!(
            read_all(&**adx.blob.as_ref().unwrap()).unwrap(),
            vec![7u8; 3000]
        );
    }
}
