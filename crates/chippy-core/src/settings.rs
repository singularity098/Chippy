//! Chippy's settings, kept as JSON in the user's config folder
//! (`CHIPPY_HOME` overrides where).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::decode::DecodeOptions;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

impl Repeat {
    pub fn next(self) -> Repeat {
        match self {
            Repeat::Off => Repeat::All,
            Repeat::All => Repeat::One,
            Repeat::One => Repeat::Off,
        }
    }
    pub fn index(self) -> i32 {
        self as i32
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Column {
    pub id: String,
    pub visible: bool,
    pub width: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Where the file browser starts (its home button); one of
    /// `music_dirs`.
    pub music_dir: Option<PathBuf>,
    /// Every music folder, switched between in the file browser.
    pub music_dirs: Vec<PathBuf>,
    /// Bring back the last playlist, track and place at start-up.
    pub restore_session: bool,
    /// List every file, not only folders, archives and music.
    pub show_all_files: bool,
    /// A file opened from outside (command line, file manager) brings the
    /// other music of its folder along as the playlist.
    pub open_folder_as_playlist: bool,
    /// A file played from the file browser brings the rest of the listing
    /// (its folder, archive or multi-track file) along as the playlist;
    /// otherwise it plays on its own.
    pub browser_folder_playlist: bool,
    /// A single click of the mouse opens a folder or plays a file in the
    /// file browser (else a click picks and a double-click opens). A
    /// finger always opens with a tap.
    pub single_click: bool,
    /// The file browser comes in when the mouse rests on the left edge.
    pub hover_opens_browser: bool,
    /// The same for the settings and the right edge. None (as saved before
    /// the two were told apart): as the browser's.
    pub hover_opens_settings: Option<bool>,
    /// How wide the file browser is (logical pixels), dragged at its edge.
    pub browser_width: f32,
    pub volume: f32,
    /// Every start begins at `start_volume` (0..1) rather than the volume
    /// last set.
    pub reset_volume: bool,
    pub start_volume: f32,
    /// Evens out the loudness of files tagged with their ReplayGain.
    pub replaygain: crate::replaygain::Mode,
    pub repeat: Repeat,
    pub shuffle: bool,
    pub theme: String,
    pub fullscreen: bool,
    pub window_width: u32,
    pub window_height: u32,
    pub maximized: bool,
    /// Where the window was (its outer top-left corner, in physical
    /// pixels), when the window system says.
    pub window_x: Option<i32>,
    pub window_y: Option<i32>,
    /// How much bigger than the system's size text and controls are drawn
    /// (1.0 is the system's size; Ctrl+plus and Ctrl+minus change it).
    pub zoom: f32,
    pub columns: Vec<Column>,
    /// The playlist's columns are as wide as their text needs. Off once a
    /// column's edge is dragged: they keep the widths in `columns`.
    pub auto_columns: bool,
    pub prefer_embedded_art: bool,
    /// Seconds: tracks that do not say how long they are play this long.
    pub default_length_s: u32,
    pub fade_s: u32,
    pub loops: f32,
    pub usf_hle: bool,
    pub gme_accuracy: bool,
    /// Spectrum bar count.
    pub spectrum_bars: u32,
    /// A folder of SF2 SoundFonts for MIDI, and the file name of the one
    /// in use.
    pub soundfont_dir: Option<PathBuf>,
    pub soundfont: Option<String>,
    /// MIDI mode: chiptunes play their notes as MIDI, with the instruments
    /// of a style (its id, see `notes::style::Style`). Never saved: every
    /// start begins with it off.
    #[serde(skip)]
    pub midi_mode: bool,
    pub midi_style: String,
    /// Linux: run as a native Wayland window. Off, a Wayland desktop runs
    /// Chippy through XWayland, where dropping files on the window and the
    /// window's icon work (the toolkit supports neither on Wayland yet).
    pub native_wayland: bool,
    /// Desktop: starting Chippy again (or opening a file with it) brings the
    /// window already open to the front, and plays there, rather than
    /// opening a second window.
    pub single_instance: bool,
    /// Export: 0 WAV, 1 FLAC, 2 MP3, 3 Opus; the notes: 4 MIDI, 6
    /// Guitar Pro; 7 the samples, 9 the samples as a SoundFont. Bitrates in kbps; the rate
    /// to save samples at (0: each one's own); the folder; the expansion
    /// and the SoundFont to add to (none: a new one).
    pub export_format: u32,
    pub export_mp3_kbps: u32,
    pub export_opus_kbps: u32,
    pub export_sample_rate: u32,
    pub export_dir: Option<PathBuf>,
    pub export_xpn_into: Option<PathBuf>,
    pub export_sf2_into: Option<PathBuf>,
    /// A SoundFont export: also each track as MIDI playing on it; a drum
    /// kit for each track (else one for them all); the tracks of several
    /// games in one SoundFont (else one a game).
    pub export_sf2_midi: bool,
    pub export_sf2_kit_per_track: bool,
    pub export_sf2_combine: bool,
    /// A folder of ROM files ([`crate::roms`]) for all of the music.
    pub rom_dir: Option<PathBuf>,
    /// Through a pitch shift (which itself is never saved): keep the
    /// formants where they were (voices and instruments keep their
    /// character rather than sounding smaller or bigger), and move the
    /// highs (above about 8 kHz) rather than scaling them, keeping more of
    /// the brightness.
    pub keep_formants: bool,
    pub keep_highs: bool,
    /// The equalizer: in use, and each of [`EQ_BANDS`]' gain in dB. Off, the
    /// bands are kept but not heard.
    pub eq_on: bool,
    pub eq: [i32; 10],
    /// The model that tells instruments apart, to mute them (its id; what
    /// is muted is never saved).
    pub stem_model: String,
    /// It runs on the graphics card, once what that takes is downloaded
    /// (desktop only).
    pub stem_gpu: bool,
}

pub fn default_columns() -> Vec<Column> {
    crate::meta::COLUMNS
        .iter()
        .map(|(id, _)| {
            let (visible, width) = match *id {
                "track" => (true, 50.0),
                "title" => (true, 200.0),
                "artist" => (true, 190.0),
                "album" => (true, 210.0),
                "length" => (true, 76.0),
                "path" => (false, 360.0),
                "comment" => (false, 260.0),
                "year" | "channels" => (false, 70.0),
                _ => (false, 130.0),
            };
            Column {
                id: id.to_string(),
                visible,
                width,
            }
        })
        .collect()
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            music_dir: directories::UserDirs::new().and_then(|u| u.audio_dir().map(PathBuf::from)),
            music_dirs: Vec::new(),
            restore_session: true,
            show_all_files: false,
            open_folder_as_playlist: true,
            browser_folder_playlist: true,
            single_click: true,
            // Nothing hovers on Android.
            hover_opens_browser: !cfg!(target_os = "android"),
            hover_opens_settings: None,
            browser_width: 520.0,
            volume: 0.8,
            reset_volume: false,
            start_volume: 0.5,
            replaygain: crate::replaygain::Mode::Off,
            repeat: Repeat::All,
            shuffle: false,
            theme: "Iris".into(),
            fullscreen: false,
            window_width: 1360,
            window_height: 820,
            maximized: false,
            window_x: None,
            window_y: None,
            zoom: 1.0,
            columns: default_columns(),
            auto_columns: true,
            prefer_embedded_art: true,
            default_length_s: 150,
            fade_s: 8,
            loops: 2.0,
            usf_hle: true,
            native_wayland: false,
            single_instance: true,
            export_format: 1,
            export_mp3_kbps: 320,
            export_opus_kbps: 160,
            export_sample_rate: 0,
            export_dir: None,
            export_xpn_into: None,
            export_sf2_into: None,
            export_sf2_midi: true,
            export_sf2_kit_per_track: false,
            export_sf2_combine: false,
            rom_dir: None,
            keep_formants: false,
            keep_highs: false,
            eq_on: false,
            eq: [0; 10],
            stem_model: "demucs6".into(),
            stem_gpu: true,
            gme_accuracy: true,
            spectrum_bars: 32,
            soundfont_dir: None,
            soundfont: None,
            midi_mode: false,
            midi_style: "original".into(),
        }
    }
}

/// The folder that, beside the program, makes Chippy portable: settings
/// are kept in it instead of the user's profile (the Windows zip has one).
pub const PORTABLE_DIR: &str = "chippy-settings";

/// Where settings and the session are kept: `CHIPPY_HOME`; else a
/// `chippy-settings` folder beside the program, if there is one; else the
/// system's place (`~/.config/chippy`, `%APPDATA%\chippy\config`).
pub fn config_dir() -> PathBuf {
    if let Some(h) = std::env::var_os("CHIPPY_HOME") {
        return PathBuf::from(h);
    }
    #[cfg(not(target_os = "android"))]
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join(PORTABLE_DIR)))
        .filter(|d| d.is_dir())
    {
        return dir;
    }
    directories::ProjectDirs::from("", "", "chippy")
        .map(|d| d.config_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from(".chippy"))
}

impl Settings {
    pub fn path() -> PathBuf {
        config_dir().join("settings.json")
    }

    pub fn load() -> Settings {
        let mut s: Settings = std::fs::read(Self::path())
            .ok()
            .and_then(|d| {
                serde_json::from_slice(&d)
                    .map_err(|e| log::warn!("settings.json unreadable: {e}"))
                    .ok()
            })
            .unwrap_or_default();
        s.normalise();
        // With every band flat there is nothing to hear: it starts off.
        // (It was once on by default, and saved so.)
        s.eq_on &= s.eq != [0; 10];
        s
    }

    /// At start-up: the volume to start at, if it is set to reset.
    pub fn apply_start_volume(&mut self) {
        if self.reset_volume {
            self.volume = self.start_volume;
        }
    }

    /// Keeps known columns (adding new ones) in the stored order.
    pub fn normalise(&mut self) {
        let known: Vec<&str> = crate::meta::COLUMNS.iter().map(|c| c.0).collect();
        self.columns.retain(|c| known.contains(&c.id.as_str()));
        for d in default_columns() {
            if !self.columns.iter().any(|c| c.id == d.id) {
                self.columns.push(d);
            }
        }
        if !self.columns.iter().any(|c| c.visible) {
            self.columns = default_columns();
        }
        for c in &mut self.columns {
            c.width = c.width.clamp(36.0, 1200.0);
        }
        self.browser_width = self.browser_width.clamp(260.0, 4000.0);
        self.volume = self.volume.clamp(0.0, 1.0);
        self.start_volume = self.start_volume.clamp(0.0, 1.0);
        self.loops = self.loops.clamp(0.0, 20.0);
        self.spectrum_bars = self.spectrum_bars.clamp(8, 96);
        // Settings from before there were several music folders: the one
        // folder is the first. The home folder is always one of them.
        let mut seen = std::collections::HashSet::new();
        self.music_dirs.retain(|d| seen.insert(d.clone()));
        if let Some(home) = &self.music_dir {
            if !self.music_dirs.contains(home) {
                self.music_dirs.insert(0, home.clone());
            }
        } else {
            self.music_dir = self.music_dirs.first().cloned();
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        let p = Self::path();
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = p.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).unwrap_or_default())?;
        std::fs::rename(tmp, p)
    }

    pub fn decode_options(&self, sample_rate: u32) -> DecodeOptions {
        DecodeOptions {
            sample_rate,
            default_length_ms: self.default_length_s as u64 * 1000,
            fade_ms: self.fade_s as u64 * 1000,
            loops: self.loops as f64,
            usf_hle: self.usf_hle,
            gme_accuracy: self.gme_accuracy,
        }
    }
}

/// The equalizer's bands, in Hz, how they read, and how far each goes
/// either way (dB).
pub const EQ_BANDS: [u32; 10] = [31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];
pub const EQ_LABELS: [&str; 10] = [
    "31", "62", "125", "250", "500", "1k", "2k", "4k", "8k", "16k",
];
pub const EQ_MAX: i32 = 12;

/// "+3", "0", "−12".
pub fn eq_label(db: i32) -> String {
    match db {
        0 => "0".into(),
        d if d > 0 => format!("+{d}"),
        d => format!("−{}", -d),
    }
}

impl Settings {
    /// Sets one band of the equalizer, within its reach.
    pub fn set_eq_band(&mut self, band: usize, db: i32) {
        if let Some(b) = self.eq.get_mut(band) {
            *b = db.clamp(-EQ_MAX, EQ_MAX);
        }
    }

    /// The gains to be heard: flat while the equalizer is off.
    pub fn eq_gains(&self) -> [f32; 10] {
        let on = self.eq_on;
        self.eq.map(|db| {
            if on {
                db.clamp(-EQ_MAX, EQ_MAX) as f32
            } else {
                0.0
            }
        })
    }

    /// The equalizer changes the sound.
    pub fn eq_active(&self) -> bool {
        self.eq_on && self.eq.iter().any(|&db| db != 0)
    }
}

/// Playback speed: from a quarter to twice as fast, in quarters. Never
/// saved: every start plays at 1.
pub const SPEED_MIN: f32 = 0.25;
pub const SPEED_MAX: f32 = 2.0;
pub const SPEED_STEP: f32 = 0.25;

/// The offered speed nearest `v`.
pub fn snap_speed(v: f32) -> f32 {
    if !v.is_finite() {
        return 1.0;
    }
    ((v / SPEED_STEP).round() * SPEED_STEP).clamp(SPEED_MIN, SPEED_MAX)
}

/// "1×", "0.75×", "1.25×", "2×".
pub fn speed_label(v: f32) -> String {
    let s = format!("{:.2}", snap_speed(v));
    let s = s.trim_end_matches('0').trim_end_matches('.');
    format!("{s}×")
}

/// Pitch shift: up to an octave either way, in semitones. Never saved:
/// every start plays as it is.
pub const PITCH_MAX: i32 = 12;

/// The offered shift nearest `v`.
pub fn clamp_pitch(v: i32) -> i32 {
    v.clamp(-PITCH_MAX, PITCH_MAX)
}

/// "±0", "+2", "−3".
pub fn pitch_label(v: i32) -> String {
    match clamp_pitch(v) {
        0 => "±0".into(),
        v if v > 0 => format!("+{v}"),
        v => format!("−{}", -v),
    }
}

/// What was playing when Chippy last ran, kept beside the settings in
/// `session.json` (when [`Settings::restore_session`] is on).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub tracks: Vec<crate::vfs::TrackRef>,
    pub current: Option<usize>,
    pub position_ms: u64,
}

impl Session {
    pub fn path() -> PathBuf {
        config_dir().join("session.json")
    }

    pub fn load() -> Option<Session> {
        let d = std::fs::read(Self::path()).ok()?;
        serde_json::from_slice(&d)
            .map_err(|e| log::warn!("session.json unreadable: {e}"))
            .ok()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let p = Self::path();
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = p.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec(self).unwrap_or_default())?;
        std::fs::rename(tmp, p)
    }

    pub fn forget() {
        let _ = std::fs::remove_file(Self::path());
    }
}

/// Moves item `i` of `v` `d` places along (towards the front if
/// negative), stopping at the ends; false if nothing moved.
pub fn move_item<T>(v: &mut [T], i: i32, d: i32) -> bool {
    if i < 0 || i as usize >= v.len() {
        return false;
    }
    let to = (i + d).clamp(0, v.len() as i32 - 1) as usize;
    let from = i as usize;
    if to == from {
        return false;
    }
    if to < from {
        v[to..=from].rotate_right(1);
    } else {
        v[from..=to].rotate_left(1);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_items() {
        let mut v = vec![1, 2, 3, 4];
        assert!(move_item(&mut v, 3, -1));
        assert_eq!(v, [1, 2, 4, 3]);
        assert!(move_item(&mut v, 0, 2));
        assert_eq!(v, [2, 4, 1, 3]);
        assert!(!move_item(&mut v, 0, -1));
        assert!(!move_item(&mut v, 9, 1));
        assert!(move_item(&mut v, 1, 10));
        assert_eq!(v, [2, 1, 3, 4]);
    }

    #[test]
    fn music_dirs_include_home() {
        let mut s = Settings {
            music_dir: Some("/m/a".into()),
            music_dirs: vec!["/m/b".into(), "/m/b".into()],
            ..Default::default()
        };
        s.normalise();
        assert_eq!(s.music_dirs, [PathBuf::from("/m/a"), PathBuf::from("/m/b")]);
        let mut s = Settings {
            music_dir: None,
            music_dirs: vec!["/m/b".into()],
            ..Default::default()
        };
        s.normalise();
        assert_eq!(s.music_dir, Some(PathBuf::from("/m/b")));
    }

    #[test]
    fn round_trip_and_unknown_fields() {
        let s = Settings::default();
        let j = serde_json::to_string(&s).unwrap();
        let back: Settings = serde_json::from_str(&j).unwrap();
        assert_eq!(s, back);
        let partial: Settings = serde_json::from_str(r#"{"volume": 0.3, "bogus": 1}"#).unwrap();
        assert_eq!(partial.volume, 0.3);
        assert!(!partial.columns.is_empty());
    }

    #[test]
    fn normalise_adds_columns() {
        let mut s = Settings {
            columns: vec![Column {
                id: "title".into(),
                visible: true,
                width: 5.0,
            }],
            ..Default::default()
        };
        s.normalise();
        assert_eq!(s.columns[0].id, "title");
        assert_eq!(s.columns[0].width, 36.0);
        assert_eq!(s.columns.len(), crate::meta::COLUMNS.len());
    }

    #[test]
    fn equalizer() {
        let mut s = Settings::default();
        assert!(!s.eq_on && !s.eq_active());
        s.eq_on = true;
        s.set_eq_band(0, 40);
        s.set_eq_band(99, 3);
        assert_eq!(s.eq_gains()[0], 12.0);
        s.eq_on = false;
        assert!(!s.eq_active() && s.eq_gains() == [0.0; 10]);
        assert_eq!(s.eq[0], 12);
        assert_eq!(
            (eq_label(3), eq_label(0), eq_label(-2)),
            ("+3".into(), "0".into(), "−2".into())
        );
    }

    #[test]
    fn speeds() {
        assert_eq!(snap_speed(1.1), 1.0);
        assert_eq!(snap_speed(0.0), 0.25);
        assert_eq!(snap_speed(9.0), 2.0);
        assert_eq!(snap_speed(1.0 + SPEED_STEP), 1.25);
        assert_eq!(speed_label(1.0), "1×");
        assert_eq!(speed_label(0.75), "0.75×");
        assert_eq!(speed_label(1.5), "1.5×");
        assert_eq!(speed_label(2.0), "2×");
    }

    #[test]
    fn pitches() {
        assert_eq!(clamp_pitch(20), 12);
        assert_eq!(clamp_pitch(-20), -12);
        assert_eq!(pitch_label(0), "±0");
        assert_eq!(pitch_label(2), "+2");
        assert_eq!(pitch_label(-3), "−3");
    }

    #[test]
    fn start_volume() {
        let mut s = Settings {
            volume: 0.9,
            ..Default::default()
        };
        s.apply_start_volume();
        assert_eq!(s.volume, 0.9);
        s.reset_volume = true;
        s.start_volume = 0.3;
        s.apply_start_volume();
        assert_eq!(s.volume, 0.3);
    }

    #[test]
    fn repeat_cycles() {
        assert_eq!(Repeat::Off.next().next().next(), Repeat::Off);
    }
}
