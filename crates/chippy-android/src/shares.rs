//! Network shares, for the engine to read by `smb://` paths: what
//! `chippy_core::files` asks for, answered by the `smb-shares` crate.

use chippy_core::files::{self, Meta, Source};
use smb_shares::{Address, Item, Login, Seal, Shares};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Encrypts the shares' logins with a key of the system's (the Android
/// Keystore's), which never leaves it. Null when it can't.
#[uniffi::export(callback_interface)]
pub trait Vault: Send + Sync {
    fn seal(&self, open: Vec<u8>) -> Option<Vec<u8>>;
    fn open(&self, sealed: Vec<u8>) -> Option<Vec<u8>>;
}

struct Sealed(Box<dyn Vault>);

impl Seal for Sealed {
    fn seal(&self, open: &[u8]) -> Option<Vec<u8>> {
        self.0.seal(open.to_vec())
    }
    fn open(&self, sealed: &[u8]) -> Option<Vec<u8>> {
        self.0.open(sealed.to_vec())
    }
}

static SHARES: OnceLock<Shares> = OnceLock::new();

/// From here on shares can be read. `data`: the app's private folder, which
/// the logins are kept in.
pub fn start(data: &Path, vault: Box<dyn Vault>) {
    match Shares::new(data.join("shares.sealed"), Box::new(Sealed(vault))) {
        Ok(s) => {
            if SHARES.set(s.clone()).is_ok() {
                files::set_shares(Box::new(Reader(s)));
            }
        }
        Err(e) => log::error!("network shares can't be read: {e}"),
    }
}

struct Reader(Shares);

fn meta(i: &Item) -> Meta {
    Meta {
        dir: i.dir,
        file: !i.dir,
        len: i.size,
        modified: i.modified,
        link: i.link,
    }
}

impl files::Shares for Reader {
    fn metadata(&self, path: &Path) -> io::Result<Meta> {
        self.0.stat(path).map(|i| meta(&i))
    }
    fn list(&self, folder: &Path) -> io::Result<Vec<(String, Meta)>> {
        let items = self.0.list(folder)?;
        Ok(items.iter().map(|i| (i.name.clone(), meta(i))).collect())
    }
    fn open(&self, path: &Path) -> io::Result<(Box<dyn Source>, u64)> {
        let f = self.0.open(path)?;
        let len = f.len();
        Ok((Box::new(f), len))
    }
    fn refresh(&self, folder: &Path) {
        self.0.refresh(folder);
    }
}

/// The servers signed in to, and as whom.
pub fn signed_in() -> Vec<(String, String)> {
    SHARES.get().map(Shares::signed_in).unwrap_or_default()
}

/// Whose login is used for the server `path` is on ("" for none).
pub fn user_of(path: &Path) -> String {
    Address::of(path)
        .and_then(|a| SHARES.get()?.user(&a.server))
        .unwrap_or_default()
}

/// Signs in where `address` says (as someone types it), and keeps the login
/// if it works. Gives back the folder's path, and whether the login could
/// be kept for the next start.
pub fn sign_in(address: &str, user: &str, password: &str) -> Result<(PathBuf, bool), String> {
    let (address, in_address) = Address::typed(address)
        .ok_or("Give the server and the share, as in nas/music or smb://nas/music")?;
    let shares = SHARES.get().ok_or("Network shares can't be read")?;
    let user = Some(user.trim())
        .filter(|u| !u.is_empty())
        .unwrap_or(&in_address);
    let path = address.to_path();
    shares.refresh(&path);
    let kept = shares
        .sign_in(&address, Login::new(user, password))
        .and_then(|kept| shares.list(&path).map(|_| kept))
        .map_err(|e| sentence(&e.to_string()))?;
    Ok((path, kept))
}

pub fn sign_out(server: &str) {
    if let Some(s) = SHARES.get() {
        s.sign_out(server);
    }
}

/// An error as it stands on its own.
pub fn sentence(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        // (A server's name, or its address, stays as it is.)
        Some(f) if s.starts_with("this ") || s.starts_with("no ") => {
            f.to_uppercase().chain(c).collect()
        }
        _ => s.to_string(),
    }
}
