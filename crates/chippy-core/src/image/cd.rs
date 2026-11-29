//! A CD's data track, sector by sector. A sector holds 2048 bytes of a
//! file system's data, stored one of several ways: cooked (just those
//! bytes), raw (2352 bytes with a sync pattern, address and error
//! correction), or Mode 2 without the sync and address (2336 bytes).
//!
//! PlayStation and other CD-XA discs also have Mode 2 Form 2 sectors,
//! 2324 bytes of audio or video with an 8-byte subheader saying which
//! stream they belong to. Their XA audio (`.XA`, `.STR`) is only whole as
//! raw sectors, which is how vgmstream reads it, so those files are read
//! out as 2352-byte sectors.

use anyhow::{anyhow, bail, Result};
use std::sync::{Arc, Mutex};

use super::blob::{BlobRef, Blocked, Blocks};
use crate::decode::disc::{self, Chd, CHD_FRAME};
use crate::vfs::Location;

pub const USER: usize = 2048;
pub const RAW: usize = 2352;

/// How a track's sectors are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// 2048 bytes of user data.
    Cooked,
    /// Mode 2 without the 16 bytes of sync and header: subheader, data.
    Mode2,
    /// The whole 2352-byte sector.
    Raw,
}

/// A data track: `sectors` sectors of `src`, the first at byte `first`,
/// one every `stride` bytes.
pub struct Track {
    pub src: BlobRef,
    pub first: u64,
    pub stride: u64,
    pub layout: Layout,
    pub sectors: u64,
    /// The disc address of the track's first sector.
    pub lba: u64,
}

impl Track {
    /// The size of each sector as stored, and its layout.
    pub fn layout_of(stride: u64, mode: &str) -> Option<Layout> {
        match mode {
            "MODE1" | "MODE2_FORM1" => return Some(Layout::Cooked),
            "MODE2" | "MODE2_FORM_MIX" => return Some(Layout::Mode2),
            "MODE1_RAW" | "MODE2_RAW" => return Some(Layout::Raw),
            "" => {}
            _ => return None,
        }
        match stride {
            2048 => Some(Layout::Cooked),
            2336 => Some(Layout::Mode2),
            2352 | 2448 => Some(Layout::Raw),
            _ => None,
        }
    }

    fn stored(&self, n: u64, len: usize) -> Result<Vec<u8>> {
        let mut b = vec![0; len];
        self.src.read_at(self.first + n * self.stride, &mut b)?;
        Ok(b)
    }

    /// Sector `n`'s 2048 bytes of user data.
    pub fn user(&self, n: u64) -> Result<Vec<u8>> {
        Ok(match self.layout {
            Layout::Cooked => self.stored(n, USER)?,
            Layout::Mode2 => self.stored(n, 2336)?[8..8 + USER].to_vec(),
            Layout::Raw => {
                let raw = self.stored(n, RAW)?;
                let at = if raw[15] == 2 { 24 } else { 16 };
                raw[at..at + USER].to_vec()
            }
        })
    }

    /// Whether whole sectors can be read (XA audio needs them).
    pub fn has_raw(&self) -> bool {
        self.layout != Layout::Cooked
    }

    /// Sector `n` as 2352 bytes, its sync and header made up where the
    /// image left them out.
    pub fn raw(&self, n: u64) -> Result<Vec<u8>> {
        match self.layout {
            Layout::Raw => self.stored(n, RAW),
            Layout::Mode2 => {
                let mut s = Vec::with_capacity(RAW);
                s.push(0);
                s.extend([0xff; 10]);
                s.push(0);
                // The address, minutes:seconds:frames in BCD, from 2 s in.
                let a = self.lba + n + 150;
                let bcd = |v: u64| (((v / 10) << 4) | (v % 10)) as u8;
                s.extend([bcd(a / 4500), bcd(a / 75 % 60), bcd(a % 75), 2]);
                s.extend(self.stored(n, 2336)?);
                Ok(s)
            }
            Layout::Cooked => bail!("the image keeps only the sectors' data"),
        }
    }
}

/// The track's user data as one run of bytes, starting `skip` sectors in.
struct UserData {
    track: Arc<Track>,
}

impl Blocks for UserData {
    fn block_size(&self) -> usize {
        USER
    }
    fn len(&self) -> u64 {
        self.track.sectors * USER as u64
    }
    fn block(&self, i: u64) -> Result<Vec<u8>> {
        self.track.user(i)
    }
}

pub fn user_data(track: Arc<Track>) -> BlobRef {
    if track.layout == Layout::Cooked && track.stride == USER as u64 {
        return Arc::new(super::blob::Slice {
            inner: track.src.clone(),
            off: track.first,
            len: track.sectors * USER as u64,
        });
    }
    Arc::new(Blocked::new(UserData { track }))
}

/// `count` raw sectors of the track from sector `start`.
struct RawSectors {
    track: Arc<Track>,
    start: u64,
    count: u64,
}

impl Blocks for RawSectors {
    fn block_size(&self) -> usize {
        RAW
    }
    fn len(&self) -> u64 {
        self.count * RAW as u64
    }
    fn block(&self, i: u64) -> Result<Vec<u8>> {
        self.track.raw(self.start + i)
    }
}

pub fn raw_sectors(track: Arc<Track>, start: u64, count: u64) -> BlobRef {
    Arc::new(Blocked::new(RawSectors {
        track,
        start,
        count,
    }))
}

// -------------------------------------------------------------------- CHD

/// A CHD's units (CD frames of 2448 bytes, or DVD sectors of 2048) as one
/// run of bytes, read a hunk at a time.
pub struct ChdBlob {
    chd: Mutex<(Chd, Vec<u8>, Vec<u8>)>,
    hunk_bytes: usize,
    len: u64,
}

impl ChdBlob {
    pub fn open(loc: &Location) -> Result<ChdBlob> {
        let chd = disc::open_any_chd(loc)?;
        let hunk = chd.get_hunksized_buffer();
        let hunk_bytes = hunk.len();
        let len = chd.header().logical_bytes();
        Ok(ChdBlob {
            chd: Mutex::new((chd, hunk, Vec::new())),
            hunk_bytes,
            len,
        })
    }

    pub fn unit_bytes(&self) -> u64 {
        self.chd.lock().unwrap().0.header().unit_bytes() as u64
    }

    /// Whether it is a CD (its units are CD frames with subcode).
    pub fn is_cd(&self) -> bool {
        self.unit_bytes() == CHD_FRAME
    }
}

struct Hunks(ChdBlob);

impl Blocks for Hunks {
    fn block_size(&self) -> usize {
        self.0.hunk_bytes
    }
    fn len(&self) -> u64 {
        self.0.len
    }
    fn block(&self, i: u64) -> Result<Vec<u8>> {
        let mut g = self.0.chd.lock().unwrap();
        let (chd, hunk, comp) = &mut *g;
        chd.hunk(i as u32)
            .and_then(|mut h| h.read_hunk_in(comp, hunk))
            .map_err(|e| anyhow!("CHD hunk {i}: {e}"))?;
        Ok(hunk.clone())
    }
}

/// The CHD's bytes, and whether it is a CD.
pub fn open_chd(loc: &Location) -> Result<(BlobRef, bool)> {
    let c = ChdBlob::open(loc)?;
    let cd = c.is_cd();
    Ok((Arc::new(Blocked::new(Hunks(c))), cd))
}

/// The data tracks of a CD image, biggest first (a Dreamcast's main file
/// system is in its high-density area, its third track).
pub fn data_tracks(loc: &Location) -> Result<Vec<Arc<Track>>> {
    let d = disc::read_disc(loc)?;
    let mut chd: Option<BlobRef> = None;
    let mut out = Vec::new();
    for t in d.tracks.iter().filter(|t| !t.audio) {
        let Some(sectors) = t.sectors else { continue };
        let (src, first, stride) = match &t.source {
            disc::Source::Raw {
                file,
                offset,
                stride,
                ..
            } => {
                let src: BlobRef = match file {
                    Location::Fs(p) => Arc::new(super::blob::FileBlob::open(p)?),
                    Location::Archive { .. } => Arc::new(super::blob::Mem(file.read()?)),
                };
                (src, *offset, *stride)
            }
            disc::Source::Chd { frame } => {
                if chd.is_none() {
                    chd = Some(open_chd(loc)?.0);
                }
                (chd.clone().unwrap(), frame * CHD_FRAME, CHD_FRAME)
            }
            disc::Source::Encoded { .. } => continue,
        };
        let Some(layout) = Track::layout_of(stride, &t.mode) else {
            continue;
        };
        out.push(Arc::new(Track {
            src,
            first,
            stride,
            layout,
            sectors,
            lba: t.lba.unwrap_or(0),
        }));
    }
    out.sort_by_key(|t| std::cmp::Reverse(t.sectors));
    Ok(out)
}
