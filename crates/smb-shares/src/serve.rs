//! The shares' files over HTTP, for a player that opens addresses, not
//! files of ours (mpv, FFmpeg). Only this device can reach it, and other
//! apps on it can't guess the addresses: they start with a long random
//! word, new with each start.

use crate::{lock, Address, File, Shares};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Files let go of, for the next request: a player seeks by asking anew.
type Idle = Arc<Mutex<Vec<(Address, Instant, File)>>>;
const IDLE_FILES: usize = 4;
const IDLE_FOR: Duration = Duration::from_secs(30);

pub struct Server {
    port: u16,
    word: String,
}

impl Server {
    pub fn start(shares: Shares) -> io::Result<Server> {
        let mut random = [0u8; 24];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut random)?;
        let word: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        let idle = Idle::default();
        let sweep = idle.clone();
        shares.spawn(async move {
            // (An open file can't be changed by others.)
            loop {
                tokio::time::sleep(IDLE_FOR / 2).await;
                lock(&sweep).retain(|f| f.1.elapsed() < IDLE_FOR);
            }
        });
        let expected = word.clone();
        std::thread::Builder::new()
            .name("shares-http".into())
            .spawn(move || {
                for s in listener.incoming().flatten() {
                    let (shares, idle, word) = (shares.clone(), idle.clone(), expected.clone());
                    let answering = std::thread::Builder::new()
                        .name("shares-file".into())
                        .spawn(move || {
                            if let Err(e) = answer(s, &shares, &idle, &word) {
                                log::debug!("a player let go of a file: {e}");
                            }
                        });
                    if let Err(e) = answering {
                        log::warn!("no thread for a player: {e}");
                    }
                }
            })?;
        Ok(Server { port, word })
    }

    /// Where a player finds the file: the same each time it is asked.
    pub fn url(&self, path: &Path) -> Option<String> {
        let a = Address::of(path)?.to_string();
        let a = encode(a.strip_prefix("smb://")?);
        Some(format!("http://127.0.0.1:{}/{}/{a}", self.port, self.word))
    }
}

fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                out.push(b as char)
            }
            _ => out += &format!("%{b:02X}"),
        }
    }
    out
}

fn decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            out.push(u8::from_str_radix(s.get(i + 1..i + 3)?, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// `bytes=from-to`, as the first byte and the one after the last. None: it
/// is not in the file.
fn range(header: &str, len: u64) -> Option<(u64, u64)> {
    let (from, to) = header.trim().strip_prefix("bytes=")?.split_once('-')?;
    let (from, end) = match (from.trim(), to.trim()) {
        ("", n) => (len.saturating_sub(n.parse().ok()?), len),
        (f, "") => (f.parse().ok()?, len),
        (f, t) => (f.parse().ok()?, t.parse::<u64>().ok()?.saturating_add(1)),
    };
    (from < end.min(len)).then_some((from, end.min(len)))
}

fn answer(stream: TcpStream, shares: &Shares, idle: &Idle, word: &str) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_nodelay(true)?;
    let mut lines = BufReader::new((&stream).take(64 << 10)).lines();
    let request = lines.next().ok_or(io::ErrorKind::UnexpectedEof)??;
    let mut wanted = None;
    for l in lines {
        let l = l?;
        if l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':') {
            if k.eq_ignore_ascii_case("range") {
                wanted = Some(v.to_string());
            }
        }
    }
    let mut out = &stream;
    let mut refuse = |status: &str| {
        write!(
            out,
            "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
    };
    let mut parts = request.split(' ');
    let (method, target) = (parts.next(), parts.next().unwrap_or_default());
    let head = match method {
        Some("GET") => false,
        Some("HEAD") => true,
        _ => return refuse("405 Method Not Allowed"),
    };
    let path = target
        .strip_prefix('/')
        .and_then(|t| t.strip_prefix(word))
        .and_then(|t| t.strip_prefix('/'))
        .and_then(decode);
    let address = path.and_then(|p| Address::of(Path::new(&format!("smb://{p}"))));
    let Some(address) = address else {
        return refuse("404 Not Found");
    };
    let before = {
        let mut all = lock(idle);
        let i = all.iter().position(|f| f.0 == address);
        i.map(|i| all.swap_remove(i).2)
    };
    let file = match before {
        Some(f) => f,
        None => match shares.open(&address.to_path()) {
            Ok(f) => f,
            Err(e) => {
                log::warn!("a file on a share can't be played: {e}");
                return refuse(match e.kind() {
                    io::ErrorKind::NotFound => "404 Not Found",
                    io::ErrorKind::PermissionDenied => "403 Forbidden",
                    _ => "502 Bad Gateway",
                });
            }
        },
    };
    let len = file.len();
    let (status, from, to) = match &wanted {
        None => ("200 OK", 0, len),
        Some(w) => match range(w, len) {
            Some((f, t)) => ("206 Partial Content", f, t),
            None => {
                return write!(
                    out,
                    "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{len}\r\n\
                     Content-Length: 0\r\nConnection: close\r\n\r\n"
                )
            }
        },
    };
    let mut header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/octet-stream\r\n\
         Accept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n",
        to - from
    );
    if wanted.is_some() {
        header += &format!("Content-Range: bytes {from}-{}/{len}\r\n", to - 1);
    }
    write!(out, "{header}\r\n")?;
    let sent = if head {
        Ok(())
    } else {
        send(&file, from, to, out)
    };
    let mut all = lock(idle);
    all.push((address, Instant::now(), file));
    if all.len() > IDLE_FILES {
        all.remove(0);
    }
    sent
}

fn send(file: &File, mut at: u64, to: u64, mut out: &TcpStream) -> io::Result<()> {
    let mut buf = vec![0; 128 << 10];
    while at < to {
        let want = (to - at).min(buf.len() as u64) as usize;
        let n = file.read_at(at, &mut buf[..want])?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        at += n as u64;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        assert_eq!(range("bytes=0-", 10), Some((0, 10)));
        assert_eq!(range(" bytes=2-4", 10), Some((2, 5)));
        assert_eq!(range("bytes=2-99", 10), Some((2, 10)));
        assert_eq!(range("bytes=-3", 10), Some((7, 10)));
        assert_eq!(range("bytes=10-", 10), None);
        assert_eq!(range("bytes=0-", 0), None);
    }

    #[test]
    fn names_survive() {
        let s = "nas/films/Größe #1 100%?.mkv";
        assert!(encode(s).is_ascii() && !encode(s).contains(['#', '?', ' ']));
        assert_eq!(decode(&encode(s)).as_deref(), Some(s));
        assert_eq!(decode("%zz"), None);
        assert_eq!(decode("%c"), None);
    }
}
