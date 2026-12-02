//! The small readers of text and headers: playlists (M3U, PLS, XSPF,
//! WPL), lyrics (LRC and plain), PSF headers and tags, and the sniffing of
//! a file without an extension.
#![no_main]

use chippy_core::{formats, lyrics, playlist_file, psf};
use libfuzzer_sys::fuzz_target;

mod common;

fuzz_target!(|input: &[u8]| {
    let (ext, data) = common::split(input);
    let _ = formats::sniff(data);
    if let Ok(p) = psf::parse(data) {
        let _ = p.program_data();
        let _ = p.tag("length").map(psf::parse_time_ms);
    }
    let text = String::from_utf8_lossy(data);
    let _ = playlist_file::parse(&text, &ext);
    let l = lyrics::parse(&text, &ext);
    let _ = l.text();
    let _ = l.line_at(1000);
});
