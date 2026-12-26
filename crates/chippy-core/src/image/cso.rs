//! The PSP's compressed ISO (CSO, version 1): blocks of the image each
//! stored deflated, or as they are when that is no smaller.

use anyhow::{bail, Context, Result};
use std::io::Read;
use std::sync::Arc;

use super::blob::{read_exact, u32le, u64le, Blob, BlobRef, Blocked, Blocks};

struct Cso {
    file: BlobRef,
    block_size: usize,
    len: u64,
    align: u32,
    index: Vec<u32>,
}

/// A PSP CSO: "CISO" with a 0x18-byte header.
pub fn detect(file: &dyn Blob) -> bool {
    read_exact(file, 0, 8).is_ok_and(|h| &h[..4] == b"CISO" && matches!(u32le(&h, 4), 0 | 0x18))
}

pub fn open(file: BlobRef) -> Result<BlobRef> {
    let h = read_exact(&*file, 0, 0x18)?;
    let len = u64le(&h, 8);
    let block_size = u32le(&h, 16) as usize;
    let (version, align) = (h[20], h[21] as u32);
    if block_size == 0 || version > 1 {
        bail!("this CSO's version (lz4-compressed) isn't supported");
    }
    let blocks = len.div_ceil(block_size as u64) as usize;
    if blocks > 1 << 24 || block_size > 1 << 24 || align > 24 {
        bail!("damaged CSO header");
    }
    let raw = read_exact(&*file, 0x18, (blocks + 1) * 4)?;
    let index = (0..=blocks).map(|i| u32le(&raw, i * 4)).collect();
    Ok(Arc::new(Blocked::new(Cso {
        file,
        block_size,
        len,
        align,
        index,
    })))
}

impl Blocks for Cso {
    fn block_size(&self) -> usize {
        self.block_size
    }
    fn len(&self) -> u64 {
        self.len
    }
    fn block(&self, i: u64) -> Result<Vec<u8>> {
        let i = i as usize;
        let (a, b) = (
            *self.index.get(i).context("CSO block out of range")?,
            *self.index.get(i + 1).context("CSO block out of range")?,
        );
        let start = ((a & 0x7FFF_FFFF) as u64) << self.align;
        let end = ((b & 0x7FFF_FFFF) as u64) << self.align;
        if a & 0x8000_0000 != 0 {
            // (The last one holds only what is left of the image.)
            let left = self.len - i as u64 * self.block_size as u64;
            let size = left.min(self.block_size as u64) as usize;
            return read_exact(&*self.file, start, size);
        }
        let stored = read_exact(&*self.file, start, end.saturating_sub(start) as usize)?;
        let mut out = Vec::with_capacity(self.block_size);
        flate2::read::DeflateDecoder::new(&stored[..])
            .take(self.block_size as u64)
            .read_to_end(&mut out)?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::blob::{read_all, Mem};
    use std::io::Write;

    /// A CSO of `index` (the blocks' places) and `body`.
    fn cso(len: u64, block: u32, align: u8, index: &[u32], body: &[u8]) -> BlobRef {
        let mut f = b"CISO".to_vec();
        f.extend(0x18u32.to_le_bytes());
        f.extend(len.to_le_bytes());
        f.extend(block.to_le_bytes());
        f.extend([1, align, 0, 0]);
        for i in index {
            f.extend(i.to_le_bytes());
        }
        f.extend(body);
        Arc::new(Mem(Arc::new(f)))
    }

    #[test]
    fn a_short_last_block_is_read() {
        // Two blocks of 8, the second only 3 bytes, both as they are.
        let at = 0x18 + 3 * 4;
        let raw = |n: u32| n | 0x8000_0000;
        let f = cso(11, 8, 0, &[raw(at), raw(at + 8), at + 11], b"hello world");
        assert_eq!(read_all(&*open(f).unwrap()).unwrap(), b"hello world");
    }

    #[test]
    fn damaged_images_are_refused() {
        assert!(open(cso(16, 8, 200, &[36, 40, 44], &[0; 8])).is_err());
        assert!(open(cso(16, u32::MAX, 0, &[32, 36], &[0; 8])).is_err());
        // A block that says it takes 2 GB.
        let f = cso(8, 8, 0, &[32, 0x7FFF_FFFF], &[0; 8]);
        assert!(read_all(&*open(f).unwrap()).is_err());
    }

    #[test]
    fn reads_blocks() {
        let data: Vec<u8> = (0..5000u32).map(|i| (i / 7) as u8).collect();
        let bs = 2048usize;
        let blocks: Vec<&[u8]> = data.chunks(bs).collect();
        let head = 0x18 + (blocks.len() + 1) * 4;
        let mut body = Vec::new();
        let mut index = Vec::new();
        for (i, c) in blocks.iter().enumerate() {
            let at = (head + body.len()) as u32;
            if i == 0 {
                index.push(at | 0x8000_0000);
                let mut c = c.to_vec();
                c.resize(bs, 0);
                body.extend(c);
            } else {
                index.push(at);
                let mut z = flate2::write::DeflateEncoder::new(Vec::new(), Default::default());
                z.write_all(c).unwrap();
                body.extend(z.finish().unwrap());
            }
        }
        index.push((head + body.len()) as u32);
        let mut f = b"CISO".to_vec();
        f.extend(0x18u32.to_le_bytes());
        f.extend((data.len() as u64).to_le_bytes());
        f.extend((bs as u32).to_le_bytes());
        f.extend([1, 0, 0, 0]);
        for i in index {
            f.extend(i.to_le_bytes());
        }
        f.extend(body);
        let file: BlobRef = Arc::new(Mem(Arc::new(f)));
        assert!(detect(&*file));
        assert_eq!(read_all(&*open(file).unwrap()).unwrap(), data);
    }
}
