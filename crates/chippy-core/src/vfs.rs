//! One path space for folders, archives and multi-track files.
//!
//! A *virtual path* looks like an ordinary path, but may run on through an
//! archive and into a file of several tracks:
//! `/music/nes.zip/Mega Man 2/mm2.nsfe` is the track list of an NSFE inside
//! a folder of a zip. [`resolve`] turns one into a [`Node`] (something that
//! can be listed), and [`list`] lists it.

use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::HashSet;
use std::io::ErrorKind::{InvalidInput, PermissionDenied, TimedOut};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::archive;
use crate::decode::{self, DecodeOptions};
use crate::files;
use crate::formats::{self, FileKind};
use crate::image;

/// Where a file's bytes live.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Location {
    Fs(PathBuf),
    /// A file inside an archive on disk; `entry` is '/'-separated.
    Archive {
        archive: PathBuf,
        entry: String,
    },
}

impl Location {
    pub fn name(&self) -> String {
        match self {
            Location::Fs(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            Location::Archive { entry, .. } => archive::name_of(entry).to_string(),
        }
    }

    /// The virtual path of the file itself.
    pub fn vpath(&self) -> PathBuf {
        match self {
            Location::Fs(p) => p.clone(),
            Location::Archive { archive, entry } => archive.join(entry),
        }
    }

    /// The file's size in bytes, if it can be found without reading it.
    pub fn size(&self) -> Option<u64> {
        match self {
            Location::Fs(p) => files::metadata(p).ok().map(|m| m.len),
            Location::Archive { archive, entry } => {
                let entry = archive::clean(entry);
                archive::list(archive)
                    .ok()?
                    .iter()
                    .find(|e| !e.is_dir && e.path == entry)
                    .map(|e| e.size)
            }
        }
    }

    /// The whole file, in memory; refused for a file bigger than
    /// [`formats::MAX_READ`], which is not music, whatever its name says.
    pub fn read(&self) -> Result<Arc<Vec<u8>>> {
        if let Some(n) = self.size().filter(|&n| n > formats::MAX_READ) {
            bail!(
                "{} is {}: far too big to be music Chippy can play",
                self.name(),
                formats::size_text(n)
            );
        }
        match self {
            Location::Fs(p) => Ok(Arc::new(files::read(p)?)),
            Location::Archive { archive, entry } => archive::read(archive, entry),
        }
    }

    /// The same file, with a path into a network share whose mount has
    /// moved (kio-fuse mounts somewhere new each time it starts) or that
    /// is written as an `smb:` URL turned into where it is mounted now.
    /// Anything else, and a share that can't be mounted, is as it was.
    pub fn remounted(&self) -> Location {
        let fix = |p: &Path| -> Option<PathBuf> {
            if !crate::smb::is_remote(p) || files::on_share(p) || p.exists() {
                return None;
            }
            crate::smb::local(p).ok()
        };
        match self {
            Location::Fs(p) => fix(p).map(Location::Fs),
            Location::Archive { archive, entry } => fix(archive).map(|archive| Location::Archive {
                archive,
                entry: entry.clone(),
            }),
        }
        .unwrap_or_else(|| self.clone())
    }

    /// The node holding this file (its folder, or its folder in the archive).
    pub fn parent_node(&self) -> Node {
        match self {
            Location::Fs(p) => Node::Dir(
                p.parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| PathBuf::from("/")),
            ),
            Location::Archive { archive, entry } => Node::ArchiveDir {
                archive: archive.clone(),
                dir: archive::parent_of(entry).to_string(),
            },
        }
    }

    /// Another file named relative to this one's folder (a USF `_lib`, an
    /// M3U next to an NSF, a companion header). Letter case is ignored if
    /// the exact name is not there.
    pub fn sibling(&self, rel: &str) -> Option<Location> {
        let rel = rel.replace('\\', "/");
        match self {
            Location::Fs(p) => {
                let dir = p.parent()?;
                let exact = dir.join(&rel);
                if files::is_file(&exact) {
                    return Some(Location::Fs(exact));
                }
                // Case-insensitive match on the last component.
                let full = dir.join(&rel);
                let (pdir, name) = (
                    full.parent()?,
                    full.file_name()?.to_string_lossy().to_lowercase(),
                );
                files::read_dir(pdir).ok()?.iter().find_map(|e| {
                    (e.name().to_lowercase() == name && e.is_file()).then(|| Location::Fs(e.path()))
                })
            }
            Location::Archive { archive, entry } => {
                let dir = archive::parent_of(entry);
                let want = if dir.is_empty() {
                    rel
                } else {
                    format!("{dir}/{rel}")
                };
                let entries = archive::list(archive).ok()?;
                archive::find_ci(&entries, &want).map(|entry| Location::Archive {
                    archive: archive.clone(),
                    entry,
                })
            }
        }
    }

    /// The other files in this file's folder (or folder in the archive),
    /// itself included.
    pub fn folder_files(&self) -> Vec<Location> {
        match self {
            Location::Fs(p) => p
                .parent()
                .and_then(|d| files::read_dir(d).ok())
                .map(|rd| {
                    rd.iter()
                        .filter(|e| e.is_file())
                        .map(|e| Location::Fs(e.path()))
                        .collect()
                })
                .unwrap_or_default(),
            Location::Archive { archive, entry } => archive::list(archive)
                .map(|entries| {
                    archive::children(&entries, archive::parent_of(entry))
                        .into_iter()
                        .filter(|e| !e.is_dir)
                        .map(|e| Location::Archive {
                            archive: archive.clone(),
                            entry: e.path,
                        })
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    /// The file's extension, lowercase; for a file named without one, the
    /// extension its first bytes call for ([`formats::sniff`]), if any.
    pub fn extension(&self) -> String {
        let ext = formats::extension(&self.name());
        if !ext.is_empty() {
            return ext;
        }
        self.sniffed().unwrap_or_default().to_string()
    }

    /// What the file is: by its extension, or by its first bytes.
    pub fn kind(&self) -> FileKind {
        formats::kind_of_ext(&self.extension())
    }

    /// [`formats::sniff`] on the file's first bytes, remembered.
    fn sniffed(&self) -> Option<&'static str> {
        use std::collections::HashMap;
        use std::sync::Mutex;
        type Key = (PathBuf, Option<std::time::SystemTime>, u64);
        static SEEN: Mutex<Option<HashMap<Key, Option<&'static str>>>> = Mutex::new(None);
        let key = decode::stamp(self);
        if let Some(v) = SEEN.lock().unwrap().as_ref().and_then(|m| m.get(&key)) {
            return *v;
        }
        let v = match self {
            Location::Fs(p) => {
                use std::io::Read;
                let mut head = Vec::with_capacity(formats::SNIFF_LEN);
                // (Opening a pipe would wait for something to write to it.)
                files::metadata(p)
                    .and_then(|m| match m.file {
                        true => files::File::open(p),
                        false => Err(std::io::ErrorKind::InvalidInput.into()),
                    })
                    .and_then(|f| f.take(formats::SNIFF_LEN as u64).read_to_end(&mut head))
                    .ok()
                    .and_then(|_| formats::sniff(&head))
            }
            Location::Archive { .. } => self
                .read()
                .ok()
                .and_then(|d| formats::sniff(&d[..d.len().min(formats::SNIFF_LEN)])),
        };
        let mut seen = SEEN.lock().unwrap();
        let map = seen.get_or_insert_with(HashMap::new);
        if map.len() > 4096 {
            map.clear();
        }
        map.insert(key, v);
        v
    }

    /// The real file on disk, when the file is not inside an archive.
    pub fn fs_path(&self) -> Option<&Path> {
        match self {
            Location::Fs(p) => Some(p),
            _ => None,
        }
    }
}

/// A playable track: a file, or one track of a file holding several.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TrackRef {
    pub loc: Location,
    /// 0-based track within the file; `None` plays the file's default track.
    pub sub: Option<u32>,
}

impl TrackRef {
    pub fn file(loc: Location) -> Self {
        TrackRef { loc, sub: None }
    }
}

/// Something the file browser can list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    Dir(PathBuf),
    /// A folder inside an archive ("" is its top).
    ArchiveDir {
        archive: PathBuf,
        dir: String,
    },
    /// The tracks of a multi-track file.
    Tracks(Location),
}

impl Node {
    pub fn vpath(&self) -> PathBuf {
        match self {
            Node::Dir(p) => p.clone(),
            Node::ArchiveDir { archive, dir } if dir.is_empty() => archive.clone(),
            Node::ArchiveDir { archive, dir } => archive.join(dir),
            Node::Tracks(loc) => loc.vpath(),
        }
    }

    /// The node one level up, if there is one.
    pub fn parent(&self) -> Option<Node> {
        match self {
            Node::Dir(p) => files::parent(p).map(|p| Node::Dir(p.to_path_buf())),
            // (A web page's sound, in memory, is in no folder.)
            Node::ArchiveDir { archive, .. } if archive::is_web(archive) => None,
            Node::ArchiveDir { archive, dir } if dir.is_empty() => {
                archive.parent().map(|p| Node::Dir(p.to_path_buf()))
            }
            // Up from a CD image's or cartridge's files: its tracks.
            Node::ArchiveDir { archive, dir } if dir == image::FILES && image::is_host(archive) => {
                Some(Node::Tracks(Location::Fs(archive.clone())))
            }
            Node::ArchiveDir { archive, dir } => Some(Node::ArchiveDir {
                archive: archive.clone(),
                dir: archive::parent_of(dir).to_string(),
            }),
            Node::Tracks(loc) => Some(loc.parent_node()),
        }
    }

    pub fn display_name(&self) -> String {
        let p = self.vpath();
        p.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| p.to_string_lossy().into_owned())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Dir,
    Archive,
    /// A music file (which may turn out to hold several tracks).
    Audio,
    /// One track of a multi-track file (or of a playlist).
    Track,
    /// A playlist file: opens as a list of its tracks.
    Playlist,
    Image,
    Other,
}

impl Entry {
    /// What to say when an entry that plays nothing (an image, another
    /// file) is opened.
    pub fn not_playable_text(&self) -> String {
        let ext = formats::extension(&self.name);
        if formats::too_big(&ext, self.size) {
            format!(
                "{} is {}: far too big to be a .{ext} file, so it is not music Chippy can play",
                self.name,
                formats::size_text(self.size)
            )
        } else {
            format!("{} is not something Chippy can play", self.name)
        }
    }
}

impl EntryKind {
    pub fn is_container(self) -> bool {
        matches!(
            self,
            EntryKind::Dir | EntryKind::Archive | EntryKind::Playlist
        )
    }
    pub fn is_playable(self) -> bool {
        matches!(self, EntryKind::Audio | EntryKind::Track)
    }
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub name: String,
    pub kind: EntryKind,
    pub vpath: PathBuf,
    pub size: u64,
    /// What plays when the entry is opened (music files and tracks).
    pub track: Option<TrackRef>,
    /// Track length, when known (tracks of multi-track files).
    pub length_ms: Option<u64>,
    /// Whether opening it may reveal a list of tracks.
    pub may_hold_tracks: bool,
}

impl Entry {
    /// Whether the entry joins the playlist when another file of its
    /// folder is played with the folder as the playlist, or the folder is
    /// added to the playlist: music files and tracks do, but files that
    /// don't hold exactly one track (a CD image's sheet, a game's songs,
    /// an image with no audio tracks) don't. Like playlists, those are
    /// queued only when opened themselves. CD images and game ROMs are
    /// left out by their extension alone: they can be huge, and reading
    /// each one to count its tracks would make playing a folder slow.
    pub fn plays_with_folder(&self, opts: &DecodeOptions) -> bool {
        if !self.kind.is_playable() {
            return false;
        }
        if !self.may_hold_tracks {
            return true;
        }
        let Some(t) = &self.track else {
            return false;
        };
        if formats::is_game_image_ext(&t.loc.extension()) {
            return false;
        }
        decode::track_list(&t.loc, opts).is_ok_and(|l| l.len() == 1)
    }
}

/// Turns a virtual path into the node it names.
pub fn resolve(vpath: &Path) -> Result<Node> {
    if vpath.as_os_str().is_empty() {
        bail!("empty path");
    }
    if archive::is_web(vpath) {
        return archive::held_node(vpath)
            .ok_or_else(|| anyhow!("{} is not open any more", vpath.display()));
    }
    // A network share (an smb:// URL, or a path in a mount that has moved).
    let remote;
    let vpath = if crate::smb::is_remote(vpath) {
        remote = crate::smb::local(vpath)?;
        remote.as_path()
    } else {
        vpath
    };
    let missing = match files::metadata(vpath) {
        Ok(m) if m.dir => return Ok(Node::Dir(vpath.to_path_buf())),
        Ok(_) => None,
        // The server says why, or doesn't answer: what is asked of it next
        // would end the same way.
        Err(e)
            if files::on_share(vpath)
                && matches!(e.kind(), PermissionDenied | TimedOut | InvalidInput) =>
        {
            return Err(e.into())
        }
        Err(e) => Some(e),
    };
    // (A share's error says more: the server may be what is missing.)
    let not_found = || match missing {
        Some(e) if files::on_share(vpath) => e.into(),
        _ => anyhow!("{} not found", vpath.display()),
    };
    let mut prefix = vpath.to_path_buf();
    let mut rest: Vec<String> = Vec::new();
    while !files::is_file(&prefix) {
        let (Some(name), Some(up)) = (prefix.file_name(), files::parent(&prefix)) else {
            return Err(not_found());
        };
        rest.push(name.to_string_lossy().into_owned());
        prefix = up.to_path_buf();
    }
    rest.reverse();
    let inner = rest.join("/");
    // A CD image's or cartridge's files, in the folder beside its tracks.
    let in_files = image::is_host(&prefix)
        && (inner == image::FILES || inner.starts_with(&format!("{}/", image::FILES)));
    if archive::archive_kind(&prefix).is_some() || in_files {
        if inner.is_empty() {
            return Ok(Node::ArchiveDir {
                archive: prefix,
                dir: String::new(),
            });
        }
        let entries = archive::list(&prefix)?;
        if let Some(e) = entries.iter().find(|e| e.path == inner) {
            return Ok(if e.is_dir {
                Node::ArchiveDir {
                    archive: prefix,
                    dir: inner,
                }
            } else {
                Node::Tracks(Location::Archive {
                    archive: prefix,
                    entry: inner,
                })
            });
        }
        bail!("{} not found in {}", inner, prefix.display());
    }
    if inner.is_empty() {
        Ok(Node::Tracks(Location::Fs(prefix)))
    } else {
        Err(not_found())
    }
}

/// Lists a node. Folders and archives come first, then files, in natural
/// order ("Track 2" before "Track 10"). Unless `show_all`, only folders,
/// archives and music are listed (and no hidden files).
pub fn list(node: &Node, show_all: bool, opts: &DecodeOptions) -> Result<Vec<Entry>> {
    let mut out = match node {
        Node::Tracks(loc) => return list_tracks(loc, opts),
        _ => list_unsorted(node, show_all)?,
    };
    sort_entries(&mut out);
    Ok(out)
}

fn file_entry(name: String, vpath: PathBuf, size: u64, loc: Location) -> Entry {
    // A file without an extension is judged by its first bytes.
    let ext = loc.extension();
    let (kind, track) = match formats::kind_of_ext(&ext) {
        // Far bigger than any file of its format: something else that
        // shares the extension.
        FileKind::Audio(_) if formats::too_big(&ext, size) => (EntryKind::Other, None),
        FileKind::Archive(_) => (EntryKind::Archive, None),
        FileKind::Audio(_) => (EntryKind::Audio, Some(TrackRef::file(loc))),
        FileKind::Playlist => (EntryKind::Playlist, None),
        FileKind::Image => (EntryKind::Image, None),
        FileKind::Other => (EntryKind::Other, None),
    };
    let may_hold_tracks = kind == EntryKind::Audio && formats::may_hold_tracks_ext(&ext);
    Entry {
        name,
        kind,
        vpath,
        size,
        track,
        length_ms: None,
        may_hold_tracks,
    }
}

fn shown(e: &Entry, show_all: bool) -> bool {
    show_all
        || (!e.name.starts_with('.')
            && matches!(
                e.kind,
                EntryKind::Dir
                    | EntryKind::Archive
                    | EntryKind::Audio
                    | EntryKind::Track
                    | EntryKind::Playlist
            ))
}

fn list_dir(dir: &Path, show_all: bool) -> Result<Vec<Entry>> {
    let mut out = Vec::new();
    for e in files::read_dir(dir)? {
        let (name, path) = (e.name(), e.path());
        // Follows symlinks.
        let Ok(md) = e.metadata() else {
            continue;
        };
        let entry = if md.dir {
            Entry {
                name,
                kind: EntryKind::Dir,
                vpath: path,
                size: 0,
                track: None,
                length_ms: None,
                may_hold_tracks: false,
            }
        } else if md.file {
            file_entry(name, path.clone(), md.len, Location::Fs(path))
        } else {
            // A pipe, a socket or a device: nothing to play, and reading
            // one can wait for ever.
            continue;
        };
        out.push(entry);
    }
    promote_m3us(&mut out);
    hide_track_lists(&mut out);
    if !show_all {
        hide_disc_files(&mut out);
    }
    out.retain(|e| shown(e, show_all));
    Ok(out)
}

fn list_archive(archive_path: &Path, dir: &str, show_all: bool) -> Result<Vec<Entry>> {
    let entries = archive::list(archive_path)?;
    let mut out = Vec::new();
    for e in archive::children(&entries, dir) {
        let name = archive::name_of(&e.path).to_string();
        let vpath = archive_path.join(&e.path);
        let entry = if e.is_dir {
            Entry {
                name,
                kind: EntryKind::Dir,
                vpath,
                size: 0,
                track: None,
                length_ms: None,
                may_hold_tracks: false,
            }
        } else {
            let mut en = file_entry(
                name,
                vpath,
                e.size,
                Location::Archive {
                    archive: archive_path.to_path_buf(),
                    entry: e.path.clone(),
                },
            );
            // Archives inside archives are not opened.
            if en.kind == EntryKind::Archive {
                en.kind = EntryKind::Other;
            }
            en
        };
        out.push(entry);
    }
    promote_m3us(&mut out);
    hide_track_lists(&mut out);
    if !show_all {
        hide_disc_files(&mut out);
    }
    out.retain(|e| shown(e, show_all));
    Ok(out)
}

/// Leaves out the raw files a CD image's sheet names (a CUE's BINs, a
/// GDI's tracks, a CCD's IMG): the sheet lists their tracks.
fn hide_disc_files(entries: &mut Vec<Entry>) {
    let hidden: std::collections::HashSet<String> = entries
        .iter()
        .filter(|e| matches!(formats::extension(&e.name).as_str(), "cue" | "gdi" | "ccd"))
        .filter_map(|e| e.track.as_ref())
        .flat_map(|t| decode::disc::companions(&t.loc))
        .map(|n| n.to_lowercase())
        .collect();
    if !hidden.is_empty() {
        entries.retain(|e| e.kind.is_container() || !hidden.contains(&e.name.to_lowercase()));
    }
}

/// Turns per-song M3Us (`01 Title.m3u` holding `game.wsr::WSR,$03,...`)
/// into tracks that play their song, named like the M3U.
fn promote_m3us(entries: &mut [Entry]) {
    let wsrs: Vec<Location> = entries
        .iter()
        .filter(|e| formats::extension(&e.name) == "wsr")
        .filter_map(|e| e.track.as_ref().map(|t| t.loc.clone()))
        .collect();
    for wsr in wsrs {
        for song in decode::wsr::m3u_songs(&wsr) {
            let Some(e) = entries
                .iter_mut()
                .find(|e| e.kind == EntryKind::Playlist && e.name == song.m3u_name)
            else {
                continue;
            };
            e.name = formats::split_name(&e.name).0.to_string();
            e.kind = EntryKind::Track;
            e.track = Some(TrackRef {
                loc: wsr.clone(),
                sub: Some(song.index),
            });
            e.length_ms = song.length_ms;
        }
    }
}

/// Leaves out the M3Us that name a chiptune's songs (`game.m3u` beside
/// `game.nsf`): the file lists its songs by them itself.
fn hide_track_lists(entries: &mut Vec<Entry>) {
    let stems: std::collections::HashSet<String> = entries
        .iter()
        .filter(|e| e.kind == EntryKind::Audio)
        .map(|e| formats::split_name(&e.name).0.to_lowercase())
        .collect();
    entries.retain(|e| {
        e.kind != EntryKind::Playlist
            || formats::extension(&e.name) != "m3u"
            || !stems.contains(&formats::split_name(&e.name).0.to_lowercase())
    });
}

/// A playlist's tracks, in its order, named by its titles.
fn list_playlist(loc: &Location) -> Result<Vec<Entry>> {
    let items = crate::playlist_file::read(loc)?;
    if items.is_empty() {
        bail!("{} names no music Chippy can find", loc.name());
    }
    Ok(items
        .into_iter()
        .map(|i| Entry {
            name: i.title.unwrap_or_else(|| i.track.loc.name()),
            kind: EntryKind::Track,
            vpath: i.track.loc.vpath(),
            size: 0,
            track: Some(i.track),
            length_ms: i.length_ms,
            may_hold_tracks: false,
        })
        .collect())
}

fn list_tracks(loc: &Location, opts: &DecodeOptions) -> Result<Vec<Entry>> {
    if loc.kind() == FileKind::Playlist {
        return list_playlist(loc);
    }
    // A CD image's or cartridge's files, in a folder after its tracks.
    let files = match loc {
        Location::Fs(p) if image::is_host(p) && image::has_files(p) => Some(Entry {
            name: image::FILES.to_string(),
            kind: EntryKind::Dir,
            vpath: p.join(image::FILES),
            size: 0,
            track: None,
            length_ms: None,
            may_hold_tracks: false,
        }),
        _ => None,
    };
    let tracks = match decode::track_list(loc, opts) {
        Ok(t) => t,
        // A data disc, or a cartridge whose songs can't be read: its files.
        Err(_) if files.is_some() => Vec::new(),
        Err(e) => return Err(e),
    };
    let width = tracks.len().to_string().len().max(2);
    let mut out: Vec<Entry> = tracks
        .into_iter()
        .map(|t| Entry {
            name: if t.title.is_empty() {
                format!("{:0width$}", t.index + 1)
            } else {
                format!("{:0width$}  {}", t.index + 1, t.title)
            },
            kind: EntryKind::Track,
            vpath: loc.vpath(),
            size: 0,
            track: Some(TrackRef {
                loc: loc.clone(),
                sub: Some(t.index),
            }),
            length_ms: t.length_ms,
            may_hold_tracks: false,
        })
        .collect();
    out.extend(files);
    Ok(out)
}

/// Compares names the way people count: digit runs by value, the rest
/// ignoring case.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let mut na = String::new();
                while let Some(c) = a.peek().copied().filter(char::is_ascii_digit) {
                    na.push(c);
                    a.next();
                }
                let mut nb = String::new();
                while let Some(c) = b.peek().copied().filter(char::is_ascii_digit) {
                    nb.push(c);
                    b.next();
                }
                let (ta, tb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
                let o = ta
                    .len()
                    .cmp(&tb.len())
                    .then_with(|| ta.cmp(tb))
                    .then_with(|| na.len().cmp(&nb.len()));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(x), Some(y)) => {
                let o = x.to_lowercase().cmp(y.to_lowercase());
                if o != Ordering::Equal {
                    return o;
                }
                a.next();
                b.next();
            }
        }
    }
}

/// The archive `here` is inside of, if it is in one.
pub fn archive_of(here: &Node) -> Option<&Path> {
    match here {
        Node::ArchiveDir { archive, .. } | Node::Tracks(Location::Archive { archive, .. }) => {
            Some(archive)
        }
        _ => None,
    }
}

/// Where a search from `here` starts: inside an archive, the top of that
/// archive; else the top of the one of `folders` it is in (the deepest,
/// should they nest), else `here` itself.
pub fn search_root(here: &Node, folders: &[PathBuf]) -> Node {
    if let Some(archive) = archive_of(here) {
        return Node::ArchiveDir {
            archive: archive.to_path_buf(),
            dir: String::new(),
        };
    }
    // Shares compare by URL: their local folder may move.
    let key = |p: &Path| {
        crate::smb::url_of(p)
            .map(PathBuf::from)
            .unwrap_or_else(|| p.to_path_buf())
    };
    let vpath = here.vpath();
    let at = key(&vpath);
    let folder = folders
        .iter()
        .map(|f| key(f))
        .filter(|f| at.starts_with(f))
        .max_by_key(|f| f.components().count());
    folder
        // The folder as `here` writes it.
        .and_then(|f| vpath.ancestors().find(|a| key(a) == f))
        .filter(|&top| top != vpath)
        .map(|top| Node::Dir(top.to_path_buf()))
        .unwrap_or_else(|| here.clone())
}

/// Whether `name` passes the browser's filter: every word of the filter
/// appears in it, ignoring case.
/// Whether a search finds `name`, in the folders `folders` below the one
/// searched: every word of `query` is in the name or in one of those, and one
/// at least in the name itself (so a folder found doesn't bring all that is
/// in it), ignoring case. The words may come in any order.
pub fn matches_search(folders: &str, name: &str, query: &str) -> bool {
    let (folders, name) = (folders.to_lowercase(), name.to_lowercase());
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    words.iter().any(|w| name.contains(w))
        && words
            .iter()
            .all(|w| name.contains(w) || folders.contains(w))
}

/// Looks for folders and files matching `query` ([`matches_search`])
/// anywhere below `root`, a folder or a folder of an archive. Archives met
/// on the way are matched by name but not looked into (big ones are slow to
/// read). Hands each folder's matches to `found` as it goes, nearest folders
/// first; stops when `found` returns false. Multi-track files are not
/// opened.
pub fn search(root: &Node, query: &str, show_all: bool, found: &mut dyn FnMut(Vec<Entry>) -> bool) {
    use std::collections::VecDeque;
    if query.trim().is_empty() {
        return;
    }
    // Each folder with the names of those down to it from `root`.
    let mut queue = VecDeque::from([(root.clone(), String::new())]);
    let mut seen: HashSet<PathBuf> = HashSet::new();
    while let Some((node, folders)) = queue.pop_front() {
        if let Node::Dir(d) = &node {
            if !first_time(d, &mut seen) {
                continue;
            }
        }
        let Ok(entries) = list_unsorted(&node, show_all) else {
            continue;
        };
        let mut hits = Vec::new();
        for e in entries {
            let below = match (&node, e.kind) {
                (Node::Dir(_), EntryKind::Dir) => Some(Node::Dir(e.vpath.clone())),
                (Node::ArchiveDir { archive, .. }, EntryKind::Dir) => Some(Node::ArchiveDir {
                    archive: archive.clone(),
                    dir: e
                        .vpath
                        .strip_prefix(archive)
                        .map(|p| p.to_string_lossy().replace('\\', "/"))
                        .unwrap_or_default(),
                }),
                _ => None,
            };
            if let Some(n) = below {
                queue.push_back((n, format!("{folders}/{}", e.name)));
            }
            if matches_search(&folders, &e.name, query) {
                hits.push(e);
            }
        }
        if !hits.is_empty() {
            sort_entries(&mut hits);
            if !found(hits) {
                return;
            }
        }
    }
}

/// The tracks of an entry, for exporting them: a music file's (each
/// track of one that holds several: a game's songs, an NSF's), and all the
/// music below a folder or archive, its own files first, then its folders'
/// in turn; a playlist's tracks. At most `max` of them. CD images and game
/// ROMs below a folder are left out (as when playing a folder: reading
/// each to list its songs would be slow); one exported itself is not.
pub fn tracks_for_export(e: &Entry, opts: &DecodeOptions, max: usize) -> Vec<TrackRef> {
    let mut out = Vec::new();
    match e.kind {
        EntryKind::Track => out.extend(e.track.clone()),
        EntryKind::Audio => file_tracks(e, opts, &mut out),
        EntryKind::Playlist => {
            if let Some(t) = &e.track {
                if let Ok(l) = list(&Node::Tracks(t.loc.clone()), false, opts) {
                    out.extend(l.into_iter().filter_map(|x| x.track));
                }
            } else if let Ok(n) = resolve(&e.vpath) {
                if let Ok(l) = list(&n, false, opts) {
                    out.extend(l.into_iter().filter_map(|x| x.track));
                }
            }
        }
        EntryKind::Dir | EntryKind::Archive => {
            if let Ok(n) = resolve(&e.vpath) {
                let mut seen = HashSet::new();
                walk_for_export(&n, opts, max, &mut seen, &mut out);
            }
        }
        _ => {}
    }
    out.truncate(max);
    out
}

/// A music file's tracks: each of a multi-track file's, else the file.
fn file_tracks(e: &Entry, opts: &DecodeOptions, out: &mut Vec<TrackRef>) {
    let Some(t) = &e.track else { return };
    if e.may_hold_tracks {
        if let Ok(l) = list_tracks(&t.loc, opts) {
            let tracks: Vec<TrackRef> = l
                .into_iter()
                .filter(|x| x.kind == EntryKind::Track)
                .filter_map(|x| x.track)
                .collect();
            if !tracks.is_empty() {
                out.extend(tracks);
                return;
            }
        }
    }
    out.push(t.clone());
}

/// Whether a folder gone through is new to `seen`. Symlinked folders can
/// loop; those on a share don't say where they lead, so of them only the
/// folder started from is gone into.
fn first_time(d: &Path, seen: &mut HashSet<PathBuf>) -> bool {
    if files::on_share(d) {
        let link = !seen.is_empty() && files::metadata(d).is_ok_and(|m| m.link);
        return !link && seen.insert(d.to_path_buf());
    }
    seen.insert(std::fs::canonicalize(d).unwrap_or_else(|_| d.to_path_buf()))
}

fn walk_for_export(
    node: &Node,
    opts: &DecodeOptions,
    max: usize,
    seen: &mut HashSet<PathBuf>,
    out: &mut Vec<TrackRef>,
) {
    if out.len() >= max {
        return;
    }
    if let Node::Dir(d) = node {
        if !first_time(d, seen) {
            return;
        }
    }
    let Ok(entries) = list(node, false, opts) else {
        return;
    };
    let mut below = Vec::new();
    for e in &entries {
        if out.len() >= max {
            return;
        }
        match e.kind {
            EntryKind::Audio => {
                let game = e
                    .track
                    .as_ref()
                    .is_some_and(|t| formats::is_game_image_ext(&t.loc.extension()));
                if !game {
                    file_tracks(e, opts, out);
                }
            }
            EntryKind::Track => out.extend(e.track.clone()),
            EntryKind::Dir | EntryKind::Archive => {
                if let Ok(n) = resolve(&e.vpath) {
                    below.push(n);
                }
            }
            _ => {}
        }
    }
    for n in below {
        walk_for_export(&n, opts, max, seen, out);
    }
}

fn list_unsorted(node: &Node, show_all: bool) -> Result<Vec<Entry>> {
    match node {
        Node::Dir(dir) => list_dir(dir, show_all),
        Node::ArchiveDir { archive, dir } => list_archive(archive, dir, show_all),
        Node::Tracks(_) => Ok(Vec::new()),
    }
}

fn sort_entries(out: &mut [Entry]) {
    out.sort_by(|a, b| {
        b.kind
            .is_container()
            .cmp(&a.kind.is_container())
            .then_with(|| natural_cmp(&a.name, &b.name))
    });
}

pub fn matches_filter(name: &str, filter: &str) -> bool {
    let name = name.to_lowercase();
    filter
        .split_whitespace()
        .all(|w| name.contains(&w.to_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn searches_the_whole_folder_one_is_in() {
        let at = |p: &str, folders: &[&str]| {
            let folders: Vec<PathBuf> = folders.iter().map(PathBuf::from).collect();
            search_root(&Node::Dir(p.into()), &folders).vpath()
        };
        assert_eq!(at("/m/Music/a/b", &["/m/Music"]), Path::new("/m/Music"));
        assert_eq!(at("/m/Music", &["/m/Music"]), Path::new("/m/Music"));
        assert_eq!(
            at("/m/Music/a/b", &["/m", "/m/Music/a"]),
            Path::new("/m/Music/a")
        );
        assert_eq!(at("/m/Musical", &["/m/Music"]), Path::new("/m/Musical"));
    }

    #[test]
    fn huge_files_are_not_read_as_tunes() {
        // A 40 GB file named like an AdLib tune (a genome alignment, .bam),
        // made sparse: listed as not music, and refused before any of it
        // is read.
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("sample.bam");
        std::fs::File::create(&p)
            .unwrap()
            .set_len(40 << 30)
            .unwrap();
        let opts = DecodeOptions::default();
        let top = list(&Node::Dir(dir.path().into()), true, &opts).unwrap();
        assert_eq!(top[0].kind, EntryKind::Other);
        assert!(top[0].not_playable_text().contains("40.0 GB"));
        let loc = Location::Fs(p);
        assert!(loc.read().is_err());
        let t = TrackRef::file(loc.clone());
        let err = decode::open_decoder(&t, &opts).err().unwrap().to_string();
        assert!(err.contains("far too big"), "{err}");
        assert!(decode::read_meta(&t, &opts).is_err());
        assert!(decode::track_list(&loc, &opts).is_err());
    }

    #[test]
    fn files_without_extensions_are_judged_by_their_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::write(d.join("f5"), b"fLaC\0\0\0\x22").unwrap();
        std::fs::write(d.join("tune"), b"NESM\x1a\x01\x05\x01").unwrap();
        std::fs::write(d.join("notes"), b"just some text").unwrap();
        let opts = DecodeOptions::default();
        let top = list(&Node::Dir(d.into()), false, &opts).unwrap();
        let names: Vec<_> = top.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["f5", "tune"]);
        assert!(top.iter().all(|e| e.kind == EntryKind::Audio));
        assert!(!top[0].may_hold_tracks && top[1].may_hold_tracks);
        assert_eq!(Location::Fs(d.join("f5")).extension(), "flac");
    }

    #[test]
    fn playlists_open_as_their_tracks() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::write(d.join("b.flac"), b"fLaC").unwrap();
        std::fs::write(d.join("a.mp3"), b"x").unwrap();
        // GME's song list beside its NSF: not a playlist to show.
        std::fs::write(d.join("game.nsf"), b"NESM\x1a").unwrap();
        std::fs::write(d.join("game.m3u"), "game.nsf::NSF,1,Intro\n").unwrap();
        std::fs::write(
            d.join("Mix.m3u8"),
            "#EXTM3U\n#EXTINF:61,Bee\nb.flac\na.mp3\n",
        )
        .unwrap();
        let opts = DecodeOptions::default();
        let top = list(&Node::Dir(d.into()), false, &opts).unwrap();
        let names: Vec<_> = top.iter().map(|e| (e.name.as_str(), e.kind)).collect();
        assert_eq!(
            names,
            [
                ("Mix.m3u8", EntryKind::Playlist),
                ("a.mp3", EntryKind::Audio),
                ("b.flac", EntryKind::Audio),
                ("game.nsf", EntryKind::Audio),
            ]
        );
        let node = resolve(&d.join("Mix.m3u8")).unwrap();
        let tracks = list(&node, false, &opts).unwrap();
        let names: Vec<_> = tracks.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["Bee", "a.mp3"]);
        assert!(tracks.iter().all(|e| e.kind == EntryKind::Track));
        assert_eq!(tracks[0].length_ms, Some(61_000));
        assert_eq!(
            tracks[1].track.as_ref().unwrap().loc,
            Location::Fs(d.join("a.mp3"))
        );
    }

    #[test]
    fn searches_below() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::create_dir_all(d.join("a/Mega Man/deep")).unwrap();
        std::fs::write(d.join("a/Mega Man/deep/Wily Stage.spc"), b"x").unwrap();
        std::fs::write(d.join("a/other.spc"), b"x").unwrap();
        std::fs::write(d.join("mega.txt"), b"x").unwrap();
        let mut z = zip::ZipWriter::new(std::fs::File::create(d.join("pack.zip")).unwrap());
        z.start_file(
            "sub/mega drive.vgm",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        z.write_all(b"x").unwrap();
        z.finish().unwrap();
        let mut names = Vec::new();
        search(&Node::Dir(d.to_path_buf()), "MEGA", false, &mut |hits| {
            names.extend(hits.into_iter().map(|e| e.name));
            true
        });
        // The text file is hidden unless every file is shown, and the zip
        // is not looked into from outside it.
        assert_eq!(names, ["Mega Man"]);

        // From inside the zip, the whole of it is searched, and only it.
        let inside = Node::ArchiveDir {
            archive: d.join("pack.zip"),
            dir: "sub".into(),
        };
        let top = search_root(&inside, &[d.to_path_buf()]);
        assert_eq!(top.vpath(), d.join("pack.zip"));
        let mut names = Vec::new();
        search(&top, "mega", false, &mut |hits| {
            names.extend(hits.into_iter().map(|e| e.name));
            true
        });
        assert_eq!(names, ["mega drive.vgm"]);
        let mut n = 0;
        search(&Node::Dir(d.to_path_buf()), "stage", false, &mut |hits| {
            n += hits.len();
            assert!(hits[0].vpath.ends_with("a/Mega Man/deep/Wily Stage.spc"));
            true
        });
        assert_eq!(n, 1);

        // Words of its folders count too, in any order, beside one of its own.
        let found = |query: &str| {
            let mut got = Vec::new();
            search(&Node::Dir(d.to_path_buf()), query, false, &mut |hits| {
                got.extend(hits.into_iter().map(|e| e.name));
                true
            });
            got
        };
        assert_eq!(found("stage mega"), ["Wily Stage.spc"]);
        assert_eq!(found("deep man"), ["deep"]);
    }

    /// A PlayStation VAG: a header, then PS-ADPCM frames (here a tone).
    fn vag(frames: usize) -> Vec<u8> {
        let mut v = b"VAGp".to_vec();
        v.extend(0x20u32.to_be_bytes());
        v.extend(0u32.to_be_bytes());
        v.extend(((frames * 16) as u32).to_be_bytes());
        v.extend(22_050u32.to_be_bytes());
        v.resize(0x20, 0);
        v.extend(b"song");
        v.resize(0x30, 0);
        for i in 0..frames {
            // Shift 0, no filter; nibbles alternating up and down.
            v.push(0);
            v.push(if i + 1 == frames { 1 } else { 0 });
            v.extend([0x77u8; 7]);
            v.extend([0x99u8; 7]);
        }
        v
    }

    #[test]
    fn disc_images_open_as_folders() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let iso = crate::image::iso9660::build::image(&[("SOUND/BGM.VAG", &vag(400), 0)]);
        std::fs::write(d.join("game.iso"), &iso).unwrap();
        let opts = DecodeOptions::default();
        let top = list(&Node::Dir(d.into()), false, &opts).unwrap();
        assert_eq!(top[0].kind, EntryKind::Archive);
        let node = resolve(&d.join("game.iso/SOUND")).unwrap();
        let songs = list(&node, false, &opts).unwrap();
        assert_eq!(songs.len(), 1);
        assert_eq!(songs[0].kind, EntryKind::Audio);
        let t = songs[0].track.clone().unwrap();
        let mut dec = decode::open_decoder(&t, &opts).unwrap();
        let mut buf = vec![0f32; 2000];
        assert!(dec.read(&mut buf).unwrap() > 0);
        assert!(buf.iter().any(|&s| s != 0.0));

        // A CUE's data track: its files in a folder after its tracks.
        let mut bin = iso.clone();
        bin.extend(vec![0u8; 2352 * 2]);
        std::fs::write(d.join("cd.bin"), &bin).unwrap();
        std::fs::write(
            d.join("cd.cue"),
            format!(
                "FILE \"cd.bin\" BINARY\n TRACK 01 MODE1/2048\n  INDEX 01 00:00:00\n\
                 TRACK 02 AUDIO\n  INDEX 01 00:{:02}:{:02}\n",
                iso.len() / 2048 / 75,
                iso.len() / 2048 % 75
            ),
        )
        .unwrap();
        let cue = d.join("cd.cue");
        let tracks = list(&Node::Tracks(Location::Fs(cue.clone())), false, &opts).unwrap();
        let names: Vec<_> = tracks.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["02", "Files"]);
        let files = resolve(&tracks[1].vpath).unwrap();
        assert_eq!(
            files,
            Node::ArchiveDir {
                archive: cue.clone(),
                dir: "Files".into()
            }
        );
        assert_eq!(
            files.parent(),
            Some(Node::Tracks(Location::Fs(cue.clone())))
        );
        let inner = list(&resolve(&cue.join("Files/SOUND")).unwrap(), false, &opts).unwrap();
        assert_eq!(inner[0].name, "BGM.VAG");
    }

    #[test]
    fn cd_images_list_their_tracks() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::write(d.join("game.bin"), vec![0u8; 2352 * 4]).unwrap();
        std::fs::write(
            d.join("game.cue"),
            "FILE \"game.bin\" BINARY\n TRACK 01 MODE1/2352\n  INDEX 01 00:00:00\n\
             TRACK 02 AUDIO\n  INDEX 01 00:00:01\n TRACK 03 AUDIO\n  INDEX 01 00:00:03\n",
        )
        .unwrap();
        let opts = DecodeOptions::default();
        let names = |all| -> Vec<String> {
            list(&Node::Dir(d.into()), all, &opts)
                .unwrap()
                .into_iter()
                .map(|e| e.name)
                .collect()
        };
        // The BIN is the CUE's: only shown when every file is.
        assert_eq!(names(false), ["game.cue"]);
        assert_eq!(names(true), ["game.bin", "game.cue"]);
        let tracks = list(
            &Node::Tracks(Location::Fs(d.join("game.cue"))),
            false,
            &opts,
        )
        .unwrap();
        let names: Vec<_> = tracks.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["02", "03"]);
        assert_eq!(tracks[1].track.as_ref().unwrap().sub, Some(2));
    }

    #[test]
    fn natural_order() {
        let mut v = vec!["Track 10", "track 2", "Track 1", "Alpha", "track 02b"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            v,
            vec!["Alpha", "Track 1", "track 2", "track 02b", "Track 10"]
        );
    }

    #[test]
    fn filter() {
        assert!(matches_filter("Mega Man 2 - Wily.nsfe", "mega wily"));
        assert!(!matches_filter("Mega Man 2", "zelda"));
        assert!(matches_filter("anything", "  "));
    }

    #[test]
    fn resolving_through_archives() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub/a.flac"), b"x").unwrap();
        std::fs::write(dir.path().join("notes.txt"), b"x").unwrap();
        let z = dir.path().join("pack.zip");
        {
            let mut w = zip::ZipWriter::new(std::fs::File::create(&z).unwrap());
            let o = zip::write::SimpleFileOptions::default();
            w.start_file("Game/song.nsf", o).unwrap();
            w.write_all(b"NESM").unwrap();
            w.finish().unwrap();
        }
        assert_eq!(resolve(dir.path()).unwrap(), Node::Dir(dir.path().into()));
        assert_eq!(
            resolve(&z).unwrap(),
            Node::ArchiveDir {
                archive: z.clone(),
                dir: String::new()
            }
        );
        assert_eq!(
            resolve(&z.join("Game")).unwrap(),
            Node::ArchiveDir {
                archive: z.clone(),
                dir: "Game".into()
            }
        );
        assert_eq!(
            resolve(&z.join("Game/song.nsf")).unwrap(),
            Node::Tracks(Location::Archive {
                archive: z.clone(),
                entry: "Game/song.nsf".into()
            })
        );
        assert!(resolve(&z.join("nope")).is_err());
        let up = Node::ArchiveDir {
            archive: z.clone(),
            dir: "Game".into(),
        }
        .parent()
        .unwrap();
        assert_eq!(
            up,
            Node::ArchiveDir {
                archive: z.clone(),
                dir: String::new()
            }
        );
        assert_eq!(up.parent().unwrap(), Node::Dir(dir.path().into()));

        let opts = DecodeOptions::default();
        let names: Vec<_> = list(&Node::Dir(dir.path().into()), false, &opts)
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, vec!["pack.zip", "sub"]);
        let all = list(&Node::Dir(dir.path().into()), true, &opts).unwrap();
        assert_eq!(all.len(), 3);
        let inside = list(
            &Node::ArchiveDir {
                archive: z.clone(),
                dir: "Game".into(),
            },
            false,
            &opts,
        )
        .unwrap();
        assert_eq!(inside[0].kind, EntryKind::Audio);
        assert!(inside[0].may_hold_tracks);
        let loc = inside[0].track.as_ref().unwrap().loc.clone();
        assert_eq!(&**loc.read().unwrap(), b"NESM");
    }
}
