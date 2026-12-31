//! Opening a page: a stand-in for yt-dlp is asked, as the real one would be.
//! (A test binary of its own: Chippy keeps its folders in the environment.)
#![cfg(unix)]

use chippy_engine::remote::Fetch;
use chippy_engine::ytdlp::{self, Programs, Supply};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Answers by the page's name, and notes the cookies it was given.
const STAND_IN: &str = r##"#!/bin/sh
for a; do last="$a"; done
case "$*" in
*--load-info-json*)
  while [ "$1" != --load-info-json ]; do shift; done
  grep -q 'AC/DC' "$2" || exit 4
  echo "chippy 2 4 NA"
  printf OggS > sound.webm
  exit;;
esac
prev=; for a; do [ "$prev" = --cookies ] && cp "$a" "$HOME/seen" && echo new >> "$a"; prev="$a"; done
case "$last" in
*song) echo '{"title": "AC/DC: Live?", "ext": "webm", "formats": []}';;
*one) case "$*" in
  *--playlist-items*) echo '{"entries": [{"title": "AC/DC", "ext": "webm"}]}';;
  *) echo '{"entries": [{"url": "x"}]}';; esac;;
*list) echo '{"entries": [{"url": "x"}, {"url": "y"}]}';;
*live) echo '{"title": "Radio", "ext": "mp4", "is_live": true}';;
*old) [ -f "$HOME/renewed" ] || { echo "ERROR: [site] broken; please report this" >&2; exit 1; }
  echo '{"title": "AC/DC new", "ext": "webm"}';;
*) echo "ERROR: Unsupported URL: $last" >&2; exit 1;;
esac
"##;

static RENEWED: AtomicUsize = AtomicUsize::new(0);

struct StandIn(PathBuf);

impl Supply for StandIn {
    fn programs(&self, renew: bool) -> Option<Programs> {
        if renew {
            RENEWED.fetch_add(1, Ordering::Relaxed);
            std::fs::write(self.0.join("renewed"), "").unwrap();
        }
        Some(Programs {
            program: "sh".into(),
            args: vec![self.0.join("yt-dlp").display().to_string()],
            env: vec![("HOME".into(), self.0.display().to_string())],
            qjs: None,
        })
    }
}

/// A site where every address is a page.
fn site() -> String {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("http://{}", l.local_addr().unwrap());
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            let _ = s.read(&mut [0u8; 2048]);
            let body = "<!DOCTYPE html><p>A page";
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    at
}

fn open(url: &str, cookies: Option<&str>) -> Result<PathBuf, String> {
    let f = Fetch::start(url, cookies, Vec::new()).map_err(|e| format!("{e:#}"))?;
    let start = Instant::now();
    loop {
        if let Some(r) = f.finished() {
            return r.map_err(|e| format!("{e:#}"));
        }
        assert!(start.elapsed() < Duration::from_secs(20), "{:?}", f.stage());
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn name(p: &Path) -> String {
    p.file_name().unwrap().to_string_lossy().into_owned()
}

#[test]
fn a_page_goes_to_ytdlp() {
    let home = tempfile::tempdir().unwrap();
    std::env::set_var("CHIPPY_HOME", home.path());
    let tools = tempfile::tempdir().unwrap();
    std::fs::write(tools.path().join("yt-dlp"), STAND_IN).unwrap();
    ytdlp::set_supply(Box::new(StandIn(tools.path().to_path_buf())));
    let at = site();

    let jar = "# Netscape HTTP Cookie File\n.a.org\tTRUE\t/\tTRUE\t0\tid\t5\n";
    let p = open(&format!("{at}/song"), Some(jar)).unwrap();
    assert_eq!(name(&p), "AC_DC_ Live_.webm");
    assert_eq!(std::fs::read(&p).unwrap(), b"OggS");
    // It had the cookies, and none are left lying about.
    let seen = std::fs::read_to_string(tools.path().join("seen")).unwrap();
    assert_eq!(seen, jar);
    let work = home.path().join("yt-dlp/work");
    assert_eq!(std::fs::read_dir(work).unwrap().count(), 0);

    assert_eq!(
        name(&open(&format!("{at}/one"), None).unwrap()),
        "AC_DC.webm"
    );
    let why = |page: &str| open(&format!("{at}/{page}"), None).unwrap_err();
    assert!(why("list").contains("playlist"));
    assert!(why("live").contains("live stream"));
    assert!(why("nothing").contains("no music on that page"));
    assert_eq!(RENEWED.load(Ordering::Relaxed), 0);

    // A site that changed: once, with a newer yt-dlp.
    assert_eq!(
        name(&open(&format!("{at}/old"), None).unwrap()),
        "AC_DC new.webm"
    );
    assert_eq!(RENEWED.load(Ordering::Relaxed), 1);
    std::fs::remove_file(tools.path().join("renewed")).unwrap();
    assert_eq!(why("old"), "yt-dlp: [site] broken");
    assert_eq!(RENEWED.load(Ordering::Relaxed), 1);

    assert!(open(&format!("{at}/song"), Some("no cookies"))
        .unwrap_err()
        .contains("not a cookies.txt"));
}
