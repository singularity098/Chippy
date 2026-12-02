//! Looks inside an archive or disc image (zip, 7z, tar, RAR, ISO, CHD,
//! CUE...) as the file browser does: lists it, its folders, and reads the
//! first few files in it.
#![no_main]

use chippy_core::decode::DecodeOptions;
use chippy_core::vfs::{self, EntryKind, Node};
use libfuzzer_sys::fuzz_target;

mod common;

fuzz_target!(|input: &[u8]| {
    let (ext, data) = common::split(input);
    let file = common::TempFile::new(&ext, data);
    let opts = DecodeOptions::default();
    let Ok(node) = vfs::resolve(&file.0) else {
        return;
    };
    let mut todo = vec![(node, 0)];
    let mut read = 0;
    while let Some((node, depth)) = todo.pop() {
        let Ok(entries) = vfs::list(&node, true, &opts) else {
            continue;
        };
        for e in entries.iter().take(16) {
            match e.kind {
                EntryKind::Dir | EntryKind::Archive if depth < 2 => {
                    if let Ok(n) = vfs::resolve(&e.vpath) {
                        todo.push((n, depth + 1));
                    }
                }
                _ if read < 4 => {
                    if let Some(t) = &e.track {
                        read += 1;
                        let _ = t.loc.read();
                    }
                }
                _ => {}
            }
        }
    }
});
