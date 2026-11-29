//! The Nintendo DS cartridge's file system (NitroFS): a name table of
//! folders, each listing its files and subfolders, and an allocation
//! table giving each file's start and end in the ROM.

use anyhow::{bail, Result};
use std::sync::Arc;

use super::blob::{read_exact, u16le, u32le, Blob, BlobRef, Slice};
use super::FsFile;

/// Whether the ROM looks like a DS cartridge: its name and allocation
/// tables inside it.
pub fn detect(rom: &dyn Blob) -> bool {
    let Ok(h) = read_exact(rom, 0, 0x50) else {
        return false;
    };
    let (fnt, fnt_len, fat, fat_len) = (
        u32le(&h, 0x40) as u64,
        u32le(&h, 0x44) as u64,
        u32le(&h, 0x48) as u64,
        u32le(&h, 0x4C) as u64,
    );
    fnt >= 0x200
        && fnt_len >= 8
        && fat >= 0x200
        && fat_len % 8 == 0
        && fnt + fnt_len <= rom.len()
        && fat + fat_len <= rom.len()
}

/// The game's title in the header.
pub fn title(rom: &dyn Blob) -> Option<String> {
    let h = read_exact(rom, 0, 12).ok()?;
    let end = h.iter().position(|&b| b == 0).unwrap_or(12);
    let s = String::from_utf8_lossy(&h[..end]).trim().to_string();
    (!s.is_empty()).then_some(s)
}

pub fn read(rom: &BlobRef) -> Result<Vec<FsFile>> {
    if !detect(&**rom) {
        bail!("not a DS ROM");
    }
    let h = read_exact(&**rom, 0, 0x50)?;
    let fnt = read_exact(&**rom, u32le(&h, 0x40) as u64, u32le(&h, 0x44) as usize)?;
    let fat = read_exact(&**rom, u32le(&h, 0x48) as u64, u32le(&h, 0x4C) as usize)?;
    let dirs = (u16le(&fnt, 6) as usize).min(fnt.len() / 8);
    let mut out = Vec::new();
    let mut todo = vec![(0usize, String::new())];
    let mut seen = vec![false; dirs];
    while let Some((d, path)) = todo.pop() {
        if d >= dirs || std::mem::replace(&mut seen[d], true) {
            continue;
        }
        let mut pos = u32le(&fnt, d * 8) as usize;
        let mut id = u16le(&fnt, d * 8 + 4) as usize;
        while pos < fnt.len() {
            let t = fnt[pos] as usize;
            pos += 1;
            if t == 0 {
                break;
            }
            let len = t & 0x7F;
            let Some(raw) = fnt.get(pos..pos + len) else {
                break;
            };
            pos += len;
            let name = String::from_utf8_lossy(raw).replace(['/', '\\'], "_");
            let full = if path.is_empty() {
                name
            } else {
                format!("{path}/{name}")
            };
            if t & 0x80 != 0 {
                let Some(sub) = fnt.get(pos..pos + 2) else {
                    break;
                };
                pos += 2;
                out.push(FsFile::dir(&full));
                todo.push(((u16le(sub, 0) & 0x0FFF) as usize, full));
            } else {
                if id * 8 + 8 <= fat.len() {
                    let (s, e) = (u32le(&fat, id * 8) as u64, u32le(&fat, id * 8 + 4) as u64);
                    if s <= e && e <= rom.len() {
                        out.push(FsFile::file(
                            &full,
                            Arc::new(Slice {
                                inner: rom.clone(),
                                off: s,
                                len: e - s,
                            }),
                        ));
                    }
                }
                id += 1;
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) mod build {
    /// A DS ROM holding these files at its top level and in folders one
    /// deep (path, data).
    pub fn rom(files: &[(&str, &[u8])]) -> Vec<u8> {
        use std::collections::BTreeMap;
        let mut dirs: BTreeMap<String, Vec<(String, usize)>> = BTreeMap::new();
        dirs.insert(String::new(), Vec::new());
        for (i, (p, _)) in files.iter().enumerate() {
            let (d, n) = p.rsplit_once('/').unwrap_or(("", p));
            assert!(!d.contains('/'));
            dirs.entry(d.to_string())
                .or_default()
                .push((n.to_string(), i));
        }
        let names: Vec<String> = dirs.keys().cloned().collect();
        let main_len = names.len() * 8;
        let mut subs = Vec::new();
        let mut main = vec![0u8; main_len];
        let mut order = Vec::new();
        for (k, d) in names.iter().enumerate() {
            let off = (main_len + subs.len()) as u32;
            main[k * 8..k * 8 + 4].copy_from_slice(&off.to_le_bytes());
            main[k * 8 + 4..k * 8 + 6].copy_from_slice(&(order.len() as u16).to_le_bytes());
            let parent: u16 = if k == 0 { names.len() as u16 } else { 0xF000 };
            main[k * 8 + 6..k * 8 + 8].copy_from_slice(&parent.to_le_bytes());
            for (n, i) in &dirs[d] {
                subs.push(n.len() as u8);
                subs.extend(n.as_bytes());
                order.push(*i);
            }
            if k == 0 {
                for (j, sub) in names.iter().enumerate().skip(1) {
                    subs.push(0x80 | sub.len() as u8);
                    subs.extend(sub.as_bytes());
                    subs.extend((0xF000u16 | j as u16).to_le_bytes());
                }
            }
            subs.push(0);
        }
        let fnt = [main, subs].concat();
        let mut rom = vec![0u8; 0x200];
        rom[..4].copy_from_slice(b"GAME");
        let fnt_at = rom.len();
        rom.extend(&fnt);
        let fat_at = rom.len();
        rom.extend(vec![0u8; order.len() * 8]);
        for (id, &i) in order.iter().enumerate() {
            let s = rom.len() as u32;
            rom.extend(files[i].1);
            let e = rom.len() as u32;
            rom[fat_at + id * 8..fat_at + id * 8 + 4].copy_from_slice(&s.to_le_bytes());
            rom[fat_at + id * 8 + 4..fat_at + id * 8 + 8].copy_from_slice(&e.to_le_bytes());
        }
        rom[0x40..0x44].copy_from_slice(&(fnt_at as u32).to_le_bytes());
        rom[0x44..0x48].copy_from_slice(&(fnt.len() as u32).to_le_bytes());
        rom[0x48..0x4C].copy_from_slice(&(fat_at as u32).to_le_bytes());
        rom[0x4C..0x50].copy_from_slice(&((order.len() * 8) as u32).to_le_bytes());
        rom
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::blob::{read_all, Mem};

    #[test]
    fn reads_the_name_table() {
        let rom = build::rom(&[
            ("sound/sound_data.sdat", b"SDAT"),
            ("sound/bgm.strm", b"STRM"),
            ("arm9.bin", b"code"),
        ]);
        let rom: BlobRef = Arc::new(Mem(Arc::new(rom)));
        assert_eq!(title(&*rom).as_deref(), Some("GAME"));
        let files = read(&rom).unwrap();
        let mut names: Vec<_> = files.iter().map(|f| f.path.as_str()).collect();
        names.sort();
        assert_eq!(
            names,
            [
                "arm9.bin",
                "sound",
                "sound/bgm.strm",
                "sound/sound_data.sdat"
            ]
        );
        let f = files.iter().find(|f| f.path.ends_with("strm")).unwrap();
        assert_eq!(read_all(&**f.blob.as_ref().unwrap()).unwrap(), b"STRM");
    }
}
