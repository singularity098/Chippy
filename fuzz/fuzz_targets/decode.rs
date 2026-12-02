//! Opens a music file as Chippy does when it is listed and played: its
//! tracks, its tags, then a second or so of its first two tracks' sound
//! and a seek.
#![no_main]

use chippy_core::decode::{self, DecodeOptions};
use chippy_core::vfs::{Location, TrackRef};
use chippy_core::{formats, meta};
use libfuzzer_sys::fuzz_target;

mod common;

fuzz_target!(|input: &[u8]| {
    let (ext, data) = common::split(input);
    let _ = formats::sniff(data);
    let file = common::TempFile::new(&ext, data);
    let loc = Location::Fs(file.0.clone());
    let opts = DecodeOptions::default();
    let subs: Vec<Option<u32>> = match decode::track_list(&loc, &opts) {
        Ok(l) if l.len() > 1 => l.iter().take(2).map(|t| Some(t.index)).collect(),
        _ => vec![None],
    };
    for sub in subs {
        let t = TrackRef {
            loc: loc.clone(),
            sub,
        };
        let _ = meta::read(&t, &opts);
        let Ok(mut d) = decode::open_decoder(&t, &opts) else {
            continue;
        };
        let _ = d.duration_ms();
        let mut buf = vec![0f32; 2 * 4096];
        let mut frames = 0;
        while frames < d.sample_rate().min(192_000) as usize {
            match d.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => frames += n,
            }
        }
        let _ = d.seek(500);
        let _ = d.read(&mut buf);
        let _ = d.seek(0);
        let _ = d.read(&mut buf);
    }
});
