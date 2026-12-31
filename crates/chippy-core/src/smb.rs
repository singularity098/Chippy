//! Network shares named by `smb://host/share/folder` URLs.
//!
//! Nothing here speaks SMB. On Linux the share is mounted the way the
//! desktop's own file manager would, so the logins it saved are used and no
//! other setup is needed: through KDE's kio-fuse (what Dolphin uses to hand
//! remote files to other programs; the passwords come from KWallet), else
//! through GNOME's GVfs (`gio mount`; the passwords come from the keyring).
//! Either gives a local folder, which is then read like any other. On
//! Windows the URL becomes a UNC path (`\\host\share\folder`). On Android,
//! which mounts none, the app reads them itself ([`crate::files`]).
//!
//! The local folder of a kio-fuse mount changes each time kio-fuse starts,
//! so a path saved inside one (a playlist's, the browser's last folder) is
//! mounted again through [`local`] when it is gone; [`url_of`] gives the
//! URL back for showing a path.

use anyhow::{anyhow, bail, Result};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// A share and a path in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Url {
    /// `host`, or `user@host`, with any `:port`.
    pub authority: String,
    pub share: String,
    /// '/'-separated, without a leading '/' ("" for the share's top).
    pub path: String,
}

impl Url {
    /// Parses `smb://host/share/path` (also with one slash, or a trailing
    /// one). The share may be missing only in the sense of an error.
    pub fn parse(s: &str) -> Option<Url> {
        let s = s.trim();
        let rest = strip_scheme(s)?;
        let rest = rest.trim_start_matches(['/', '\\']);
        let mut parts = rest
            .split(['/', '\\'])
            .filter(|p| !p.is_empty() && *p != ".");
        let authority = parts.next()?.to_string();
        let share = parts.next().unwrap_or_default().to_string();
        let path = parts.collect::<Vec<_>>().join("/");
        Some(Url {
            authority,
            share,
            path,
        })
    }

    /// The host, without the user or port.
    pub fn host(&self) -> &str {
        let h = self.authority.rsplit('@').next().unwrap_or(&self.authority);
        match h.rsplit_once(':') {
            Some((h, port)) if port.chars().all(|c| c.is_ascii_digit()) => h,
            _ => h,
        }
    }

    /// The authority without a password (`user:password@host`, as
    /// kio-fuse names its folders and as it is shown).
    pub fn shown_authority(&self) -> String {
        match self.authority.rsplit_once('@') {
            Some((user, host)) => {
                let user = user.split(':').next().unwrap_or(user);
                format!("{user}@{host}")
            }
            None => self.authority.clone(),
        }
    }

    /// The share's top, password included (to mount it).
    pub fn share_url(&self) -> String {
        format!("smb://{}/{}", self.authority, self.share)
    }

    /// The share's top without a password, for messages and the log.
    pub fn shown_share(&self) -> String {
        format!("smb://{}/{}", self.shown_authority(), self.share)
    }
}

impl std::fmt::Display for Url {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "smb://{}", self.shown_authority())?;
        if !self.share.is_empty() {
            write!(f, "/{}", self.share)?;
        }
        if !self.path.is_empty() {
            write!(f, "/{}", self.path)?;
        }
        Ok(())
    }
}

fn strip_scheme(s: &str) -> Option<&str> {
    let (scheme, rest) = s.split_once(':')?;
    scheme.eq_ignore_ascii_case("smb").then_some(rest)
}

/// Whether a path is written as an `smb:` URL.
pub fn is_url(p: &Path) -> bool {
    p.to_str().and_then(strip_scheme).is_some()
}

/// Whether a path is on a share: an `smb:` URL, or a path in a share
/// mounted by kio-fuse or GVfs.
pub fn is_remote(p: &Path) -> bool {
    is_url(p) || mounted_url(p).is_some()
}

/// The `smb:` URL of a path: itself if it is one, the URL of a path in a
/// mounted share, else None.
pub fn url_of(p: &Path) -> Option<String> {
    if is_url(p) {
        return Url::parse(p.to_str()?).map(|u| u.to_string());
    }
    mounted_url(p).map(|u| u.to_string())
}

/// The shares gone to since Chippy started.
static OPENED: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn share_of(p: &Path) -> Option<String> {
    let u = Url::parse(&url_of(p)?)?;
    let host = u.authority.rsplit('@').next().unwrap_or(&u.authority);
    Some(format!("{host}/{}", u.share).to_lowercase())
}

/// Notes that the user went to a share.
pub fn opened(p: &Path) {
    if let (Some(share), Ok(mut all)) = (share_of(p), OPENED.lock()) {
        if !all.contains(&share) {
            all.push(share);
        }
    }
}

/// Whether a path is on a share not gone to yet: nothing may read it
/// unasked, as that can wake its disks.
pub fn is_asleep(p: &Path) -> bool {
    is_remote(p) && !share_of(p).is_some_and(|s| OPENED.lock().is_ok_and(|a| a.contains(&s)))
}

/// The local path to read `p` by: a URL's share is mounted (if it is not
/// already), and a path in a share mounted earlier whose mount is gone is
/// mounted again. Any other path is given back as it is.
pub fn local(p: &Path) -> Result<PathBuf> {
    let url = if is_url(p) {
        let s = p.to_str().unwrap_or_default();
        Url::parse(s).ok_or_else(|| anyhow!("{s} is not an smb:// address"))?
    } else {
        match mounted_url(p) {
            Some(u) if !p.exists() => u,
            _ => return Ok(p.to_path_buf()),
        }
    };
    if crate::files::on_share(p) {
        return Ok(p.to_path_buf());
    }
    if url.share.is_empty() {
        bail!("{url}: name a share too (smb://host/share)");
    }
    let mut top = mount(&url)?;
    for part in url.path.split('/').filter(|s| !s.is_empty()) {
        top.push(part);
    }
    Ok(top)
}

/// The URL a path in a kio-fuse or GVfs mount stands for.
fn mounted_url(p: &Path) -> Option<Url> {
    let s = p.to_str()?;
    let parts: Vec<&str> = s.split('/').collect();
    // kio-fuse: <runtime dir>/kio-fuse-XXXXXX/smb/<authority>/<share>/...
    if let Some(i) = parts.iter().position(|c| c.starts_with("kio-fuse-")) {
        if parts
            .get(i + 1)
            .is_some_and(|c| c.eq_ignore_ascii_case("smb"))
        {
            let authority = parts.get(i + 2).filter(|a| !a.is_empty())?;
            return Some(Url {
                authority: authority.to_string(),
                share: parts.get(i + 3).copied().unwrap_or_default().to_string(),
                path: join_rest(&parts[(i + 4).min(parts.len())..]),
            });
        }
    }
    // GVfs: <runtime dir>/gvfs/smb-share:server=host,share=name[,user=u]/...
    if let Some(i) = parts.iter().position(|c| *c == "gvfs") {
        let spec = parts.get(i + 1)?.strip_prefix("smb-share:")?;
        let mut server = None;
        let mut share = None;
        let mut user = None;
        let mut port = None;
        for kv in spec.split(',') {
            match kv.split_once('=') {
                Some(("server", v)) => server = Some(unescape_gvfs(v)),
                Some(("share", v)) => share = Some(unescape_gvfs(v)),
                Some(("user", v)) => user = Some(unescape_gvfs(v)),
                Some(("port", v)) => port = Some(unescape_gvfs(v)),
                _ => {}
            }
        }
        let mut authority = server?;
        if let Some(u) = user {
            authority = format!("{u}@{authority}");
        }
        if let Some(p) = port {
            authority = format!("{authority}:{p}");
        }
        return Some(Url {
            authority,
            share: share?,
            path: join_rest(&parts[i + 2..]),
        });
    }
    None
}

fn join_rest(parts: &[&str]) -> String {
    parts
        .iter()
        .filter(|p| !p.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join("/")
}

/// GVfs escapes odd characters in its mount names as `%XX`.
fn unescape_gvfs(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The local folder of a share's top, mounting it if needed.
#[cfg(all(unix, not(target_os = "android"), not(target_vendor = "apple")))]
fn mount(url: &Url) -> Result<PathBuf> {
    use std::collections::HashMap;
    static MOUNTS: Mutex<Option<HashMap<String, PathBuf>>> = Mutex::new(None);

    let key = url.share_url().to_lowercase();
    if let Some(p) = MOUNTS
        .lock()
        .ok()
        .and_then(|m| m.as_ref().and_then(|m| m.get(&key).cloned()))
    {
        if p.is_dir() {
            return Ok(p);
        }
    }
    let kio = match kio_fuse(url) {
        Ok(p) => Ok(p),
        Err(e) => {
            log::info!("kio-fuse could not mount {}: {e:#}", url.shown_share());
            Err(e)
        }
    };
    let p = match kio {
        Ok(p) => p,
        Err(kio_err) => gvfs(url).map_err(|gvfs_err| {
            log::info!("GVfs could not mount {}: {gvfs_err:#}", url.shown_share());
            anyhow!(
                "can't open {}: neither KDE's kio-fuse ({kio_err:#}) nor GNOME's GVfs \
                 ({gvfs_err:#}) could mount it. Install kio-fuse (KDE) or gvfs-smb (GNOME), \
                 and check that the share opens in the file manager",
                url.shown_share()
            )
        })?,
    };
    if let Ok(mut m) = MOUNTS.lock() {
        m.get_or_insert_with(HashMap::new).insert(key, p.clone());
    }
    Ok(p)
}

/// Asks kio-fuse (started by D-Bus if it is not running) for the share.
#[cfg(all(unix, not(target_os = "android"), not(target_vendor = "apple")))]
fn kio_fuse(url: &Url) -> Result<PathBuf> {
    let conn = zbus::blocking::connection::Builder::session()?
        .method_timeout(std::time::Duration::from_secs(60))
        .build()?;
    let reply = conn.call_method(
        Some("org.kde.KIOFuse"),
        "/org/kde/KIOFuse",
        Some("org.kde.KIOFuse.VFS"),
        "mountUrl",
        &(url.share_url(),),
    )?;
    let p: String = reply.body().deserialize()?;
    let p = PathBuf::from(p);
    if !p.is_dir() {
        bail!("{} is not a folder", p.display());
    }
    Ok(p)
}

/// `gio mount`s the share and finds its folder under the runtime dir.
#[cfg(all(unix, not(target_os = "android"), not(target_vendor = "apple")))]
fn gvfs(url: &Url) -> Result<PathBuf> {
    use std::process::{Command, Stdio};
    let root = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .ok_or_else(|| anyhow!("no XDG_RUNTIME_DIR"))?
        .join("gvfs");
    let find = || -> Option<PathBuf> {
        std::fs::read_dir(&root).ok()?.flatten().find_map(|e| {
            let p = e.path();
            let u = mounted_url(&p)?;
            (u.host().eq_ignore_ascii_case(url.host()) && u.share.eq_ignore_ascii_case(&url.share))
                .then_some(p)
        })
    };
    if let Some(p) = find() {
        return Ok(p);
    }
    let out = Command::new("gio")
        .arg("mount")
        .arg(url.share_url())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| anyhow!("gio: {e}"))?;
    // "Already mounted" is a failure to gio, but fine here.
    if let Some(p) = find() {
        return Ok(p);
    }
    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    bail!(if err.is_empty() {
        "gio mount failed".to_string()
    } else {
        err
    })
}

#[cfg(windows)]
fn mount(url: &Url) -> Result<PathBuf> {
    Ok(PathBuf::from(format!(r"\\{}\{}", url.host(), url.share)))
}

#[cfg(not(any(
    windows,
    all(unix, not(target_os = "android"), not(target_vendor = "apple"))
)))]
fn mount(url: &Url) -> Result<PathBuf> {
    bail!(
        "{}: network shares aren't supported here",
        url.shown_share()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_urls() {
        let u = Url::parse("smb://nas/music/Chiptunes/").unwrap();
        assert_eq!(u.authority, "nas");
        assert_eq!(u.share, "music");
        assert_eq!(u.path, "Chiptunes");
        assert_eq!(u.to_string(), "smb://nas/music/Chiptunes");
        let u = Url::parse("SMB:/me@nas:445/music").unwrap();
        assert_eq!(u.host(), "nas");
        assert_eq!(u.share_url(), "smb://me@nas:445/music");
        let u = Url::parse("smb://me:secret@nas/music/x").unwrap();
        assert_eq!(u.share_url(), "smb://me:secret@nas/music");
        assert_eq!(u.to_string(), "smb://me@nas/music/x");
        assert_eq!(u.shown_share(), "smb://me@nas/music");
        assert!(Url::parse("/home/me/music").is_none());
        assert!(is_url(Path::new("smb://nas/music")));
        assert!(!is_url(Path::new("/smb/nas")));
    }

    #[test]
    fn maps_mounts_back_to_urls() {
        let k = Path::new("/run/user/1000/kio-fuse-AbCdEf/smb/me@nas/music/NES/a.nsf");
        assert_eq!(url_of(k).as_deref(), Some("smb://me@nas/music/NES/a.nsf"));
        let k = Path::new("/run/user/1000/kio-fuse-AbCdEf/smb/nas/music");
        assert_eq!(url_of(k).as_deref(), Some("smb://nas/music"));
        let g = Path::new("/run/user/1000/gvfs/smb-share:server=nas,share=music,user=me/NES");
        assert_eq!(url_of(g).as_deref(), Some("smb://me@nas/music/NES"));
        let g = Path::new("/run/user/1000/gvfs/smb-share:server=nas,share=my%20music");
        assert_eq!(url_of(g).as_deref(), Some("smb://nas/my music"));
        assert_eq!(url_of(Path::new("/home/me/gvfs/x")), None);
        assert!(!is_remote(Path::new("/home/me/music")));
    }

    #[test]
    fn local_paths_pass_through() {
        let p = Path::new("/home/me/music");
        assert_eq!(local(p).unwrap(), p);
        assert!(local(Path::new("smb://nas")).is_err());
    }
}
