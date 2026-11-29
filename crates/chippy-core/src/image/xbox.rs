//! Xbox and Xbox 360 discs (XDVDFS). A folder is a binary tree of
//! entries, each with a left and right subtree. A full disc image puts the
//! game's partition some way in; an XISO is the partition alone.

use anyhow::Result;
use std::collections::HashSet;
use std::sync::Arc;

use super::blob::{read_exact, u16le, u32le, Blob, BlobRef, Slice};
use super::FsFile;

const SECTOR: u64 = 2048;
const MAGIC: &[u8] = b"MICROSOFT*XBOX*MEDIA";
/// Where the game partition starts: an XISO, then Xbox (XGD1), Xbox 360
/// (XGD2, XGD3) disc images.
const PARTITIONS: &[u64] = &[0, 0x1830_0000, 0x0FD9_0000, 0x0208_0000];

/// The game partition's start, if the image holds one.
pub fn detect(vol: &dyn Blob) -> Option<u64> {
    PARTITIONS
        .iter()
        .copied()
        .find(|&p| read_exact(vol, p + 32 * SECTOR, MAGIC.len()).is_ok_and(|m| m == MAGIC))
}

pub fn read(vol: &BlobRef, part: u64) -> Result<Vec<FsFile>> {
    let d = read_exact(&**vol, part + 32 * SECTOR, 28)?;
    let (root, size) = (u32le(&d, 20) as u64, u32le(&d, 24) as u64);
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    dir(vol, part, root, size, "", 0, &mut seen, &mut out)?;
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn dir(
    vol: &BlobRef,
    part: u64,
    sector: u64,
    size: u64,
    path: &str,
    depth: usize,
    seen: &mut HashSet<u64>,
    out: &mut Vec<FsFile>,
) -> Result<()> {
    if depth > 32 || size == 0 || size > 16 << 20 || !seen.insert(sector) {
        return Ok(());
    }
    let table = read_exact(&**vol, part + sector * SECTOR, size as usize)?;
    // Walks the tree from its root, at the table's start.
    let mut todo = vec![0usize];
    let mut visited = HashSet::new();
    while let Some(at) = todo.pop() {
        if at + 14 > table.len() || !visited.insert(at) {
            continue;
        }
        let e = &table[at..];
        let (left, right) = (u16le(e, 0), u16le(e, 2));
        if left == 0xFFFF {
            continue;
        }
        let (start, len, attr, nlen) = (
            u32le(e, 4) as u64,
            u32le(e, 8) as u64,
            e[12],
            e[13] as usize,
        );
        if 14 + nlen > e.len() {
            continue;
        }
        let name = String::from_utf8_lossy(&e[14..14 + nlen]).replace(['/', '\\'], "_");
        if left != 0 {
            todo.push(left as usize * 4);
        }
        if right != 0 {
            todo.push(right as usize * 4);
        }
        if name.is_empty() {
            continue;
        }
        let full = if path.is_empty() {
            name
        } else {
            format!("{path}/{name}")
        };
        if attr & 0x10 != 0 {
            out.push(FsFile::dir(&full));
            dir(vol, part, start, len, &full, depth + 1, seen, out)?;
        } else {
            let off = part + start * SECTOR;
            if off + len <= vol.len() {
                out.push(FsFile::file(
                    &full,
                    Arc::new(Slice {
                        inner: vol.clone(),
                        off,
                        len,
                    }),
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::blob::{read_all, Mem};

    /// An entry: left, right (in dwords), sector, size, attributes, name.
    fn entry(left: u16, right: u16, sector: u32, size: u32, attr: u8, name: &str) -> Vec<u8> {
        let mut e = Vec::new();
        e.extend(left.to_le_bytes());
        e.extend(right.to_le_bytes());
        e.extend(sector.to_le_bytes());
        e.extend(size.to_le_bytes());
        e.push(attr);
        e.push(name.len() as u8);
        e.extend(name.as_bytes());
        while e.len() % 4 != 0 {
            e.push(0xff);
        }
        e
    }

    #[test]
    fn walks_the_trees() {
        let mut img = vec![0u8; 40 * 2048];
        img[32 * 2048..32 * 2048 + 20].copy_from_slice(MAGIC);
        img[32 * 2048 + 20..32 * 2048 + 24].copy_from_slice(&34u32.to_le_bytes());
        img[32 * 2048 + 24..32 * 2048 + 28].copy_from_slice(&2048u32.to_le_bytes());
        // Root at sector 34: "music" (a folder at 35) with "default.xbe"
        // to its right.
        let a = entry(0, 5, 35, 2048, 0x10, "music");
        let b = entry(0, 0, 36, 3, 0, "default.xbe");
        assert_eq!(a.len(), 20);
        let root = [a, b].concat();
        img[34 * 2048..34 * 2048 + root.len()].copy_from_slice(&root);
        let m = entry(0, 0, 37, 5, 0, "track01.wma");
        img[35 * 2048..35 * 2048 + m.len()].copy_from_slice(&m);
        img[36 * 2048..36 * 2048 + 3].copy_from_slice(b"XBE");
        img[37 * 2048..37 * 2048 + 5].copy_from_slice(b"music");
        let vol: BlobRef = Arc::new(Mem(Arc::new(img)));
        assert_eq!(detect(&*vol), Some(0));
        let files = read(&vol, 0).unwrap();
        let mut names: Vec<_> = files.iter().map(|f| f.path.as_str()).collect();
        names.sort();
        assert_eq!(names, ["default.xbe", "music", "music/track01.wma"]);
        let t = files.iter().find(|f| f.path.ends_with("wma")).unwrap();
        assert_eq!(read_all(&**t.blob.as_ref().unwrap()).unwrap(), b"music");
    }
}
