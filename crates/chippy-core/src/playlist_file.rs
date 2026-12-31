//! Playlist files: M3U, M3U8 (extended or plain), PLS, XSPF and Windows
//! Media Player's WPL. Opened, a playlist lists the tracks it names, in its
//! order, like a folder of them.
//!
//! Entries are paths relative to the playlist's folder, absolute paths or
//! `file://` URLs; they may run into archives and multi-track files as any
//! virtual path does. Internet streams (`http://`...) are left out: Chippy
//! plays files. A playlist inside an archive finds its tracks in the archive.

use anyhow::{bail, Result};
use std::path::{Component, Path, PathBuf};

use crate::decode::wsr::decode_text;
use crate::files;
use crate::formats::{self, FileKind};
use crate::vfs::{self, Location, Node, TrackRef};

/// One line of a playlist, as written.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    /// The path or URL.
    pub target: String,
    /// The title the playlist gives it (`#EXTINF`, PLS `TitleN`).
    pub title: Option<String>,
    pub length_ms: Option<u64>,
}

/// One track of a playlist, found.
#[derive(Debug, Clone)]
pub struct Item {
    pub track: TrackRef,
    pub title: Option<String>,
    pub length_ms: Option<u64>,
}

/// Whether a file is a playlist, by its extension.
pub fn is_playlist(name: &str) -> bool {
    formats::kind_of(name) == FileKind::Playlist
}

/// The lines of a playlist's text: PLS when it says `[playlist]` (or
/// `ext` is "pls"), XSPF or WPL when it is XML, M3U otherwise.
pub fn parse(text: &str, ext: &str) -> Vec<Line> {
    let text = text.trim_start_matches('\u{feff}');
    let first = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if ext == "pls" || first.eq_ignore_ascii_case("[playlist]") {
        parse_pls(text)
    } else if matches!(ext, "xspf" | "wpl") || first.starts_with('<') {
        parse_xml(text)
    } else {
        parse_m3u(text)
    }
}

fn parse_m3u(text: &str) -> Vec<Line> {
    let mut out = Vec::new();
    let (mut title, mut length_ms) = (None, None);
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(info) = line.strip_prefix("#EXTINF:") {
            // #EXTINF:<seconds>[ key="value"...],<title>
            let (head, t) = info.split_once(',').unwrap_or((info, ""));
            let secs = head.split_whitespace().next().unwrap_or("");
            length_ms = secs
                .parse::<f64>()
                .ok()
                .filter(|&s| s > 0.0)
                .map(|s| (s * 1000.0) as u64);
            let t = t.trim();
            title = (!t.is_empty()).then(|| t.to_string());
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        // Game music M3Us: "game.nsf::NSF,3,Title,..."; the file is what
        // can be played from here.
        let target = match line.split_once("::") {
            Some((file, _)) if !has_scheme(line) => file.trim(),
            _ => line,
        };
        out.push(Line {
            target: target.to_string(),
            title: title.take(),
            length_ms: length_ms.take(),
        });
    }
    out
}

fn parse_pls(text: &str) -> Vec<Line> {
    use std::collections::BTreeMap;
    let mut items: BTreeMap<u32, Line> = BTreeMap::new();
    for line in text.lines() {
        let Some((key, value)) = line.trim().split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        let split = key.find(|c: char| c.is_ascii_digit()).unwrap_or(key.len());
        let (field, n) = key.split_at(split);
        let Ok(n) = n.parse::<u32>() else { continue };
        let item = items.entry(n).or_insert_with(|| Line {
            target: String::new(),
            title: None,
            length_ms: None,
        });
        match field {
            "file" => item.target = value.to_string(),
            "title" if !value.is_empty() => item.title = Some(value.to_string()),
            "length" => {
                item.length_ms = value
                    .parse::<f64>()
                    .ok()
                    .filter(|&s| s > 0.0)
                    .map(|s| (s * 1000.0) as u64)
            }
            _ => {}
        }
    }
    items
        .into_values()
        .filter(|l| !l.target.is_empty())
        .collect()
}

/// XSPF (`<track><location>`, with `<title>`, `<creator>` and `<duration>`
/// in ms) and WPL (`<media src="...">`, a SMIL document), told apart by
/// their elements rather than the extension.
fn parse_xml(text: &str) -> Vec<Line> {
    let opts = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    let doc = match roxmltree::Document::parse_with_options(text, opts) {
        Ok(d) => d,
        Err(e) => {
            log::debug!("playlist: not XML: {e}");
            return Vec::new();
        }
    };
    let named = |n: &roxmltree::Node, name: &str| {
        n.is_element() && n.tag_name().name().eq_ignore_ascii_case(name)
    };
    let child_text = |n: &roxmltree::Node, name: &str| {
        n.children()
            .find(|c| named(c, name))
            .and_then(|c| c.text())
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
    };
    let mut out = Vec::new();
    for n in doc.descendants() {
        if named(&n, "track") {
            // XSPF: the first location Chippy can use (a track may list
            // several, a stream and a file, say).
            let locations: Vec<String> = n
                .children()
                .filter(|c| named(c, "location"))
                .filter_map(|c| c.text())
                .map(|t| xspf_location(t.trim()))
                .filter(|t| !t.is_empty())
                .collect();
            let Some(target) = locations
                .iter()
                .find(|t| local_path(t).is_some())
                .or(locations.first())
            else {
                continue;
            };
            let title = match (child_text(&n, "creator"), child_text(&n, "title")) {
                (Some(a), Some(t)) => Some(format!("{a} - {t}")),
                (_, t) => t,
            };
            out.push(Line {
                target: target.clone(),
                title,
                length_ms: child_text(&n, "duration")
                    .and_then(|d| d.parse::<u64>().ok())
                    .filter(|&d| d > 0),
            });
        } else if named(&n, "media") {
            // WPL (and other SMIL playlists)
            if let Some(src) = n.attribute("src").map(str::trim).filter(|s| !s.is_empty()) {
                out.push(Line {
                    target: src.to_string(),
                    title: None,
                    length_ms: None,
                });
            }
        }
    }
    out
}

/// An XSPF location is a URI: a relative one ("My%20Song.mp3") is a path
/// once its escapes are decoded; absolute ones are decoded later, by
/// [`local_path`].
fn xspf_location(loc: &str) -> String {
    if has_scheme(loc) {
        loc.to_string()
    } else {
        percent_decode(loc)
    }
}

/// Whether `s` starts with a URL scheme ("http://", "file://"); a drive
/// letter ("C:\") is not one.
fn has_scheme(s: &str) -> bool {
    match s.find("://") {
        Some(i) if i >= 2 => s[..i]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')),
        _ => false,
    }
}

/// Decodes `%xx` escapes (as UTF-8).
pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        // (By bytes: what follows a % may be part of a character.)
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = |c: u8| (c as char).to_digit(16);
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The local path a line names, if it names one: `file://` URLs become
/// paths, other URLs (streams) give `None`.
fn local_path(target: &str) -> Option<String> {
    if !has_scheme(target) {
        return Some(target.replace('\\', "/"));
    }
    let (scheme, rest) = target.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("file") {
        return None;
    }
    // file:///path, file://localhost/path; Windows: file:///C:/path.
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let path = percent_decode(rest);
    let b = path.as_bytes();
    if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
        return Some(path[1..].to_string());
    }
    Some(path)
}

/// Whether a path is absolute here or as written on Windows ("C:/...",
/// "//server/...").
fn is_absolute(p: &str) -> bool {
    let b = p.as_bytes();
    p.starts_with('/') || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
}

/// `p` with its "." and ".." taken out (without asking the disk).
fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            c => out.push(c.as_os_str()),
        }
    }
    out
}

/// The tracks a playlist names, in its order: those Chippy can find and
/// play. Playlists naming other playlists are opened too (a few deep).
pub fn read(loc: &Location) -> Result<Vec<Item>> {
    let mut out = Vec::new();
    read_into(loc, 0, &mut out)?;
    Ok(out)
}

fn read_into(loc: &Location, depth: u32, out: &mut Vec<Item>) -> Result<()> {
    let data = loc.read()?;
    if data.len() > 16 << 20 {
        bail!("{} is too big for a playlist", loc.name());
    }
    for line in parse(&decode_text(&data), &loc.extension()) {
        let Some(target) = find(loc, &line.target) else {
            log::debug!("{}: not found: {}", loc.name(), line.target);
            continue;
        };
        match target.kind() {
            FileKind::Audio(_) => out.push(Item {
                track: TrackRef::file(target),
                title: line.title,
                length_ms: line.length_ms,
            }),
            FileKind::Playlist if depth < 4 && target != *loc => {
                let _ = read_into(&target, depth + 1, out);
            }
            _ => log::debug!("{}: not music: {}", loc.name(), line.target),
        }
    }
    Ok(())
}

/// The file a playlist line names.
fn find(playlist: &Location, target: &str) -> Option<Location> {
    let path = local_path(target.trim())?;
    if path.is_empty() {
        return None;
    }
    let file_of = |vpath: &Path| {
        let vpath = normalize(vpath);
        let vpath = fix_case(&vpath).unwrap_or(vpath);
        match vfs::resolve(&vpath) {
            Ok(Node::Tracks(l)) => Some(l),
            _ => None,
        }
    };
    if is_absolute(&path) {
        return file_of(Path::new(&path));
    }
    // Beside the playlist (ignoring letter case when it must), else as a
    // path running into an archive or multi-track file.
    if !path.contains("..") {
        if let Some(l) = playlist.sibling(&path) {
            return Some(l);
        }
    }
    let dir = playlist.parent_node().vpath();
    file_of(&dir.join(&path))
}

/// `p` as the disk spells it, when only letter case differs (playlists
/// made on Windows); as far as the disk goes, the rest (into an archive)
/// left as it is.
fn fix_case(p: &Path) -> Option<PathBuf> {
    if files::exists(p) {
        return None;
    }
    let mut out = PathBuf::new();
    let mut comps = p.components();
    for c in comps.by_ref() {
        let Component::Normal(name) = c else {
            out.push(c.as_os_str());
            continue;
        };
        let exact = out.join(name);
        if files::exists(&exact) {
            out = exact;
            if files::is_file(&out) {
                break;
            }
            continue;
        }
        let want = name.to_string_lossy().to_lowercase();
        let found = files::read_dir(&out)
            .ok()?
            .into_iter()
            .find(|e| e.name().to_lowercase() == want)?;
        out = found.path();
        if files::is_file(&out) {
            break;
        }
    }
    out.extend(comps);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_escapes() {
        assert_eq!(percent_decode("a%20b%C3%A9"), "a bé");
        // A % before a character of several bytes, or at the end, is kept
        // as it is (this one panicked, found by fuzzing).
        assert_eq!(percent_decode("x%é1"), "x%é1");
        assert_eq!(percent_decode("%2"), "%2");
    }

    #[test]
    fn extended_m3u() {
        let l = parse(
            "#EXTM3U\n#EXTINF:123,Artist - Song\nmusic/a.mp3\n\n# a comment\nb.flac\n\
             #EXTINF:-1 tvg-id=\"x\",Radio\nhttp://example.com/stream\n",
            "m3u",
        );
        assert_eq!(l.len(), 3);
        assert_eq!(l[0].target, "music/a.mp3");
        assert_eq!(l[0].title.as_deref(), Some("Artist - Song"));
        assert_eq!(l[0].length_ms, Some(123_000));
        assert_eq!(l[1].title, None);
        assert_eq!(l[2].length_ms, None);
        assert_eq!(l[2].title.as_deref(), Some("Radio"));
    }

    #[test]
    fn game_music_m3u() {
        let l = parse("game.nsf::NSF,3,Boss,1:30,,5\n", "m3u");
        assert_eq!(l[0].target, "game.nsf");
    }

    #[test]
    fn pls() {
        let l = parse(
            "[playlist]\nFile2=two.ogg\nTitle2=Two\nFile1=C:\\Music\\one.mp3\nLength1=-1\n\
             NumberOfEntries=2\nVersion=2\n",
            "pls",
        );
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].target, "C:\\Music\\one.mp3");
        assert_eq!(l[0].length_ms, None);
        assert_eq!(l[1].title.as_deref(), Some("Two"));
    }

    #[test]
    fn xspf() {
        let l = parse(
            "\u{feff}<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <playlist version=\"1\" xmlns=\"http://xspf.org/ns/0/\">\n\
             <title>Mix</title><trackList>\n\
             <track><location>http://example.com/a.ogg</location>\
             <location>file:///home/me/A%20%26%20B.ogg</location>\
             <creator>Band</creator><title>A &amp; B</title><duration>61500</duration></track>\n\
             <track><location>sub/My%20Song.mp3</location></track>\n\
             <track><title>No location</title></track>\n\
             </trackList></playlist>\n",
            "xspf",
        );
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].target, "file:///home/me/A%20%26%20B.ogg");
        assert_eq!(
            local_path(&l[0].target).as_deref(),
            Some("/home/me/A & B.ogg")
        );
        assert_eq!(l[0].title.as_deref(), Some("Band - A & B"));
        assert_eq!(l[0].length_ms, Some(61_500));
        assert_eq!(l[1].target, "sub/My Song.mp3");
        assert_eq!(l[1].title, None);
    }

    #[test]
    fn wpl() {
        let l = parse(
            "<?wpl version=\"1.0\"?>\r\n<smil>\r\n<head><title>Mix</title></head>\r\n\
             <body><seq>\r\n<media src=\"..\\Music\\Tom &amp; Jerry.wma\" tid=\"{1}\"/>\r\n\
             <media src=\"C:\\Music\\b.mp3\"/>\r\n</seq></body></smil>\r\n",
            "wpl",
        );
        let targets: Vec<&str> = l.iter().map(|l| l.target.as_str()).collect();
        assert_eq!(targets, ["..\\Music\\Tom & Jerry.wma", "C:\\Music\\b.mp3"]);
        assert_eq!(
            local_path(targets[0]).as_deref(),
            Some("../Music/Tom & Jerry.wma")
        );
    }

    #[test]
    fn paths_and_urls() {
        assert_eq!(local_path("a\\b.mp3").as_deref(), Some("a/b.mp3"));
        assert_eq!(
            local_path("file:///home/me/My%20Song.mp3").as_deref(),
            Some("/home/me/My Song.mp3")
        );
        assert_eq!(
            local_path("file://localhost/x.mp3").as_deref(),
            Some("/x.mp3")
        );
        assert_eq!(
            local_path("file:///C:/Music/a.mp3").as_deref(),
            Some("C:/Music/a.mp3")
        );
        assert_eq!(local_path("https://example.com/a.mp3"), None);
        assert_eq!(local_path("C:\\a.mp3").as_deref(), Some("C:/a.mp3"));
        assert!(is_absolute("C:/a.mp3") && is_absolute("/a") && !is_absolute("a/b"));
        assert_eq!(
            normalize(Path::new("/a/b/../c/./d")),
            PathBuf::from("/a/c/d")
        );
    }

    #[test]
    fn reads_tracks_beside_and_below() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::create_dir(d.join("Sub")).unwrap();
        std::fs::write(d.join("Sub/One.mp3"), b"x").unwrap();
        std::fs::write(d.join("two.flac"), b"x").unwrap();
        std::fs::write(d.join("notes.txt"), b"x").unwrap();
        std::fs::write(
            d.join("list.m3u8"),
            format!(
                "#EXTM3U\n#EXTINF:5,First\nsub/one.mp3\nmissing.mp3\nnotes.txt\n{}\nhttp://x/y.mp3\ninner.pls\n",
                d.join("two.flac").display()
            ),
        )
        .unwrap();
        std::fs::write(
            d.join("inner.pls"),
            "[playlist]\nFile1=SUB/one.MP3\nFile2=Sub/../inner.xspf\n",
        )
        .unwrap();
        std::fs::write(
            d.join("inner.xspf"),
            "<playlist xmlns=\"http://xspf.org/ns/0/\"><trackList><track><location>two.flac</location></track></trackList></playlist>",
        )
        .unwrap();
        let items = read(&Location::Fs(d.join("list.m3u8"))).unwrap();
        let names: Vec<String> = items.iter().map(|i| i.track.loc.name()).collect();
        assert_eq!(names, ["One.mp3", "two.flac", "One.mp3", "two.flac"]);
        assert_eq!(items[0].title.as_deref(), Some("First"));
        assert_eq!(items[0].length_ms, Some(5000));
    }
}
