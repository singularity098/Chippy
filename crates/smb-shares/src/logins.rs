//! The servers' logins, in one file that is sealed as a whole: its key is
//! the system's to keep (on Android the Keystore, which never gives it
//! out), so the file is of no use to anyone who gets hold of it.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;

/// Encrypts and decrypts, with a key that is kept elsewhere. None when it
/// can't.
pub trait Seal: Send + Sync {
    fn seal(&self, open: &[u8]) -> Option<Vec<u8>>;
    fn open(&self, sealed: &[u8]) -> Option<Vec<u8>>;
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Login {
    pub user: String,
    #[serde(default)]
    pub domain: String,
    pub password: String,
}

impl Login {
    /// `user` may name its domain, as `DOMAIN\user`.
    pub fn new(user: &str, password: &str) -> Login {
        let user = user.trim();
        let (domain, user) = user.split_once(['\\', '/']).unwrap_or(("", user));
        Login {
            user: user.into(),
            domain: domain.into(),
            password: password.into(),
        }
    }

    pub(crate) fn shown_user(&self) -> String {
        match self.domain.as_str() {
            "" => self.user.clone(),
            d => format!("{d}\\{}", self.user),
        }
    }
}

/// (Without the password: this may end up in a log.)
impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Login").field("user", &self.user).finish()
    }
}

pub(crate) struct Logins {
    file: PathBuf,
    seal: Box<dyn Seal>,
    all: BTreeMap<String, Login>,
}

impl Logins {
    pub fn load(file: PathBuf, seal: Box<dyn Seal>) -> Logins {
        let all = match std::fs::read(&file) {
            Ok(sealed) => seal
                .open(&sealed)
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_else(|| {
                    // (Brought from another phone by a backup, say: the key
                    // stayed there.)
                    log::warn!("the shares' logins can't be decrypted: they have to be given anew");
                    BTreeMap::new()
                }),
            Err(e) => {
                if e.kind() != io::ErrorKind::NotFound {
                    log::warn!("the shares' logins can't be read: {e}");
                }
                BTreeMap::new()
            }
        };
        Logins { file, seal, all }
    }

    pub fn get(&self, server: &str) -> Option<&Login> {
        self.all.get(server)
    }

    pub fn all(&self) -> impl Iterator<Item = (&String, &Login)> {
        self.all.iter()
    }

    /// Keeps a login (None: forgets it). False when it could not be put on
    /// disk: it is good until the app ends then. It is never written
    /// unsealed.
    pub fn set(&mut self, server: &str, login: Option<Login>) -> bool {
        let before = self.all.get(server);
        if before == login.as_ref() {
            return true;
        }
        match login {
            Some(l) => self.all.insert(server.into(), l),
            None => self.all.remove(server),
        };
        match self.save() {
            Ok(()) => true,
            Err(e) => {
                log::warn!("the shares' logins can't be saved: {e}");
                // (What was there is out of date: a login taken out must
                // not stay.)
                let _ = std::fs::remove_file(&self.file);
                false
            }
        }
    }

    fn save(&self) -> io::Result<()> {
        if self.all.is_empty() {
            return match std::fs::remove_file(&self.file) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        let open = serde_json::to_vec(&self.all)?;
        let sealed = self.seal.seal(&open);
        let sealed = sealed.ok_or_else(|| io::Error::other("they can't be encrypted"))?;
        if let Some(d) = self.file.parent() {
            std::fs::create_dir_all(d)?;
        }
        let part = self.file.with_extension("part");
        write_private(&part, &sealed)?;
        std::fs::rename(&part, &self.file)
    }
}

/// Writes a file that only this app's user may read.
fn write_private(path: &std::path::Path, data: &[u8]) -> io::Result<()> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(path)?;
    io::Write::write_all(&mut f, data)?;
    f.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Not encryption, but nothing readable either; with another key, or
    /// none, it fails as the real one does.
    struct Xor(Option<u8>);
    impl Seal for Xor {
        fn seal(&self, open: &[u8]) -> Option<Vec<u8>> {
            let k = self.0?;
            Some([k].into_iter().chain(open.iter().map(|b| b ^ k)).collect())
        }
        fn open(&self, sealed: &[u8]) -> Option<Vec<u8>> {
            let (k, rest) = sealed.split_first()?;
            (Some(*k) == self.0).then(|| rest.iter().map(|b| b ^ k).collect())
        }
    }

    #[test]
    fn keeps_them_sealed() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("logins");
        let load = |k| Logins::load(file.clone(), Box::new(Xor(k)));
        let login = Login::new(r"HOME\me", "hunter2");
        assert_eq!(login.shown_user(), r"HOME\me");
        assert!(!format!("{login:?}").contains("hunter2"));

        let mut l = load(Some(0xa5));
        assert!(l.set("nas", Some(login.clone())));
        let raw = std::fs::read(&file).unwrap();
        for word in ["hunter2", "me", "nas"] {
            assert!(!raw.windows(word.len()).any(|w| w == word.as_bytes()));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert_eq!(load(Some(0xa5)).get("nas"), Some(&login));
        // Another phone's key.
        assert_eq!(load(Some(0x11)).get("nas"), None);
        // The last one forgotten takes the file with it.
        assert!(l.set("nas", None));
        assert!(!file.exists());
    }

    #[test]
    fn never_writes_them_open() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("logins");
        let mut l = Logins::load(file, Box::new(Xor(None)));
        assert!(!l.set("nas", Some(Login::new("me", "hunter2"))));
        assert!(l.get("nas").is_some());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
