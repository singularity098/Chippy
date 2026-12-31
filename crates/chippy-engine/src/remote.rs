//! Opening a file by its web address: it is downloaded whole, then played
//! like any other, so everything Chippy plays (and archives) works, and
//! seeks. An address that is a page, not a file, goes to yt-dlp (`ytdlp.rs`).
//!
//! Music, a page's sound included, is only ever held in memory, for as long
//! as the app wants it ([`release`]). Archives and disc images, which are
//! read as files, are kept beside the settings, for the last session's
//! playlist to find them again; the oldest go once they take up much room.

use crate::ytdlp;
use anyhow::{bail, Context, Result};
use chippy_core::archive;
use chippy_core::formats::{self, FileKind};
use chippy_core::image;
use chippy_core::playlist_file::percent_decode;
use chippy_core::vfs::{Location, Node};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The biggest archive or disc image downloaded.
const MAX_FILE: u64 = 2 << 30;
/// The biggest music file held in memory. (Hours of it; a phone has less to
/// spare.)
const MAX_HELD: u64 = if cfg!(target_os = "android") {
    512 << 20
} else {
    formats::MAX_READ
};
/// Room for the downloads kept; the oldest beyond it go.
const MAX_KEPT: u64 = 1 << 30;

/// Where downloads are kept.
fn dir() -> PathBuf {
    chippy_core::settings::config_dir().join("remote")
}

/// Whether a path is a download's.
pub fn is_download(p: &Path) -> bool {
    p.starts_with(dir())
}

/// Lets go of the music held in memory that is neither in the
/// playlist nor open in the browser.
pub fn release<'a>(playlist: impl Iterator<Item = &'a Location> + Clone, open: Option<&Node>) {
    archive::release(|held| {
        let is = |l: &Location| matches!(l, Location::Archive { archive, .. } if archive == held);
        open.is_some_and(|n| n.vpath().starts_with(held)) || playlist.clone().any(is)
    });
}

/// What a download is at.
#[derive(Debug, Clone, PartialEq)]
pub enum Stage {
    /// Asking the server (this one) what it has.
    Opening(String),
    /// Getting yt-dlp, the first time.
    Preparing,
    /// Getting a newer one.
    Renewing,
    /// yt-dlp looks at the page (of this site).
    Looking(String),
    Downloading(String),
}

impl std::fmt::Display for Stage {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Stage::Opening(host) => write!(f, "Opening {host}"),
            Stage::Preparing => f.write_str("Getting yt-dlp ready"),
            Stage::Renewing => f.write_str("Getting a newer yt-dlp"),
            Stage::Looking(host) => write!(f, "Looking for music on {host}"),
            Stage::Downloading(name) => write!(f, "Downloading {name}"),
        }
    }
}

/// A download going on; dropping it calls it off.
pub struct Fetch {
    url: String,
    shared: Arc<Progress>,
    rx: crossbeam_channel::Receiver<Result<Got>>,
}

#[derive(Debug)]
enum Got {
    File(PathBuf),
    Music(Music),
}

/// Music downloaded into memory.
#[derive(Debug, Default)]
pub(crate) struct Music {
    pub name: String,
    pub data: Vec<u8>,
}

impl Music {
    /// Adds what came next, up to `max` bytes in all.
    pub fn add(&mut self, piece: &[u8], max: u64) -> Result<()> {
        if (self.data.len() + piece.len()) as u64 > max {
            return Err(too_big(max));
        }
        // (Memory that isn't there is an error, not the end of Chippy.)
        if self.data.try_reserve(piece.len()).is_err() {
            bail!("There is not enough memory for it");
        }
        self.data.extend_from_slice(piece);
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Progress {
    pub cancel: AtomicBool,
    pub done: AtomicU64,
    /// 0 when the server doesn't say.
    pub total: AtomicU64,
    stage: Mutex<Option<Stage>>,
}

impl Progress {
    /// The next thing it is at, nothing of which is done yet.
    pub fn stage(&self, s: Stage) {
        self.done.store(0, Ordering::Relaxed);
        self.total.store(0, Ordering::Relaxed);
        *self.stage.lock().unwrap() = Some(s);
    }
}

impl Drop for Fetch {
    fn drop(&mut self) {
        self.shared.cancel.store(true, Ordering::Relaxed);
    }
}

impl Fetch {
    /// Starts downloading what a typed address points at. The files `keep`
    /// (the playlist's) are not cleared away to make room. `cookies`: the
    /// text of a cookies.txt, for a site one has to be signed in to.
    pub fn start(address: &str, cookies: Option<&str>, keep: Vec<PathBuf>) -> Result<Fetch> {
        let url = tidy(address)?;
        let cookies = cookies.map(ytdlp::read_cookies).transpose()?;
        let shared = Arc::new(Progress::default());
        let (tx, rx) = crossbeam_channel::bounded(1);
        shared.stage(Stage::Opening(host(&url).to_string()));
        let progress = shared.clone();
        let at = url.clone();
        std::thread::Builder::new()
            .name("open-url".into())
            .spawn(move || {
                crate::background_thread();
                let dir = dir();
                let mut result = fetch(&url, &dir, &progress);
                let ask = |n: &NoFile| !n.kept_back || cookies.is_some();
                if let Some(n) = result.as_ref().err().and_then(|e| e.downcast_ref()) {
                    if ask(n) {
                        log::info!("{url}: {n}; asking yt-dlp");
                        result = ytdlp::fetch(&url, cookies.as_deref(), MAX_HELD, &progress)
                            .map(Got::Music);
                    }
                }
                if let Ok(Got::File(path)) = &result {
                    let mut keep = keep;
                    keep.push(path.clone());
                    clear_old(&dir, &keep, MAX_KEPT);
                }
                let _ = tx.send(result);
            })?;
        Ok(Fetch {
            url: at,
            shared,
            rx,
        })
    }

    /// What it is at, to show.
    pub fn stage(&self) -> Stage {
        let s = self.shared.stage.lock().unwrap().clone();
        s.unwrap_or(Stage::Preparing)
    }

    /// How much has come (0..1), if the server says how much there is.
    pub fn progress(&self) -> Option<f32> {
        let total = self.shared.total.load(Ordering::Relaxed);
        let done = self.shared.done.load(Ordering::Relaxed);
        (total > 0).then(|| (done as f32 / total as f32).min(1.0))
    }

    /// The file, or why there is none, once it is over. Music is
    /// held in memory from now on, until [`release`] finds it unwanted.
    pub fn finished(&self) -> Option<Result<Location>> {
        match self.rx.try_recv() {
            Ok(r) => Some(r.map(|got| match got {
                Got::File(p) => Location::Fs(p),
                Got::Music(m) => archive::hold(&self.url, &m.name, m.data),
            })),
            Err(crossbeam_channel::TryRecvError::Empty) => None,
            Err(_) => Some(Err(anyhow::anyhow!("the download failed"))),
        }
    }
}

/// The address is no file, or its server gives none: yt-dlp may know what
/// to do with it.
#[derive(Debug)]
struct NoFile {
    why: String,
    /// It is a file, though: yt-dlp can only help with the cookies.
    kept_back: bool,
}

impl std::fmt::Display for NoFile {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}

impl std::error::Error for NoFile {}

fn no_file(why: &str) -> NoFile {
    NoFile {
        why: why.into(),
        kept_back: false,
    }
}

pub(crate) fn too_big(max: u64) -> anyhow::Error {
    anyhow::anyhow!("The file is too big (over {})", formats::size_text(max))
}

/// A typed address as a URL: `https://` unless it says otherwise, no
/// fragment, and spaces and accents escaped.
fn tidy(address: &str) -> Result<String> {
    let a = address.trim();
    let a = a.split('#').next().unwrap_or(a);
    let url = match a.split_once("://") {
        Some((s, rest)) if s.eq_ignore_ascii_case("http") || s.eq_ignore_ascii_case("https") => {
            format!("{}://{rest}", s.to_ascii_lowercase())
        }
        Some((s, _)) => bail!("Only http and https addresses can be opened, not {s}"),
        None => format!("https://{a}"),
    };
    if host(&url).is_empty() || host(&url).contains(char::is_whitespace) {
        bail!("That is not a web address");
    }
    let mut out = String::with_capacity(url.len());
    for b in url.bytes() {
        if b.is_ascii_graphic() && !b"\"<>\\^`{|}".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    Ok(out)
}

pub(crate) fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split(['/', '?']).next().unwrap_or("");
    authority.rsplit('@').next().unwrap_or(authority)
}

/// The file's name at the end of a URL's path.
fn name_in_url(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let path = rest.split('?').next()?.split_once('/')?.1;
    clean_name(&percent_decode(path.rsplit('/').next()?))
}

/// The name a `Content-Disposition` header gives.
fn name_in_header(h: &str) -> Option<String> {
    let mut plain = None;
    for part in h.split(';').skip(1) {
        let Some((k, v)) = part.split_once('=') else {
            continue;
        };
        let v = v.trim().trim_matches('"');
        match k.trim().to_ascii_lowercase().as_str() {
            // UTF-8''My%20Song.mp3
            "filename*" => {
                if let Some(n) = v.splitn(3, '\'').nth(2) {
                    return clean_name(&percent_decode(n));
                }
            }
            "filename" => plain = clean_name(v),
            _ => {}
        }
    }
    plain
}

/// A name fit for a file on any system, never a path.
pub(crate) fn clean_name(n: &str) -> Option<String> {
    let n = n.rsplit(['/', '\\']).next().unwrap_or(n);
    let n: String = n
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let n = n.trim().trim_end_matches('.').trim_start_matches('.');
    // (Room for an extension; file systems stop at 255 bytes.)
    let (stem, ext) = match n.rfind('.') {
        Some(i) if n.len() - i <= 12 => n.split_at(i),
        _ => (n, ""),
    };
    let mut end = stem.len().min(180);
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    let n = format!("{}{ext}", &stem[..end]);
    (!n.is_empty()).then_some(n)
}

/// The extension of a kind of content, for one neither the name nor the
/// first bytes tell.
fn ext_of_type(content_type: &str) -> Option<&'static str> {
    let t = content_type.split(';').next()?.trim().to_ascii_lowercase();
    Some(match t.as_str() {
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/ogg" | "application/ogg" => "ogg",
        "audio/opus" => "opus",
        "audio/mp4" | "audio/x-m4a" | "audio/m4a" => "m4a",
        "audio/aac" | "audio/aacp" => "aac",
        "audio/wav" | "audio/x-wav" | "audio/wave" | "audio/vnd.wave" => "wav",
        "audio/aiff" | "audio/x-aiff" => "aiff",
        "audio/webm" => "webm",
        "audio/x-ms-wma" => "wma",
        "audio/midi" | "audio/x-midi" | "audio/mid" => "mid",
        "application/zip" => "zip",
        "application/x-7z-compressed" => "7z",
        _ => return None,
    })
}

fn playable(name: &str) -> bool {
    matches!(
        formats::kind_of(name),
        FileKind::Audio(_) | FileKind::Archive(_) | FileKind::Playlist
    )
}

/// `name` with the extension of what the file is, if its own isn't one
/// Chippy knows (`download.php?id=5`).
fn name_for(name: String, head: &[u8], content_type: &str) -> Result<String> {
    // A stream in pieces (HLS), whose list is a playlist by its name only.
    if String::from_utf8_lossy(head).contains("#EXT-X-") {
        bail!(no_file("That is a stream in pieces"));
    }
    if playable(&name) && !is_page(head) {
        if formats::kind_of(&name) == FileKind::Playlist {
            bail!("That is a playlist: open the addresses in it one by one");
        }
        return Ok(name);
    }
    let ext = formats::sniff(head).or_else(|| ext_of_type(content_type));
    match ext {
        Some(e) if !is_page(head) => {
            let stem = formats::split_name(&name).0;
            Ok(format!("{stem}.{e}"))
        }
        _ if is_page(head) || content_type.starts_with("text/html") => {
            bail!(no_file("That address is a web page"))
        }
        _ => bail!("{name} is not a file Chippy can play"),
    }
}

fn is_page(head: &[u8]) -> bool {
    let text = String::from_utf8_lossy(&head[..head.len().min(256)]).to_ascii_lowercase();
    let text = text.trim_start_matches('\u{feff}').trim_start();
    text.starts_with("<!doctype html") || text.starts_with("<html")
}

/// The folder an address's download is kept in.
fn folder(root: &Path, url: &str) -> PathBuf {
    let id = Sha256::digest(url.as_bytes());
    let id: String = id.iter().take(8).map(|b| format!("{b:02x}")).collect();
    root.join(id)
}

/// The whole file already kept in a download's folder.
fn kept(dir: &Path) -> Option<PathBuf> {
    let files = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path());
    let mut files = files.filter(|p| p.extension().is_none_or(|e| e != "part"));
    files.next()
}

/// Whether a file is read as one on disk: an archive, or an image of a disc
/// or cartridge, which the browser opens as a folder.
fn needs_disk(name: &str) -> bool {
    matches!(formats::kind_of(name), FileKind::Archive(_)) || image::handles(Path::new(name))
}

/// Downloads a file: music into memory, what [`needs_disk`] below `root`.
fn fetch(url: &str, root: &Path, progress: &Progress) -> Result<Got> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .user_agent(concat!("chippy/", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    let mut response = match agent.get(url).call() {
        Ok(r) => r,
        Err(ureq::Error::StatusCode(404 | 410)) => bail!("There is nothing at that address"),
        // (Some sites show their pages to browsers only, but yt-dlp has ways.)
        Err(ureq::Error::StatusCode(c)) => bail!(NoFile {
            why: match c {
                401 | 403 => "The server doesn't allow it (sign-in?)".into(),
                c => format!("The server answered with error {c}"),
            },
            kept_back: name_in_url(url).is_some_and(|n| playable(&n)),
        }),
        Err(e) => return Err(e).context("Cannot reach it"),
    };
    let header = |n: &str| {
        let v = response.headers().get(n)?;
        Some(String::from_utf8_lossy(v.as_bytes()).into_owned())
    };
    // Internet radio: it never ends.
    if response
        .headers()
        .keys()
        .any(|k| k.as_str().starts_with("icy-"))
    {
        bail!("That is a live stream; Chippy opens only files");
    }
    let content_type = header("content-type").unwrap_or_default();
    let name = header("content-disposition")
        .and_then(|h| name_in_header(&h))
        .or_else(|| name_in_url(url))
        .unwrap_or_else(|| host(url).replace(':', "_"));
    // (None for a compressed answer, whose length isn't the file's.)
    let total = response.body().content_length().unwrap_or(0);
    if total > MAX_FILE {
        return Err(too_big(MAX_FILE));
    }

    let mut body = response
        .body_mut()
        .with_config()
        .limit(MAX_FILE + 1)
        .reader();
    // Enough of it to tell what it is, before the rest is fetched.
    let mut head = Vec::new();
    (&mut body)
        .take(formats::SNIFF_LEN as u64)
        .read_to_end(&mut head)
        .context("The download broke off")?;
    let name = name_for(name, &head, &content_type)?;
    if head.is_empty() {
        bail!("The file is empty");
    }
    progress.stage(Stage::Downloading(name.clone()));
    progress.total.store(total, Ordering::Relaxed);
    if needs_disk(&name) {
        return save(name, &head, body, total, &folder(root, url), progress).map(Got::File);
    }
    if total > MAX_HELD {
        return Err(too_big(MAX_HELD));
    }
    let mut music = Music {
        name,
        ..Music::default()
    };
    copy(&head, body, progress, |piece| music.add(piece, MAX_HELD))?;
    music.data.shrink_to_fit();
    Ok(Got::Music(music))
}

/// Hands `head`, then the rest of the download, to `out` in pieces.
fn copy(
    head: &[u8],
    mut body: impl Read,
    progress: &Progress,
    mut out: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    out(head)?;
    let mut done = head.len() as u64;
    let mut buf = vec![0u8; 128 * 1024];
    loop {
        progress.done.store(done, Ordering::Relaxed);
        if progress.cancel.load(Ordering::Relaxed) {
            bail!("cancelled");
        }
        let n = body.read(&mut buf).context("The download broke off")?;
        if n == 0 {
            return Ok(());
        }
        done += n as u64;
        if done > MAX_FILE {
            return Err(too_big(MAX_FILE));
        }
        out(&buf[..n])?;
    }
}

/// Downloads into the folder `dir`, unless it is there from before.
fn save(
    name: String,
    head: &[u8],
    body: impl Read,
    total: u64,
    dir: &Path,
    progress: &Progress,
) -> Result<PathBuf> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    // Downloaded before, and the same as far as can be told: played again.
    if let Some(p) = kept(dir) {
        if total > 0 && std::fs::metadata(&p).is_ok_and(|m| m.len() == total) {
            return Ok(p);
        }
    }
    // (A name of its own: one called off may still be writing.)
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
    let part = dir.join(format!("{}-{serial}.part", std::process::id()));
    let result = (|| {
        let mut out =
            std::fs::File::create(&part).with_context(|| format!("writing {}", part.display()))?;
        copy(head, body, progress, |piece| {
            out.write_all(piece).context("writing the download")
        })?;
        drop(out);
        if let Some(old) = kept(dir) {
            let _ = std::fs::remove_file(old);
        }
        let to = dir.join(name);
        std::fs::rename(&part, &to).with_context(|| format!("writing {}", to.display()))?;
        Ok(to)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
        // (Only if there is nothing else in it.)
        let _ = std::fs::remove_dir(dir);
    }
    result
}

/// Deletes the oldest downloads until the rest fit in `room` bytes, but
/// none that holds a file in `keep`.
fn clear_old(root: &Path, keep: &[PathBuf], room: u64) {
    let Ok(dirs) = std::fs::read_dir(root) else {
        return;
    };
    let mut all: Vec<(std::time::SystemTime, u64, PathBuf)> = dirs
        .flatten()
        .filter_map(|d| {
            let files = std::fs::read_dir(d.path()).ok()?.flatten();
            let size = files.filter_map(|f| f.metadata().ok()).map(|m| m.len());
            Some((d.metadata().ok()?.modified().ok()?, size.sum(), d.path()))
        })
        .collect();
    all.sort();
    let mut used: u64 = all.iter().map(|a| a.1).sum();
    for (_, size, dir) in all {
        if used <= room {
            break;
        }
        if !keep.iter().any(|k| k.starts_with(&dir)) && std::fs::remove_dir_all(&dir).is_ok() {
            used -= size;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// Serves one answer, `path` at its address.
    fn serve(path: &str, headers: &str, body: &[u8]) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/{path}", l.local_addr().unwrap());
        let mut answer = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n",
            body.len()
        )
        .into_bytes();
        answer.extend(body);
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let _ = s.read(&mut [0u8; 2048]);
            let _ = s.write_all(&answer);
        });
        url
    }

    fn get(root: &Path, path: &str, headers: &str, body: &[u8]) -> Result<String> {
        let url = tidy(&serve(path, headers, body)).unwrap();
        let (name, got) = match fetch(&url, root, &Progress::default())? {
            Got::Music(m) => (m.name, m.data),
            Got::File(p) => {
                assert!(p.starts_with(root));
                (Location::Fs(p.clone()).name(), std::fs::read(&p).unwrap())
            }
        };
        assert_eq!(got, body);
        Ok(name)
    }

    #[test]
    fn tidies_addresses() {
        assert_eq!(
            tidy(" a.org/x y.mp3#t=3 ").unwrap(),
            "https://a.org/x%20y.mp3"
        );
        assert_eq!(tidy("HTTP://a.org/%20é").unwrap(), "http://a.org/%20%C3%A9");
        for bad in ["", "ftp://a.org/x.mp3", "https:///x", "two words"] {
            assert!(tidy(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn names_are_never_paths() {
        assert_eq!(
            name_in_url("https://a.org/m/My%20Song.mp3?x=/y").unwrap(),
            "My Song.mp3"
        );
        assert_eq!(name_in_url("https://a.org/..%2F..%2Fetc").unwrap(), "etc");
        assert_eq!(name_in_url("https://a.org/%2e%2e"), None);
        assert_eq!(name_in_url("https://a.org"), None);
        assert_eq!(
            name_in_header("attachment; filename=\"a.mp3\"; filename*=UTF-8''b%C3%A9.mp3").unwrap(),
            "bé.mp3"
        );
        assert_eq!(
            name_in_header("attachment; filename=\"..\\x:y.ogg\"").unwrap(),
            "x_y.ogg"
        );
        assert!(clean_name(&"é".repeat(400)).unwrap().len() <= 200);
    }

    #[test]
    fn downloads_and_names_files() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        assert_eq!(get(d, "My%20Song.mp3", "", b"abc").unwrap(), "My Song.mp3");
        // Named by its first bytes, or its type.
        assert_eq!(
            get(d, "get.php?id=1", "", b"fLaC\0\0\0\x22").unwrap(),
            "get.flac"
        );
        let ogg = "Content-Type: audio/ogg\r\n";
        assert_eq!(get(d, "x", ogg, b"?").unwrap(), "x.ogg");
        let named = "Content-Disposition: attachment; filename=\"t.nsf\"\r\n";
        assert_eq!(get(d, "dl", named, b"NESM\x1a\x01").unwrap(), "t.nsf");
        // All of them in memory; only what is read as a file is one.
        let files = || std::fs::read_dir(d).unwrap().count();
        assert_eq!(files(), 0);
        assert_eq!(get(d, "nes.zip", "", b"PK\x03\x04").unwrap(), "nes.zip");
        assert_eq!(files(), 1);
        assert_eq!(get(d, "game.nds", "", b"rom").unwrap(), "game.nds");
        assert_eq!(files(), 2);
    }

    #[test]
    fn refuses_what_is_not_a_music_file() {
        let dir = tempfile::tempdir().unwrap();
        let why = |path: &str, headers: &str, body: &[u8]| {
            format!("{:#}", get(dir.path(), path, headers, body).unwrap_err())
        };
        assert!(why("song.mp3", "", b"<!DOCTYPE html><p>").contains("web page"));
        assert!(why("x.mp3", "icy-name: Radio\r\n", b"abc").contains("live stream"));
        assert!(why("x.m3u", "", b"http://a/b.mp3").contains("playlist"));
        assert!(why("x.m3u8", "", b"#EXTM3U\n#EXT-X-VERSION:3\n").contains("in pieces"));
        assert!(why("x.exe", "", b"MZ").contains("not a file"));
        assert!(why("x.mp3", "", b"").contains("empty"));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn music_in_memory_has_a_limit() {
        let mut m = Music::default();
        m.add(b"abc", 4).unwrap();
        assert!(m.add(b"de", 4).is_err());
        assert_eq!(m.data, b"abc");
    }

    #[test]
    fn a_call_off_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let p = Progress::default();
        p.cancel.store(true, Ordering::Relaxed);
        for name in ["a.mp3", "a.zip"] {
            assert!(fetch(&serve(name, "", b"abc"), dir.path(), &p).is_err());
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn makes_room_but_keeps_the_playlists() {
        let dir = tempfile::tempdir().unwrap();
        for n in ["a", "b", "c"] {
            std::fs::create_dir(dir.path().join(n)).unwrap();
            std::fs::write(dir.path().join(n).join("f.mp3"), [0; 10]).unwrap();
            std::thread::sleep(Duration::from_millis(20));
        }
        clear_old(dir.path(), &[dir.path().join("a/f.mp3")], 20);
        let left = |n: &str| dir.path().join(n).exists();
        assert!(left("a") && !left("b") && left("c"));
    }
}
