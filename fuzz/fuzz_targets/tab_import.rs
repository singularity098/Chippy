//! Imports a MIDI file or chiptune as tab (what Tabby does through
//! chippy-tab): its tunes, then the notes of the first, over ten seconds.
#![no_main]

use libfuzzer_sys::fuzz_target;

mod common;

fuzz_target!(|input: &[u8]| {
    let (ext, data) = common::split(input);
    let file = common::TempFile::new(&ext, data);
    if !chippy_tab::supported(&file.0.to_string_lossy()) {
        return;
    }
    let _ = chippy_tab::tunes(&file.0);
    let _ = chippy_tab::import_document(&file.0, None, Some(10_000));
});
