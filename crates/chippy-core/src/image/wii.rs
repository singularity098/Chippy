//! Nintendo Wii discs. The game's files are in its game partition, whose
//! data is encrypted (AES-128-CBC) in 32 KiB clusters: 1 KiB of hashes,
//! then 31 KiB of data. The partition's title key is in its ticket,
//! encrypted with the console's common key. Decrypted, the data is laid
//! out like a GameCube disc, with offsets divided by 4.
//!
//! Dolphin's RVZ and WIA images keep the partitions decrypted already,
//! and hand them over as they are (see [`super::rvz`]).

use aes::cipher::{generic_array::GenericArray, BlockDecrypt, KeyInit};
use aes::Aes128;
use anyhow::{bail, Result};
use std::sync::Arc;

use super::blob::{read_exact, u32be, Blob, BlobRef, Blocked, Blocks};
use super::{gamecube, FsFile};

pub const MAGIC: u32 = 0x5D1C_9EA3;
/// A cluster on the disc, and the data in it after its hashes.
pub const CLUSTER: u64 = 0x8000;
pub const CLUSTER_DATA: usize = 0x7C00;
const HASHES: usize = 0x400;

/// The common keys: retail, and Korean.
const COMMON_KEYS: [[u8; 16]; 2] = [
    [
        0xeb, 0xe4, 0x2a, 0x22, 0x5e, 0x85, 0x93, 0xe4, 0x48, 0xd9, 0xc5, 0x45, 0x73, 0x81, 0xaa,
        0xf7,
    ],
    [
        0x63, 0xb8, 0x2b, 0xb4, 0xf4, 0x61, 0x4e, 0x2e, 0x13, 0xf2, 0xfe, 0xfb, 0xba, 0x4c, 0x9b,
        0x7e,
    ],
];

/// Whether the disc is a Wii disc.
pub fn detect(vol: &dyn Blob) -> bool {
    read_exact(vol, 0, 0x20).is_ok_and(|h| u32be(&h, 0x18) == MAGIC)
}

/// The disc's files, from its game partition. `decrypted`: partitions'
/// data already decrypted, by where it starts on the disc.
pub fn read(vol: &BlobRef, decrypted: &[(u64, BlobRef)]) -> Result<Vec<FsFile>> {
    let part = game_partition(&**vol)?;
    let h = read_exact(&**vol, part, 0x2C0)?;
    let start = part + ((u32be(&h, 0x2B8) as u64) << 2);
    let data = match decrypted.iter().find(|(at, _)| *at == start) {
        Some((_, d)) => d.clone(),
        None => decrypt(vol, start, (u32be(&h, 0x2BC) as u64) << 2, &h)?,
    };
    gamecube::read(&data, 2)
}

/// Where the game partition (type 0) starts, from the partition tables.
fn game_partition(vol: &dyn Blob) -> Result<u64> {
    let t = read_exact(vol, 0x40000, 0x20)?;
    for g in 0..4 {
        let (count, at) = (u32be(&t, g * 8), (u32be(&t, g * 8 + 4) as u64) << 2);
        if count > 64 {
            continue;
        }
        let Ok(e) = read_exact(vol, at, count as usize * 8) else {
            continue;
        };
        for p in e.chunks_exact(8) {
            if u32be(p, 4) == 0 {
                return Ok((u32be(p, 0) as u64) << 2);
            }
        }
    }
    bail!("this Wii disc has no game partition")
}

/// The title key in a partition's ticket (`h`, its header), decrypted.
fn title_key(h: &[u8]) -> [u8; 16] {
    let common = COMMON_KEYS
        .get(h[0x1F1] as usize)
        .unwrap_or(&COMMON_KEYS[0]);
    let mut iv = [0u8; 16];
    iv[..8].copy_from_slice(&h[0x1DC..0x1E4]);
    let mut key: [u8; 16] = h[0x1BF..0x1CF].try_into().unwrap();
    cbc_decrypt(&Aes128::new(common.into()), iv, &mut key);
    key
}

fn cbc_decrypt(aes: &Aes128, iv: [u8; 16], data: &mut [u8]) {
    let mut prev = iv;
    for b in data.chunks_exact_mut(16) {
        let ct: [u8; 16] = (*b).try_into().unwrap();
        let mut blk = GenericArray::from(ct);
        aes.decrypt_block(&mut blk);
        for (o, (p, v)) in b.iter_mut().zip(prev.iter().zip(blk.iter())) {
            *o = p ^ v;
        }
        prev = ct;
    }
}

/// A partition's data, decrypted a cluster at a time.
struct Encrypted {
    vol: BlobRef,
    aes: Aes128,
    start: u64,
    clusters: u64,
}

/// The data of the partition whose (`size` bytes of) data start at
/// `start`; `h` is its header.
fn decrypt(vol: &BlobRef, start: u64, size: u64, h: &[u8]) -> Result<BlobRef> {
    // A scrubbed or cut-short image may end before the partition does.
    let size = size.min(vol.len().saturating_sub(start));
    Ok(Arc::new(Blocked::new(Encrypted {
        vol: vol.clone(),
        aes: Aes128::new(&title_key(h).into()),
        start,
        clusters: size / CLUSTER,
    })))
}

impl Blocks for Encrypted {
    fn block_size(&self) -> usize {
        CLUSTER_DATA
    }
    fn len(&self) -> u64 {
        self.clusters * CLUSTER_DATA as u64
    }
    fn block(&self, i: u64) -> Result<Vec<u8>> {
        let mut c = read_exact(&*self.vol, self.start + i * CLUSTER, CLUSTER as usize)?;
        let iv: [u8; 16] = c[0x3D0..0x3E0].try_into().unwrap();
        cbc_decrypt(&self.aes, iv, &mut c[HASHES..]);
        c.drain(..HASHES);
        Ok(c)
    }
}

#[cfg(test)]
pub(crate) mod build {
    use super::*;
    use aes::cipher::BlockEncrypt;

    pub const TITLE_KEY: [u8; 16] = *b"0123456789abcdef";
    /// Where the game partition, and its data, start.
    pub const PART: usize = 0x50000;
    pub const DATA_OFF: usize = 0x20000;

    fn cbc_encrypt(key: &[u8; 16], iv: [u8; 16], data: &mut [u8]) {
        let aes = Aes128::new(key.into());
        let mut prev = iv;
        for b in data.chunks_exact_mut(16) {
            for (x, p) in b.iter_mut().zip(prev) {
                *x ^= p;
            }
            let mut blk = GenericArray::clone_from_slice(b);
            aes.encrypt_block(&mut blk);
            b.copy_from_slice(&blk);
            prev = b.try_into().unwrap();
        }
    }

    /// A Wii disc, its game partition holding `data` (decrypted) and
    /// encrypted with `TITLE_KEY` unless `plain` (as RVZ keeps it: the
    /// partition's data is then left as zeros).
    pub fn disc(data: &[u8], plain: bool) -> Vec<u8> {
        let clusters = data.len().div_ceil(CLUSTER_DATA);
        let mut d = vec![0u8; PART + DATA_OFF];
        d[0x18..0x1C].copy_from_slice(&MAGIC.to_be_bytes());
        d[0x20..0x24].copy_from_slice(b"WIIG");
        // One partition table, with one partition.
        d[0x40000..0x40004].copy_from_slice(&1u32.to_be_bytes());
        d[0x40004..0x40008].copy_from_slice(&(0x40020u32 >> 2).to_be_bytes());
        d[0x40020..0x40024].copy_from_slice(&((PART as u32) >> 2).to_be_bytes());
        // The ticket: the title key, encrypted with the common key.
        let p = &mut d[PART..];
        let title_id = *b"\x00\x01\x00\x00WIIG";
        p[0x1DC..0x1E4].copy_from_slice(&title_id);
        let mut key = TITLE_KEY;
        let mut iv = [0u8; 16];
        iv[..8].copy_from_slice(&title_id);
        cbc_encrypt(&COMMON_KEYS[0], iv, &mut key);
        p[0x1BF..0x1CF].copy_from_slice(&key);
        p[0x2B8..0x2BC].copy_from_slice(&((DATA_OFF as u32) >> 2).to_be_bytes());
        let size = (clusters as u64 * CLUSTER) as u32;
        p[0x2BC..0x2C0].copy_from_slice(&(size >> 2).to_be_bytes());
        for i in 0..clusters {
            let mut c = vec![0u8; CLUSTER as usize];
            if !plain {
                // Hashes (stand-ins), the IV among them.
                for (k, b) in c[..HASHES].iter_mut().enumerate() {
                    *b = (k * 13 + i * 7) as u8;
                }
                let iv: [u8; 16] = c[0x3D0..0x3E0].try_into().unwrap();
                let src = &data[i * CLUSTER_DATA..data.len().min((i + 1) * CLUSTER_DATA)];
                c[HASHES..HASHES + src.len()].copy_from_slice(src);
                cbc_encrypt(&TITLE_KEY, iv, &mut c[HASHES..]);
            }
            d.extend(c);
        }
        d
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::blob::{read_all, Mem};

    #[test]
    fn decrypts_the_game_partition() {
        let data = gamecube::build::disc(
            &[
                ("sound/bgm.brstm", &[3u8; 70_000]),
                ("sound/se.brsar", b"RSAR"),
            ],
            true,
        );
        let vol: BlobRef = Arc::new(Mem(Arc::new(build::disc(&data, false))));
        assert!(detect(&*vol) && !gamecube::detect(&*vol));
        assert_eq!(gamecube::title(&*vol).as_deref(), Some("WIIG"));
        let files = read(&vol, &[]).unwrap();
        let names: Vec<_> = files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(names, ["sound", "sound/bgm.brstm", "sound/se.brsar"]);
        let bgm = read_all(&**files[1].blob.as_ref().unwrap()).unwrap();
        assert!(bgm == [3u8; 70_000]);
        assert_eq!(
            read_all(&**files[2].blob.as_ref().unwrap()).unwrap(),
            b"RSAR"
        );
    }
}
