//! The sound of what a web page plays (a video, a song on a music site):
//! yt-dlp, which knows some thousand sites, finds and downloads it, only the
//! sound where the site has it apart. The sound comes through a pipe and stays
//! in memory: it is never a file.
//!
//! On the desktop yt-dlp and QuickJS (which it solves YouTube's puzzles
//! with) are downloaded the first time they are needed, and kept beside the
//! settings. Android runs no downloaded programs: there they are in the APK,
//! and the app says where ([`set_supply`]).

use crate::process;
use crate::remote::{self, Progress, Stage};
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime};

/// Only sound; else a small picture with it; else whatever has sound. (One
/// file always: there is no FFmpeg program here to join two.)
const FORMAT: &str = "ba/b[height<=480]/b/ba*";
/// Sites change often: when one fails and yt-dlp was last renewed longer ago
/// than this, a newer one is tried.
const STALE: Duration = Duration::from_secs(7 * 24 * 3600);

/// How to run yt-dlp.
#[derive(Debug, Clone, Default)]
pub struct Programs {
    pub program: PathBuf,
    /// What comes before its own arguments (the script, for Python).
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub qjs: Option<PathBuf>,
}

/// Where the programs come from, if not from here.
pub trait Supply: Send + Sync {
    /// Makes them ready (slow the first time), after fetching a newer yt-dlp
    /// if `renew`.
    fn programs(&self, renew: bool) -> Option<Programs>;
}

static SUPPLY: OnceLock<Box<dyn Supply>> = OnceLock::new();

pub fn set_supply(s: Box<dyn Supply>) {
    let _ = SUPPLY.set(s);
}

fn dir() -> PathBuf {
    chippy_core::settings::config_dir().join("yt-dlp")
}

/// Written when yt-dlp was last renewed.
fn stamp() -> PathBuf {
    dir().join("renewed")
}

fn stale() -> bool {
    let at = std::fs::metadata(stamp()).and_then(|m| m.modified());
    at.map_or(true, |t| {
        SystemTime::now()
            .duration_since(t)
            .is_ok_and(|age| age > STALE)
    })
}

/// The programs, fetched if they aren't here yet; `renew`: the newest.
fn programs(renew: bool, progress: &Progress) -> Result<Programs> {
    // One at a time: a call-off may be followed by another try at once.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    std::fs::create_dir_all(dir()).with_context(|| format!("creating {}", dir().display()))?;
    let Some(s) = SUPPLY.get() else {
        return own::programs(renew, progress);
    };
    progress.stage(if renew {
        Stage::Renewing
    } else {
        Stage::Preparing
    });
    let p = s.programs(renew).context("yt-dlp can't be made ready")?;
    if renew {
        std::fs::write(stamp(), "")?;
    }
    Ok(p)
}

/// The desktop's own copies.
#[cfg(any(
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ),
    all(windows, target_arch = "x86_64")
))]
mod own {
    use super::*;
    use crate::download;

    const LATEST: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download";
    const QJS: &str = "https://github.com/quickjs-ng/quickjs/releases/download/v0.19.0";
    /// (yt-dlp as released, QuickJS as released, and its checksum.)
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    const NAMES: (&str, &str, &str) = (
        "yt-dlp_linux",
        "qjs-linux-x86_64",
        "a3ccc5e977de30b9441a9100fa07479f2e307330d9df6cd62dec0ea7e14393cb",
    );
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    const NAMES: (&str, &str, &str) = (
        "yt-dlp_linux_aarch64",
        "qjs-linux-aarch64",
        "c2169b136a273bd2663285eced4f6a192ed2d1786bc29e3e24b723dbd4ddbf12",
    );
    #[cfg(all(windows, target_arch = "x86_64"))]
    const NAMES: (&str, &str, &str) = (
        "yt-dlp.exe",
        "qjs-windows-x86_64.exe",
        "b1315b129faab4fd7fa466946289f33446917476e86cbb5ad523124318e6628c",
    );
    const MAX: u64 = 200 << 20;

    pub fn programs(renew: bool, progress: &Progress) -> Result<Programs> {
        let exe = std::env::consts::EXE_SUFFIX;
        let ytdlp = dir().join(format!("yt-dlp{exe}"));
        // (Its version in its name: a later Chippy may bring another.)
        let qjs = dir().join(format!("qjs-0.19.0{exe}"));
        if !qjs.is_file() {
            progress.stage(Stage::Preparing);
            get(&format!("{QJS}/{}", NAMES.1), NAMES.2, &qjs, progress)
                .context("Cannot get QuickJS, which yt-dlp needs")?;
        }
        if renew || !ytdlp.is_file() {
            progress.stage(if ytdlp.is_file() {
                Stage::Renewing
            } else {
                Stage::Preparing
            });
            latest(&ytdlp, progress).context("Cannot get yt-dlp")?;
        }
        Ok(Programs {
            program: ytdlp,
            qjs: Some(qjs),
            ..Programs::default()
        })
    }

    /// Fetches the newest yt-dlp, unless that is the one here, checked
    /// against the checksum published with it.
    fn latest(to: &Path, progress: &Progress) -> Result<()> {
        let sums = download::agent()
            .get(format!("{LATEST}/SHA2-256SUMS"))
            .call()?
            .body_mut()
            .with_config()
            .limit(1 << 20)
            .read_to_string()?;
        let want = checksum(&sums, NAMES.0).context("the release has none for this system")?;
        let have = std::fs::read_to_string(stamp()).unwrap_or_default();
        if have != want || !to.is_file() {
            get(&format!("{LATEST}/{}", NAMES.0), want, to, progress)?;
        }
        std::fs::write(stamp(), want)?;
        Ok(())
    }

    pub(super) fn checksum<'a>(sums: &'a str, name: &str) -> Option<&'a str> {
        let of = |l: &'a str| l.split_once("  ").filter(|(_, n)| n.trim() == name);
        sums.lines().find_map(of).map(|(s, _)| s)
    }

    /// Downloads a program, there only once it can be run.
    fn get(url: &str, sha256: &str, to: &Path, progress: &Progress) -> Result<()> {
        let new = to.with_extension("new");
        progress.done.store(0, Ordering::Relaxed);
        download::fetch(url, MAX, sha256, &new, &progress.cancel, &mut |n, total| {
            progress.total.store(total, Ordering::Relaxed);
            progress.done.fetch_add(n, Ordering::Relaxed);
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755))?;
        }
        std::fs::rename(&new, to).with_context(|| format!("writing {}", to.display()))
    }
}

/// Where yt-dlp isn't released for: the system's, if it has one.
#[cfg(not(any(
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ),
    all(windows, target_arch = "x86_64")
)))]
mod own {
    use super::*;

    pub fn programs(_: bool, _: &Progress) -> Result<Programs> {
        Ok(Programs {
            program: "yt-dlp".into(),
            ..Programs::default()
        })
    }
}

/// A folder for one run's small files (cookies, what the page has), gone
/// with it.
struct Work(PathBuf);

/// Linux's folder in memory. (Android has none.)
const SHM: &str = "/dev/shm";

impl Work {
    fn new() -> Result<Work> {
        if cfg!(target_os = "linux") {
            if let Ok(w) = Work::within(Path::new(SHM), "chippy-") {
                return Ok(w);
            }
        }
        let root = dir().join("work");
        std::fs::create_dir_all(&root).with_context(|| format!("creating {}", root.display()))?;
        Work::within(&root, "")
    }

    fn within(root: &Path, prefix: &str) -> Result<Work> {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        // What a crash left behind (cookies, at worst).
        for d in std::fs::read_dir(root)?.flatten() {
            let ours = d.file_name().to_string_lossy().starts_with(prefix);
            let at = d.metadata().and_then(|m| m.modified());
            let old = at.is_ok_and(|t| {
                t.elapsed()
                    .is_ok_and(|e| e > Duration::from_secs(24 * 3600))
            });
            if ours && old {
                let _ = std::fs::remove_dir_all(d.path());
            }
        }
        let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        let nanos = nanos.map_or(0, |d| d.as_nanos());
        let d = root.join(format!("{prefix}{}-{serial}-{nanos:x}", std::process::id()));
        // (Others can write to the folder in memory: this one must be new,
        // and from the start nobody else's to read.)
        let mut b = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        b.create(&d)
            .with_context(|| format!("creating {}", d.display()))?;
        Ok(Work(d))
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Reads a cookies.txt, as far as telling that it is one.
pub(crate) fn read_cookies(text: &str) -> Result<String> {
    // Its lines are seven fields with tabs between.
    let ok = |l: &str| l.split('\t').count() >= 7;
    if !text.lines().any(ok) {
        bail!("That is not a cookies.txt (in the Netscape format)");
    }
    Ok(text.trim_start_matches('\u{feff}').to_string())
}

/// The sound of what a page plays.
pub(crate) struct Sound {
    pub name: String,
    pub data: Vec<u8>,
}

/// Downloads the sound of what the page `url` plays, of at most `max` bytes,
/// into memory. `cookies`: a cookies.txt's text.
pub(crate) fn fetch(
    url: &str,
    cookies: Option<&str>,
    max: u64,
    progress: &Progress,
) -> Result<Sound> {
    let p = programs(false, progress)?;
    let result = fetch_with(&p, url, cookies, max, progress);
    let failed = match &result {
        Err(e) => e.downcast_ref::<Failed>().is_some_and(|f| !f.known),
        Ok(_) => false,
    };
    if !failed || !stale() || progress.cancel.load(Ordering::Relaxed) {
        return result;
    }
    log::info!("yt-dlp failed; trying a newer one");
    match programs(true, progress) {
        Ok(p) => fetch_with(&p, url, cookies, max, progress),
        Err(e) => {
            log::warn!("yt-dlp can't be renewed: {e:#}");
            result
        }
    }
}

/// Why yt-dlp got nothing.
#[derive(Debug)]
struct Failed {
    text: String,
    /// A newer one wouldn't do better.
    known: bool,
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::error::Error for Failed {}

fn failure(errors: &str, cookies: bool) -> Failed {
    let line = errors.lines().rev().find(|l| l.starts_with("ERROR:"));
    let line = line.or_else(|| errors.lines().rev().find(|l| !l.trim().is_empty()));
    let line = line.unwrap_or("it stopped without saying why");
    let line = line.trim_start_matches("ERROR:").trim();
    let known = |text: &str| Failed {
        text: text.into(),
        known: true,
    };
    if line.contains("Unsupported URL") {
        return known("There is no music on that page that Chippy can get");
    }
    let lower = line.to_lowercase();
    if !cookies && (lower.contains("--cookies") || lower.contains("sign in to")) {
        return known("The site wants you signed in: open it again with a cookies.txt");
    }
    // (Its advice is for its own command line.)
    let cut = ["; please report", ". Use --", " Use --", ". See  http"];
    let end = cut.iter().filter_map(|c| line.find(c)).min();
    Failed {
        text: format!("yt-dlp: {}", &line[..end.unwrap_or(line.len())]),
        known: false,
    }
}

fn fetch_with(
    p: &Programs,
    url: &str,
    cookies: Option<&str>,
    max: u64,
    progress: &Progress,
) -> Result<Sound> {
    let work = Work::new()?;
    // (A copy: yt-dlp writes the site's new cookies back to it.)
    let jar = work.0.join("cookies.txt");
    if let Some(c) = cookies {
        std::fs::write(&jar, c).context("writing the cookies")?;
    }
    let command = || {
        let mut c = Command::new(&p.program);
        c.args(&p.args)
            .envs(p.env.iter().map(|(k, v)| (k, v)))
            .args(["--ignore-config", "--no-warnings", "--no-playlist"])
            .args(["--socket-timeout", "30", "-f", FORMAT]);
        if let Some(q) = &p.qjs {
            c.arg("--js-runtimes")
                .arg(format!("quickjs:{}", q.display()));
        }
        if cookies.is_some() {
            c.arg("--cookies").arg(&jar);
        }
        c
    };
    let check = |done: std::io::Result<process::Finished>| -> Result<()> {
        let done = done.context("yt-dlp does not run")?;
        if progress.cancel.load(Ordering::Relaxed) {
            bail!("cancelled");
        }
        if !done.ok {
            log::info!("yt-dlp: {}", done.errors.trim());
            bail!(failure(&done.errors, cookies.is_some()));
        }
        Ok(())
    };

    // First what is there, and then that.
    progress.stage(Stage::Looking(remote::host(url).to_string()));
    let look = |how: &[&str]| -> Result<Value> {
        let mut c = command();
        c.arg("-J").args(how).args(["--", url]);
        let mut json = String::new();
        check(process::run(c, &progress.cancel, |l| {
            if l.starts_with('{') {
                json = l.to_string();
            }
        }))?;
        serde_json::from_str(&json).context("yt-dlp said nothing Chippy understands")
    };
    let mut info = look(&["--flat-playlist"])?;
    if let Some(list) = info["entries"].as_array() {
        match list.len() {
            0 => bail!("There is no music on that page that Chippy can get"),
            1 => {}
            _ => bail!("That is a playlist: open the addresses in it one by one"),
        }
        // A "playlist" of one is that one.
        info = look(&["--playlist-items", "1"])?["entries"][0].take();
    }
    if info["is_live"] == true || info["live_status"] == "is_upcoming" {
        bail!("That is a live stream; Chippy opens only what has an end");
    }
    let title = info["title"].as_str().unwrap_or_default();
    let ext = info["ext"].as_str().unwrap_or("m4a");
    // (A title's slashes and dots are not a path's.)
    let name = format!("{}.{ext}", title.replace(['/', '\\'], "_"));
    let name = remote::clean_name(&name).unwrap_or_else(|| format!("sound.{ext}"));
    let size = ["filesize", "filesize_approx"]
        .iter()
        .find_map(|k| info[*k].as_f64());
    let size = size.unwrap_or(0.0) as u64;
    if info["filesize"].as_u64().is_some_and(|n| n > max) {
        return Err(remote::too_big(max));
    }

    progress.stage(Stage::Downloading(name.clone()));
    progress.total.store(size, Ordering::Relaxed);
    let json = work.0.join("info.json");
    std::fs::write(&json, info.to_string()).context("writing what was found")?;
    let mut c = command();
    c.arg("--load-info-json").arg(&json);
    // (Mending a file takes FFmpeg; Chippy plays them as they come.)
    c.args(["--fixup", "never", "--no-progress"]);
    // To its stdout. (What a site has in pieces, it still puts each piece in
    // a file of the folder it runs in, for as long as it passes it on.)
    c.args(["-o", "-"]).current_dir(&work.0);
    let mut data: Vec<u8> = Vec::new();
    let mut failed = None;
    let done = process::run_bytes(c, &progress.cancel, |piece| {
        if failed.is_some() {
            return;
        }
        // (Memory that isn't there is an error, not the end of Chippy.)
        if (data.len() + piece.len()) as u64 > max {
            failed = Some(remote::too_big(max));
        } else if data.try_reserve(piece.len()).is_err() {
            failed = Some(anyhow::anyhow!("There is not enough memory for it"));
        } else {
            data.extend_from_slice(piece);
            progress.done.store(data.len() as u64, Ordering::Relaxed);
            return;
        }
        data = Vec::new();
        progress.cancel.store(true, Ordering::Relaxed);
    });
    if let Some(e) = failed {
        return Err(e);
    }
    check(done)?;
    if data.is_empty() {
        bail!("yt-dlp downloaded nothing");
    }
    data.shrink_to_fit();
    Ok(Sound { name, data })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_why_in_its_own_words() {
        let f = failure(
            "WARNING: x\nERROR: [youtube] abc: Video unavailable. See  https://x\n",
            false,
        );
        assert_eq!(f.text, "yt-dlp: [youtube] abc: Video unavailable");
        assert!(!f.known);
        let sign = "ERROR: [youtube] abc: Sign in to confirm your age. Use --cookies-from-browser or --cookies for it";
        assert!(failure(sign, false).text.contains("cookies.txt"));
        // With cookies given that is no help.
        let f = failure(sign, true);
        assert_eq!(f.text, "yt-dlp: [youtube] abc: Sign in to confirm your age");
        assert!(failure("ERROR: Unsupported URL: http://a/", false).known);
    }

    #[test]
    fn knows_a_cookies_txt() {
        let good = "# Netscape HTTP Cookie File\n.a.org\tTRUE\t/\tTRUE\t0\tid\t5\n";
        assert_eq!(read_cookies(good).unwrap(), good);
        assert!(read_cookies("{\"cookies\": []}").is_err());
        assert!(read_cookies("").is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn finds_its_checksum() {
        let sums = "aa  yt-dlp\nbb  yt-dlp_linux\ncc  yt-dlp_linux.zip\n";
        assert_eq!(own::checksum(sums, "yt-dlp_linux"), Some("bb"));
        assert_eq!(own::checksum(sums, "yt-dlp_win"), None);
    }
}
