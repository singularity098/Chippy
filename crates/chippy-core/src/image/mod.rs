//! Game discs and cartridges opened like folders, so the music files in
//! them play (most disc games stream their music from files vgmstream
//! knows: ADX, XA, VAG, DSP, BRSTM, XWB...).
//!
//! Two kinds of image are opened:
//! * disc images that are only files (ISO, PSP CSO, GameCube and Wii
//!   ISO/GCM, GCZ, CISO and Dolphin's RVZ/WIA, Xbox XISO), opened as
//!   folders;
//! * images that also hold tracks (CD images, whose audio tracks they list,
//!   and DS cartridges, whose songs they list), where the files are in a
//!   folder named [`FILES`] beside the tracks.
//!
//! Files are read from the image as they are needed, not unpacked.

pub mod blob;
pub mod cd;
mod cso;
mod gamecube;
pub mod iso9660;
pub mod nitro;
mod rvz;
pub(crate) mod wii;
mod xbox;

use anyhow::{anyhow, bail, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use crate::archive::ArchiveEntry;
use crate::formats;
use crate::vfs::Location;
use blob::{BlobRef, FileBlob};

/// The folder an image's files are listed in, beside its tracks.
pub const FILES: &str = "Files";

/// Images opened as folders.
pub const FOLDER_IMAGES: &[&str] = &["iso", "gcm", "gcz", "ciso", "rvz", "wia", "cso", "xiso"];
/// Images that list tracks, and their files in a [`FILES`] folder.
pub const HOSTS: &[&str] = &["cue", "chd", "gdi", "ccd", "nds"];

/// A file or folder in an image.
pub struct FsFile {
    pub path: String,
    /// The file's bytes; None for a folder.
    pub blob: Option<BlobRef>,
}

impl FsFile {
    pub fn dir(path: &str) -> FsFile {
        FsFile {
            path: path.to_string(),
            blob: None,
        }
    }
    pub fn file(path: &str, blob: BlobRef) -> FsFile {
        FsFile {
            path: path.to_string(),
            blob: Some(blob),
        }
    }
}

/// An opened image: its listing and its files.
pub struct Image {
    /// The game's title, when the image says.
    pub title: Option<String>,
    entries: Arc<Vec<ArchiveEntry>>,
    files: HashMap<String, BlobRef>,
}

fn ext(path: &Path) -> String {
    path.file_name()
        .map(|n| formats::extension(&n.to_string_lossy()))
        .unwrap_or_default()
}

/// Whether the file is an image this module opens (as a folder, or with
/// a [`FILES`] folder).
pub fn handles(path: &Path) -> bool {
    let e = ext(path);
    FOLDER_IMAGES.contains(&e.as_str()) || HOSTS.contains(&e.as_str())
}

/// Whether the image lists its files in a [`FILES`] folder beside tracks.
pub fn is_host(path: &Path) -> bool {
    HOSTS.contains(&ext(path).as_str())
}

/// Whether the image (which [`is_host`]) has files to list.
pub fn has_files(path: &Path) -> bool {
    open(path).is_ok_and(|i| !i.files.is_empty())
}

type Stamp = (PathBuf, Option<SystemTime>, u64);

fn stamp(path: &Path) -> Stamp {
    let md = std::fs::metadata(path).ok();
    (
        path.to_path_buf(),
        md.as_ref().and_then(|m| m.modified().ok()),
        md.map(|m| m.len()).unwrap_or(0),
    )
}

/// Images opened lately (each keeps its file open).
const CACHE: usize = 6;
type Cache = Mutex<Vec<(Stamp, Result<Arc<Image>, String>)>>;

fn cache() -> &'static Cache {
    static C: OnceLock<Cache> = OnceLock::new();
    C.get_or_init(Default::default)
}

/// Opens an image (or takes it from those opened lately).
pub fn open(path: &Path) -> Result<Arc<Image>> {
    let key = stamp(path);
    if let Some((_, r)) = cache().lock().unwrap().iter().find(|(k, _)| *k == key) {
        return r.clone().map_err(|e| anyhow!(e));
    }
    let r = load(path).map(Arc::new).map_err(|e| format!("{e:#}"));
    let mut c = cache().lock().unwrap();
    c.push((key, r.clone()));
    if c.len() > CACHE {
        let _ = c.remove(0);
    }
    r.map_err(|e| anyhow!(e))
}

pub fn list(path: &Path) -> Result<Arc<Vec<ArchiveEntry>>> {
    Ok(open(path)?.entries.clone())
}

/// One file of the image, to read as it is needed.
pub fn blob(path: &Path, entry: &str) -> Result<BlobRef> {
    open(path)?
        .files
        .get(entry)
        .cloned()
        .ok_or_else(|| anyhow!("{entry} not found in {}", path.display()))
}

/// One file of the image, read whole.
pub fn read(path: &Path, entry: &str) -> Result<Vec<u8>> {
    blob::read_all(&*blob(path, entry)?)
}

fn load(path: &Path) -> Result<Image> {
    let host = is_host(path);
    let (title, files) = if host {
        load_host(path)?
    } else {
        let file: BlobRef = Arc::new(FileBlob::open(path)?);
        let (vol, parts) = unpack(file)?;
        load_volume(vol, &parts)?
    };
    let prefix = if host {
        format!("{FILES}/")
    } else {
        String::new()
    };
    let mut entries = Vec::with_capacity(files.len() + 1);
    let mut map = HashMap::new();
    if host && !files.is_empty() {
        entries.push(ArchiveEntry {
            path: FILES.to_string(),
            is_dir: true,
            size: 0,
        });
    }
    for f in files {
        let path = format!("{prefix}{}", f.path);
        entries.push(ArchiveEntry {
            path: path.clone(),
            is_dir: f.blob.is_none(),
            size: f.blob.as_ref().map(|b| b.len()).unwrap_or(0),
        });
        if let Some(b) = f.blob {
            map.insert(path, b);
        }
    }
    Ok(Image {
        title,
        entries: Arc::new(entries),
        files: map,
    })
}

/// A compressed image's contents; other images as they are. (And Wii
/// partitions' data that the image keeps decrypted, by where it starts.)
fn unpack(file: BlobRef) -> Result<rvz::Opened> {
    let vol = if cso::detect(&*file) {
        cso::open(file)?
    } else if gamecube::is_gcz(&*file) {
        gamecube::open_gcz(file)?
    } else if gamecube::is_ciso(&*file) {
        gamecube::open_ciso(file)?
    } else if rvz::detect(&*file) {
        return rvz::open(file);
    } else {
        file
    };
    Ok((vol, Vec::new()))
}

type Listing = (Option<String>, Vec<FsFile>);

/// The file system of a disc image that is only that (2048-byte sectors,
/// or a raw CD image). `decrypted`: see [`wii::read`].
fn load_volume(vol: BlobRef, decrypted: &[(u64, BlobRef)]) -> Result<Listing> {
    if gamecube::detect(&*vol) {
        return Ok((gamecube::title(&*vol), gamecube::read(&vol, 0)?));
    }
    if wii::detect(&*vol) {
        return Ok((gamecube::title(&*vol), wii::read(&vol, decrypted)?));
    }
    if iso9660::detect(&*vol) {
        return Ok((None, iso9660::read(&vol, 0, None)?));
    }
    if let Some(part) = xbox::detect(&*vol) {
        return Ok((None, xbox::read(&vol, part)?));
    }
    // A raw CD image: 2352-byte sectors.
    let sync = [
        0u8, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0,
    ];
    if blob::read_exact(&*vol, 0, 12).is_ok_and(|s| s == sync) {
        let track = Arc::new(cd::Track {
            sectors: vol.len() / cd::RAW as u64,
            src: vol,
            first: 0,
            stride: cd::RAW as u64,
            layout: cd::Layout::Raw,
            lba: 0,
        });
        let user = cd::user_data(track.clone());
        if iso9660::detect(&*user) {
            return Ok((None, iso9660::read(&user, 0, Some(&track))?));
        }
    }
    bail!("not a disc image this can read")
}

/// The files of a CD image's data track, a DVD CHD, or a DS cartridge.
fn load_host(path: &Path) -> Result<Listing> {
    let loc = Location::Fs(path.to_path_buf());
    if ext(path) == "nds" {
        let rom: BlobRef = Arc::new(FileBlob::open(path)?);
        return Ok((nitro::title(&*rom), nitro::read(&rom)?));
    }
    if ext(path) == "chd" {
        let (chd, is_cd) = cd::open_chd(&loc)?;
        if !is_cd {
            // A DVD (PlayStation 2, Xbox).
            return load_volume(chd, &[]);
        }
    }
    for track in cd::data_tracks(&loc)? {
        let user = cd::user_data(track.clone());
        if iso9660::detect(&*user) {
            if let Ok(files) = iso9660::read(&user, track.lba, Some(&track)) {
                return Ok((None, files));
            }
        }
    }
    // Audio CDs, and discs whose data isn't ISO 9660 (3DO, PC Engine).
    Ok((None, Vec::new()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_iso_and_raw_images() {
        let dir = tempfile::tempdir().unwrap();
        let iso =
            iso9660::build::image(&[("BGM/TITLE.ADX", b"adx!", 0), ("SLUS_000.01", b"exe", 0)]);
        let p = dir.path().join("game.iso");
        std::fs::write(&p, &iso).unwrap();
        let l = list(&p).unwrap();
        let mut names: Vec<_> = l.iter().map(|e| (e.path.as_str(), e.size)).collect();
        names.sort();
        assert_eq!(
            names,
            [("BGM", 0), ("BGM/TITLE.ADX", 4), ("SLUS_000.01", 3)]
        );
        assert_eq!(read(&p, "BGM/TITLE.ADX").unwrap(), b"adx!");

        // The same as a raw (2352-byte, Mode 1) image, with a sheet.
        let mut raw = Vec::new();
        for s in iso.chunks(2048) {
            raw.extend([
                0u8, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0,
            ]);
            raw.extend([0, 2, 0, 1]);
            raw.extend(s);
            raw.extend([0u8; 288]);
        }
        std::fs::write(dir.path().join("game.bin"), &raw).unwrap();
        let cue = dir.path().join("game.cue");
        std::fs::write(
            &cue,
            "FILE \"game.bin\" BINARY\n TRACK 01 MODE1/2352\n  INDEX 01 00:00:00\n",
        )
        .unwrap();
        assert!(is_host(&cue) && has_files(&cue));
        let l = list(&cue).unwrap();
        assert!(l.iter().any(|e| e.path == "Files" && e.is_dir));
        assert_eq!(read(&cue, "Files/BGM/TITLE.ADX").unwrap(), b"adx!");
        // And alone, without one.
        let p = dir.path().join("raw.iso");
        std::fs::write(&p, &raw).unwrap();
        assert_eq!(read(&p, "SLUS_000.01").unwrap(), b"exe");
    }

    #[test]
    fn xa_files_are_read_as_raw_sectors() {
        let dir = tempfile::tempdir().unwrap();
        // A Mode 2 image: the XA file's sector has a Form 2 subheader.
        let iso = iso9660::build::image(&[("MUSIC.XA", &[0u8; 2048], 0x3800 | 0x0D55)]);
        let mut raw = Vec::new();
        for (n, s) in iso.chunks(2048).enumerate() {
            raw.extend([
                0u8, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0,
            ]);
            raw.extend([0, 2, n as u8, 2]);
            raw.extend([1, 0, 0x64, 0, 1, 0, 0x64, 0]);
            raw.extend(s);
            raw.extend([0xEEu8; 280]);
        }
        std::fs::write(dir.path().join("x.bin"), &raw).unwrap();
        let cue = dir.path().join("x.cue");
        std::fs::write(
            &cue,
            "FILE \"x.bin\" BINARY\n TRACK 01 MODE2/2352\n  INDEX 01 00:00:00\n",
        )
        .unwrap();
        let l = list(&cue).unwrap();
        let xa = l.iter().find(|e| e.path == "Files/MUSIC.XA").unwrap();
        assert_eq!(xa.size, 2352);
        let d = read(&cue, "Files/MUSIC.XA").unwrap();
        assert_eq!(&d[..12], &raw[..12]);
        assert_eq!(d[18], 0x64);
        assert_eq!(d[2351], 0xEE);
    }

    #[test]
    fn opens_ds_cartridges() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("game.nds");
        std::fs::write(&p, nitro::build::rom(&[("sound/bgm.strm", b"STRM")])).unwrap();
        assert!(has_files(&p));
        assert_eq!(read(&p, "Files/sound/bgm.strm").unwrap(), b"STRM");
        assert_eq!(open(&p).unwrap().title.as_deref(), Some("GAME"));
    }
}
