//! ROM files some chips and machines need, which Chippy can't ship: the
//! person puts them beside their music (or in any folder above it), or in
//! the `roms` folder of Chippy's settings folder.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::vfs::Location;

/// A ROM Chippy can use when it is found.
pub struct Rom {
    /// The file names it goes by (letter case is ignored).
    pub names: &'static [&'static str],
    /// Its size in bytes: other files of the same name are passed over.
    pub size: usize,
    /// What plays better with it, for the settings.
    pub what: &'static str,
}

/// The YM2608 (OPNA)'s rhythm samples (bass drum, snare, cymbal, hi-hat,
/// tom, rim shot): PC-98 and PC-88 music in S98 and VGM files.
pub const YM2608_RHYTHM: Rom = Rom {
    names: &["ym2608_adpcm_rom.bin", "2608_rom.bin", "ym2608.rom"],
    size: 0x2000,
    what: "PC-98 / PC-88 rhythm drums (YM2608) in S98 and VGM files; without it they are silent",
};

/// The ColecoVision's BIOS: its SGC files run on it.
pub const COLECO_BIOS: Rom = Rom {
    names: &[
        "coleco.rom",
        "colecovision.rom",
        "coleco.bin",
        "colecovision.bin",
    ],
    size: 0x2000,
    what: "ColecoVision music in SGC files; without it they don't open",
};

/// The Commodore 64's KERNAL, BASIC and character ROMs. libsidplayfp has
/// stand-ins for most tunes; the real ones play the rest (tunes that call
/// the KERNAL in unusual ways, and BASIC programs).
pub const C64_KERNAL: Rom = Rom {
    names: &["kernal", "kernal.rom", "kernal.bin", "kernal-901227-03.bin"],
    size: 0x2000,
    what: "Commodore 64 KERNAL, for the few SID tunes the built-in stand-in can't play",
};
pub const C64_BASIC: Rom = Rom {
    names: &["basic", "basic.rom", "basic.bin", "basic-901226-01.bin"],
    size: 0x2000,
    what: "Commodore 64 BASIC, for SID tunes written in BASIC",
};
pub const C64_CHARGEN: Rom = Rom {
    names: &[
        "chargen",
        "chargen.rom",
        "chargen.bin",
        "characters-901225-01.bin",
        "chargen-901225-01.bin",
    ],
    size: 0x1000,
    what: "Commodore 64 character ROM, read by a handful of SID tunes",
};

/// Every ROM Chippy looks for.
pub const ALL: &[&Rom] = &[
    &YM2608_RHYTHM,
    &COLECO_BIOS,
    &C64_KERNAL,
    &C64_BASIC,
    &C64_CHARGEN,
];

/// The settings folder's `roms` folder.
pub fn dir() -> PathBuf {
    crate::settings::config_dir().join("roms")
}

/// The settings' note on ROM files: what they are, then where they go.
pub fn settings_text() -> String {
    let place = if cfg!(target_os = "android") {
        "Put them beside the music that needs them, or in any folder above it (your music folder, say).".to_string()
    } else {
        format!(
            "Put them beside the music that needs them, in any folder above it, or in {}.",
            dir().display()
        )
    };
    format!(
        "Chippy plays everything without ROM files, but a few chips and machines play better (or at all) with the real ones, which can't be shipped with it. Letter case doesn't matter; the size must match.\n\n{}\n\n{place}",
        summary()
    )
}

/// A line per ROM for the settings: its file name, size and use.
pub fn summary() -> String {
    ALL.iter()
        .map(|r| {
            let size = if r.size % 1024 == 0 {
                format!("{} KB", r.size / 1024)
            } else {
                format!("{} bytes", r.size)
            };
            format!("• {} ({size}): {}.", r.names[0], r.what)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

type Found = Option<Arc<Vec<u8>>>;

/// The ROM, looked for beside `near`, in the folders above it, then in
/// [`dir`]. Remembered per folder.
pub fn find(rom: &Rom, near: &Location) -> Found {
    static SEEN: Mutex<Option<HashMap<(usize, PathBuf), Found>>> = Mutex::new(None);
    let start = match near {
        Location::Fs(p) => p.parent().map(Path::to_path_buf),
        Location::Archive { archive, .. } => archive.parent().map(Path::to_path_buf),
    }
    .unwrap_or_default();
    let key = (rom as *const Rom as usize, start.clone());
    if let Some(v) = SEEN.lock().unwrap().as_ref().and_then(|m| m.get(&key)) {
        return v.clone();
    }
    let in_archive = || {
        let Location::Archive { .. } = near else {
            return None;
        };
        rom.names.iter().find_map(|n| {
            let d = near.sibling(n)?.read().ok()?;
            (d.len() == rom.size).then_some(d)
        })
    };
    let found = in_archive().or_else(|| {
        start
            .ancestors()
            .map(Path::to_path_buf)
            .chain(std::iter::once(dir()))
            .find_map(|d| in_folder(rom, &d))
    });
    SEEN.lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(key, found.clone());
    found
}

fn in_folder(rom: &Rom, dir: &Path) -> Found {
    std::fs::read_dir(dir).ok()?.flatten().find_map(|e| {
        let name = e.file_name().to_string_lossy().to_lowercase();
        if !rom.names.contains(&name.as_str()) {
            return None;
        }
        let md = std::fs::metadata(e.path()).ok()?;
        if !md.is_file() || md.len() != rom.size as u64 {
            return None;
        }
        std::fs::read(e.path()).ok().map(Arc::new)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn found_in_a_folder_above() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::create_dir_all(d.join("PC-98/Game")).unwrap();
        std::fs::write(d.join("YM2608_ADPCM_ROM.bin"), vec![7u8; 0x2000]).unwrap();
        // The wrong size is passed over.
        std::fs::write(d.join("PC-98/ym2608_adpcm_rom.bin"), vec![1u8; 10]).unwrap();
        let song = Location::Fs(d.join("PC-98/Game/01.s98"));
        let rom = find(&YM2608_RHYTHM, &song).unwrap();
        assert_eq!(rom[0], 7);
        assert!(summary().contains("ym2608_adpcm_rom.bin (8 KB)"));
    }
}
