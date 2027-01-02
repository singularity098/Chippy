//! The app's dialogs: the system file pickers (open a file, choose a
//! folder), a track's properties, and exporting the playlist.

use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use chippy_core::meta::{self, format_ms, TrackMeta};
use chippy_core::vfs::{self, EntryKind, TrackRef};

use super::{ss, App};
use crate::export::{self, Format, Progress};
use crate::midimode;
use crate::tabs::{Available, Instruments, MixPart, TabView};
use crate::{
    Export, FretDot, Info, InfoField, Lyrics, Now, StaffHead, StaffStem, Stems, TabBar, TabCell,
    TabLine, TabPart, Tabs,
};
use chippy_core::lyrics;
use chippy_core::notes::score::Score;
use chippy_core::notes::staff::{Accidental, Clef};
use chippy_core::notes::style::Style;

/// The lyrics dialog's state: the track whose lyrics are shown.
#[derive(Default)]
pub struct LyricsState {
    pub track: Option<TrackRef>,
    pub lyrics: Option<lyrics::Lyrics>,
    pub line: i32,
}

/// The guitar tab dialog's state.
#[derive(Default)]
pub struct TabsState {
    /// What MIDI mode last said about the playing track (shown on its
    /// button, beside the tab's).
    pub midi_status: Option<midimode::Status>,
    pub shown: bool,
    pub view: TabView,
    /// The track's parts under Mute Instruments, and as last shown there.
    pub instruments: TabView,
    pub listed: Instruments,
    /// Whether the playing track has lyrics and notes to show.
    pub avail: Available,
    pub line: i32,
    pub playhead: f32,
    /// Where playback was at the last tick.
    pub pos_ms: u64,
    /// What each of the merge menu's items does: merge with that part
    /// (an index into the parts), or (None) take the merge apart.
    pub merges: Vec<Option<usize>>,
    /// The notes on the fretboard, as last sent.
    pub dots: Vec<crate::tabs::FretDot>,
}

/// What a file picker running on its own thread came back with.
#[cfg_attr(target_os = "android", allow(dead_code))]
pub enum Picked {
    MusicDir(PathBuf),
    SoundfontDir(PathBuf),
    ExportDir(PathBuf),
    /// An MPC expansion to add the export's programs to.
    XpnInto(PathBuf),
    /// A SoundFont to add the export's samples to.
    Sf2Into(PathBuf),
    /// A file for a pad of a track's.
    PadFile(TrackRef, usize, PathBuf),
    Open(Vec<PathBuf>),
    /// A cookies.txt, for the next web address.
    Cookies(PathBuf),
    /// Where to save the guitar tab, and the tab as it was when asked
    /// (another track may be showing by the time a place is chosen).
    SaveTab(PathBuf, Box<Score>),
    /// Cancelled, or no picker could be shown.
    Nothing(Option<String>),
}

impl TabsState {
    pub fn new() -> TabsState {
        let mut t = TabsState::default();
        // One set of mutes, in the guitar tab and under Mute Instruments.
        t.instruments = TabView::sharing(&t.view);
        t
    }
}

/// The export dialog's state, between opening it and finishing.
#[derive(Default)]
pub struct ExportState {
    /// Playlist rows to export.
    pub rows: Vec<usize>,
    /// Or tracks from the file browser (a folder's, a game's), with their
    /// tags.
    pub browsed: Option<Vec<(TrackRef, TrackMeta)>>,
    pub cancel: Option<Arc<AtomicBool>>,
    pub total: usize,
    pub index: usize,
    pub name: String,
    /// The export running is of samples (a folder a track).
    pub samples: bool,
    /// To an MPC expansion: a program a track.
    pub xpn: bool,
    /// The names typed for a new expansion and for the tracks' programs
    /// ("" for the defaults).
    pub xpn_name: String,
    pub xpn_programs: HashMap<TrackRef, String>,
    /// To a SoundFont; the name typed for a new one; what came of it.
    pub sf2: bool,
    pub sf2_name: String,
    pub summary: Option<String>,
}

#[cfg(not(target_os = "android"))]
fn spawn_picker(
    tx: crossbeam_channel::Sender<Picked>,
    f: impl FnOnce() -> Picked + Send + 'static,
) {
    std::thread::Builder::new()
        .name("picker".into())
        .spawn(move || {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
                .unwrap_or_else(|_| Picked::Nothing(Some("The file dialog failed".into())));
            let _ = tx.send(r);
        })
        .ok();
}

impl App {
    // ------------------------------------------------------- file pickers

    /// The system's file picker, to open files (or a folder) as if chosen
    /// in the browser.
    pub(super) fn pick_open(&mut self) {
        if self.picker_open {
            return;
        }
        self.pick_open_desktop();
    }

    #[cfg(not(target_os = "android"))]
    fn pick_open_desktop(&mut self) {
        self.picker_open = true;
        let start = self.picker_start();
        spawn_picker(self.pick_tx.clone(), move || {
            let mut d = rfd::FileDialog::new().set_title("Open music");
            if let Some(s) = start {
                d = d.set_directory(s);
            }
            match d.pick_files() {
                Some(f) if !f.is_empty() => Picked::Open(f),
                _ => Picked::Nothing(None),
            }
        });
    }

    /// Picks a cookies.txt, for the next web address.
    pub(super) fn choose_cookies(&mut self) {
        if self.picker_open {
            return;
        }
        #[cfg(not(target_os = "android"))]
        {
            self.picker_open = true;
            spawn_picker(self.pick_tx.clone(), move || {
                let d = rfd::FileDialog::new()
                    .set_title("Use the cookies in a cookies.txt")
                    .add_filter("cookies.txt", &["txt"])
                    .add_filter("All files", &["*"]);
                match d.pick_file() {
                    Some(p) => Picked::Cookies(p),
                    None => Picked::Nothing(None),
                }
            });
        }
    }

    /// The system's folder picker, for a setting ("music", "soundfont") or
    /// the export folder ("export").
    pub(super) fn choose_dir(&mut self, which: &str) {
        if self.picker_open {
            return;
        }
        let current = match which {
            // A new music folder: start from the browser's folder.
            "music" => None,
            "soundfont" => self.settings.soundfont_dir.clone(),
            "export" => self.settings.export_dir.clone(),
            _ => return,
        };
        let start = current
            .filter(|d| d.is_dir())
            .or_else(|| self.picker_start());
        let which = which.to_string();
        let title = match which.as_str() {
            "music" => "Music folder",
            "soundfont" => "SoundFont folder",
            _ => "Export to folder",
        };
        {
            self.picker_open = true;
            spawn_picker(self.pick_tx.clone(), move || {
                let mut d = rfd::FileDialog::new().set_title(title);
                if let Some(s) = start {
                    d = d.set_directory(s);
                }
                match d.pick_folder() {
                    Some(p) => match which.as_str() {
                        "music" => Picked::MusicDir(p),
                        "soundfont" => Picked::SoundfontDir(p),
                        _ => Picked::ExportDir(p),
                    },
                    None => Picked::Nothing(None),
                }
            });
        }
    }

    /// Picks an MPC expansion made before, to add the export's programs to.
    pub(super) fn choose_xpn(&mut self) {
        if self.picker_open {
            return;
        }
        #[cfg(not(target_os = "android"))]
        {
            let start = self
                .settings
                .export_xpn_into
                .as_ref()
                .and_then(|p| p.parent().map(|d| d.to_path_buf()))
                .or_else(|| self.settings.export_dir.clone())
                .filter(|d| d.is_dir())
                .or_else(|| self.picker_start());
            self.picker_open = true;
            spawn_picker(self.pick_tx.clone(), move || {
                let mut d = rfd::FileDialog::new()
                    .set_title("Add to an MPC expansion")
                    .add_filter("MPC expansion", &["xpn", "XPN"]);
                if let Some(s) = start {
                    d = d.set_directory(s);
                }
                match d.pick_file() {
                    Some(p) => Picked::XpnInto(p),
                    None => Picked::Nothing(None),
                }
            });
        }
    }

    /// Picks a file to put on pad `slot` of `track`'s.
    pub(super) fn choose_pad_file(&mut self, track: TrackRef, slot: usize) {
        if self.picker_open {
            return;
        }
        #[cfg(not(target_os = "android"))]
        {
            let start = self.pad_dir.clone().or_else(|| self.picker_start());
            self.picker_open = true;
            spawn_picker(self.pick_tx.clone(), move || {
                let mut d = rfd::FileDialog::new()
                    .set_title("Open a file on the pad")
                    .add_filter(
                        "Audio files",
                        &[
                            "wav", "WAV", "aif", "AIF", "aiff", "AIFF", "flac", "FLAC", "mp3",
                            "MP3", "ogg", "OGG", "opus", "OPUS", "m4a", "M4A",
                        ],
                    )
                    .add_filter("All files", &["*"]);
                if let Some(s) = start {
                    d = d.set_directory(s);
                }
                match d.pick_file() {
                    Some(p) => Picked::PadFile(track, slot, p),
                    None => Picked::Nothing(None),
                }
            });
        }
    }

    /// Exports to a new MPC expansion rather than adding to one.
    pub(super) fn xpn_new(&mut self) {
        self.settings.export_xpn_into = None;
        self.mark_dirty();
        self.sync_export();
    }

    /// Picks a SoundFont made before, to add the export's samples to.
    pub(super) fn choose_sf2(&mut self) {
        if self.picker_open {
            return;
        }
        #[cfg(not(target_os = "android"))]
        {
            let start = self
                .settings
                .export_sf2_into
                .as_ref()
                .and_then(|p| p.parent().map(|d| d.to_path_buf()))
                .or_else(|| self.settings.export_dir.clone())
                .filter(|d| d.is_dir())
                .or_else(|| self.picker_start());
            self.picker_open = true;
            spawn_picker(self.pick_tx.clone(), move || {
                let mut d = rfd::FileDialog::new()
                    .set_title("Add to a SoundFont")
                    .add_filter("SoundFont", &["sf2", "SF2"]);
                if let Some(s) = start {
                    d = d.set_directory(s);
                }
                match d.pick_file() {
                    Some(p) => Picked::Sf2Into(p),
                    None => Picked::Nothing(None),
                }
            });
        }
    }

    /// Exports to a new SoundFont rather than adding to one.
    pub(super) fn sf2_new(&mut self) {
        self.settings.export_sf2_into = None;
        self.mark_dirty();
        self.sync_export();
    }

    /// The SoundFont chosen to add to, if it is still there.
    fn sf2_into(&self) -> Option<PathBuf> {
        self.settings
            .export_sf2_into
            .clone()
            .filter(|p| p.is_file())
    }

    /// The SoundFont export's switches: MIDI files too, a kit a track,
    /// the games in one.
    pub(super) fn set_sf2_option(&mut self, which: &str, v: bool) {
        let s = &mut self.settings;
        match which {
            "midi" => s.export_sf2_midi = v,
            "kits" => s.export_sf2_kit_per_track = v,
            _ => s.export_sf2_combine = v,
        }
        self.mark_dirty();
        self.sync_export();
    }

    /// The name typed for a new SoundFont.
    pub(super) fn set_sf2_name(&mut self, name: &str) {
        self.export.sf2_name = name.to_string();
    }

    /// The expansion chosen to add to, if it is still there.
    fn xpn_into(&self) -> Option<PathBuf> {
        self.settings
            .export_xpn_into
            .clone()
            .filter(|p| p.is_file())
    }

    /// Where pickers open: the browser's folder on disk, else the music
    /// folder.
    fn picker_start(&self) -> Option<PathBuf> {
        let mut node = self.node.clone();
        while let Some(n) = node {
            if let vfs::Node::Dir(d) = &n {
                return Some(d.clone());
            }
            node = n.parent();
        }
        self.settings.music_dir.clone()
    }

    pub(super) fn picked(&mut self, p: Picked) {
        self.picker_open = false;
        match p {
            Picked::MusicDir(d) => self.add_music_dir(d),
            Picked::SoundfontDir(d) => self.set_soundfont_dir(d),
            Picked::ExportDir(d) => {
                self.settings.export_dir = Some(d);
                self.mark_dirty();
                self.sync_export();
            }
            Picked::XpnInto(p) => {
                self.settings.export_xpn_into = Some(p);
                self.mark_dirty();
                self.sync_export();
            }
            Picked::Sf2Into(p) => {
                if crate::sf2::describe(&p).is_none() {
                    self.toast(
                        &format!("{} is not a SoundFont Chippy can read", super::tilde(&p)),
                        true,
                    );
                    return;
                }
                self.settings.export_sf2_into = Some(p);
                self.mark_dirty();
                self.sync_export();
            }
            Picked::PadFile(track, slot, path) => {
                self.pad_dir = path.parent().map(|d| d.to_path_buf());
                self.pad_file(track, slot, path);
            }
            Picked::Open(files) => self.open_paths(files),
            Picked::Cookies(path) => self.set_cookies(Some(path)),
            Picked::SaveTab(path, score) => self.save_tab_to(path, &score),
            Picked::Nothing(Some(e)) => self.toast(&e, true),
            Picked::Nothing(None) => {}
        }
    }

    /// Opens files picked or dropped: the first plays as if opened from
    /// outside; any others join the playlist.
    pub(super) fn open_paths(&mut self, paths: Vec<PathBuf>) {
        let mut paths = paths.into_iter();
        let Some(first) = paths.next() else { return };
        self.open_external(&first);
        let rest: Vec<PathBuf> = paths.collect();
        if rest.is_empty() {
            return;
        }
        let opts = self.decode_options();
        let mut tracks: Vec<TrackRef> = Vec::new();
        for p in rest {
            let Ok(node) = vfs::resolve(&p) else { continue };
            match node {
                vfs::Node::Tracks(loc)
                    if loc.kind() != chippy_core::formats::FileKind::Playlist =>
                {
                    tracks.push(TrackRef::file(loc))
                }
                n => {
                    if let Ok(list) = vfs::list(&n, false, &opts) {
                        tracks.extend(
                            list.into_iter()
                                .filter(|e| {
                                    e.kind == EntryKind::Audio || e.kind == EntryKind::Track
                                })
                                .filter_map(|e| e.track),
                        );
                    }
                }
            }
        }
        // Tracks the first one already queued are left where they are.
        tracks.retain(|t| !self.queue.items.iter().any(|i| &i.track == t));
        if tracks.is_empty() {
            return;
        }
        let n = tracks.len();
        let start = self.queue.len();
        self.queue.append(tracks);
        self.rebuild_rows();
        self.load_meta_from(start);
        self.toast(
            &format!("Also added {n} {}", if n == 1 { "track" } else { "tracks" }),
            false,
        );
    }

    // ---------------------------------------------------------- properties

    pub(super) fn show_info(&mut self, i: i32) {
        let Some(item) = self.queue.items.get(i.max(0) as usize) else {
            return;
        };
        let t = item.track.clone();
        let m = item
            .meta
            .clone()
            .unwrap_or_else(|| meta::read(&t, &self.decode_options()));
        let fields = info_fields(&t, &m);
        let all: String = fields
            .iter()
            .map(|(k, v)| format!("{k}: {v}"))
            .collect::<Vec<_>>()
            .join("\n");
        let model: Vec<InfoField> = fields
            .into_iter()
            .map(|(label, value)| InfoField {
                label: ss(label),
                value: ss(value),
            })
            .collect();
        let ui = self.ui();
        let info = ui.global::<Info>();
        info.set_title(ss(if m.title.is_empty() {
            t.loc.name()
        } else {
            m.title.clone()
        }));
        info.set_fields(ModelRc::new(VecModel::from(model)));
        info.set_all_text(ss(all));
        info.set_shown(true);
    }

    pub(super) fn close_info(&mut self) {
        let ui = self.ui();
        ui.global::<Info>().set_shown(false);
        ui.invoke_focus_main();
    }

    // -------------------------------------------------------------- export

    /// Opens the export dialog for one playlist row (all those picked, when
    /// it is one of several picked), or all (-1).
    pub(super) fn open_export(&mut self, row: i32) {
        if self.export.cancel.is_some() {
            self.ui().global::<Export>().set_shown(true);
            return;
        }
        let rows: Vec<usize> = if row < 0 {
            (0..self.queue.len()).collect()
        } else if (row as usize) < self.queue.len() {
            if self.row_sel.len() > 1 && self.row_sel.contains(row as usize) {
                self.row_sel
                    .rows()
                    .into_iter()
                    .filter(|&r| r < self.queue.len())
                    .collect()
            } else {
                vec![row as usize]
            }
        } else {
            Vec::new()
        };
        if rows.is_empty() {
            self.toast("The playlist is empty", true);
            return;
        }
        let what = if rows.len() == 1 {
            let item = &self.queue.items[rows[0]];
            format!(
                "“{}”",
                item.meta
                    .as_ref()
                    .map(|m| m.title.clone())
                    .unwrap_or_else(|| item.track.loc.name())
            )
        } else {
            format!("{} tracks", rows.len())
        };
        if self.export.rows != rows || self.export.browsed.is_some() {
            self.forget_export_names();
        }
        self.export.rows = rows;
        self.export.browsed = None;
        self.show_export(&what);
    }

    /// Opens the export dialog for tracks from the file browser: `name`'s
    /// (a folder's, a game's), or `name` itself, when it is one track.
    pub(super) fn open_export_tracks(&mut self, tracks: Vec<TrackRef>, name: &str) {
        if self.export.cancel.is_some() {
            self.ui().global::<Export>().set_shown(true);
            return;
        }
        if tracks.is_empty() {
            self.toast("Nothing to export there", true);
            return;
        }
        let opts = self.decode_options();
        let tracks: Vec<(TrackRef, TrackMeta)> = tracks
            .into_iter()
            .map(|t| {
                let m = self
                    .queue
                    .items
                    .iter()
                    .find(|i| i.track == t)
                    .and_then(|i| i.meta.clone())
                    .unwrap_or_else(|| meta::read(&t, &opts));
                (t, m)
            })
            .collect();
        let what = match &tracks[..] {
            [(t, m)] => format!(
                "“{}”",
                if m.title.is_empty() {
                    t.loc.name()
                } else {
                    m.title.clone()
                }
            ),
            _ => format!("“{name}” ({} tracks)", tracks.len()),
        };
        self.forget_export_names();
        self.export.rows.clear();
        self.export.browsed = Some(tracks);
        self.show_export(&what);
    }

    /// Another set of tracks: the names typed for the last are let go.
    fn forget_export_names(&mut self) {
        self.export.xpn_name.clear();
        self.export.xpn_programs.clear();
        self.export.sf2_name.clear();
    }

    fn show_export(&mut self, what: &str) {
        let ui = self.ui();
        let e = ui.global::<Export>();
        e.set_xpn_name(ss(&self.export.xpn_name));
        e.set_sf2_name(ss(&self.export.sf2_name));
        e.set_what(ss(what));
        e.set_status(SharedString::new());
        e.set_progress(0.0);
        self.sync_export();
        e.set_shown(true);
    }

    /// How many of the rows to export can go to `format`, of how many.
    fn possible_count(&self, format: Format) -> (usize, usize) {
        if let Some(b) = &self.export.browsed {
            return (
                b.iter().filter(|(t, _)| format.possible(t)).count(),
                b.len(),
            );
        }
        let rows = &self.export.rows;
        let ok = rows
            .iter()
            .filter_map(|&i| self.queue.items.get(i))
            .filter(|item| format.possible(&item.track))
            .count();
        (ok, rows.len())
    }

    /// How many of the rows to export can be MIDI, of how many.
    fn midi_count(&self) -> (usize, usize) {
        self.possible_count(Format::Midi)
    }

    /// The format to export to: the one chosen, unless that is the notes
    /// (or the samples) and none of the tracks have them.
    pub(super) fn export_format(&self) -> Format {
        match Format::from_index(self.settings.export_format) {
            // (The MPC's has a dialog of its own: the pads.)
            Format::Xpn => Format::Flac,
            f if self.possible_count(f).0 == 0 => Format::Flac,
            f => f,
        }
    }

    pub(super) fn sync_export(&self) {
        let ui = self.ui();
        let e = ui.global::<Export>();
        let s = &self.settings;
        let only = |(ok, total): (usize, usize)| {
            ss(if ok > 0 && ok < total {
                format!("Only {ok} of the {total} tracks can be: the others are left out.")
            } else {
                String::new()
            })
        };
        let midi = self.midi_count();
        e.set_midi_ok(midi.0 > 0);
        e.set_midi_note(only(midi));
        let samples = self.possible_count(Format::Samples);
        e.set_samples_ok(samples.0 > 0);
        e.set_samples_note(only(samples));
        let rates = export::sample_rates();
        let labels: Vec<SharedString> = rates
            .iter()
            .map(|&r| ss(export::sample_rate_label(r)))
            .collect();
        e.set_sample_rates(ModelRc::new(VecModel::from(labels)));
        e.set_sample_rate(
            rates
                .iter()
                .position(|&r| r == s.export_sample_rate)
                .unwrap_or(0) as i32,
        );
        // (While it exports to the MPC, that.)
        let format = match self.export.cancel {
            Some(_) if self.export.xpn => Format::Xpn,
            _ => self.export_format(),
        };
        e.set_format(format.index() as i32);
        e.set_format_detail(ss(format.detail()));
        e.set_bitrate(match format {
            Format::Opus => s.export_opus_kbps,
            _ => s.export_mp3_kbps,
        } as i32);
        e.set_folder(ss(s
            .export_dir
            .as_deref()
            .map(super::tilde)
            .unwrap_or_default()));
        e.set_xpn_name_default(ss(self.pads.expansion_name()));
        self.sync_sf2(format);
        match self.xpn_into() {
            Some(p) => {
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                e.set_xpn_into(ss(&name));
            }
            None => e.set_xpn_into(SharedString::new()),
        }
    }

    /// The SoundFont export's settings, as the dialog shows them.
    fn sync_sf2(&self, format: Format) {
        let ui = self.ui();
        let e = ui.global::<Export>();
        let s = &self.settings;
        e.set_sf2_midi(s.export_sf2_midi);
        e.set_sf2_kit_per_track(s.export_sf2_kit_per_track);
        e.set_sf2_combine(s.export_sf2_combine);
        // Tags read only for the SoundFont, which needs them for its name.
        let tracks = match format {
            Format::Sf2 => self.export_tracks(Format::Sf2),
            _ => Vec::new(),
        };
        e.set_sf2_name_default(ss(export::sf2_default_name(&tracks)));
        e.set_sf2_games(export::sf2_games(&tracks).max(1) as i32);
        match self.sf2_into() {
            Some(p) => {
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                e.set_sf2_into(ss(&name));
                let what = match (format == Format::Sf2)
                    .then(|| export::sf2_describe(&p))
                    .flatten()
                {
                    Some((title, presets, drums)) => format!(
                        "{} ({} instruments, {} drums)",
                        if title.is_empty() {
                            name.clone()
                        } else {
                            title
                        },
                        presets,
                        drums
                    ),
                    None => name.clone(),
                };
                e.set_sf2_detail(ss(format!(
                    "Adds what isn't in {what} yet ({}).",
                    super::tilde(&p)
                )));
            }
            None => {
                e.set_sf2_into(SharedString::new());
                e.set_sf2_detail(ss("A new SoundFont in the folder."));
            }
        }
    }

    /// The rows to export that can go to `format`, with their tags.
    pub(super) fn export_tracks(&self, format: Format) -> Vec<(TrackRef, TrackMeta)> {
        if let Some(b) = &self.export.browsed {
            return b
                .iter()
                .filter(|(t, _)| format.possible(t))
                .cloned()
                .collect();
        }
        let opts = self.decode_options();
        self.export
            .rows
            .iter()
            .filter_map(|&i| self.queue.items.get(i))
            .filter(|item| format.possible(&item.track))
            .map(|item| {
                let m = item
                    .meta
                    .clone()
                    .unwrap_or_else(|| meta::read(&item.track, &opts));
                (item.track.clone(), m)
            })
            .collect()
    }

    /// The name typed for a new expansion.
    pub(super) fn set_xpn_name(&mut self, name: &str) {
        self.export.xpn_name = name.to_string();
    }

    pub(super) fn set_export_format(&mut self, i: i32) {
        if self.possible_count(Format::from_index(i.max(0) as u32)).0 == 0 {
            return;
        }
        self.settings.export_format = i.clamp(0, 9) as u32;
        self.mark_dirty();
        self.sync_export();
    }

    /// Picks the rate to save samples at, from [`export::sample_rates`].
    pub(super) fn set_export_sample_rate(&mut self, i: i32) {
        let rates = export::sample_rates();
        self.settings.export_sample_rate = rates[(i.max(0) as usize).min(rates.len() - 1)];
        self.mark_dirty();
        self.sync_export();
    }

    pub(super) fn step_export_bitrate(&mut self, d: i32) {
        const MP3: &[u32] = &[96, 128, 160, 192, 224, 256, 320];
        const OPUS: &[u32] = &[64, 96, 128, 160, 192, 256];
        let (steps, v) = match Format::from_index(self.settings.export_format) {
            Format::Opus => (OPUS, &mut self.settings.export_opus_kbps),
            _ => (MP3, &mut self.settings.export_mp3_kbps),
        };
        let pos = steps
            .iter()
            .position(|&s| s >= *v)
            .unwrap_or(steps.len() - 1) as i32;
        *v = steps[(pos + d).clamp(0, steps.len() as i32 - 1) as usize];
        self.mark_dirty();
        self.sync_export();
    }

    pub(super) fn start_export(&mut self, format: Format) {
        if self.export.cancel.is_some() {
            return;
        }
        // Added to an expansion: the folder is the expansion's.
        let xpn_into = (format == Format::Xpn).then(|| self.xpn_into()).flatten();
        let sf2_into = (format == Format::Sf2).then(|| self.sf2_into()).flatten();
        let folder = match xpn_into.as_ref().or(sf2_into.as_ref()) {
            Some(p) => p.parent().map(|d| d.to_path_buf()),
            None => self.settings.export_dir.clone(),
        };
        let Some(folder) = folder else {
            self.toast("Choose a folder first", true);
            return;
        };
        if let Err(e) = std::fs::create_dir_all(&folder) {
            self.toast(&format!("Cannot use {}: {e}", folder.display()), true);
            return;
        }
        let opts = self.decode_options();
        let mut tracks = self.export_tracks(format);
        // The tracks laid out on the pads, without those with no samples
        // chosen there.
        let mut pads = Vec::new();
        if format == Format::Xpn {
            tracks.retain(|(t, _)| {
                let Some(b) = self.pads.board(t) else {
                    return true;
                };
                pads.push(export::PadPick {
                    track: t.clone(),
                    pads: b.picked(),
                });
                b.chosen_count().0 > 0
            });
            if tracks.is_empty() {
                self.toast("No samples are chosen on the pads", true);
            }
        }
        if tracks.is_empty() {
            return;
        }
        // The WonderSwan core plays one song at a time.
        let is_wsr = |t: &TrackRef| t.loc.extension() == "wsr";
        if tracks.iter().any(|(t, _)| is_wsr(t)) && self.current_track().is_some_and(is_wsr) {
            self.stop();
            self.toast(
                "Stopped playback: WonderSwan songs export one at a time",
                false,
            );
        }
        let kbps = match format {
            Format::Opus => self.settings.export_opus_kbps,
            _ => self.settings.export_mp3_kbps,
        };
        let shown = self.tabs.view.shown_for_export(&tracks, format);
        let cancel = Arc::new(AtomicBool::new(false));
        self.export.cancel = Some(cancel.clone());
        self.export.samples = format.is_samples();
        self.export.xpn = format == Format::Xpn;
        self.export.sf2 = format == Format::Sf2;
        self.export.summary = None;
        self.export.total = tracks.len();
        self.export.index = 0;
        export::spawn(
            export::Job {
                tracks,
                folder,
                format,
                kbps,
                sample_rate: self.settings.export_sample_rate,
                opts,
                shown,
                pads,
                xpn_into,
                xpn_name: Some(self.export.xpn_name.clone()),
                xpn_programs: self.export.xpn_programs.clone(),
                sf2: export::Sf2Options {
                    into: sf2_into,
                    name: self.export.sf2_name.clone(),
                    midi: self.settings.export_sf2_midi,
                    kits: if self.settings.export_sf2_kit_per_track {
                        crate::sf2::Kits::PerSong
                    } else {
                        crate::sf2::Kits::One
                    },
                    combine: self.settings.export_sf2_combine,
                },
                cut: self.stems.for_export(),
            },
            cancel,
            self.export_tx.clone(),
        );
        let ui = self.ui();
        let e = ui.global::<Export>();
        e.set_running(true);
        e.set_progress(0.0);
        self.sync_export();
        e.set_status(ss("Starting…"));
    }

    pub(super) fn cancel_export(&mut self) {
        if let Some(c) = &self.export.cancel {
            c.store(true, Ordering::Relaxed);
            self.ui().global::<Export>().set_status(ss("Cancelling…"));
        }
    }

    pub(super) fn close_export(&mut self) {
        if self.export.cancel.is_some() {
            return;
        }
        let ui = self.ui();
        ui.global::<Export>().set_shown(false);
        ui.invoke_focus_main();
    }

    pub(super) fn export_progress(&mut self, p: Progress) {
        let ui = self.ui();
        let e = ui.global::<Export>();
        match p {
            Progress::Track { index, total, name } => {
                self.export.index = index;
                self.export.total = total;
                self.export.name = name;
                e.set_status(ss(format!(
                    "{} of {}: {}",
                    index + 1,
                    total,
                    self.export.name
                )));
            }
            Progress::Fraction(f) => e.set_progress(f),
            Progress::Summary(s) => self.export.summary = Some(s),
            Progress::Finished {
                written,
                failed,
                cancelled,
            } => {
                self.export.cancel = None;
                e.set_running(false);
                self.sync_export();
                e.set_progress(if cancelled { 0.0 } else { 1.0 });
                let folders = self.export.samples;
                let xpn = self.export.xpn;
                let sf2 = self.export.sf2;
                let files = |n: usize| match (folders, n == 1) {
                    _ if sf2 && n == 1 => "track to the SoundFont",
                    _ if sf2 => "tracks to the SoundFont",
                    _ if xpn && n == 1 => "program to the MPC expansion",
                    _ if xpn => "programs to the MPC expansion",
                    (true, true) => "folder of samples",
                    (true, false) => "folders of samples",
                    (false, true) => "file",
                    (false, false) => "files",
                };
                let msg = if cancelled {
                    format!("Cancelled after {written} {}", files(written))
                } else if let (true, Some(summary)) = (failed.is_empty(), &self.export.summary) {
                    summary.clone()
                } else if failed.is_empty() {
                    format!("Exported {written} {}", files(written))
                } else {
                    format!(
                        "Exported {written} {}; {} failed ({})",
                        files(written),
                        failed.len(),
                        failed[0]
                    )
                };
                e.set_status(ss(&msg));
                let shown = e.get_shown();
                if !shown {
                    self.toast(&msg, !failed.is_empty());
                }
            }
        }
    }
}

impl App {
    // ---------------------------------------------------- lyrics and tabs

    /// The playing (or chosen) track, its title and its length.
    fn sheet_track(&self) -> Option<(TrackRef, String, Option<u64>)> {
        let i = self.queue.current?;
        let item = self.queue.items.get(i)?;
        let title = item
            .meta
            .as_ref()
            .map(|m| m.title.clone())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| item.track.loc.name());
        let length = item
            .meta
            .as_ref()
            .and_then(|m| m.length_ms)
            .or(self.duration_ms);
        Some((item.track.clone(), title, length))
    }

    pub(super) fn show_lyrics(&mut self) {
        let ui = self.ui();
        let l = ui.global::<Lyrics>();
        if l.get_shown() {
            return self.close_lyrics();
        }
        if self.sheet_track().is_none() {
            self.toast("Play something first", true);
            return;
        }
        if self.tabs.shown {
            self.close_tabs();
        }
        self.load_lyrics();
        l.set_shown(true);
    }

    fn load_lyrics(&mut self) {
        let Some((track, title, _)) = self.sheet_track() else {
            return;
        };
        let found = lyrics::find(&track);
        let ui = self.ui();
        let l = ui.global::<Lyrics>();
        l.set_title(ss(format!("Lyrics: {title}")));
        match &found {
            Some(ly) => {
                let lines: Vec<SharedString> = ly.lines.iter().map(|x| ss(&x.text)).collect();
                l.set_lines(ModelRc::new(VecModel::from(lines)));
                let times: Vec<SharedString> = ly
                    .lines
                    .iter()
                    .map(|x| {
                        x.ms.map_or_else(SharedString::new, |ms| ss(lyrics::stamp(ms)))
                    })
                    .collect();
                l.set_times(ModelRc::new(VecModel::from(times)));
                l.set_synced(ly.synced);
                l.set_source(ss(format!(
                    "From {}{}",
                    ly.source,
                    if ly.synced { " · timed" } else { "" }
                )));
                l.set_all_text(ss(ly.text()));
                l.set_message(SharedString::new());
            }
            None => {
                l.set_lines(ModelRc::default());
                l.set_times(ModelRc::default());
                l.set_synced(false);
                l.set_source(SharedString::new());
                l.set_all_text(SharedString::new());
                let name = track.loc.name();
                let (stem, _) = chippy_core::formats::split_name(&name);
                l.set_message(ss(format!(
                    "No lyrics found for this track.\n\nPut them in a file beside it, \
                     “{stem}.lrc” (timed, so they follow the song) or “{stem}.txt”; \
                     lyrics in the file's own tags are found too."
                )));
            }
        }
        l.set_current(-1);
        self.lyrics = LyricsState {
            track: Some(track),
            lyrics: found,
            line: -1,
        };
    }

    pub(super) fn close_lyrics(&mut self) {
        self.lyrics = LyricsState::default();
        let ui = self.ui();
        ui.global::<Lyrics>().set_shown(false);
        ui.invoke_focus_main();
    }

    pub(super) fn seek_lyrics_line(&mut self, i: i32) {
        let ms = self
            .lyrics
            .lyrics
            .as_ref()
            .and_then(|l| l.lines.get(i.max(0) as usize))
            .and_then(|l| l.ms);
        if let Some(ms) = ms {
            self.seek(ms);
        }
    }

    pub(super) fn show_tabs(&mut self) {
        if self.tabs.shown {
            return self.close_tabs();
        }
        if self.sheet_track().is_none() {
            self.toast("Play something first", true);
            return;
        }
        if self.lyrics.track.is_some() {
            self.close_lyrics();
        }
        self.tabs.shown = true;
        self.load_tabs();
        self.ui().global::<Tabs>().set_shown(true);
    }

    fn load_tabs(&mut self) {
        let Some((track, title, length)) = self.sheet_track() else {
            return;
        };
        self.tabs.view.load(&track, length);
        self.tabs.line = -1;
        self.ui()
            .global::<Tabs>()
            .set_title(ss(format!("Guitar tab: {title}")));
        self.sync_tabs();
    }

    /// Puts the tab away; what was worked out is kept, to come back to.
    pub(super) fn close_tabs(&mut self) {
        self.tabs.shown = false;
        let ui = self.ui();
        ui.global::<Tabs>().set_shown(false);
        ui.invoke_focus_main();
    }

    pub(super) fn step_tab_part(&mut self, d: i32) {
        self.keeping_tab_view(|v| v.step_part(d));
    }

    pub(super) fn set_tab_part(&mut self, i: i32) {
        self.keeping_tab_view(|v| v.set_part(i.max(0) as usize));
    }

    /// Item `i` of the merge menu: the shown part merged with another, or
    /// taken apart.
    pub(super) fn merge_tab_part(&mut self, i: i32) {
        let Some(&what) = self.tabs.merges.get(i.max(0) as usize) else {
            return;
        };
        self.keeping_tab_view(|v| match what {
            Some(other) => v.merge_with(other),
            None => v.unmerge(),
        });
    }

    /// Item `i` of the tunings: a tuning, or (after them all, until there
    /// is one) "Custom…", which makes a tuning of one's own from the one in
    /// use.
    pub(super) fn set_tab_tuning(&mut self, i: i32) {
        let i = i.max(0) as usize;
        self.keeping_tab_view(|v| {
            if i >= v.tuning_names().len() {
                v.start_custom();
            } else {
                v.set_tuning(i);
            }
        });
    }

    /// Changes the tuning of one's own with `f`.
    pub(super) fn custom_tab_tuning(&mut self, f: impl FnOnce(&mut TabView)) {
        self.keeping_tab_view(f);
    }

    /// Changes the tab with `f` (another part, instrument...), keeping the
    /// same bars in view rather than jumping to the playhead.
    fn keeping_tab_view(&mut self, f: impl FnOnce(&mut TabView)) {
        let top = self.ui().global::<Tabs>().get_top_line();
        let seen = self.tabs.view.in_view(top);
        f(&mut self.tabs.view);
        self.sync_tabs();
        let Some(seen) = seen else { return };
        let to = self.tabs.view.keep_in_view(seen);
        let (line, x) = self
            .tabs
            .view
            .position(self.tabs.pos_ms)
            .map_or((-1, 0.0), |(i, x)| (i as i32, x));
        self.tabs.line = line;
        self.tabs.playhead = x;
        let ui = self.ui();
        let t = ui.global::<Tabs>();
        t.set_current(line);
        t.set_playhead(x);
        t.set_keep_line(to);
        t.set_keep((t.get_keep() + 1) & 0x3FFF);
    }

    /// The Mute Instruments list is open: what the playing track's own
    /// parts are, as far as found.
    pub(super) fn look_instruments(&mut self) {
        let playing = self.sheet_track();
        let playing = playing.as_ref().map(|(t, _, l)| (t, *l));
        let now = self.tabs.instruments.look(playing);
        if now != self.tabs.listed {
            let ui = self.ui();
            let s = ui.global::<Stems>();
            let (direct, parts) = match &now {
                Instruments::None => (0, Vec::new()),
                Instruments::Finding => (1, Vec::new()),
                Instruments::Parts(p) => (2, p.iter().map(tab_part).collect()),
            };
            // (Changed in place: the list stays where it is scrolled.)
            use slint::Model;
            let model = s.get_parts();
            if model.row_count() == parts.len() {
                for (i, p) in parts.into_iter().enumerate() {
                    model.set_row_data(i, p);
                }
            } else {
                s.set_parts(ModelRc::new(VecModel::from(parts)));
            }
            s.set_direct(direct);
            self.tabs.listed = now;
        }
        self.show_parts_set();
    }

    /// Lights the button while the playing track has parts muted.
    pub(super) fn show_parts_set(&mut self) {
        let set = self
            .sheet_track()
            .is_some_and(|(t, ..)| self.tabs.view.any_set(&t));
        self.ui().global::<Stems>().set_parts_set(set);
    }

    pub(super) fn change_instruments(&mut self, f: impl FnOnce(&mut TabView)) {
        f(&mut self.tabs.instruments);
        self.look_instruments();
        // (The guitar tab shows the same.)
        if self.tabs.shown {
            self.sync_tab_parts();
        }
    }

    pub(super) fn toggle_tab_mute(&mut self, i: i32) {
        self.tabs.view.toggle_mute(i.max(0) as usize);
        self.sync_tab_parts();
    }

    pub(super) fn toggle_tab_solo(&mut self, i: i32) {
        self.tabs.view.toggle_solo(i.max(0) as usize);
        self.sync_tab_parts();
    }

    pub(super) fn clear_tab_mutes(&mut self) {
        self.tabs.view.clear_mutes();
        self.sync_tab_parts();
    }

    /// The list of parts, with what is muted and soloed.
    fn sync_tab_parts(&mut self) {
        let ui = self.ui();
        let t = ui.global::<Tabs>();
        let v = &self.tabs.view;
        let parts: Vec<TabPart> = v.mix_parts().iter().map(tab_part).collect();
        t.set_parts(ModelRc::new(VecModel::from(parts)));
        t.set_can_mute(v.can_mute());
        t.set_any_muted(v.any_muted());
    }

    /// The notes on the fretboard at `pos_ms`, if they changed.
    fn sync_fretboard(&mut self, pos_ms: u64) {
        let dots = self.tabs.view.fret_dots(pos_ms);
        if dots == self.tabs.dots {
            return;
        }
        let model: Vec<FretDot> = dots
            .iter()
            .map(|d| FretDot {
                string: d.string as i32,
                fret: d.fret as i32,
                name: ss(&d.name),
                now: d.now,
            })
            .collect();
        self.ui()
            .global::<Tabs>()
            .set_fret_dots(ModelRc::new(VecModel::from(model)));
        self.tabs.dots = dots;
    }

    pub(super) fn shift_tab_octave(&mut self, d: i32) {
        self.tabs.view.shift_octave(d);
        self.sync_tabs();
    }

    pub(super) fn nudge_tab(&mut self, d: i32) {
        self.tabs.view.nudge(d);
        self.sync_tabs();
    }

    pub(super) fn reset_tab_adjust(&mut self) {
        self.tabs.view.reset_adjust();
        self.sync_tabs();
    }

    pub(super) fn set_tab_width(&mut self, digits: i32) {
        if self.tabs.view.set_width(digits as f32) {
            self.tabs.line = -1;
            self.sync_tabs();
        }
    }

    pub(super) fn select_tab_bar(&mut self, i: i32, extend: bool) {
        self.tabs.view.select_bar(i.max(0) as usize, extend);
        self.sync_tabs();
    }

    pub(super) fn seek_tab_bar(&mut self, i: i32) {
        if let Some(ms) = self.tabs.view.bar_start(i.max(0) as usize) {
            self.seek(ms);
        }
    }

    pub(super) fn set_tab_sig(&mut self, i: i32) {
        self.tabs.view.set_sig(i.max(0) as usize);
        self.tabs.line = -1;
        self.sync_tabs();
    }

    pub(super) fn step_tab_speed(&mut self, d: i32) {
        self.tabs.view.step_speed(d);
        self.tabs.line = -1;
        self.sync_tabs();
    }

    pub(super) fn shift_tab_bars(&mut self, d: i32) {
        self.tabs.view.shift_bars(d);
        self.tabs.line = -1;
        self.sync_tabs();
    }

    pub(super) fn reset_tab_meter(&mut self) {
        self.tabs.view.reset_meter();
        self.tabs.line = -1;
        self.sync_tabs();
    }

    /// Asks where to save the tab (Guitar Pro).
    pub(super) fn save_tab(&mut self) {
        if self.picker_open || self.tabs.view.meter().is_none() {
            return;
        }
        self.save_tab_desktop();
    }

    #[cfg(not(target_os = "android"))]
    fn save_tab_desktop(&mut self) {
        let title = self.tab_title();
        let Some(score) = self.tabs.view.score(&title) else {
            return;
        };
        self.picker_open = true;
        let start = self.settings.export_dir.clone().filter(|d| d.is_dir());
        spawn_picker(self.pick_tx.clone(), move || {
            let mut d = rfd::FileDialog::new()
                .set_title("Save the tab")
                .add_filter("Guitar Pro 5", &["gp5"])
                .set_file_name(format!("{}.gp5", export::safe_name(&title)));
            if let Some(s) = start {
                d = d.set_directory(s);
            }
            match d.save_file() {
                Some(p) => Picked::SaveTab(p, Box::new(score)),
                None => Picked::Nothing(None),
            }
        });
    }

    /// The title of the track in the tab.
    fn tab_title(&self) -> String {
        let t = self.ui().global::<Tabs>().get_title().to_string();
        t.trim_start_matches("Guitar tab: ").to_string()
    }

    fn save_tab_to(&mut self, mut path: PathBuf, score: &Score) {
        // Added, not put in place of what is after the last dot: a title
        // can hold one ("Dr. Wily").
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("gp5"))
        {
            path.as_mut_os_string().push(".gp5");
        }
        match export::write_notes(score, &path) {
            Ok(()) => {
                let name = path.file_name().map(|n| n.to_string_lossy().to_string());
                self.toast(&format!("Saved {}", name.unwrap_or_default()), false);
            }
            Err(e) => self.toast(&format!("Couldn't save the tab: {e:#}"), true),
        }
    }

    /// Plays from `ms` (a note clicked in the tab).
    pub(super) fn seek_tab_to(&mut self, ms: i32) {
        self.seek(ms.max(0) as u64);
    }

    pub(super) fn seek_tab_line(&mut self, i: i32) {
        if let Some(l) = self.tabs.view.lines().get(i.max(0) as usize) {
            self.seek(l.start_ms.max(0.0).ceil() as u64);
        }
    }

    /// Sends the whole tab view to the dialog.
    fn sync_tabs(&mut self) {
        let ui = self.ui();
        let t = ui.global::<Tabs>();
        let v = &self.tabs.view;
        t.set_busy(v.busy());
        t.set_message(ss(v.message()));
        let parts: Vec<SharedString> = v.part_names().iter().map(ss).collect();
        t.set_part_names(ModelRc::new(VecModel::from(parts)));
        t.set_part(v.part_index() as i32);
        let names = v.tuning_names();
        let custom = v.custom_strings();
        let mut tunings: Vec<SharedString> = names.iter().map(ss).collect();
        if custom.is_empty() {
            tunings.push(ss("Custom…"));
        }
        t.set_tunings(ModelRc::new(VecModel::from(tunings)));
        t.set_tuning(v.tuning_index() as i32);
        t.set_custom(v.is_custom());
        let bases = &names[..names.len() - usize::from(!custom.is_empty())];
        t.set_custom_bases(ModelRc::new(VecModel::from(
            bases.iter().map(ss).collect::<Vec<_>>(),
        )));
        t.set_custom_strings(ModelRc::new(VecModel::from(
            custom.iter().map(ss).collect::<Vec<_>>(),
        )));
        t.set_max_strings(crate::tabs::MAX_STRINGS as i32);
        t.set_bass_clef(v.clef() == Clef::Bass);
        let strings: Vec<SharedString> = v.strings().iter().map(ss).collect();
        t.set_strings(ModelRc::new(VecModel::from(strings)));
        let selected = v.selection();
        let nudged = v.nudged_bars();
        let lines: Vec<TabLine> = v
            .lines()
            .iter()
            .map(|l| {
                // The bar at `x` across the line (-1: none).
                let bar_at = |x: f32| -> i32 {
                    l.segments
                        .iter()
                        .find(|s| x >= s.0 && x < s.1)
                        .or(l.segments.last())
                        .map_or(-1, |s| s.2 as i32)
                };
                let ms_at =
                    |x: f32| -> i32 { l.chord_at(x).unwrap_or(l.start_ms).max(0.0).ceil() as i32 };
                TabLine {
                    start: ss(&l.label),
                    cells: ModelRc::new(VecModel::from(
                        l.cells
                            .iter()
                            .map(|&(x, string, fret, soft)| TabCell {
                                x,
                                string: string as i32,
                                fret: ss(if soft {
                                    format!("({fret})")
                                } else {
                                    fret.to_string()
                                }),
                                soft,
                                ms: ms_at(x),
                                bar: bar_at(x),
                            })
                            .collect::<Vec<_>>(),
                    )),
                    heads: ModelRc::new(VecModel::from(
                        l.staff
                            .iter()
                            .flat_map(|c| {
                                c.heads.iter().map(move |h| StaffHead {
                                    x: c.x,
                                    pos: h.pos,
                                    accidental: match h.accidental {
                                        Accidental::None => 0,
                                        Accidental::Sharp => 1,
                                        Accidental::Flat => 2,
                                        Accidental::Natural => 3,
                                    },
                                    side: h.side as i32,
                                    hollow: c.hollow,
                                    dotted: c.dotted,
                                    soft: h.soft,
                                })
                            })
                            .collect::<Vec<_>>(),
                    )),
                    stems: ModelRc::new(VecModel::from(
                        l.staff
                            .iter()
                            .map(|c| StaffStem {
                                x: c.x,
                                low: c.heads.first().map_or(0, |h| h.pos),
                                high: c.heads.last().map_or(0, |h| h.pos),
                                stem: c.stem,
                                up: c.up,
                                flags: c.flags as i32,
                                ms: c.ms.max(0.0).ceil() as i32,
                                bar: bar_at(c.x),
                            })
                            .collect::<Vec<_>>(),
                    )),
                    bars: ModelRc::new(VecModel::from(
                        l.segments
                            .iter()
                            .map(|&(x0, x1, i)| TabBar {
                                x0,
                                x1,
                                index: i as i32,
                                line: l.bars.iter().any(|b| b.1 == i),
                                label: ss((i + 1).to_string()),
                                selected: selected.is_some_and(|(a, b)| (a..=b).contains(&i)),
                                nudged: nudged.contains(&i),
                            })
                            .collect::<Vec<_>>(),
                    )),
                }
            })
            .collect();
        t.set_lines(ModelRc::new(VecModel::from(lines)));
        let mut merges: Vec<Option<usize>> = Vec::new();
        let mut items: Vec<SharedString> = Vec::new();
        for (k, name) in v.merge_choices() {
            merges.push(Some(k));
            items.push(ss(format!("With {name}")));
        }
        if v.is_merged() {
            merges.push(None);
            items.push(ss("Take this merge apart"));
        }
        t.set_merge_items(ModelRc::new(VecModel::from(items)));
        t.set_detail(ss(v.detail()));
        let adjust = v.adjust();
        t.set_octave(adjust.octave);
        t.set_position(v.steps());
        t.set_adjusted(v.adjusted());
        t.set_selection(ss(match selected {
            Some((a, b)) if a == b => format!("Bar {}", a + 1),
            Some((a, b)) => format!("Bars {}–{}", a + 1, b + 1),
            None => String::new(),
        }));
        t.set_has_bars(v.meter().is_some());
        t.set_meter_text(ss(v.meter_text()));
        let sigs: Vec<SharedString> = TabView::sig_names().iter().map(ss).collect();
        t.set_sigs(ModelRc::new(VecModel::from(sigs)));
        t.set_sig(v.sig_index() as i32);
        t.set_speed(v.speed());
        t.set_meter_adjusted(v.meter_adjusted());
        t.set_can_up(v.can_nudge(true));
        t.set_can_down(v.can_nudge(false));
        let title = t.get_title().to_string();
        t.set_all_text(ss(v.text(title.trim_start_matches("Guitar tab: "))));
        t.set_current(-1);
        t.set_frets(v.fretboard().map_or(12, |f| f.frets as i32));
        self.tabs.line = -1;
        self.tabs.merges = merges;
        self.tabs.dots.clear();
        self.sync_tab_parts();
        self.sync_fretboard(self.tabs.pos_ms);
    }

    // ---------------------------------------------------------- MIDI mode

    /// Puts the saved MIDI mode in place, and the styles on the button.
    pub(super) fn init_midi_mode(&mut self) {
        let style = Style::from_id(&self.settings.midi_style).unwrap_or(Style::Original);
        midimode::set(self.settings.midi_mode.then_some(style));
        let ui = self.ui();
        let n = ui.global::<Now>();
        let choices: Vec<SharedString> = std::iter::once("Off (chip)")
            .chain(Style::ALL.iter().map(|s| s.name()))
            .map(ss)
            .collect();
        n.set_midi_choices(ModelRc::new(VecModel::from(choices)));
        n.set_midi_style(style.index() as i32);
        n.set_midi_mode(self.settings.midi_mode);
    }

    pub(super) fn toggle_midi_mode(&mut self) {
        self.settings.midi_mode = !self.settings.midi_mode;
        self.apply_midi_mode();
    }

    pub(super) fn set_midi_style(&mut self, i: i32) {
        let style = Style::from_index(i.max(0) as usize).unwrap_or(Style::Original);
        self.settings.midi_style = style.id().into();
        self.settings.midi_mode = true;
        self.apply_midi_mode();
    }

    fn apply_midi_mode(&mut self) {
        let style = Style::from_id(&self.settings.midi_style).unwrap_or(Style::Original);
        midimode::set(self.settings.midi_mode.then_some(style));
        let ui = self.ui();
        let n = ui.global::<Now>();
        n.set_midi_mode(self.settings.midi_mode);
        n.set_midi_style(style.index() as i32);
        ui.global::<Tabs>().set_can_mute(self.tabs.view.can_mute());
        self.save_settings();
        if self.settings.midi_mode && self.soundfont_index().is_none() {
            self.toast(
                "MIDI mode needs a SoundFont: choose a folder of SF2 files in Settings, under MIDI",
                true,
            );
        }
    }

    /// Shows what MIDI mode is doing with the playing track.
    fn midi_mode_tick(&mut self) {
        let status = midimode::status();
        if self.tabs.midi_status == Some(status) {
            return;
        }
        self.tabs.midi_status = Some(status);
        self.ui().global::<Now>().set_midi_state(match status {
            midimode::Status::Off => 0,
            midimode::Status::Unsupported => 1,
            midimode::Status::Preparing => 2,
            midimode::Status::Playing => 3,
            midimode::Status::Failed => 4,
        });
        if status == midimode::Status::Failed {
            let e = midimode::error();
            self.toast(&format!("Can't play this track as MIDI: {e}"), true);
        }
    }

    /// Follows playback in the open lyrics and tab, and follows the
    /// playlist to the next track.
    pub(super) fn sheets_tick(&mut self, pos_ms: u64) {
        self.midi_mode_tick();
        let playing = self.current_track().cloned();
        // Whether there are lyrics and notes, for the buttons.
        let a = &mut self.tabs.avail;
        if a.check(playing.as_ref()) | a.poll() || self.tabs.view.failed() {
            let (lyrics, notes) = (a.lyrics(), a.notes(&self.tabs.view));
            let ui = self.ui();
            let n = ui.global::<Now>();
            if n.get_has_lyrics() != lyrics {
                n.set_has_lyrics(lyrics);
            }
            if n.get_has_notes() != notes {
                n.set_has_notes(notes);
            }
        }
        if self.lyrics.track.is_some() {
            if playing.is_some() && playing != self.lyrics.track {
                self.load_lyrics();
            }
            let line = self
                .lyrics
                .lyrics
                .as_ref()
                .and_then(|l| l.line_at(pos_ms))
                .map_or(-1, |i| i as i32);
            if line != self.lyrics.line {
                self.lyrics.line = line;
                self.ui().global::<Lyrics>().set_current(line);
            }
        }
        self.tabs.pos_ms = pos_ms;
        if self.tabs.shown {
            if playing.is_some() && playing != self.tabs.view.track {
                self.load_tabs();
            }
            if self.tabs.view.poll() {
                self.sync_tabs();
            }
            let (line, x) = self
                .tabs
                .view
                .position(pos_ms)
                .map_or((-1, 0.0), |(i, x)| (i as i32, x));
            let ui = self.ui();
            let t = ui.global::<Tabs>();
            if line != self.tabs.line {
                self.tabs.line = line;
                t.set_current(line);
            }
            if (x - self.tabs.playhead).abs() > 0.0005 {
                self.tabs.playhead = x;
                t.set_playhead(x);
            }
            if t.get_fretboard_shown() {
                self.sync_fretboard(pos_ms);
            }
        }
    }
}

/// A track's properties, as (label, value) pairs; empty values left out.
fn info_fields(t: &TrackRef, m: &TrackMeta) -> Vec<(String, String)> {
    let mut f: Vec<(String, String)> = Vec::new();
    let mut add = |k: &str, v: String| {
        if !v.trim().is_empty() {
            f.push((k.to_string(), v));
        }
    };
    add("Title", m.title.clone());
    add("Artist", m.artist.clone());
    add("Album / game", m.album.clone());
    add(
        "Track",
        m.track_no.map(|n| n.to_string()).unwrap_or_default(),
    );
    add("Length", m.length_ms.map(format_ms).unwrap_or_default());
    add("Year", m.year.clone());
    add("Genre", m.genre.clone());
    add("System", m.system.clone());
    add("Copyright", m.copyright.clone());
    add("Ripped by", m.dumper.clone());
    add("Comment", m.comment.clone());
    add("Format", m.format.clone());
    add(
        "Sample rate",
        m.sample_rate.map(|r| format!("{r} Hz")).unwrap_or_default(),
    );
    add(
        "Channels",
        m.channels.map(|c| c.to_string()).unwrap_or_default(),
    );
    add(
        "Bitrate",
        m.bitrate_kbps
            .map(|b| format!("{b} kbps"))
            .unwrap_or_default(),
    );
    add(
        "Track in file",
        t.sub.map(|s| format!("{}", s + 1)).unwrap_or_default(),
    );
    add("File name", t.loc.name());
    add("Location", t.loc.vpath().to_string_lossy().into_owned());
    if let Some(size) = file_size(t) {
        add("File size", size);
    }
    // Every tag of PSF-family files (PSF, PSF2, USF, GSF, 2SF, SSF...),
    // including the ones not shown above.
    for (k, v) in chippy_core::psf::tags_of(&t.loc) {
        add(&format!("Tag: {k}"), v);
    }
    f
}

fn file_size(t: &TrackRef) -> Option<String> {
    let bytes = match &t.loc {
        vfs::Location::Fs(p) => std::fs::metadata(p).ok()?.len(),
        vfs::Location::Archive { .. } => t.loc.read().ok()?.len() as u64,
    };
    Some(human_size(bytes))
}

fn human_size(b: u64) -> String {
    const UNITS: &[&str] = &["bytes", "KB", "MB", "GB"];
    let mut v = b as f64;
    let mut u = 0;
    while v >= 1024.0 && u + 1 < UNITS.len() {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{b} bytes")
    } else {
        format!("{v:.1} {} ({b} bytes)", UNITS[u])
    }
}

/// A row of a list of parts, as the window takes it.
fn tab_part(p: &MixPart) -> TabPart {
    let (line, solid) = p.kind.icon();
    TabPart {
        name: ss(&p.name),
        kind: ss(p.kind.label()),
        icon_line: ss(line),
        icon_solid: ss(solid),
        pick: p.pick.map_or(-1, |i| i as i32),
        muted: p.muted,
        soloed: p.soloed,
        audible: p.audible,
        can_mute: p.can_mute,
    }
}
