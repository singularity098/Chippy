// Shared by the fuzz targets. An input is a file name's extension, a NUL,
// then the file's bytes ("nsf\0NESM\x1a..."), so the fuzzer changes what a
// file is named as well as what is in it. With no NUL in the first bytes,
// the file has no extension (Chippy then judges it by its first bytes).

#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

pub fn split(input: &[u8]) -> (String, &[u8]) {
    match input.iter().take(10).position(|&b| b == 0) {
        Some(i) => {
            let ext: String = String::from_utf8_lossy(&input[..i])
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '_'))
                .collect();
            (ext, &input[i + 1..])
        }
        None => (String::new(), input),
    }
}

/// A file holding `data`, named with `ext`, removed when dropped. Each is
/// named afresh: Chippy keeps what it read from a file by its path, time
/// and size, which a file written over in the same instant would share.
pub struct TempFile(pub PathBuf);

impl TempFile {
    pub fn new(ext: &str, data: &[u8]) -> TempFile {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!("chippy-fuzz-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let n = N.fetch_add(1, Ordering::Relaxed);
        let name = if ext.is_empty() {
            format!("f{n}")
        } else {
            format!("f{n}.{ext}")
        };
        let path = dir.join(name);
        std::fs::write(&path, data).unwrap();
        TempFile(path)
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
