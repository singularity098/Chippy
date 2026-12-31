//! The real yt-dlp, fetched from the web, on real addresses:
//!
//!     CHIPPY_URLS="https://… https://…" cargo test -p chippy-engine --test ytdlp_real -- --ignored --nocapture

use chippy_core::decode::{self, DecodeOptions};
use chippy_core::vfs::{Location, TrackRef};
use chippy_engine::remote::Fetch;
use std::time::Duration;

#[test]
#[ignore = "needs the web"]
fn plays_what_is_on_pages() {
    let home = tempfile::tempdir().unwrap();
    std::env::set_var("CHIPPY_HOME", home.path());
    let urls = std::env::var("CHIPPY_URLS").expect("CHIPPY_URLS");
    for url in urls.split_whitespace() {
        let f = Fetch::start(url, None, Vec::new()).unwrap();
        let mut stage = None;
        let path = loop {
            if stage != Some(f.stage()) {
                stage = Some(f.stage());
                println!("{}", f.stage());
            }
            if let Some(r) = f.finished() {
                break r.unwrap();
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let track = TrackRef::file(Location::Fs(path.clone()));
        let mut d = decode::open_decoder(&track, &DecodeOptions::default()).unwrap();
        let mut heard = 0.0f32;
        let mut buf = vec![0.0f32; 8192];
        for _ in 0..20 {
            let n = d.read(&mut buf).unwrap();
            heard = buf[..n].iter().fold(heard, |m, s| m.max(s.abs()));
        }
        println!(
            "{} ({:?} ms), peak {heard}",
            path.display(),
            d.duration_ms()
        );
        assert!(heard > 0.0, "{url} is silent");
    }
}
