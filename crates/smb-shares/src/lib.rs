//! Network shares (SMB 2 and 3), read by paths written as
//! `smb://server/share/folder/file`, for Android: it has no way to mount
//! one for an app, as a desktop's file manager does.
//!
//! The same crate is in Chippy and in Viddy: change both.
//!
//! [`Shares`] lists folders and opens files, connecting as needed (and
//! again, when a connection was lost). Its calls block. The logins are kept
//! by [`logins`], sealed with a key of the system's.

mod file;
mod logins;
mod path;
#[cfg(feature = "serve")]
mod serve;

pub use file::File;
pub use logins::{Login, Seal};
pub use path::{is_share, parent, Address};
#[cfg(feature = "serve")]
pub use serve::Server;

use logins::Logins;
use smb2::{ClientConfig, ErrorKind, SmbClient, Tree};
use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

/// How long a folder's listing is good for: opening one asks for it several
/// times over (the folder, what goes with a file in it, the next file).
const LISTING_KEPT: Duration = Duration::from_secs(20);
/// And a failure: long enough that a server that is away holds things up
/// once, not once for each file asked for.
const FAILURE_KEPT: Duration = Duration::from_secs(4);
const LISTINGS: usize = 200;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(6);
/// Sized for a server whose disks have to spin up first.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(20);
/// A connection not used for this long may be dead without anyone having
/// said so (the phone slept, or changed networks): a new one is quicker
/// than finding out.
const IDLE: Duration = Duration::from_secs(120);

/// Something in a folder.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub name: String,
    pub dir: bool,
    /// A folder that leads somewhere else, perhaps back up.
    pub link: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

impl Item {
    fn folder(name: &str) -> Item {
        Item {
            name: name.into(),
            dir: true,
            link: false,
            size: 0,
            modified: None,
        }
    }
}

/// An error that can be kept and given again.
#[derive(Debug, Clone)]
struct Failure(io::ErrorKind, String);

impl From<Failure> for io::Error {
    fn from(f: Failure) -> io::Error {
        io::Error::new(f.0, f.1)
    }
}

/// A share that is connected to.
pub(crate) struct Connected {
    inner: tokio::sync::Mutex<(SmbClient, Tree)>,
    used: Mutex<Instant>,
}

#[derive(Default)]
enum Slot {
    #[default]
    None,
    Up(Arc<Connected>),
    Failed(Instant, Failure),
}

/// (server, share)
type Key = (String, String);
type Listing = Result<Arc<Vec<Item>>, Failure>;

struct Inner {
    logins: Mutex<Logins>,
    slots: Mutex<HashMap<Key, Arc<tokio::sync::Mutex<Slot>>>>,
    listings: Mutex<HashMap<Address, (Instant, Listing)>>,
}

/// The shares, and the way to them. Cheap to clone.
#[derive(Clone)]
pub struct Shares {
    inner: Arc<Inner>,
    runtime: Arc<tokio::runtime::Runtime>,
}

/// (A panic elsewhere must not end the shares for good.)
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shares {
    /// `file`: where the logins are kept, sealed by `seal`.
    pub fn new(file: PathBuf, seal: Box<dyn Seal>) -> io::Result<Shares> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("shares")
            .enable_all()
            .build()?;
        Ok(Shares {
            inner: Arc::new(Inner {
                logins: Mutex::new(Logins::load(file, seal)),
                slots: Mutex::default(),
                listings: Mutex::default(),
            }),
            runtime: Arc::new(runtime),
        })
    }

    // ------------------------------------------------------------- logins

    /// The user a server is signed in to as, if a login is kept for it.
    pub fn user(&self, server: &str) -> Option<String> {
        lock(&self.inner.logins).get(server).map(|l| l.shown_user())
    }

    /// Every server a login is kept for, with its user.
    pub fn signed_in(&self) -> Vec<(String, String)> {
        let logins = lock(&self.inner.logins);
        logins
            .all()
            .map(|(server, l)| (server.clone(), l.shown_user()))
            .collect()
    }

    /// Signs in to `address`'s server: tries the login (an empty user: as a
    /// guest), and keeps it if it works. Its error is for people. What it
    /// gives back is whether the login could be kept for the next start.
    pub fn sign_in(&self, address: &Address, login: Login) -> io::Result<bool> {
        let login = (!login.user.is_empty()).then_some(login);
        let result = self.block(async {
            let (mut client, _) = connect(address, login.as_ref(), None).await?;
            if address.share.is_empty() {
                client.list_shares().await.map(drop)
            } else {
                client.connect_share(&address.share).await.map(drop)
            }
            .map_err(|e| failure(&e, address, login.is_some()))
        });
        result?;
        let kept = lock(&self.inner.logins).set(&address.server, login);
        self.disconnect(&address.server);
        Ok(kept)
    }

    /// Forgets a server's login.
    pub fn sign_out(&self, server: &str) {
        lock(&self.inner.logins).set(server, None);
        self.disconnect(server);
    }

    fn disconnect(&self, server: &str) {
        lock(&self.inner.slots).retain(|k, _| k.0 != server);
        lock(&self.inner.listings).retain(|a, _| a.server != server);
    }

    // -------------------------------------------------------------- files

    /// Forgets what is known of a folder and of failures, to ask anew.
    pub fn refresh(&self, path: &Path) {
        let Some(a) = Address::of(path) else { return };
        lock(&self.inner.listings).retain(|k, v| *k != a && v.1.is_ok());
        lock(&self.inner.slots).retain(|k, s| {
            k.0 != a.server || !matches!(s.try_lock().as_deref(), Ok(Slot::Failed(..)))
        });
    }

    /// Whether [`Shares::list`] would answer without asking the server.
    pub fn is_known(&self, path: &Path) -> bool {
        Address::of(path).is_none_or(|a| self.kept(&a).is_some())
    }

    fn kept(&self, a: &Address) -> Option<Listing> {
        let l = lock(&self.inner.listings);
        let (at, r) = l.get(a)?;
        let keep = if r.is_ok() {
            LISTING_KEPT
        } else {
            FAILURE_KEPT
        };
        (at.elapsed() < keep).then(|| r.clone())
    }

    /// What is in a folder; of a server alone, its shares.
    pub fn list(&self, path: &Path) -> io::Result<Arc<Vec<Item>>> {
        self.list_at(&address(path)?)
    }

    fn list_at(&self, a: &Address) -> io::Result<Arc<Vec<Item>>> {
        if let Some(l) = self.kept(a) {
            return Ok(l?);
        }
        let l = self.block(self.fetch(a)).map(Arc::new);
        let mut all = lock(&self.inner.listings);
        if all.len() >= LISTINGS {
            all.retain(|_, v| v.0.elapsed() < LISTING_KEPT);
            if all.len() >= LISTINGS {
                all.clear();
            }
        }
        all.insert(a.clone(), (Instant::now(), l.clone()));
        Ok(l?)
    }

    async fn fetch(&self, a: &Address) -> Result<Vec<Item>, Failure> {
        if a.share.is_empty() {
            let login = self.login(&a.server);
            let (mut client, _) = connect(a, login.as_ref(), None).await?;
            let shares = client.list_shares().await;
            let shares = shares.map_err(|e| failure(&e, a, login.is_some()))?;
            return Ok(shares.iter().map(|s| Item::folder(&s.name)).collect());
        }
        let entries = self
            .retrying(a, async |c| {
                let (client, tree) = &mut *c.inner.lock().await;
                client.list_directory(tree, &a.path).await
            })
            .await?;
        Ok(entries
            .into_iter()
            .filter(|e| {
                // (Windows' own: the recycle bin and the like.)
                let system = smb2::FileAttributes::HIDDEN | smb2::FileAttributes::SYSTEM;
                e.name != "." && e.name != ".." && e.attributes.0 & system != system
            })
            .map(|e| Item {
                dir: e.is_directory,
                link: e.is_link(),
                size: if e.is_directory { 0 } else { e.size },
                modified: e.modified.to_system_time(),
                name: e.name,
            })
            .collect())
    }

    /// What is at `path`, asked of its folder. Letter case doesn't matter,
    /// as it doesn't to the server.
    pub fn stat(&self, path: &Path) -> io::Result<Item> {
        let a = address(path)?;
        let Some((folder, name)) = a.split() else {
            self.list_at(&a)?;
            return Ok(Item::folder(""));
        };
        let items = self.list_at(&folder)?;
        let found = items.iter().find(|i| i.name == name).or_else(|| {
            let name = name.to_lowercase();
            items.iter().find(|i| i.name.to_lowercase() == name)
        });
        found
            .cloned()
            .ok_or_else(|| Failure(io::ErrorKind::NotFound, format!("{a} is not there")).into())
    }

    pub fn is_dir(&self, path: &Path) -> bool {
        self.stat(path).is_ok_and(|i| i.dir)
    }
    pub fn is_file(&self, path: &Path) -> bool {
        self.stat(path).is_ok_and(|i| !i.dir)
    }

    /// Opens a file to read from anywhere in.
    pub fn open(&self, path: &Path) -> io::Result<File> {
        File::open(self.clone(), address(path)?)
    }

    /// The whole of a file.
    pub fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        let mut f = self.open(path)?;
        let mut out = Vec::with_capacity(f.len() as usize);
        io::Read::read_to_end(&mut f, &mut out)?;
        Ok(out)
    }

    // -------------------------------------------------------- connections

    pub(crate) fn block<T>(&self, f: impl Future<Output = T>) -> T {
        self.runtime.block_on(f)
    }
    pub(crate) fn spawn<T: Send + 'static>(
        &self,
        f: impl Future<Output = T> + Send + 'static,
    ) -> tokio::task::JoinHandle<T> {
        self.runtime.spawn(f)
    }

    fn login(&self, server: &str) -> Option<Login> {
        lock(&self.inner.logins).get(server).cloned()
    }

    async fn connected(&self, a: &Address) -> Result<Arc<Connected>, Failure> {
        let key = (a.server.clone(), a.share.to_lowercase());
        let slot = lock(&self.inner.slots).entry(key).or_default().clone();
        // (Held while connecting: whoever else wants the share waits for
        // the one connection.)
        let mut slot = slot.lock().await;
        match &*slot {
            Slot::Up(c) => {
                // (More than this one holder: a file is open on it.)
                let mut used = lock(&c.used);
                if used.elapsed() < IDLE || Arc::strong_count(c) > 1 {
                    *used = Instant::now();
                    drop(used);
                    return Ok(c.clone());
                }
            }
            Slot::Failed(at, f) if at.elapsed() < FAILURE_KEPT => return Err(f.clone()),
            _ => {}
        }
        let login = self.login(&a.server);
        match connect(a, login.as_ref(), Some(&a.share)).await {
            Ok((client, tree)) => {
                let tree = tree.expect("a share was asked for");
                let c = Arc::new(Connected {
                    inner: tokio::sync::Mutex::new((client, tree)),
                    used: Mutex::new(Instant::now()),
                });
                *slot = Slot::Up(c.clone());
                Ok(c)
            }
            Err(f) => {
                *slot = Slot::Failed(Instant::now(), f.clone());
                Err(f)
            }
        }
    }

    /// Lets go of a connection that failed, unless there is a new one.
    async fn drop_connection(&self, a: &Address, c: &Arc<Connected>) {
        let key = (a.server.clone(), a.share.to_lowercase());
        let slot = lock(&self.inner.slots).get(&key).cloned();
        if let Some(slot) = slot {
            let mut slot = slot.lock().await;
            if matches!(&*slot, Slot::Up(now) if Arc::ptr_eq(now, c)) {
                *slot = Slot::None;
            }
        }
    }

    /// Does something on a share; once more on a new connection, if the one
    /// there was is found to be lost.
    pub(crate) async fn retrying<T>(
        &self,
        a: &Address,
        f: impl AsyncFn(&Arc<Connected>) -> smb2::Result<T>,
    ) -> Result<T, Failure> {
        let mut again = true;
        loop {
            let c = self.connected(a).await?;
            match f(&c).await {
                Ok(v) => return Ok(v),
                Err(e) => {
                    if lost(&e) {
                        log::info!("the connection to {} was lost: {e}", a.server);
                        self.drop_connection(a, &c).await;
                        if std::mem::take(&mut again) {
                            continue;
                        }
                    }
                    return Err(failure(&e, a, self.login(&a.server).is_some()));
                }
            }
        }
    }
}

impl Connected {
    pub(crate) async fn reader(&self, path: &str) -> smb2::Result<smb2::FileReader> {
        let (client, tree) = &mut *self.inner.lock().await;
        client.open_file_reader(tree, path).await
    }
}

fn address(path: &Path) -> io::Result<Address> {
    Address::of(path).ok_or_else(|| {
        let text = format!("{} is not an smb:// address", path.display());
        io::Error::new(io::ErrorKind::InvalidInput, text)
    })
}

/// Whether a new connection could do better.
fn lost(e: &smb2::Error) -> bool {
    matches!(
        e.kind(),
        ErrorKind::ConnectionLost
            | ErrorKind::TimedOut
            | ErrorKind::SessionExpired
            | ErrorKind::Io
            | ErrorKind::SignatureInvalid
    )
}

/// Connects to a server, and to one of its shares. Without a login, as
/// nobody, then as "Guest": servers open to all take one or the other.
async fn connect(
    a: &Address,
    login: Option<&Login>,
    share: Option<&str>,
) -> Result<(SmbClient, Option<Tree>), Failure> {
    let nobody = |user: &str| Login {
        user: user.into(),
        ..Login::default()
    };
    let tries = match login {
        Some(l) => vec![l.clone()],
        None => vec![nobody(""), nobody("Guest")],
    };
    let mut first = None;
    for l in tries {
        let connecting = async {
            let mut client = SmbClient::connect(ClientConfig {
                addr: a.socket(),
                timeout: CONNECT_TIMEOUT,
                username: l.user,
                password: l.password,
                domain: l.domain,
                response_timeout: Some(ANSWER_TIMEOUT),
                ..ClientConfig::default()
            })
            .await?;
            let tree = match share {
                Some(s) => Some(client.connect_share(s).await?),
                None => None,
            };
            Ok((client, tree))
        };
        match connecting.await {
            Ok(c) => return Ok(c),
            Err(e) => {
                log::info!("can't connect to {}: {e}", a.server);
                let refused = refused(&e);
                first.get_or_insert(failure(&e, a, login.is_some()));
                if !refused {
                    break;
                }
            }
        }
    }
    Err(first.expect("it was tried"))
}

fn refused(e: &smb2::Error) -> bool {
    matches!(
        e.kind(),
        ErrorKind::AuthRequired
            | ErrorKind::AccessDenied
            | ErrorKind::GuestSessionRefused
            | ErrorKind::SigningRequired
    )
}

/// What went wrong, for people. `PermissionDenied`: another login may help.
fn failure(e: &smb2::Error, a: &Address, signed_in: bool) -> Failure {
    let server = &a.server;
    let (kind, text) = match e.kind() {
        ErrorKind::AccessDenied if signed_in => (
            io::ErrorKind::PermissionDenied,
            format!("this user may not open {a}"),
        ),
        _ if refused(e) && signed_in => (
            io::ErrorKind::PermissionDenied,
            format!("{server} does not accept this user name and password"),
        ),
        _ if refused(e) => (
            io::ErrorKind::PermissionDenied,
            format!("{server} asks for a user name and password"),
        ),
        ErrorKind::HostLookupFailed => (
            io::ErrorKind::NotFound,
            format!("no server called {server} was found: try its IP address"),
        ),
        ErrorKind::ConnectionLost | ErrorKind::TimedOut | ErrorKind::Io => (
            io::ErrorKind::TimedOut,
            format!("{server} does not answer: is it on, and on this network?"),
        ),
        ErrorKind::NotFound => (io::ErrorKind::NotFound, format!("{a} is not there")),
        _ => (io::ErrorKind::Other, format!("{a}: {e}")),
    };
    Failure(kind, text)
}
