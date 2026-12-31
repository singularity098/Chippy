//! Music files where they lie: on disk, or on a network share that is read
//! without being mounted.
//!
//! On a desktop a share is a folder like any other once it is mounted (see
//! [`crate::smb`]). Android has no way to mount one, so there the app hands
//! in what reads them ([`set_shares`]), and paths written as
//! `smb://server/share/folder/file` are used as they are. These functions
//! stand in for those of `std::fs` wherever a path may be such a one.

use crate::smb::is_url;
use std::ffi::OsString;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::SystemTime;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Meta {
    pub dir: bool,
    pub file: bool,
    pub len: u64,
    pub modified: Option<SystemTime>,
    /// On a share: a folder leading somewhere else, perhaps back up. (On
    /// disk links are followed, and don't show.)
    pub link: bool,
}

/// What reads network shares, by `smb://` paths. Its errors are for people;
/// `PermissionDenied` means that signing in may help.
pub trait Shares: Send + Sync {
    fn metadata(&self, path: &Path) -> io::Result<Meta>;
    fn list(&self, folder: &Path) -> io::Result<Vec<(String, Meta)>>;
    fn open(&self, path: &Path) -> io::Result<(Box<dyn Source>, u64)>;
    /// Forgets what it remembers of a folder, which is to be read anew.
    fn refresh(&self, folder: &Path);
}

/// A file that is open on a share.
pub trait Source: Read + Seek + Send + Sync {}
impl<T: Read + Seek + Send + Sync> Source for T {}

static SHARES: OnceLock<Box<dyn Shares>> = OnceLock::new();

/// Has `smb://` paths read by `shares` from now on, not mounted. Only the
/// first call counts.
pub fn set_shares(shares: Box<dyn Shares>) {
    let _ = SHARES.set(shares);
}

/// Whether `smb://` paths are read as they are here.
pub fn reads_shares() -> bool {
    SHARES.get().is_some()
}

fn shares_for(p: &Path) -> Option<&'static dyn Shares> {
    is_url(p).then(|| SHARES.get()).flatten().map(|s| &**s)
}

/// Whether a path is on a share that is read without being mounted: what
/// is done with it can wait for the network.
pub fn on_share(p: &Path) -> bool {
    shares_for(p).is_some()
}

/// Has a folder on a share read anew the next time.
pub fn refresh(folder: &Path) {
    if let Some(s) = shares_for(folder) {
        s.refresh(folder);
    }
}

pub fn metadata(p: &Path) -> io::Result<Meta> {
    if let Some(s) = shares_for(p) {
        return s.metadata(p);
    }
    std::fs::metadata(p).map(|m| Meta {
        dir: m.is_dir(),
        file: m.is_file(),
        len: m.len(),
        modified: m.modified().ok(),
        link: false,
    })
}

pub fn is_file(p: &Path) -> bool {
    metadata(p).is_ok_and(|m| m.file)
}
pub fn is_dir(p: &Path) -> bool {
    metadata(p).is_ok_and(|m| m.dir)
}
pub fn exists(p: &Path) -> bool {
    metadata(p).is_ok()
}

/// The folder a path is in; none for a disk's top, and for a server.
pub fn parent(p: &Path) -> Option<&Path> {
    let up = p.parent()?;
    // ("smb://server" is in nothing: "smb:" is no place.)
    (!is_url(p) || up.components().count() > 1).then_some(up)
}

pub struct DirEntry {
    folder: PathBuf,
    name: OsString,
    /// On a share, which tells them with the names.
    meta: Option<Meta>,
}

impl DirEntry {
    pub fn path(&self) -> PathBuf {
        self.folder.join(&self.name)
    }
    pub fn name(&self) -> String {
        self.name.to_string_lossy().into_owned()
    }
    pub fn metadata(&self) -> io::Result<Meta> {
        self.meta.map_or_else(|| metadata(&self.path()), Ok)
    }
    pub fn is_file(&self) -> bool {
        self.metadata().is_ok_and(|m| m.file)
    }
}

pub fn read_dir(p: &Path) -> io::Result<Vec<DirEntry>> {
    let entry = |name, meta| DirEntry {
        folder: p.to_path_buf(),
        name,
        meta,
    };
    if let Some(s) = shares_for(p) {
        let items = s.list(p)?.into_iter();
        return Ok(items.map(|(n, m)| entry(n.into(), Some(m))).collect());
    }
    let items = std::fs::read_dir(p)?.flatten();
    Ok(items.map(|e| entry(e.file_name(), None)).collect())
}

/// A file open for reading.
pub enum File {
    Disk(std::fs::File),
    Share(Box<dyn Source>, u64),
}

impl File {
    pub fn open(p: &Path) -> io::Result<File> {
        match shares_for(p) {
            Some(s) => s.open(p).map(|(f, len)| File::Share(f, len)),
            None => std::fs::File::open(p).map(File::Disk),
        }
    }

    pub fn size(&self) -> io::Result<u64> {
        match self {
            File::Disk(f) => Ok(f.metadata()?.len()),
            File::Share(_, len) => Ok(*len),
        }
    }
}

impl Read for File {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            File::Disk(f) => f.read(buf),
            File::Share(f, _) => f.read(buf),
        }
    }
}

impl Seek for File {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        match self {
            File::Disk(f) => f.seek(to),
            File::Share(f, _) => f.seek(to),
        }
    }
}

pub fn read(p: &Path) -> io::Result<Vec<u8>> {
    if !on_share(p) {
        return std::fs::read(p);
    }
    let mut f = File::open(p)?;
    let mut out = Vec::with_capacity(f.size()?.min(64 << 20) as usize);
    f.read_to_end(&mut out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_is_the_top() {
        let up = |p: &'static str| parent(Path::new(p)).map(Path::to_path_buf);
        assert_eq!(up("smb://nas/music/NES"), Some("smb://nas/music".into()));
        assert_eq!(up("smb://nas/music"), Some("smb://nas".into()));
        assert_eq!(up("smb://nas"), None);
        assert_eq!(up("/music"), Some("/".into()));
        assert_eq!(up("/"), None);
    }
}
