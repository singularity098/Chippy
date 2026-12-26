//! Bytes read from anywhere in: a file on disk, memory, part of another
//! blob, or a compressed image unpacked a block at a time. Disc images
//! are too big to read whole, so their files are read as they are played.

use anyhow::{bail, Result};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Bytes that can be read at any offset.
pub trait Blob: Send + Sync {
    fn len(&self) -> u64;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Reads from `off` into `buf`; returns how many bytes were read, less
    /// than `buf.len()` only at the end.
    fn read_at(&self, off: u64, buf: &mut [u8]) -> Result<usize>;
}

pub type BlobRef = Arc<dyn Blob>;

/// `len` bytes from `off`, all of them or an error.
pub fn read_exact(b: &dyn Blob, off: u64, len: usize) -> Result<Vec<u8>> {
    // Before making room for it: a damaged image can ask for more than
    // there is memory for.
    if len as u64 > b.len().saturating_sub(off) {
        bail!("the image ends early");
    }
    let mut v = vec![0; len];
    let n = b.read_at(off, &mut v)?;
    if n < len {
        bail!("the image ends early");
    }
    Ok(v)
}

/// The whole blob.
pub fn read_all(b: &dyn Blob) -> Result<Vec<u8>> {
    let len = usize::try_from(b.len())?;
    let mut v = vec![0; len];
    let n = b.read_at(0, &mut v)?;
    v.truncate(n);
    Ok(v)
}

pub fn u16le(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
pub fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
pub fn u32be(b: &[u8], o: usize) -> u32 {
    u32::from_be_bytes(b[o..o + 4].try_into().unwrap())
}
pub fn u64le(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

// ------------------------------------------------------------------ memory

pub struct Mem(pub Arc<Vec<u8>>);

impl Blob for Mem {
    fn len(&self) -> u64 {
        self.0.len() as u64
    }
    fn read_at(&self, off: u64, buf: &mut [u8]) -> Result<usize> {
        let len = self.0.len() as u64;
        if off >= len {
            return Ok(0);
        }
        let n = buf.len().min((len - off) as usize);
        buf[..n].copy_from_slice(&self.0[off as usize..off as usize + n]);
        Ok(n)
    }
}

// -------------------------------------------------------------------- file

pub struct FileBlob {
    file: Mutex<File>,
    len: u64,
}

impl FileBlob {
    pub fn open(path: &Path) -> Result<FileBlob> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        Ok(FileBlob {
            file: Mutex::new(file),
            len,
        })
    }
}

impl Blob for FileBlob {
    fn len(&self) -> u64 {
        self.len
    }
    fn read_at(&self, off: u64, buf: &mut [u8]) -> Result<usize> {
        let mut f = self.file.lock().unwrap();
        f.seek(SeekFrom::Start(off))?;
        let mut got = 0;
        while got < buf.len() {
            match f.read(&mut buf[got..])? {
                0 => break,
                n => got += n,
            }
        }
        Ok(got)
    }
}

// ------------------------------------------------------------------- slice

/// `len` bytes of another blob, from `off`.
pub struct Slice {
    pub inner: BlobRef,
    pub off: u64,
    pub len: u64,
}

impl Blob for Slice {
    fn len(&self) -> u64 {
        self.len
    }
    fn read_at(&self, off: u64, buf: &mut [u8]) -> Result<usize> {
        if off >= self.len {
            return Ok(0);
        }
        let n = buf.len().min((self.len - off) as usize);
        self.inner.read_at(self.off + off, &mut buf[..n])
    }
}

/// Several blobs, one after another (a file in several extents).
pub struct Concat(pub Vec<BlobRef>);

impl Blob for Concat {
    fn len(&self) -> u64 {
        self.0.iter().map(|b| b.len()).sum()
    }
    fn read_at(&self, mut off: u64, buf: &mut [u8]) -> Result<usize> {
        let mut done = 0;
        for b in &self.0 {
            if done == buf.len() {
                break;
            }
            let len = b.len();
            if off >= len {
                off -= len;
                continue;
            }
            let n = b.read_at(off, &mut buf[done..])?;
            done += n;
            off = 0;
            if n == 0 {
                break;
            }
        }
        Ok(done)
    }
}

// ------------------------------------------------------------------ blocks

/// An image stored in blocks of the same size (compressed, or a sector's
/// user data out of a raw sector).
pub trait Blocks: Send + Sync {
    fn block_size(&self) -> usize;
    /// The size of what the blocks hold.
    fn len(&self) -> u64;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Block `i`, `block_size()` bytes (the last one may be shorter).
    fn block(&self, i: u64) -> Result<Vec<u8>>;
}

/// Reads [`Blocks`] as bytes, keeping the last few blocks read.
pub struct Blocked<B: Blocks> {
    pub blocks: B,
    cache: Mutex<Vec<(u64, Arc<Vec<u8>>)>>,
}

const BLOCK_CACHE: usize = 4;

impl<B: Blocks> Blocked<B> {
    pub fn new(blocks: B) -> Self {
        Blocked {
            blocks,
            cache: Mutex::new(Vec::new()),
        }
    }

    fn get(&self, i: u64) -> Result<Arc<Vec<u8>>> {
        if let Some((_, b)) = self.cache.lock().unwrap().iter().find(|(k, _)| *k == i) {
            return Ok(b.clone());
        }
        let b = Arc::new(self.blocks.block(i)?);
        let mut c = self.cache.lock().unwrap();
        c.push((i, b.clone()));
        if c.len() > BLOCK_CACHE {
            c.remove(0);
        }
        Ok(b)
    }
}

impl<B: Blocks> Blob for Blocked<B> {
    fn len(&self) -> u64 {
        self.blocks.len()
    }
    fn read_at(&self, off: u64, buf: &mut [u8]) -> Result<usize> {
        let len = self.len();
        if off >= len {
            return Ok(0);
        }
        let want = buf.len().min((len - off) as usize);
        let bs = self.blocks.block_size() as u64;
        let mut done = 0;
        while done < want {
            let at = off + done as u64;
            let block = self.get(at / bs)?;
            let within = (at % bs) as usize;
            if within >= block.len() {
                break;
            }
            let n = (block.len() - within).min(want - done);
            buf[done..done + n].copy_from_slice(&block[within..within + n]);
            done += n;
        }
        Ok(done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slices_and_concat() {
        let m: BlobRef = Arc::new(Mem(Arc::new((0..100u8).collect())));
        let s = Slice {
            inner: m.clone(),
            off: 10,
            len: 20,
        };
        let mut b = [0u8; 30];
        assert_eq!(s.read_at(15, &mut b).unwrap(), 5);
        assert_eq!(&b[..5], &[25, 26, 27, 28, 29]);
        let c = Concat(vec![
            Arc::new(Slice {
                inner: m.clone(),
                off: 0,
                len: 3,
            }),
            Arc::new(Slice {
                inner: m,
                off: 50,
                len: 3,
            }),
        ]);
        assert_eq!(read_all(&c).unwrap(), [0, 1, 2, 50, 51, 52]);
        let mut b = [0u8; 2];
        c.read_at(2, &mut b).unwrap();
        assert_eq!(b, [2, 50]);
        assert_eq!(read_exact(&c, 4, 2).unwrap(), [51, 52]);
        assert!(read_exact(&c, 4, 3).is_err());
        assert!(read_exact(&c, u64::MAX, 1).is_err());
        assert!(read_exact(&c, 0, isize::MAX as usize).is_err());
    }

    struct Counting;
    impl Blocks for Counting {
        fn block_size(&self) -> usize {
            4
        }
        fn len(&self) -> u64 {
            10
        }
        fn block(&self, i: u64) -> Result<Vec<u8>> {
            Ok((0..4)
                .map(|k| (i * 4 + k) as u8)
                .take(10 - i as usize * 4)
                .collect())
        }
    }

    #[test]
    fn blocks() {
        let b = Blocked::new(Counting);
        assert_eq!(read_all(&b).unwrap(), (0..10).collect::<Vec<u8>>());
        let mut x = [0u8; 3];
        assert_eq!(b.read_at(3, &mut x).unwrap(), 3);
        assert_eq!(x, [3, 4, 5]);
    }
}
