//! `smb://server/share/folder/file`.

use std::path::{Path, PathBuf};

/// A place on a server.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Address {
    /// `server` or `server:port`, in lowercase.
    pub server: String,
    /// "" for the server itself, whose folders are its shares.
    pub share: String,
    /// In the share, between '/'; "" for its top.
    pub path: String,
}

fn after_scheme(s: &str) -> Option<&str> {
    let (scheme, rest) = s.split_once(':')?;
    // (Paths taken apart and put together again have one '/' left.)
    (scheme.eq_ignore_ascii_case("smb") && rest.starts_with('/'))
        .then(|| rest.trim_start_matches('/'))
}

/// Whether a path is one of a share's.
pub fn is_share(p: &Path) -> bool {
    p.to_str().and_then(after_scheme).is_some()
}

/// The folder a path is in: for a share, up to its server; for anything
/// else, as `Path::parent`.
pub fn parent(p: &Path) -> Option<PathBuf> {
    match Address::of(p) {
        Some(a) => a.split().map(|(folder, _)| folder.to_path()),
        None => p.parent().map(Path::to_path_buf),
    }
}

impl Address {
    pub fn of(p: &Path) -> Option<Address> {
        Address::take_apart(after_scheme(p.to_str()?)?).map(|a| a.0)
    }

    /// What someone typed: `smb://nas/films`, `nas/films`, `\\nas\films`.
    /// A user in it (`smb://me@nas`) is given back beside it; a password is
    /// left out.
    pub fn typed(s: &str) -> Option<(Address, String)> {
        let s = s.trim().replace('\\', "/");
        let rest = match after_scheme(&s) {
            Some(r) => r,
            None if s.contains("://") => return None,
            None => s.trim_start_matches('/'),
        };
        Address::take_apart(rest)
    }

    fn take_apart(rest: &str) -> Option<(Address, String)> {
        let mut parts = rest.split('/').filter(|p| !p.is_empty() && *p != ".");
        let authority = parts.next()?;
        let (user, server) = match authority.rsplit_once('@') {
            Some((u, s)) => (u.split(':').next().unwrap_or_default(), s),
            None => ("", authority),
        };
        let server = server.strip_suffix(":445").unwrap_or(server);
        if server.is_empty() || server.contains(char::is_whitespace) {
            return None;
        }
        let share = parts.next().unwrap_or_default().to_string();
        let mut path: Vec<&str> = Vec::new();
        for p in parts {
            match p {
                ".." => drop(path.pop()),
                p => path.push(p),
            }
        }
        let a = Address {
            server: server.to_lowercase(),
            share,
            path: path.join("/"),
        };
        Some((a, user.to_string()))
    }

    /// The folder it is in, and its name there. None for a server.
    pub fn split(&self) -> Option<(Address, &str)> {
        let mut folder = self.clone();
        if self.path.is_empty() {
            folder.share.clear();
            return (!self.share.is_empty()).then_some((folder, &self.share));
        }
        let (dir, name) = self.path.rsplit_once('/').unwrap_or(("", &self.path));
        folder.path = dir.into();
        Some((folder, name))
    }

    pub fn to_path(&self) -> PathBuf {
        PathBuf::from(self.to_string())
    }

    /// `host:port`, to connect to.
    pub(crate) fn socket(&self) -> String {
        match self.server.rsplit_once(':') {
            // (An IPv6 address is full of them.)
            Some((h, _)) if !h.contains(':') || h.ends_with(']') => self.server.clone(),
            Some(_) if !self.server.starts_with('[') => format!("[{}]:445", self.server),
            _ => format!("{}:445", self.server),
        }
    }
}

impl std::fmt::Display for Address {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "smb://{}", self.server)?;
        for p in [&self.share, &self.path] {
            if !p.is_empty() {
                write!(f, "/{p}")?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_addresses_apart() {
        let typed = |s: &str| Address::typed(s).map(|(a, u)| (a.to_string(), u));
        let plain = Some(("smb://nas/films/New".to_string(), String::new()));
        for s in [
            "smb://nas/films/New/",
            " SMB://NAS:445/films//New",
            "nas/films/New",
            r"\\nas\films\New",
            "smb:/nas/films/x/../New",
        ] {
            assert_eq!(typed(s), plain, "{s}");
        }
        let me = Some(("smb://nas/films".to_string(), "me".to_string()));
        assert_eq!(typed("smb://me@nas/films"), me);
        // A password never gets into a path, which settings would keep.
        assert_eq!(typed("smb://me:secret@nas/films"), me);
        assert_eq!(typed("https://nas/films"), None);
        assert_eq!(typed("smb://"), None);
        assert_eq!(typed(""), None);
        assert!(!is_share(Path::new("/smb/nas")) && !is_share(Path::new("smb.mkv")));
    }

    #[test]
    fn goes_up_to_the_server() {
        let p = Path::new("smb://nas/films/New");
        let up = parent(p).unwrap();
        assert_eq!(up, Path::new("smb://nas/films"));
        let top = parent(&up).unwrap();
        assert_eq!(top, Path::new("smb://nas"));
        assert_eq!(parent(&top), None);
        assert_eq!(parent(Path::new("/a/b")).unwrap(), Path::new("/a"));
        // What the standard library makes of one.
        assert!(is_share(&p.components().collect::<PathBuf>()));
        assert_eq!(p.join("a.mkv").parent(), Some(p));
    }

    #[test]
    fn sockets() {
        let s = |s: &str| Address::typed(s).unwrap().0.socket();
        assert_eq!(s("nas"), "nas:445");
        assert_eq!(s("nas:1445/x"), "nas:1445");
        assert_eq!(s("192.168.1.2"), "192.168.1.2:445");
        assert_eq!(s("fe80::1"), "[fe80::1]:445");
        assert_eq!(s("[fe80::1]"), "[fe80::1]:445");
        assert_eq!(s("[fe80::1]:1445"), "[fe80::1]:1445");
    }
}
