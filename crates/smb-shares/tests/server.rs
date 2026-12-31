//! Against a real server: Samba's, started here for the test. Without one
//! installed (`apt install samba`) there is nothing to test.

mod samba;

use samba::{Samba, PASSWORD};
use smb_shares::{Address, Login, Seal, Shares};
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::path::Path;

/// A key that isn't one: what is sealed is tested in `logins`.
struct Plain;
impl Seal for Plain {
    fn seal(&self, d: &[u8]) -> Option<Vec<u8>> {
        Some(d.iter().map(|b| !b).collect())
    }
    fn open(&self, d: &[u8]) -> Option<Vec<u8>> {
        self.seal(d)
    }
}

fn shares_of(samba: &Samba) -> Shares {
    Shares::new(samba.dir.path().join("logins"), Box::new(Plain)).unwrap()
}

fn noise(len: usize) -> Vec<u8> {
    let mut x = 1u32;
    (0..len)
        .map(|_| {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            (x >> 24) as u8
        })
        .collect()
}

#[test]
fn a_whole_visit() {
    let Some(mut samba) = Samba::start() else {
        return;
    };
    let films = samba.dir.path().join("films");
    let big = noise(9_000_001);
    std::fs::write(films.join("New/Größe #1/Big 100%.mkv"), &big).unwrap();
    std::fs::write(films.join("a.txt"), "hello").unwrap();
    std::fs::write(films.join("empty"), "").unwrap();
    let shares = shares_of(&samba);

    // Without a login, and with a wrong one.
    let e = shares.list(&samba.path("/films")).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::PermissionDenied, "{e}");
    assert!(e.to_string().contains("asks for a user name"), "{e}");
    let address = Address::of(&samba.path("/films")).unwrap();
    let wrong = shares.sign_in(&address, Login::new(&samba.user, "nope"));
    let e = wrong.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::PermissionDenied, "{e}");
    assert!(e.to_string().contains("does not accept"), "{e}");
    assert_eq!(shares.user(&samba.server()), None);

    // The right one, which is kept.
    let login = Login::new(&samba.user, PASSWORD);
    assert!(shares.sign_in(&address, login).unwrap());
    let shares = shares_of(&samba);
    assert_eq!(shares.user(&samba.server()).as_ref(), Some(&samba.user));

    let mut names: Vec<(String, bool, u64)> = shares
        .list(&samba.path("/films"))
        .unwrap()
        .iter()
        .map(|i| (i.name.clone(), i.dir, i.size))
        .collect();
    names.sort();
    let want = [("New", true, 0), ("a.txt", false, 5), ("empty", false, 0)];
    assert_eq!(names, want.map(|(n, d, s)| (n.to_string(), d, s)));
    let mut tops: Vec<String> = shares
        .list(&samba.path(""))
        .unwrap()
        .iter()
        .map(|i| i.name.clone())
        .collect();
    tops.sort();
    assert_eq!(tops, ["films", "open"]);

    assert!(shares.is_dir(&samba.path("/films/New")));
    assert!(shares.is_file(&samba.path("/films/A.TXT")));
    let e = shares.stat(&samba.path("/films/b.txt")).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::NotFound, "{e}");
    let e = shares.list(&samba.path("/nothing")).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::NotFound, "{e}");

    assert_eq!(shares.read(&samba.path("/films/a.txt")).unwrap(), b"hello");
    assert_eq!(shares.read(&samba.path("/films/empty")).unwrap(), b"");
    let path = samba.path("/films/New/Größe #1/Big 100%.mkv");
    assert!(shares.read(&path).unwrap() == big);
    let mut f = shares.open(&path).unwrap();
    let mut buf = [0; 1000];
    for at in [8_999_990u64, 3, 262_100, 5_000_000] {
        f.seek(SeekFrom::Start(at)).unwrap();
        let mut got = Vec::new();
        (&mut f).take(1000).read_to_end(&mut got).unwrap();
        let end = (at as usize + 1000).min(big.len());
        assert!(got == big[at as usize..end], "at {at}");
    }
    f.seek(SeekFrom::End(5)).unwrap();
    assert_eq!(f.read(&mut buf).unwrap(), 0);

    // The server goes away and comes back, in the middle of a file.
    f.seek(SeekFrom::Start(0)).unwrap();
    f.read_exact(&mut buf).unwrap();
    samba.restart();
    f.seek(SeekFrom::Start(7_000_000)).unwrap();
    f.read_exact(&mut buf).unwrap();
    assert!(buf == big[7_000_000..7_001_000]);
    assert!(shares.list(&samba.path("/films/New")).is_ok());

    // Signed out: asked again, and the file is gone.
    shares.sign_out(&samba.server());
    assert!(!samba.dir.path().join("logins").exists());
    assert!(shares.list(&samba.path("/films")).is_err());
}

#[test]
fn open_to_all() {
    let Some(samba) = Samba::start() else { return };
    std::fs::write(samba.dir.path().join("open/x"), "1").unwrap();
    let shares = shares_of(&samba);
    let got = shares.list(&samba.path("/open"));
    assert_eq!(got.unwrap()[0].name, "x");
}

#[test]
fn nobody_there() {
    let dir = tempfile::tempdir().unwrap();
    let shares = Shares::new(dir.path().join("logins"), Box::new(Plain)).unwrap();
    // (A port nothing listens on.)
    let e = shares.list(Path::new("smb://127.0.0.1:1/x")).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::TimedOut, "{e}");
    let e = shares.list(Path::new("/tmp")).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
}

#[cfg(feature = "serve")]
#[test]
fn over_http() {
    use std::io::Write;
    let Some(samba) = Samba::start() else { return };
    let data = noise(1_000_000);
    std::fs::write(samba.dir.path().join("films/Ä 1.mkv"), &data).unwrap();
    let shares = shares_of(&samba);
    let address = Address::of(&samba.path("/films")).unwrap();
    let login = Login::new(&samba.user, PASSWORD);
    shares.sign_in(&address, login).unwrap();
    let server = smb_shares::Server::start(shares).unwrap();
    let url = server.url(&samba.path("/films/Ä 1.mkv")).unwrap();
    let ask = |url: &str, more: &str| {
        let rest = url.strip_prefix("http://").unwrap();
        let (host, target) = rest.split_once('/').unwrap();
        let mut s = std::net::TcpStream::connect(host).unwrap();
        write!(s, "GET /{target} HTTP/1.1\r\nHost: {host}\r\n{more}\r\n").unwrap();
        let mut all = Vec::new();
        s.read_to_end(&mut all).unwrap();
        let end = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let body = all.split_off(end + 4);
        (String::from_utf8(all).unwrap(), body)
    };
    let (head, body) = ask(&url, "");
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert!(body == data);
    let (head, body) = ask(&url, "Range: bytes=999990-\r\n");
    assert!(head.starts_with("HTTP/1.1 206"), "{head}");
    assert!(head.contains("Content-Range: bytes 999990-999999/1000000"));
    assert!(body == data[999_990..]);
    let (head, _) = ask(&url, "Range: bytes=1000000-\r\n");
    assert!(head.starts_with("HTTP/1.1 416"), "{head}");
    let (head, _) = ask(&url.replace("%C3%84", "B"), "");
    assert!(head.starts_with("HTTP/1.1 404"), "{head}");
    // Without the secret word: no.
    let (word, _) = url[7..].split_once('/').unwrap().1.split_once('/').unwrap();
    let (head, _) = ask(&url.replace(word, &"0".repeat(word.len())), "");
    assert!(head.starts_with("HTTP/1.1 404"), "{head}");
}
