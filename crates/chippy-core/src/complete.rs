//! Finishing a path as it is typed in the browser's path bar.

use crate::decode::DecodeOptions;
use crate::{smb, vfs};
use std::path::{is_separator, Path, PathBuf};

/// How a path being typed can be finished: the folders (and archives) in the
/// folder typed so far, up to the last "/", whose name starts with what
/// follows it, in any case. Each ends in "/"; the start stays as typed. A
/// leading "~" is `home`. Hidden ones only when `all`, or when a "." is
/// typed. It reads the folder, which on a share can take a while; a share
/// not gone to yet is not read, as that could wake its disks.
pub fn completions(
    typed: &str,
    home: Option<&Path>,
    all: bool,
    opts: &DecodeOptions,
    max: usize,
) -> Vec<String> {
    let Some(cut) = typed.rfind(is_separator) else {
        return Vec::new();
    };
    let (head, start) = typed.split_at(cut + 1);
    let dir = match (head.strip_prefix('~'), home) {
        (Some(rest), Some(home)) => home.join(rest.trim_start_matches(is_separator)),
        _ => PathBuf::from(head),
    };
    if !(dir.is_absolute() || smb::is_url(&dir)) || smb::is_asleep(&dir) {
        return Vec::new();
    }
    let Ok(entries) =
        vfs::resolve(&dir).and_then(|n| vfs::list(&n, all || start.starts_with('.'), opts))
    else {
        return Vec::new();
    };
    let start = start.to_lowercase();
    entries
        .into_iter()
        .filter(|e| e.kind.is_container() && e.name.to_lowercase().starts_with(&start))
        .map(|e| format!("{head}{}/", e.name))
        .filter(|s| s != typed)
        .take(max)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finishes_folders() {
        let top = std::env::temp_dir().join(format!("chippy-complete-{}", std::process::id()));
        for d in ["Chiptunes", "Classics", ".hidden"] {
            std::fs::create_dir_all(top.join(d)).unwrap();
        }
        std::fs::write(top.join("chords.nsf"), b"x").unwrap();
        let opts = DecodeOptions::default();
        let at = |typed: &str| completions(typed, Some(&top), false, &opts, 8);
        let head = format!("{}/", top.display());
        assert_eq!(at(&format!("{head}ch")), [format!("{head}Chiptunes/")]);
        assert_eq!(at("~/cl"), ["~/Classics/"]);
        assert_eq!(at("~/"), ["~/Chiptunes/", "~/Classics/"]);
        assert_eq!(at("~/."), ["~/.hidden/"]);
        assert!(at("Chip").is_empty());
        assert!(at("smb://nowhere/music/").is_empty());
        std::fs::remove_dir_all(top).unwrap();
    }
}
