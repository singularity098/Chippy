//! Reading archives as if they were folders: listing their contents and
//! pulling one file out into memory. Listings and the last few files read
//! are cached, since the file browser lists the same archive repeatedly and
//! a track is read once to probe it and again to play it.

use anyhow::{anyhow, bail, Context, Result};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use crate::files::{self, File};
use crate::formats::{kind_of_path, ArchiveKind, FileKind, MAX_READ};
use crate::vfs::{Location, Node};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveEntry {
    /// Path inside the archive, '/'-separated, no leading or trailing slash.
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
}

type Stamp = (PathBuf, Option<SystemTime>, u64);

fn stamp(path: &Path) -> Stamp {
    let md = files::metadata(path).ok();
    (
        path.to_path_buf(),
        md.as_ref().and_then(|m| m.modified),
        md.map(|m| m.len).unwrap_or(0),
    )
}

fn listings() -> &'static Mutex<HashMap<Stamp, Arc<Vec<ArchiveEntry>>>> {
    static L: OnceLock<Mutex<HashMap<Stamp, Arc<Vec<ArchiveEntry>>>>> = OnceLock::new();
    L.get_or_init(Default::default)
}

const FILE_CACHE: usize = 6;
/// The most the files kept may take together: a big one (an album in one
/// file, a video) is kept alone.
const FILE_CACHE_BYTES: usize = 256 << 20;
/// Recently read files: (archive stamp, entry) and the bytes.
type FileCache = Mutex<VecDeque<((Stamp, String), Arc<Vec<u8>>)>>;
fn files() -> &'static FileCache {
    static F: OnceLock<FileCache> = OnceLock::new();
    F.get_or_init(Default::default)
}

/// A file held in memory alone, as an archive of that one file: the sound of
/// a web page, whose address the "archive's" path is.
struct Held {
    archive: PathBuf,
    name: String,
    data: Arc<Vec<u8>>,
}

static HELD: Mutex<Vec<Held>> = Mutex::new(Vec::new());

/// Holds `data` as the file `name` in an archive at `url`, until
/// [`release`] lets go of it. Nothing of it is written to disk.
pub fn hold(url: &str, name: &str, data: Vec<u8>) -> Location {
    let archive = PathBuf::from(url);
    let mut held = HELD.lock().unwrap();
    held.retain(|h| h.archive != archive);
    held.push(Held {
        archive: archive.clone(),
        name: name.to_string(),
        data: Arc::new(data),
    });
    Location::Archive {
        archive,
        entry: name.to_string(),
    }
}

/// Lets go of what is held at the addresses `keep` doesn't want. (What is
/// playing one keeps it until it is done.)
pub fn release(keep: impl Fn(&Path) -> bool) {
    HELD.lock().unwrap().retain(|h| keep(&h.archive));
}

/// Whether a path is a web address, or in one: of a file held in memory, or
/// one that was.
pub fn is_web(path: &Path) -> bool {
    path.to_str()
        .is_some_and(|p| p.starts_with("https://") || p.starts_with("http://"))
}

/// The held file `path` leads to, or into: its archive, name and bytes.
fn held(path: &Path) -> Option<(PathBuf, String, Arc<Vec<u8>>)> {
    if !is_web(path) {
        return None;
    }
    let held = HELD.lock().unwrap();
    // (One address can go on from another: the longest is meant.)
    let h = held
        .iter()
        .filter(|h| path.starts_with(&h.archive))
        .max_by_key(|h| h.archive.as_os_str().len())?;
    Some((h.archive.clone(), h.name.clone(), h.data.clone()))
}

/// The node a path to a held file, or to its archive, names.
pub(crate) fn held_node(path: &Path) -> Option<Node> {
    let (archive, entry, _) = held(path)?;
    if path == archive {
        let dir = String::new();
        return Some(Node::ArchiveDir { archive, dir });
    }
    (path == archive.join(&entry)).then_some(Node::Tracks(Location::Archive { archive, entry }))
}

pub fn archive_kind(path: &Path) -> Option<ArchiveKind> {
    match kind_of_path(path) {
        FileKind::Archive(k) => Some(k),
        _ => None,
    }
}

/// Normalises a path stored in an archive.
pub fn clean(p: &str) -> String {
    p.replace('\\', "/")
        .split('/')
        .filter(|c| !c.is_empty() && *c != ".")
        .collect::<Vec<_>>()
        .join("/")
}

/// Every entry of the archive, with folders that are only implied by the
/// files' paths added.
pub fn list(path: &Path) -> Result<Arc<Vec<ArchiveEntry>>> {
    if is_web(path) {
        let (_, path, data) = held(path).ok_or_else(let_go)?;
        return Ok(Arc::new(vec![ArchiveEntry {
            path,
            is_dir: false,
            size: data.len() as u64,
        }]));
    }
    if crate::image::handles(path) {
        return crate::image::list(path);
    }
    let key = stamp(path);
    if let Some(l) = listings().lock().unwrap().get(&key) {
        return Ok(l.clone());
    }
    let kind = archive_kind(path).ok_or_else(|| anyhow!("not an archive: {}", path.display()))?;
    let mut raw = match kind {
        ArchiveKind::Zip => list_zip(path)?,
        ArchiveKind::SevenZip => list_7z(path)?,
        ArchiveKind::Tar => list_tar(File::open(path)?)?,
        ArchiveKind::TarGz => list_tar(flate2::read::GzDecoder::new(File::open(path)?))?,
        ArchiveKind::Rar => rar::list(path)?,
        ArchiveKind::Image => unreachable!("images are listed above"),
    };
    raw.retain(|e| !e.path.is_empty());
    let mut dirs: BTreeSet<String> = raw
        .iter()
        .filter(|e| e.is_dir)
        .map(|e| e.path.clone())
        .collect();
    for e in &raw {
        let mut p = e.path.as_str();
        while let Some(i) = p.rfind('/') {
            p = &p[..i];
            dirs.insert(p.to_string());
        }
    }
    let mut out: Vec<ArchiveEntry> = raw.into_iter().filter(|e| !e.is_dir).collect();
    out.extend(dirs.into_iter().map(|path| ArchiveEntry {
        path,
        is_dir: true,
        size: 0,
    }));
    let out = Arc::new(out);
    let mut l = listings().lock().unwrap();
    if l.len() > 64 {
        l.clear();
    }
    l.insert(key, out.clone());
    Ok(out)
}

fn let_go() -> anyhow::Error {
    anyhow!("It was only held in memory, and is gone: open its address again")
}

/// The direct children of folder `dir` ("" is the archive's top).
pub fn children(entries: &[ArchiveEntry], dir: &str) -> Vec<ArchiveEntry> {
    entries
        .iter()
        .filter(|e| parent_of(&e.path) == dir)
        .cloned()
        .collect()
}

pub fn parent_of(p: &str) -> &str {
    p.rfind('/').map(|i| &p[..i]).unwrap_or("")
}

pub fn name_of(p: &str) -> &str {
    p.rfind('/').map(|i| &p[i + 1..]).unwrap_or(p)
}

/// Reads one file of the archive into memory.
pub fn read(path: &Path, entry: &str) -> Result<Arc<Vec<u8>>> {
    let entry = clean(entry);
    if is_web(path) {
        let found = held(path).filter(|(_, name, _)| *name == entry);
        return Ok(found.ok_or_else(let_go)?.2);
    }
    let key = (stamp(path), entry.clone());
    {
        let f = files().lock().unwrap();
        if let Some((_, d)) = f.iter().find(|(k, _)| *k == key) {
            return Ok(d.clone());
        }
    }
    let data = if crate::image::handles(path) {
        crate::image::read(path, &entry)?
    } else {
        read_unpacked(path, &entry)?
    };
    let data = Arc::new(data);
    let mut f = files().lock().unwrap();
    f.push_back((key, data.clone()));
    while f.len() > FILE_CACHE
        || (f.len() > 1 && f.iter().map(|(_, d)| d.len()).sum::<usize>() > FILE_CACHE_BYTES)
    {
        f.pop_front();
    }
    Ok(data)
}

/// Room to make at first for a file an archive says is `size` bytes: what
/// it says may be wrong (a damaged archive), and memory asked for that
/// isn't there ends the program.
fn room_for(size: u64) -> usize {
    size.min(16 << 20) as usize
}

/// The rest of `r`, a file an archive says is `size` bytes. Refused past
/// [`MAX_READ`], whatever it says: it isn't music.
fn unpack(r: &mut dyn Read, size: u64) -> std::io::Result<Vec<u8>> {
    let mut buf = Vec::with_capacity(room_for(size));
    r.take(MAX_READ + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > MAX_READ {
        return Err(std::io::Error::other("too big to be music"));
    }
    Ok(buf)
}

/// One file of the archive, to read as it is needed: from a disc image
/// it is read a part at a time; from other archives it is unpacked.
pub fn blob(path: &Path, entry: &str) -> Result<crate::image::blob::BlobRef> {
    if !is_web(path) && crate::image::handles(path) {
        return crate::image::blob(path, &clean(entry));
    }
    Ok(Arc::new(crate::image::blob::Mem(read(path, entry)?)))
}

fn read_unpacked(path: &Path, entry: &str) -> Result<Vec<u8>> {
    let kind = archive_kind(path).ok_or_else(|| anyhow!("not an archive: {}", path.display()))?;
    Ok(match kind {
        ArchiveKind::Zip => read_zip(path, entry)?,
        ArchiveKind::SevenZip => read_7z(path, entry)?,
        ArchiveKind::Tar => read_tar(File::open(path)?, entry)?,
        ArchiveKind::TarGz => read_tar(flate2::read::GzDecoder::new(File::open(path)?), entry)?,
        ArchiveKind::Rar => rar::read(path, entry)?,
        ArchiveKind::Image => unreachable!("images are read above"),
    })
}

/// Looks up an entry ignoring letter case (companion files are often named
/// with different case than referenced).
pub fn find_ci(entries: &[ArchiveEntry], path: &str) -> Option<String> {
    let want = clean(path);
    entries
        .iter()
        .find(|e| !e.is_dir && e.path == want)
        .or_else(|| {
            entries
                .iter()
                .find(|e| !e.is_dir && e.path.eq_ignore_ascii_case(&want))
        })
        .map(|e| e.path.clone())
}

// ------------------------------------------------------------------ zip

fn list_zip(path: &Path) -> Result<Vec<ArchiveEntry>> {
    let mut z = zip::ZipArchive::new(BufReader::new(File::open(path)?)).context("reading zip")?;
    let mut out = Vec::with_capacity(z.len());
    for i in 0..z.len() {
        let f = z.by_index_raw(i)?;
        out.push(ArchiveEntry {
            path: clean(f.name()),
            is_dir: f.is_dir(),
            size: f.size(),
        });
    }
    Ok(out)
}

fn read_zip(path: &Path, entry: &str) -> Result<Vec<u8>> {
    let mut z = zip::ZipArchive::new(BufReader::new(File::open(path)?))?;
    // By its name alone: opening the entries before it would fail on one
    // that can't be read (locked with a password, or packed some way this
    // doesn't know).
    let i = (0..z.len())
        .find(|&i| z.name_for_index(i).is_some_and(|n| clean(n) == entry))
        .ok_or_else(|| anyhow!("{entry} not found in {}", path.display()))?;
    let mut f = z.by_index(i)?;
    let size = f.size();
    Ok(unpack(&mut f, size)?)
}

// ------------------------------------------------------------------- 7z

fn open_7z(path: &Path) -> Result<sevenz_rust::SevenZReader<BufReader<File>>> {
    let file = File::open(path).with_context(|| format!("can't open {}", path.display()))?;
    let len = file.size()?;
    let none = sevenz_rust::Password::empty();
    sevenz_rust::SevenZReader::new(BufReader::new(file), len, none)
        .map_err(|e| anyhow!("reading 7z: {e}"))
}

fn list_7z(path: &Path) -> Result<Vec<ArchiveEntry>> {
    let r = open_7z(path)?;
    Ok(r.archive()
        .files
        .iter()
        .map(|f| ArchiveEntry {
            path: clean(f.name()),
            is_dir: f.is_directory(),
            size: f.size(),
        })
        .collect())
}

fn read_7z(path: &Path, entry: &str) -> Result<Vec<u8>> {
    let mut r = open_7z(path)?;
    let mut found = None;
    let done = r.for_each_entries(|e, rd| {
        // (Stopping ends only the block of files being read: the ones
        // after it are still gone through.)
        if found.is_some() {
            return Ok(false);
        }
        if clean(e.name()) == entry {
            found = Some(unpack(rd, e.size())?);
            return Ok(false);
        }
        // Solid archives need the data before ours read through.
        std::io::copy(rd, &mut std::io::sink())?;
        Ok(true)
    });
    if let Some(data) = found {
        // Whatever is wrong with the files after it.
        return Ok(data);
    }
    done.map_err(|e| anyhow!("reading 7z: {e}"))?;
    bail!("{entry} not found in {}", path.display())
}

// ------------------------------------------------------------------ tar

fn list_tar<R: Read>(r: R) -> Result<Vec<ArchiveEntry>> {
    let mut a = tar::Archive::new(r);
    let mut out = Vec::new();
    for e in a.entries()? {
        let e = e?;
        let t = e.header().entry_type();
        if !(t.is_file() || t.is_dir()) {
            continue;
        }
        out.push(ArchiveEntry {
            path: clean(&e.path()?.to_string_lossy()),
            is_dir: t.is_dir(),
            size: e.size(),
        });
    }
    Ok(out)
}

fn read_tar<R: Read>(r: R, entry: &str) -> Result<Vec<u8>> {
    let mut a = tar::Archive::new(r);
    for e in a.entries()? {
        let mut e = e?;
        if e.header().entry_type().is_file() && clean(&e.path()?.to_string_lossy()) == entry {
            let size = e.size();
            return Ok(unpack(&mut e, size)?);
        }
    }
    bail!("{entry} not found")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn holds_a_file_in_memory() {
        // (An address can end like a disc image.)
        let url = "https://a.org/watch?v=1.iso";
        let loc = hold(url, "Song.webm", b"sound".to_vec());
        assert_eq!(loc.read().unwrap().as_slice(), b"sound");
        assert_eq!(loc.size(), Some(5));
        let Location::Archive { archive, entry } = &loc else {
            panic!("{loc:?}");
        };
        assert_eq!(blob(archive, entry).unwrap().len(), 5);

        // Another, at an address that goes on from that one.
        let longer = hold(&format!("{url}/2"), "Song.webm", b"two".to_vec());
        assert_eq!(longer.read().unwrap().as_slice(), b"two");
        assert_eq!(loc.read().unwrap().as_slice(), b"sound");

        // The browser finds it, and has nowhere to go up to.
        let folder = crate::vfs::resolve(Path::new(url)).unwrap();
        assert_eq!(folder, loc.parent_node());
        assert_eq!(folder.parent(), None);
        let listed = crate::vfs::list(&folder, false, &Default::default()).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].track.as_ref().unwrap().loc, loc);
        let found = crate::vfs::resolve(&loc.vpath()).unwrap();
        assert_eq!(found, Node::Tracks(loc.clone()));

        release(|p| p == Path::new(url));
        assert!(loc.read().is_ok());
        release(|p| p != Path::new(url));
        assert!(loc.read().is_err());
        assert!(crate::vfs::resolve(&loc.vpath()).is_err());
    }

    #[test]
    fn zip_listing_and_reading() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.zip");
        {
            let mut w = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
            let o = zip::write::SimpleFileOptions::default();
            w.start_file("Game/01 Intro.nsf", o).unwrap();
            w.write_all(b"hello").unwrap();
            w.start_file("top.flac", o).unwrap();
            w.write_all(b"x").unwrap();
            w.finish().unwrap();
        }
        let l = list(&p).unwrap();
        let top: Vec<_> = children(&l, "")
            .into_iter()
            .map(|e| (e.path, e.is_dir))
            .collect();
        assert!(top.contains(&("Game".to_string(), true)));
        assert!(top.contains(&("top.flac".to_string(), false)));
        assert_eq!(children(&l, "Game").len(), 1);
        assert_eq!(&**read(&p, "Game/01 Intro.nsf").unwrap(), b"hello");
        assert_eq!(
            find_ci(&l, "game/01 intro.NSF").as_deref(),
            Some("Game/01 Intro.nsf")
        );
    }

    /// The bytes of a zip of stored files, with `name`'s compression
    /// method changed to one nothing knows.
    fn with_unknown_method(files: &[(&str, &[u8])], name: &str) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        {
            let mut w = zip::ZipWriter::new(&mut out);
            let o = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            for (n, d) in files {
                w.start_file(*n, o).unwrap();
                w.write_all(d).unwrap();
            }
            w.finish().unwrap();
        }
        let mut b = out.into_inner();
        // Each header (the file's own, then the central one's): where its
        // method and its name are.
        for (sig, method, at) in [(b"PK\x03\x04", 8, 30), (b"PK\x01\x02", 10, 46)] {
            for i in 0..b.len().saturating_sub(at + name.len()) {
                if &b[i..i + 4] == sig && &b[i + at..i + at + name.len()] == name.as_bytes() {
                    b[i + method] = 77;
                }
            }
        }
        b
    }

    #[test]
    fn zip_files_after_one_that_cannot_be_opened_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.zip");
        let files: [(&str, &[u8]); 2] = [("locked.bin", b"???"), ("song.nsf", b"hello")];
        std::fs::write(&p, with_unknown_method(&files, "locked.bin")).unwrap();
        assert!(read(&p, "locked.bin").is_err());
        assert_eq!(&**read(&p, "song.nsf").unwrap(), b"hello");
        assert!(read(&p, "other.nsf").is_err());
    }

    #[test]
    fn a_wrong_size_asks_for_little_memory() {
        assert_eq!(room_for(100), 100);
        assert!(room_for(u64::MAX) <= 16 << 20);
        assert_eq!(unpack(&mut &b"abc"[..], u64::MAX).unwrap(), b"abc");
    }

    #[test]
    fn cleaning() {
        assert_eq!(clean("./a\\b//c/"), "a/b/c");
        assert_eq!(parent_of("a/b/c"), "a/b");
        assert_eq!(name_of("a/b/c"), "c");
        assert_eq!(parent_of("c"), "");
    }
}

// ------------------------------------------------------------------ rar

mod rar {
    //! RAR (versions 1.5 to 5) through libarchive.
    use super::{clean, files, room_for, stamp, ArchiveEntry, Stamp, MAX_READ};
    use anyhow::{bail, Result};
    use archive_sys as ffi;
    use std::ffi::CStr;
    #[cfg(not(windows))]
    use std::ffi::CString;
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    /// The archive open, and its bytes when it is read from memory (after
    /// it, so that they are let go last).
    struct Reader(*mut ffi::archive, Option<Arc<Vec<u8>>>);

    /// The biggest RAR on a share that is read, and that is kept for the
    /// next file wanted from it.
    const MAX_ON_SHARE: u64 = 512 << 20;
    const KEPT: usize = 96 << 20;

    /// A RAR on a share, whole: libarchive opens files by path.
    fn from_share(path: &Path) -> Result<Arc<Vec<u8>>> {
        static LAST: Mutex<Option<(Stamp, Arc<Vec<u8>>)>> = Mutex::new(None);
        let key = stamp(path);
        if let Some((k, d)) = &*LAST.lock().unwrap() {
            if *k == key {
                return Ok(d.clone());
            }
        }
        if key.2 > MAX_ON_SHARE {
            bail!("{} is too big a RAR to read from a share", path.display());
        }
        let data = Arc::new(files::read(path)?);
        let kept = (data.len() <= KEPT).then(|| (key, data.clone()));
        *LAST.lock().unwrap() = kept;
        Ok(data)
    }

    impl Drop for Reader {
        fn drop(&mut self) {
            unsafe { ffi::archive_read_free(self.0) };
        }
    }

    impl Reader {
        fn open(path: &Path) -> Result<Reader> {
            let a = unsafe { ffi::archive_read_new() };
            if a.is_null() {
                bail!("out of memory");
            }
            let mut r = Reader(a, None);
            unsafe {
                ffi::archive_read_support_format_rar(a);
                ffi::archive_read_support_format_rar5(a);
            }
            if files::on_share(path) {
                let data = r.1.insert(from_share(path)?);
                let (at, len) = (data.as_ptr().cast(), data.len());
                if unsafe { ffi::archive_read_open_memory(a, at, len) } != ffi::ARCHIVE_OK {
                    bail!("cannot read {}: {}", path.display(), r.error());
                }
                return Ok(r);
            }
            #[cfg(unix)]
            let name = {
                use std::os::unix::ffi::OsStrExt;
                CString::new(path.as_os_str().as_bytes())?
            };
            // UTF-16: the narrow call would take the path in the ANSI code
            // page, and miss any folder named outside it.
            #[cfg(windows)]
            let name: Vec<u16> = {
                use std::os::windows::ffi::OsStrExt;
                path.as_os_str().encode_wide().chain([0]).collect()
            };
            #[cfg(not(any(unix, windows)))]
            let name = CString::new(path.to_string_lossy().as_bytes())?;
            #[cfg(windows)]
            let open = ffi::archive_read_open_filename_w;
            #[cfg(not(windows))]
            let open = ffi::archive_read_open_filename;
            unsafe {
                if open(a, name.as_ptr(), 1 << 16) != ffi::ARCHIVE_OK {
                    bail!("cannot read {}: {}", path.display(), r.error());
                }
            }
            Ok(r)
        }

        fn error(&self) -> String {
            let e = unsafe { ffi::archive_error_string(self.0) };
            if e.is_null() {
                "not a RAR archive".into()
            } else {
                unsafe { CStr::from_ptr(e) }.to_string_lossy().into_owned()
            }
        }

        /// The next entry: (path, is a folder, size).
        fn next(&mut self) -> Result<Option<(String, bool, u64)>> {
            let mut e = std::ptr::null_mut();
            match unsafe { ffi::archive_read_next_header(self.0, &mut e) } {
                ffi::ARCHIVE_EOF => Ok(None),
                ffi::ARCHIVE_OK | ffi::ARCHIVE_WARN => unsafe {
                    let mut p = ffi::archive_entry_pathname_utf8(e);
                    if p.is_null() {
                        p = ffi::archive_entry_pathname(e);
                    }
                    let name = if p.is_null() {
                        String::new()
                    } else {
                        CStr::from_ptr(p).to_string_lossy().into_owned()
                    };
                    let dir = ffi::archive_entry_filetype(e) == ffi::AE_IFDIR;
                    Ok(Some((name, dir, ffi::archive_entry_size(e).max(0) as u64)))
                },
                _ => bail!("{}", self.error()),
            }
        }
    }

    pub fn list(path: &Path) -> Result<Vec<ArchiveEntry>> {
        let mut r = Reader::open(path)?;
        let mut out = Vec::new();
        while let Some((name, is_dir, size)) = r.next()? {
            out.push(ArchiveEntry {
                path: clean(&name),
                is_dir,
                size,
            });
        }
        Ok(out)
    }

    pub fn read(path: &Path, entry: &str) -> Result<Vec<u8>> {
        let mut r = Reader::open(path)?;
        while let Some((name, is_dir, size)) = r.next()? {
            if is_dir || clean(&name) != entry {
                continue;
            }
            let mut out = Vec::with_capacity(room_for(size));
            let mut buf = vec![0u8; 1 << 16];
            loop {
                let n = unsafe { ffi::archive_read_data(r.0, buf.as_mut_ptr().cast(), buf.len()) };
                if n < 0 {
                    bail!("cannot unpack {entry}: {}", r.error());
                }
                if n == 0 {
                    return Ok(out);
                }
                out.extend_from_slice(&buf[..n as usize]);
                if out.len() as u64 > MAX_READ {
                    bail!("cannot unpack {entry}: too big to be music");
                }
            }
        }
        bail!("{entry} not found in {}", path.display())
    }
}
