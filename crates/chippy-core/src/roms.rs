//! ROM files some chips and machines need, which Chippy can't ship: the
//! person puts them beside their music (or in any folder above it), or in
//! the `roms` folder of Chippy's settings folder.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use crate::files;
use crate::vfs::Location;

/// A ROM Chippy can use when it is found.
pub struct Rom {
    /// The file names it goes by (letter case is ignored).
    pub names: &'static [&'static str],
    /// Its size in bytes: other files of the same name are passed over.
    pub size: usize,
    /// What plays better with it, for the settings.
    pub what: &'static str,
    /// The CRC-32s of the known good dumps (MAME's and VICE's). Another
    /// file of the right size is still used, but the settings flag it.
    pub crcs: &'static [u32],
}

/// The YM2608 (OPNA)'s rhythm samples (bass drum, snare, cymbal, hi-hat,
/// tom, rim shot): PC-98 and PC-88 music in S98 and VGM files.
pub const YM2608_RHYTHM: Rom = Rom {
    names: &["ym2608_adpcm_rom.bin", "2608_rom.bin", "ym2608.rom"],
    size: 0x2000,
    what: "PC-98 / PC-88 rhythm drums (YM2608) in S98 and VGM files; without it they are silent",
    crcs: &[0x23c9_e0d8],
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
    crcs: &[0x3aa9_3ef3],
};

/// The Commodore 64's KERNAL, BASIC and character ROMs. libsidplayfp has
/// stand-ins for most tunes; the real ones play the rest (tunes that call
/// the KERNAL in unusual ways, and BASIC programs).
pub const C64_KERNAL: Rom = Rom {
    names: &["kernal", "kernal.rom", "kernal.bin", "kernal-901227-03.bin"],
    size: 0x2000,
    // Revisions 3, 2 and 1.
    what: "Commodore 64 KERNAL, for the few SID tunes the built-in stand-in can't play",
    crcs: &[0xdbe3_e7c7, 0xa5c6_87b3, 0xdce7_82fa],
};
pub const C64_BASIC: Rom = Rom {
    names: &["basic", "basic.rom", "basic.bin", "basic-901226-01.bin"],
    size: 0x2000,
    what: "Commodore 64 BASIC, for SID tunes written in BASIC",
    crcs: &[0xf833_d117],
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
    crcs: &[0xec42_72ee],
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

/// The ROM folder chosen in the settings ([`crate::settings::Settings::rom_dir`]).
static CHOSEN: RwLock<Option<PathBuf>> = RwLock::new(None);

/// Where ROMs were found for each folder of music, by [`find`].
static SEEN: Mutex<Option<HashMap<(usize, PathBuf), Found>>> = Mutex::new(None);

/// Sets the ROM folder chosen in the settings (looked in for all music).
pub fn set_chosen_dir(d: Option<PathBuf>) {
    *CHOSEN.write().unwrap() = d;
    *SEEN.lock().unwrap() = None;
}

/// The folders that serve all of the music: the chosen one, then (but on
/// Android, where people can't reach it) [`dir`].
fn shared_dirs() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = CHOSEN.read().unwrap().iter().cloned().collect();
    if !cfg!(target_os = "android") {
        out.push(dir());
    }
    out
}

/// The settings' note on ROM files: what they are and where they go
/// (the ROMs themselves are listed by [`status`]).
pub fn settings_text() -> String {
    let place = if cfg!(target_os = "android") {
        "Put them in the ROM folder chosen above, beside the music that needs them, or in any folder above it (your music folder, say).".to_string()
    } else {
        format!(
            "Put them beside the music that needs them, in any folder above it, or in {}.",
            dir().display()
        )
    };
    format!(
        "Chippy plays everything without ROM files, but a few chips and machines play better (or at all) with the real ones, which can't be shipped with it. Letter case doesn't matter; the size must match.\n\n{place} Only ROMs in a music folder (or above it){} are checked here: others still work for the music beside them.",
        if cfg!(target_os = "android") { "" } else { " or in that folder" }
    )
}

/// What the settings show for a ROM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RomState {
    /// Not in any of the folders looked in.
    Missing,
    /// Found, and its checksum is a known good dump's.
    Good,
    /// Found with the right size but an unknown checksum (a bad or
    /// altered dump): it is used, but may not play right.
    Unknown,
}

/// A ROM's line in the settings.
#[derive(Debug, Clone)]
pub struct RomStatus {
    /// Its main file name.
    pub name: &'static str,
    /// "8 KB".
    pub size: String,
    pub what: &'static str,
    pub state: RomState,
    /// Where it was found.
    pub path: Option<PathBuf>,
}

impl RomStatus {
    /// The state in words, for the settings: "Found in …, checksum OK".
    pub fn state_text(&self) -> String {
        let at = self
            .path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        match self.state {
            RomState::Missing => "Not found".to_string(),
            RomState::Good => format!("OK (checksum matches): {at}"),
            RomState::Unknown => format!(
                "Found, but its checksum isn't a known good dump's, so it may not play right: {at}"
            ),
        }
    }
}

/// Whether `data` is a known good dump of `rom`.
pub fn is_good(rom: &Rom, data: &[u8]) -> bool {
    rom.crcs.contains(&crc32fast::hash(data))
}

/// Each ROM's state, looked for in the music folders `music`, the folders
/// above them, the chosen ROM folder and [`dir`]: the places that serve all of the music. A good
/// dump is preferred to another file of the right size.
pub fn status(music: &[PathBuf]) -> Vec<RomStatus> {
    let mut folders: Vec<PathBuf> = Vec::new();
    // (Asked for with every change of the settings: not over a network.)
    for m in music.iter().filter(|m| !files::on_share(m)) {
        for d in m.ancestors() {
            if !folders.iter().any(|f| f == d) {
                folders.push(d.to_path_buf());
            }
        }
    }
    folders.extend(shared_dirs());
    status_in(&folders)
}

/// Each ROM's state, looked for in `folders`, in order.
fn status_in(folders: &[PathBuf]) -> Vec<RomStatus> {
    ALL.iter()
        .map(|r| {
            let mut state = RomState::Missing;
            let mut path = None;
            for d in folders {
                let Some((p, data)) = file_in(r, d) else {
                    continue;
                };
                if is_good(r, &data) {
                    state = RomState::Good;
                    path = Some(p);
                    break;
                }
                if state == RomState::Missing {
                    state = RomState::Unknown;
                    path = Some(p);
                }
            }
            RomStatus {
                name: r.names[0],
                size: size_text(r.size),
                what: r.what,
                state,
                path,
            }
        })
        .collect()
}

fn size_text(size: usize) -> String {
    if size.is_multiple_of(1024) {
        format!("{} KB", size / 1024)
    } else {
        format!("{size} bytes")
    }
}

type Found = Option<Arc<Vec<u8>>>;

/// The ROM, looked for beside `near`, in the folders above it, then in
/// the chosen ROM folder and [`dir`]. Remembered per folder.
pub fn find(rom: &Rom, near: &Location) -> Found {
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
            .chain(shared_dirs())
            .find_map(|d| in_folder(rom, &d))
    });
    SEEN.lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(key, found.clone());
    found
}

fn in_folder(rom: &Rom, dir: &Path) -> Found {
    file_in(rom, dir).map(|(_, d)| Arc::new(d))
}

/// The ROM's file in `dir`, if one of its names with its size is there.
fn file_in(rom: &Rom, dir: &Path) -> Option<(PathBuf, Vec<u8>)> {
    files::read_dir(dir).ok()?.iter().find_map(|e| {
        let name = e.name().to_lowercase();
        if !rom.names.contains(&name.as_str()) {
            return None;
        }
        let md = e.metadata().ok()?;
        if !md.file || md.len != rom.size as u64 {
            return None;
        }
        files::read(&e.path()).ok().map(|d| (e.path(), d))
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
    }

    #[test]
    fn status_tells_missing_unknown_and_good() {
        let dir = tempfile::tempdir().unwrap();
        let music = dir.path().join("Music");
        std::fs::create_dir_all(&music).unwrap();
        // Right size, not a known dump.
        std::fs::write(music.join("Coleco.ROM"), vec![7u8; 0x2000]).unwrap();
        let st = status_in(std::slice::from_ref(&music));
        let of = |n: &str| st.iter().find(|s| s.name == n).unwrap().clone();
        assert_eq!(of("coleco.rom").state, RomState::Unknown);
        assert_eq!(of("coleco.rom").size, "8 KB");
        assert_eq!(of("chargen").state, RomState::Missing);
        assert!(of("chargen").state_text().contains("Not found"));
        // A file whose checksum is on the list counts as good.
        let data = vec![0u8; 16];
        let fake = Rom {
            names: &["x.bin"],
            size: 16,
            what: "",
            crcs: Box::leak(Box::new([crc32fast::hash(&data)])),
        };
        assert!(is_good(&fake, &data) && !is_good(&COLECO_BIOS, &data));
    }
}
