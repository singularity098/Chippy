//! One window at a time: a second start hands what it was given (files,
//! folders) to the window already open, which comes to the front, and
//! ends.
//!
//! The open window listens on a local TCP port (127.0.0.1 only); the port
//! and a random token are written to a file in the settings folder, which
//! only the user can read. A start finds the port there, proves itself
//! with the token and sends its paths; when nothing answers (no window, or
//! one that has crashed and left the file behind), it opens its own window
//! and listens in turn.

use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

const FILE: &str = "instance";

/// Hands `paths` (none: just come to the front) to a window already open.
/// True when one took them; false when there is none to take them.
pub fn hand_over(dir: &Path, paths: &[PathBuf]) -> bool {
    let Some((port, token)) = read_file(dir) else {
        return false;
    };
    let cwd = std::env::current_dir().unwrap_or_default();
    let mut msg = format!("{token}\n");
    for p in paths {
        // (A network share's address is whole as it is.)
        let p = match chippy_core::smb::is_url(p) {
            true => p.clone(),
            false => cwd.join(p),
        };
        msg.push_str(&encode(&p));
        msg.push('\n');
    }
    msg.push('\n');
    let sent = (|| -> std::io::Result<bool> {
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(500))?;
        stream.set_read_timeout(Some(Duration::from_secs(3)))?;
        stream.set_write_timeout(Some(Duration::from_secs(3)))?;
        allow_foreground();
        stream.write_all(msg.as_bytes())?;
        let mut reply = String::new();
        BufReader::new(stream).read_line(&mut reply)?;
        Ok(reply.trim() == "ok")
    })();
    match sent {
        Ok(true) => {
            log::info!("handed over to the window already open");
            true
        }
        _ => false,
    }
}

/// Removes the file when the window closes (if it is still this window's).
pub struct Listening {
    path: PathBuf,
    token: String,
}

impl Drop for Listening {
    fn drop(&mut self) {
        if read_file_at(&self.path).is_some_and(|(_, t)| t == self.token) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Listens for later starts. What they send reaches the function given to
/// `on_open`, on the UI thread. Called once the window exists.
pub fn listen(dir: &Path) -> Option<Listening> {
    let result = (|| -> std::io::Result<Listening> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        let token = new_token();
        std::fs::create_dir_all(dir)?;
        let path = dir.join(FILE);
        write_private(&path, format!("{port} {token}\n").as_bytes())?;
        let expected = token.clone();
        std::thread::Builder::new()
            .name("single-instance".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    if let Some(paths) = receive(stream, &expected) {
                        let _ = slint::invoke_from_event_loop(move || deliver(paths));
                    }
                }
            })?;
        Ok(Listening { path, token })
    })();
    match result {
        Ok(l) => Some(l),
        Err(e) => {
            log::warn!("cannot listen for later starts: {e}");
            None
        }
    }
}

type Handler = Box<dyn Fn(Vec<PathBuf>)>;

thread_local! {
    static HANDLER: std::cell::RefCell<Option<Handler>> =
        const { std::cell::RefCell::new(None) };
}

/// What to do (on the UI thread) when a later start hands over its paths
/// (none: it was started bare, so just come to the front).
pub fn on_open(f: impl Fn(Vec<PathBuf>) + 'static) {
    HANDLER.with(|h| *h.borrow_mut() = Some(Box::new(f)));
}

fn deliver(paths: Vec<PathBuf>) {
    HANDLER.with(|h| {
        if let Some(f) = &*h.borrow() {
            f(paths);
        }
    });
}

fn receive(stream: TcpStream, token: &str) -> Option<Vec<PathBuf>> {
    stream.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    if line.trim_end() != token {
        return None;
    }
    let mut paths = Vec::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let l = line.trim_end();
        if l.is_empty() {
            break;
        }
        paths.push(decode(l)?);
    }
    let _ = (&stream).write_all(b"ok\n");
    Some(paths)
}

fn read_file(dir: &Path) -> Option<(u16, String)> {
    read_file_at(&dir.join(FILE))
}

fn read_file_at(path: &Path) -> Option<(u16, String)> {
    let text = std::fs::read_to_string(path).ok()?;
    let (port, token) = text.trim().split_once(' ')?;
    Some((port.parse().ok()?, token.to_string()))
}

fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)?.write_all(data)
}

/// 128 random bits, from the standard library's randomly keyed hasher.
fn new_token() -> String {
    use std::hash::{BuildHasher, Hasher};
    let part = || {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos(),
        );
        h.write_u32(std::process::id());
        h.finish()
    };
    format!("{:016x}{:016x}", part(), part())
}

/// A path as hex, so any file name (newlines, bytes that are not UTF-8)
/// goes through intact.
fn encode(p: &Path) -> String {
    #[cfg(unix)]
    let bytes = {
        use std::os::unix::ffi::OsStrExt;
        p.as_os_str().as_bytes().to_vec()
    };
    #[cfg(not(unix))]
    let bytes = p.to_string_lossy().into_owned().into_bytes();
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn decode(s: &str) -> Option<PathBuf> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let bytes = (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect::<Option<Vec<u8>>>()?;
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Some(PathBuf::from(std::ffi::OsString::from_vec(bytes)))
    }
    #[cfg(not(unix))]
    Some(PathBuf::from(String::from_utf8(bytes).ok()?))
}

/// Windows only lets the program the user just started bring a window to
/// the front: pass that right on to the window already open.
fn allow_foreground() {
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        extern "system" {
            fn AllowSetForegroundWindow(process: u32) -> i32;
        }
        const ASFW_ANY: u32 = u32::MAX;
        unsafe {
            AllowSetForegroundWindow(ASFW_ANY);
        }
    }
}

/// Brings a window to the front (as far as the window system lets it).
pub fn raise(window: &slint::Window) {
    use slint::winit_030::WinitWindowAccessor;
    window.set_minimized(false);
    let _ = window.show();
    window.with_winit_window(|w| w.focus_window());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_round_trip() {
        for p in ["/music/a b.nsf", "/x/line\nbreak", "C:\\Música\\ü.vgm", ""] {
            assert_eq!(decode(&encode(Path::new(p))), Some(PathBuf::from(p)));
        }
    }

    #[test]
    fn nothing_to_hand_over_to() {
        let dir = std::env::temp_dir().join(format!("single-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!hand_over(&dir, &[]));
        // A file left behind by a window that is gone.
        std::fs::write(dir.join(FILE), "1 deadbeef\n").unwrap();
        assert!(!hand_over(&dir, &[PathBuf::from("a")]));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn hands_over_to_a_listener() {
        let dir = std::env::temp_dir().join(format!("single-test2-{}", std::process::id()));
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(FILE), format!("{port} t0k\n")).unwrap();
        let server = std::thread::spawn(move || {
            let (s, _) = listener.accept().unwrap();
            receive(s, "t0k")
        });
        assert!(hand_over(&dir, &[PathBuf::from("/a/b.vgm")]));
        assert_eq!(
            server.join().unwrap(),
            Some(vec![PathBuf::from("/a/b.vgm")])
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
