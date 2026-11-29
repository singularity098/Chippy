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
    if blocks > 1 << 24 {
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
            return read_exact(&*self.file, start, self.block_size);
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
