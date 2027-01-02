//! The app's logic on Android: the file browser's state, the playlist,
//! playback, the settings and exporting, the same as the desktop's
//! (`crates/chippy/src/app.rs`) but with no UI toolkit. Each change marks
//! the parts of the screen it touched (`Dirty`); the engine (`lib.rs`) then
//! sends those parts, whole, to the Compose UI.

use crossbeam_channel::{Receiver, Sender};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chippy_core::decode::midi;
use chippy_core::meta::{self, format_ms, TrackMeta};
use chippy_core::notes::staff::{Accidental, Clef};
use chippy_core::notes::style::Style;
use chippy_core::playlist::Playlist as Queue;
use chippy_core::replaygain::Mode;
use chippy_core::settings::{Repeat, Session, Settings};
use chippy_core::vfs::{self, Entry, EntryKind, Node, TrackRef};
use chippy_core::{decode, files, formats, DecodeOptions};
use chippy_engine::audio::Output;
use chippy_engine::export::{self, Format, Progress};
use chippy_engine::midimode;
use chippy_engine::player::{Cmd, Event, Player};
use chippy_engine::remote;
use chippy_engine::spectrum::{Spectrum, FFT_LEN};
use chippy_engine::stems::{self, Panel};
use chippy_engine::tabs::{Available, Instruments, MixPart, TabView};

use crate::paths::{self, file_name, found_in, human_size, pretty, short};
use crate::shares;
use crate::types::*;

mod pads;

/// At most this many search results are listed.
const SEARCH_LIMIT: usize = 5000;
/// While tags stream in, the playlist is sent at most this often.
const PLAYLIST_EVERY: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Stopped,
    Playing,
    Paused,
}

fn stem_rows(rows: &[stems::Row]) -> Vec<StemRow> {
    rows.iter()
        .map(|r| StemRow {
            name: r.name.into(),
            muted: r.muted,
            soloed: r.soloed,
            playing: r.playing,
            fader: r.fader,
            level: r.level.clone(),
            icon_line: r.icon.0.into(),
            icon_solid: r.icon.1.into(),
        })
        .collect()
}

/// A row of a list of parts, as the app takes it.
fn tab_part(p: &MixPart) -> TabPart {
    let (line, solid) = p.kind.icon();
    TabPart {
        name: p.name.clone(),
        kind: p.kind.label().to_string(),
        icon_line: line.to_string(),
        icon_solid: solid.to_string(),
        pick: p.pick.map_or(-1, |i| i as i32),
        muted: p.muted,
        soloed: p.soloed,
        audible: p.audible,
        can_mute: p.can_mute,
    }
}

/// The parts of the screen that changed since they were last sent.
#[derive(Default)]
pub struct Dirty {
    pub browser: bool,
    pub playlist: bool,
    /// The playlist changed by the user's hand: sent at once, not
    /// throttled.
    pub playlist_now: bool,
    pub now: bool,
    pub settings: bool,
    pub export: bool,
    pub tabs: bool,
}

/// What is waiting to be sent to the UI.
#[derive(Default)]
pub struct Outbox {
    pub browser: Option<BrowserState>,
    pub playlist: Option<PlaylistState>,
    pub now: Option<NowState>,
    pub settings: Option<SettingsState>,
    pub export: Option<ExportState>,
    pub tabs: Option<TabsState>,
    /// Some(None): the track has no art.
    pub art: Option<Option<Vec<u8>>>,
    pub events: Vec<UiEvent>,
}

/// A SoundFont finished loading (or failed to).
struct FontLoaded {
    path: PathBuf,
    result: Result<Arc<rustysynth::SoundFont>, String>,
}

#[derive(Default)]
struct ExportJob {
    /// Playlist rows to export.
    rows: Vec<usize>,
    what: String,
    cancel: Option<Arc<AtomicBool>>,
    total: usize,
    index: usize,
    name: String,
    progress: f32,
    status: String,
    /// The export running is of samples (a folder a track).
    samples: bool,
    /// To an MPC expansion.
    xpn: bool,
    /// The names typed for a new expansion and for the tracks' programs
    /// ("" for the defaults).
    xpn_name: String,
    xpn_programs: HashMap<TrackRef, String>,
    /// Tracks from the file browser (a folder's, a game's), with their
    /// tags, rather than playlist rows.
    browsed: Option<Vec<(TrackRef, TrackMeta)>>,
    /// To a SoundFont; the name typed for a new one; what came of it.
    sf2: bool,
    sf2_name: String,
    summary: Option<String>,
}

/// The most tracks exported from the browser at once.
const MAX_EXPORTED: usize = 2000;

/// What is done once what it needs has been read.
type Then = Box<dyn FnOnce(&mut Core) + Send>;

pub struct Core {
    settings: Settings,
    settings_dirty: Option<Instant>,
    output: Output,
    underruns: u64,
    player: Player,

    // ---- file browser
    node: Option<Node>,
    entries: Vec<Entry>,
    /// Indices into `entries` that pass the filter, as listed.
    shown: Vec<usize>,
    filter: String,
    history: Vec<PathBuf>,
    hist_pos: usize,
    /// Where the browser last was inside each music folder.
    dir_places: HashMap<PathBuf, PathBuf>,
    selected: i32,
    browser_serial: u64,
    /// What is waiting for a network share to be read (the latest thing
    /// asked for: the one before it is let go).
    waiting: Option<u64>,
    fetched_tx: Sender<(u64, Then)>,
    fetched_rx: Receiver<(u64, Then)>,
    status: String,
    status_error: bool,
    search: String,
    /// Ctrl+F is on its way home: what is typed meanwhile is kept.
    finding: bool,
    /// The file last opened from the search results: the browser goes to its
    /// folder once the search is cleared.
    found_open: Option<PathBuf>,
    search_due: Option<Instant>,
    /// The folder searched, which results are shown relative to.
    search_top: PathBuf,
    in_results: bool,
    searching: bool,
    search_gen: Arc<AtomicU64>,
    search_tx: Sender<(u64, Option<Vec<Entry>>)>,
    search_rx: Receiver<(u64, Option<Vec<Entry>>)>,

    // ---- playlist
    queue: Queue,
    queue_gen: u64,
    meta_cache: HashMap<TrackRef, TrackMeta>,
    meta_tx: Sender<(u64, usize, TrackRef, TrackMeta)>,
    meta_rx: Receiver<(u64, usize, TrackRef, TrackMeta)>,
    reveal_serial: u64,
    playlist_sent: Instant,

    // ---- playback
    state: State,
    generation: u64,
    started: bool,
    duration_ms: Option<u64>,
    failures: usize,
    /// The track was brought back from the last session, paused: if it
    /// cannot be played, nothing else starts in its place.
    resumed: bool,
    /// The file at a web address being downloaded, to play, and how much
    /// of it was last shown to have come.
    remote: Option<remote::Fetch>,
    remote_shown: Option<(remote::Stage, Option<f32>)>,
    start_ms: u64,
    session_dirty: Option<Instant>,
    session_saved: Instant,
    muted: bool,
    /// Playback speed (1 as it is); every start begins at 1.
    speed: f32,
    /// Pitch shift in semitones (0 as it is); every start begins at 0.
    pitch: i32,
    /// The instruments muted, in what plays and in exports.
    stems: Panel,
    /// The playing track's own parts, under Mute Instruments: looked at
    /// while that is open, and as last found.
    instruments: TabView,
    instruments_open: bool,
    listed: Instruments,
    seek_serial: u64,
    art_tx: Sender<(u64, Option<Vec<u8>>)>,
    art_rx: Receiver<(u64, Option<Vec<u8>>)>,
    art_for: Option<vfs::Location>,
    art_gen: u64,
    spectrum: Spectrum,
    last_frame: Instant,

    // ---- MIDI
    soundfonts: Vec<PathBuf>,
    font_cache: Vec<(PathBuf, Arc<rustysynth::SoundFont>)>,
    font_request: Arc<AtomicU64>,
    font_tx: Sender<FontLoaded>,
    font_rx: Receiver<FontLoaded>,
    soundfont_status: String,

    // ---- guitar tab
    tabs_shown: bool,
    tabs: TabView,
    /// Whether the playing track has lyrics and notes to show.
    avail: Available,

    // ---- export
    export: ExportJob,
    pads: pads::PadsJob,
    export_tx: Sender<Progress>,
    export_rx: Receiver<Progress>,

    dirty: Dirty,
    art_out: Option<Option<Vec<u8>>>,
    events: Vec<UiEvent>,
    /// What MIDI mode last said about the playing track.
    midi_status: midimode::Status,
}

/// A music folder as it is named on its button.
fn music_dir_label(d: &Path) -> String {
    Some(file_name(d))
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| pretty(d))
}

impl Core {
    pub fn new() -> Core {
        let tabs = TabView::default();
        // One set of mutes, in the guitar tab and under Mute Instruments.
        let instruments = TabView::sharing(&tabs);
        let mut settings = Settings::load();
        settings.apply_start_volume();
        chippy_core::roms::set_chosen_dir(settings.rom_dir.clone());
        let output = Output::open();
        output.shared.lock().unwrap().volume = settings.volume;
        let player = Player::spawn(
            output.shared.clone(),
            output.rate,
            settings.decode_options(output.rate),
        );
        player.send(Cmd::ReplayGain(settings.replaygain));
        let (meta_tx, meta_rx) = crossbeam_channel::unbounded();
        let (art_tx, art_rx) = crossbeam_channel::unbounded();
        let (font_tx, font_rx) = crossbeam_channel::unbounded();
        let (export_tx, export_rx) = crossbeam_channel::unbounded();
        let (search_tx, search_rx) = crossbeam_channel::unbounded();
        let (fetched_tx, fetched_rx) = crossbeam_channel::unbounded();
        let bands = settings.spectrum_bars as usize;
        let stems = Panel::new(&settings.stem_model, false);
        let mut core = Core {
            settings,
            settings_dirty: None,
            output,
            underruns: 0,
            player,
            node: None,
            entries: Vec::new(),
            shown: Vec::new(),
            filter: String::new(),
            history: Vec::new(),
            hist_pos: 0,
            dir_places: HashMap::new(),
            selected: -1,
            browser_serial: 0,
            waiting: None,
            fetched_tx,
            fetched_rx,
            status: String::new(),
            status_error: false,
            search: String::new(),
            finding: false,
            found_open: None,
            search_due: None,
            search_top: PathBuf::new(),
            in_results: false,
            searching: false,
            search_gen: Arc::new(AtomicU64::new(0)),
            search_tx,
            search_rx,
            queue: Queue::default(),
            queue_gen: 0,
            meta_cache: HashMap::new(),
            meta_tx,
            meta_rx,
            reveal_serial: 0,
            playlist_sent: Instant::now(),
            state: State::Stopped,
            generation: 0,
            started: false,
            duration_ms: None,
            failures: 0,
            resumed: false,
            remote: None,
            remote_shown: None,
            start_ms: 0,
            session_dirty: None,
            session_saved: Instant::now(),
            muted: false,
            speed: 1.0,
            pitch: 0,
            stems,
            seek_serial: 0,
            art_tx,
            art_rx,
            art_for: None,
            art_gen: 0,
            spectrum: Spectrum::new(bands),
            last_frame: Instant::now(),
            soundfonts: Vec::new(),
            font_cache: Vec::new(),
            font_request: Arc::new(AtomicU64::new(0)),
            font_tx,
            font_rx,
            soundfont_status: String::new(),
            tabs_shown: false,
            tabs,
            instruments,
            instruments_open: false,
            listed: Instruments::None,
            avail: Available::default(),
            export: ExportJob::default(),
            pads: Default::default(),
            export_tx,
            export_rx,
            dirty: Dirty {
                browser: true,
                playlist: true,
                playlist_now: true,
                now: true,
                settings: true,
                export: true,
                tabs: false,
            },
            art_out: Some(None),
            events: Vec::new(),
            midi_status: midimode::Status::Off,
        };
        core.queue.set_shuffle(core.settings.shuffle);
        core.apply_pitch_options();
        core.apply_eq();
        core.scan_soundfonts();
        core.load_soundfont();
        midimode::set(core.settings.midi_mode.then(|| core.midi_style()));
        let last = if core.settings.restore_session {
            core.restore_session()
        } else {
            None
        };
        match last {
            Some(l) => core.show_file(&l),
            None => core.go_home(),
        }
        core
    }

    // ------------------------------------------------------------ outbox

    /// Builds what changed for the UI. The playlist waits while tags stream
    /// in, so a long one is not sent for every row.
    pub fn take_outbox(&mut self) -> Outbox {
        let mut out = Outbox {
            art: self.art_out.take(),
            events: std::mem::take(&mut self.events),
            ..Default::default()
        };
        if std::mem::take(&mut self.dirty.browser) {
            out.browser = Some(self.browser_state());
        }
        if self.dirty.playlist
            && (self.dirty.playlist_now || self.playlist_sent.elapsed() >= PLAYLIST_EVERY)
        {
            self.dirty.playlist = false;
            self.dirty.playlist_now = false;
            self.playlist_sent = Instant::now();
            out.playlist = Some(self.playlist_state());
        }
        if std::mem::take(&mut self.dirty.now) {
            out.now = Some(self.now_state());
        }
        if std::mem::take(&mut self.dirty.settings) {
            out.settings = Some(self.settings_state());
        }
        if std::mem::take(&mut self.dirty.tabs) {
            out.tabs = Some(self.tabs_state());
        }
        if std::mem::take(&mut self.dirty.export) {
            out.export = Some(self.export_state());
        }
        out
    }

    fn toast(&mut self, text: impl Into<String>, error: bool) {
        self.events.push(UiEvent::Toast {
            text: text.into(),
            error,
        });
    }

    fn playlist_changed(&mut self) {
        self.dirty.playlist = true;
        self.dirty.playlist_now = true;
    }

    fn browser_state(&self) -> BrowserState {
        let vp = self.node.as_ref().map(Node::vpath);
        BrowserState {
            title: self
                .node
                .as_ref()
                .map(|n| {
                    let name = n.display_name();
                    match paths::crumbs(&n.vpath()).last() {
                        Some((label, _)) if label != &name => label.clone(),
                        _ => name,
                    }
                })
                .unwrap_or_default(),
            crumbs: vp
                .as_deref()
                .map(paths::crumbs)
                .unwrap_or_default()
                .into_iter()
                .map(|(label, path)| Crumb {
                    label,
                    path: path.to_string_lossy().into_owned(),
                })
                .collect(),
            items: self.file_items(),
            status: self.status.clone(),
            status_error: self.status_error,
            can_up: self.node.as_ref().and_then(Node::parent).is_some(),
            can_back: self.hist_pos > 0,
            can_forward: self.hist_pos + 1 < self.history.len(),
            filter: self.filter.clone(),
            search: self.search.clone(),
            search_place: self.search_place(),
            searching: self.searching,
            in_results: self.in_results,
            music_dirs: self.music_dirs(),
            selected: self.selected,
            serial: self.browser_serial,
            download: self.remote.as_ref().map(|f| Download {
                text: f.stage().to_string(),
                progress: self.remote_shown.as_ref().and_then(|s| s.1),
            }),
            waiting: self.waiting.is_some(),
        }
    }

    fn file_items(&self) -> Vec<FileItem> {
        let playing = self.current_track();
        self.shown
            .iter()
            .map(|&i| {
                let e = &self.entries[i];
                let (stem, ext) = match e.kind {
                    EntryKind::Dir | EntryKind::Track => (e.name.as_str(), ""),
                    _ => formats::split_name(&e.name),
                };
                let kind = match e.kind {
                    EntryKind::Dir => FileKind::Folder,
                    EntryKind::Archive => FileKind::Archive,
                    EntryKind::Audio if e.may_hold_tracks => FileKind::MultiTrack,
                    EntryKind::Audio => FileKind::Audio,
                    EntryKind::Track => FileKind::Track,
                    EntryKind::Playlist => FileKind::Playlist,
                    EntryKind::Image => FileKind::Image,
                    EntryKind::Other => FileKind::Other,
                };
                let detail = match e.kind {
                    _ if self.in_results => found_in(Some(&self.search_top), &e.vpath),
                    EntryKind::Track => e.length_ms.map(format_ms).unwrap_or_default(),
                    EntryKind::Image | EntryKind::Other => human_size(e.size),
                    _ => String::new(),
                };
                let is_playing = playing.is_some_and(|p| {
                    e.track
                        .as_ref()
                        .is_some_and(|t| t.loc == p.loc && (t.sub.is_none() || t.sub == p.sub))
                });
                FileItem {
                    stem: stem.to_string(),
                    ext: ext.trim_start_matches('.').to_lowercase(),
                    kind,
                    detail,
                    playing: is_playing,
                }
            })
            .collect()
    }

    fn music_dirs(&self) -> Vec<MusicDir> {
        let here = self.node.as_ref().map(Node::vpath);
        let current = here.as_deref().and_then(|h| self.music_dir_of(h));
        self.settings
            .music_dirs
            .iter()
            .map(|d| MusicDir {
                label: music_dir_label(d),
                path: short(d),
                home: self.settings.music_dir.as_ref() == Some(d),
                current: current == Some(d.as_path()),
                remote: smb_shares::is_share(d),
            })
            .collect()
    }

    fn playlist_state(&self) -> PlaylistState {
        let rows = self
            .queue
            .items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let (title, detail) = match &item.meta {
                    Some(m) => {
                        let detail: Vec<String> = [m.column("artist"), m.column("length")]
                            .into_iter()
                            .filter(|s| !s.is_empty())
                            .collect();
                        let title = Some(m.column("title"))
                            .filter(|t| !t.is_empty())
                            .unwrap_or_else(|| item.track.loc.name());
                        (title, detail.join(" · "))
                    }
                    None => (item.track.loc.name(), String::new()),
                };
                PlRow {
                    id: item.id,
                    title,
                    detail,
                    playing: self.queue.current == Some(i),
                    pending: item.meta.is_none(),
                }
            })
            .collect();
        let n = self.queue.len();
        let total: u64 = self
            .queue
            .items
            .iter()
            .filter_map(|i| i.meta.as_ref()?.length_ms)
            .sum();
        PlaylistState {
            rows,
            playing: self.queue.current.map(|c| c as i32).unwrap_or(-1),
            summary: if n == 0 {
                String::new()
            } else {
                format!(
                    "{n} {} · {}",
                    if n == 1 { "track" } else { "tracks" },
                    format_ms(total)
                )
            },
            reveal_serial: self.reveal_serial,
        }
    }

    fn now_state(&self) -> NowState {
        let item = self.queue.current.and_then(|c| self.queue.items.get(c));
        let m = item.map(|item| {
            item.meta.clone().unwrap_or_else(|| {
                let mut m = TrackMeta::default();
                m.fill_gaps(&item.track);
                m
            })
        });
        let duration_ms = self.duration_ms.or(m.as_ref().and_then(|m| m.length_ms));
        let info = m
            .as_ref()
            .map(|m| {
                let mut info = vec![m.format.clone(), m.system.clone()];
                if let Some(r) = m.sample_rate {
                    info.push(format!("{:.1} kHz", r as f64 / 1000.0));
                }
                if let Some(b) = m.bitrate_kbps {
                    info.push(format!("{b} kbps"));
                }
                info.push(m.year.clone());
                info.into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join("  ·  ")
            })
            .unwrap_or_default();
        let up_next = self
            .queue
            .current
            .and_then(|c| {
                self.queue
                    .next(self.settings.repeat, true)
                    .filter(|&i| i != c)
            })
            .and_then(|i| self.queue.items.get(i))
            .map(|item| match &item.meta {
                Some(m) if !m.title.is_empty() => m.title.clone(),
                _ => item.track.loc.name(),
            })
            .unwrap_or_default();
        NowState {
            state: match self.state {
                State::Stopped => PlayState::Stopped,
                State::Playing => PlayState::Playing,
                State::Paused => PlayState::Paused,
            },
            has_track: item.is_some(),
            title: m.as_ref().map(|m| m.title.clone()).unwrap_or_default(),
            artist: m.as_ref().map(|m| m.artist.clone()).unwrap_or_default(),
            album: m.as_ref().map(|m| m.album.clone()).unwrap_or_default(),
            info,
            location: item
                .map(|i| pretty(&i.track.loc.vpath()))
                .unwrap_or_default(),
            total: duration_ms.map(format_ms).unwrap_or_else(|| "–:––".into()),
            duration_ms,
            seekable: self.state != State::Stopped && self.started && duration_ms.is_some(),
            shuffle: self.settings.shuffle,
            repeat: match self.settings.repeat {
                Repeat::Off => RepeatMode::Off,
                Repeat::All => RepeatMode::All,
                Repeat::One => RepeatMode::One,
            },
            up_next,
            midi: item.is_some_and(|i| decode::plays_through_soundfont(&i.track.loc)),
            soundfont: self
                .settings
                .soundfont
                .as_deref()
                .map(|n| formats::split_name(n).0.to_string())
                .unwrap_or_default(),
            has_lyrics: self.avail.lyrics(),
            has_notes: self.avail.notes(&self.tabs),
            midi_mode: self.settings.midi_mode,
            midi_style: self.midi_style().index() as u32,
            midi_styles: Style::ALL.iter().map(|s| s.name().to_string()).collect(),
            midi_state: match self.midi_status {
                midimode::Status::Off => MidiState::Off,
                midimode::Status::Unsupported => MidiState::Unsupported,
                midimode::Status::Preparing => MidiState::Preparing,
                midimode::Status::Playing => MidiState::Playing,
                midimode::Status::Failed => MidiState::Failed,
            },
            volume: self.settings.volume,
            muted: self.muted,
            speed: self.speed,
            speed_text: chippy_core::settings::speed_label(self.speed),
            pitch: self.pitch,
            pitch_text: chippy_core::settings::pitch_label(self.pitch),
            eq_on: self.settings.eq_on,
            eq_bands: (self.settings.eq.iter().enumerate())
                .map(|(i, &db)| EqBand {
                    label: chippy_core::settings::EQ_LABELS[i].into(),
                    gain: db,
                    text: chippy_core::settings::eq_label(db),
                })
                .collect(),
            stems: self.stems_state(),
            position_ms: if self.state == State::Stopped {
                0
            } else if !self.started {
                self.start_ms
            } else {
                self.position_ms()
            },
            seek_serial: self.seek_serial,
        }
    }

    fn settings_state(&self) -> SettingsState {
        let s = &self.settings;
        SettingsState {
            music_dirs: self.music_dirs(),
            servers: shares::signed_in()
                .into_iter()
                .map(|(server, user)| SignedIn { server, user })
                .collect(),
            browser_dir: self
                .node
                .as_ref()
                .map(|n| pretty(&n.vpath()))
                .unwrap_or_default(),
            show_all: s.show_all_files,
            folder_playlist: s.open_folder_as_playlist,
            browser_playlist: s.browser_folder_playlist,
            restore_session: s.restore_session,
            keep_formants: s.keep_formants,
            keep_highs: s.keep_highs,
            reset_volume: s.reset_volume,
            start_volume: format!("{}%", (s.start_volume * 100.0).round()),
            replaygain: s.replaygain.index(),
            embedded_art: s.prefer_embedded_art,
            usf_hle: s.usf_hle,
            gme_accuracy: s.gme_accuracy,
            default_length: format_ms(s.default_length_s as u64 * 1000),
            fade: format!("{} s", s.fade_s),
            loops: format!("{}", s.loops),
            bars: format!("{}", s.spectrum_bars),
            soundfont_dir: s.soundfont_dir.as_deref().map(short).unwrap_or_default(),
            soundfonts: self.soundfonts.iter().map(|f| file_name(f)).collect(),
            soundfont: self.soundfont_index().map(|i| i as i32).unwrap_or(-1),
            soundfont_status: self.soundfont_status.clone(),
            theme: s.theme.clone(),
            version: env!("CARGO_PKG_VERSION").into(),
            device: self.output.device_name.clone(),
            config_path: Settings::path().to_string_lossy().into_owned(),
            rom_files: chippy_core::roms::settings_text(),
            rom_dir: s.rom_dir.as_deref().map(pretty).unwrap_or_default(),
            roms: chippy_core::roms::status(&s.music_dirs)
                .into_iter()
                .map(|r| RomRow {
                    name: format!("{} ({})", r.name, r.size),
                    what: r.what.to_string(),
                    status: r.state_text(),
                    state: match r.state {
                        chippy_core::roms::RomState::Missing => 0,
                        chippy_core::roms::RomState::Good => 1,
                        chippy_core::roms::RomState::Unknown => 2,
                    },
                })
                .collect(),
        }
    }

    fn export_state(&self) -> ExportState {
        let s = &self.settings;
        // (While it exports to the MPC, that.)
        let format = match self.export.cancel {
            Some(_) if self.export.xpn => Format::Xpn,
            _ => self.export_format(),
        };
        let only = |(ok, total): (usize, usize)| {
            if ok > 0 && ok < total {
                format!("Only {ok} of the {total} tracks can be: the others are left out.")
            } else {
                String::new()
            }
        };
        let midi = self.possible_count(Format::Midi);
        let samples = self.possible_count(Format::Samples);
        let rates = export::sample_rates();
        // Tags read only for the SoundFont, which needs them for its name.
        let sf2_tracks = match format {
            Format::Sf2 => self.export_tracks(Format::Sf2),
            _ => Vec::new(),
        };
        ExportState {
            xpn_name: self.export.xpn_name.clone(),
            xpn_name_default: self.pads.expansion_name(),
            midi_ok: midi.0 > 0,
            midi_note: only(midi),
            samples_ok: samples.0 > 0,
            samples_note: only(samples),
            sample_rates: rates
                .iter()
                .map(|&r| export::sample_rate_label(r))
                .collect(),
            sample_rate: rates
                .iter()
                .position(|&r| r == s.export_sample_rate)
                .unwrap_or(0) as u32,
            what: self.export.what.clone(),
            format: match format {
                Format::Wav => ExportFormat::Wav,
                Format::Flac => ExportFormat::Flac,
                Format::Mp3 => ExportFormat::Mp3,
                Format::Opus => ExportFormat::Opus,
                Format::Midi => ExportFormat::Midi,
                Format::GuitarPro => ExportFormat::GuitarPro,
                Format::Samples => ExportFormat::Samples,
                Format::Xpn => ExportFormat::Xpn,
                Format::Sf2 => ExportFormat::Sf2,
            },
            format_detail: format.detail().into(),
            bitrate: match format {
                Format::Opus => s.export_opus_kbps,
                _ => s.export_mp3_kbps,
            },
            folder: s.export_dir.as_deref().map(pretty).unwrap_or_default(),
            running: self.export.cancel.is_some(),
            progress: self.export.progress,
            status: self.export.status.clone(),
            pads: self.pads_state(),
            xpn_files: self.files_in_export_dir("xpn"),
            xpn_into: self
                .xpn_into()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_default(),
            sf2_files: self.files_in_export_dir("sf2"),
            sf2_into: self
                .sf2_into()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_default(),
            sf2_detail: match self.sf2_into() {
                Some(p) => match (format == Format::Sf2)
                    .then(|| export::sf2_describe(&p))
                    .flatten()
                {
                    Some((title, presets, drums)) => format!(
                        "Adds what isn't in {} yet ({presets} instruments, {drums} drums).",
                        if title.is_empty() { pretty(&p) } else { title }
                    ),
                    None => format!("Adds what isn't in {} yet.", pretty(&p)),
                },
                None => "A new SoundFont in the folder.".into(),
            },
            sf2_name: self.export.sf2_name.clone(),
            sf2_name_default: export::sf2_default_name(&sf2_tracks),
            sf2_games: export::sf2_games(&sf2_tracks).max(1) as u32,
            sf2_midi: s.export_sf2_midi,
            sf2_kit_per_track: s.export_sf2_kit_per_track,
            sf2_combine: s.export_sf2_combine,
            stems: stem_rows(&self.stems.view().export_rows),
            stems_text: self.stems.view().export_text.clone(),
            stems_split: self.stems.view().split,
        }
    }

    fn stems_state(&self) -> StemsState {
        let v = self.stems.view();
        let (direct, parts) = match &self.listed {
            Instruments::None => (0, Vec::new()),
            Instruments::Finding => (1, Vec::new()),
            Instruments::Parts(p) => (2, p.iter().map(tab_part).collect()),
        };
        StemsState {
            direct,
            parts,
            parts_set: self
                .sheet_track()
                .is_some_and(|(t, ..)| self.tabs.any_set(&t)),
            rows: stem_rows(&v.rows),
            text: v.text.clone(),
            any_muted: v.set,
            status: v.status.clone(),
            failed: v.failed,
            device: v.device.into(),
            device_text: v.device_text.clone(),
            models: v
                .models
                .iter()
                .map(|m| StemModelRow {
                    name: m.name.into(),
                    detail: m.detail.clone(),
                    size: m.size.clone(),
                    installed: m.installed,
                    chosen: m.chosen,
                    progress: m.progress,
                    failed: m.failed,
                })
                .collect(),
            ready: v.ready,
        }
    }

    /// The files in the export folder ending in `.ext`, by name.
    fn files_in_export_dir(&self, ext: &str) -> Vec<String> {
        let Some(dir) = &self.settings.export_dir else {
            return Vec::new();
        };
        let dot = format!(".{ext}");
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                (name.to_lowercase().ends_with(&dot) && e.path().is_file()).then_some(name)
            })
            .collect();
        v.sort_by_key(|n| n.to_lowercase());
        v
    }

    /// The SoundFont chosen to add to, if it is still there.
    fn sf2_into(&self) -> Option<PathBuf> {
        self.settings
            .export_sf2_into
            .clone()
            .filter(|p| p.is_file())
    }

    /// Adds the export to the SoundFont `name` in the export folder; ""
    /// for a new one.
    pub fn set_export_sf2_into(&mut self, name: &str) {
        let path = match (&self.settings.export_dir, name) {
            (Some(dir), n) if !n.is_empty() => Some(dir.join(n)),
            _ => None,
        };
        if let Some(p) = &path {
            if chippy_engine::sf2::describe(p).is_none() {
                self.toast(format!("{name} is not a SoundFont Chippy can read"), true);
                return;
            }
        }
        self.settings.export_sf2_into = path;
        self.mark_unsaved();
        self.dirty.export = true;
    }

    /// The name typed for a new SoundFont ("" for the default).
    pub fn set_export_sf2_name(&mut self, name: &str) {
        self.export.sf2_name = name.to_string();
        self.dirty.export = true;
    }

    /// The SoundFont export's switches: "midi" (MIDI files too), "kits" (a
    /// drum kit a track), "combine" (the games in one).
    pub fn set_export_sf2_option(&mut self, which: &str, v: bool) {
        let s = &mut self.settings;
        match which {
            "midi" => s.export_sf2_midi = v,
            "kits" => s.export_sf2_kit_per_track = v,
            _ => s.export_sf2_combine = v,
        }
        self.mark_unsaved();
        self.dirty.export = true;
    }

    /// The expansion chosen to add to, if it is still there.
    fn xpn_into(&self) -> Option<PathBuf> {
        self.settings
            .export_xpn_into
            .clone()
            .filter(|p| p.is_file())
    }

    /// Adds the export to the expansion `name` in the export folder; ""
    /// for a new one.
    pub fn set_export_xpn_into(&mut self, name: &str) {
        self.settings.export_xpn_into = match (&self.settings.export_dir, name) {
            (Some(dir), n) if !n.is_empty() => Some(dir.join(n)),
            _ => None,
        };
        self.mark_unsaved();
        self.dirty.export = true;
    }

    // ---------------------------------------------------- lyrics and tabs

    /// The playing track, its title and its length.
    fn sheet_track(&self) -> Option<(TrackRef, String, Option<u64>)> {
        let i = self.queue.current?;
        let item = self.queue.items.get(i)?;
        let title = item
            .meta
            .as_ref()
            .map(|m| m.title.clone())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| item.track.loc.name());
        let length = item.meta.as_ref().and_then(|m| m.length_ms);
        Some((item.track.clone(), title, length))
    }

    /// The playing track and its title, to find its lyrics.
    pub fn track_with_lyrics(&self) -> Option<(TrackRef, String)> {
        self.sheet_track().map(|(track, title, _)| (track, title))
    }

    pub fn open_tabs(&mut self) {
        if self.sheet_track().is_none() {
            self.toast("Play something first", true);
            return;
        }
        self.tabs_shown = true;
        self.load_tabs();
    }

    fn load_tabs(&mut self) {
        if let Some((track, _, length)) = self.sheet_track() {
            self.tabs.load(&track, length);
        }
        self.dirty.tabs = true;
    }

    /// Puts the tab away; what was worked out is kept, to come back to.
    pub fn close_tabs(&mut self) {
        self.tabs_shown = false;
        self.dirty.tabs = true;
    }

    /// How many fret numbers fit across a line of the tab as shown.
    pub fn set_tab_width(&mut self, digits: f32) {
        if self.tabs.set_width(digits) {
            self.dirty.tabs = true;
        }
    }

    pub fn set_tab_part(&mut self, i: usize) {
        self.tabs.set_part(i);
        self.dirty.tabs = true;
    }

    /// Item `i` of [`TabsState::merge_items`]: the shown part merged with
    /// another, or taken apart.
    pub fn merge_tab_part(&mut self, i: usize) {
        let choices = self.tabs.merge_choices();
        match choices.get(i) {
            Some(&(other, _)) => self.tabs.merge_with(other),
            None if i == choices.len() => self.tabs.unmerge(),
            None => return,
        }
        self.dirty.tabs = true;
    }

    /// Mutes row `i` of [`TabsState::mix`], or lets it back in.
    pub fn toggle_tab_mute(&mut self, i: usize) {
        self.tabs.toggle_mute(i);
        self.dirty.tabs = true;
        self.dirty.now = true;
    }

    /// Solos row `i` of [`TabsState::mix`], or takes it out of the solo.
    pub fn toggle_tab_solo(&mut self, i: usize) {
        self.tabs.toggle_solo(i);
        self.dirty.tabs = true;
        self.dirty.now = true;
    }

    pub fn clear_tab_mutes(&mut self) {
        self.tabs.clear_mutes();
        self.dirty.tabs = true;
        // (The button under the timeline is lit for these too.)
        self.dirty.now = true;
    }

    /// Item `i` of the tunings: a tuning, or (after them all, until there
    /// is one) "Custom…", which makes a tuning of one's own from the one in
    /// use.
    pub fn set_tab_tuning(&mut self, i: usize) {
        if i >= self.tabs.tuning_names().len() {
            self.tabs.start_custom();
        } else {
            self.tabs.set_tuning(i);
        }
        self.dirty.tabs = true;
    }

    /// Changes the tuning of one's own with `f`.
    pub fn tab_custom(&mut self, f: impl FnOnce(&mut TabView)) {
        f(&mut self.tabs);
        self.dirty.tabs = true;
    }

    pub fn shift_tab_octave(&mut self, d: i32) {
        self.tabs.shift_octave(d);
        self.dirty.tabs = true;
    }

    pub fn nudge_tab(&mut self, d: i32) {
        self.tabs.nudge(d);
        self.dirty.tabs = true;
    }

    pub fn reset_tab_adjust(&mut self) {
        self.tabs.reset_adjust();
        self.dirty.tabs = true;
    }

    pub fn select_tab_bar(&mut self, i: usize, extend: bool) {
        self.tabs.select_bar(i, extend);
        self.dirty.tabs = true;
    }

    pub fn clear_tab_selection(&mut self) {
        self.tabs.clear_selection();
        self.dirty.tabs = true;
    }

    /// Plays from the start of bar `i`.
    pub fn seek_tab_bar(&mut self, i: usize) {
        if let Some(ms) = self.tabs.bar_start(i) {
            self.seek(ms);
        }
    }

    pub fn set_tab_sig(&mut self, i: usize) {
        self.tabs.set_sig(i);
        self.dirty.tabs = true;
    }

    pub fn step_tab_speed(&mut self, d: i32) {
        self.tabs.step_speed(d);
        self.dirty.tabs = true;
    }

    pub fn shift_tab_bars(&mut self, d: i32) {
        self.tabs.shift_bars(d);
        self.dirty.tabs = true;
    }

    pub fn reset_tab_meter(&mut self) {
        self.tabs.reset_meter();
        self.dirty.tabs = true;
    }

    /// Saves the tab, every part, in the export folder, as Guitar Pro.
    pub fn save_tab(&mut self) {
        let Some(folder) = self.settings.export_dir.clone() else {
            self.toast(
                "Choose an export folder first (Export, in the playlist's menu)",
                true,
            );
            return;
        };
        let title = self.sheet_track().map(|t| t.1).unwrap_or_default();
        let Some(score) = self.tabs.score(&title) else {
            return;
        };
        let mut name = export::safe_name(&title);
        if name.is_empty() {
            name = "Tab".into();
        }
        let path = folder.join(format!("{name}.{}", Format::GuitarPro.extension()));
        let done = std::fs::create_dir_all(&folder)
            .map_err(anyhow::Error::from)
            .and_then(|_| export::write_notes(&score, &path));
        match done {
            Ok(()) => self.toast(format!("Saved {}", pretty(&path)), false),
            Err(e) => self.toast(format!("Couldn't save the tab: {e:#}"), true),
        }
    }

    /// Takes in a finished tab, and follows the playlist to the next
    /// track; true while one is being worked out.
    fn tabs_tick(&mut self) -> bool {
        let playing = self
            .queue
            .current
            .and_then(|i| self.queue.items.get(i))
            .map(|i| i.track.clone());
        // Whether there are lyrics and notes, for the buttons.
        let notes = self.avail.notes(&self.tabs);
        if self.avail.check(playing.as_ref()) | self.avail.poll()
            || notes != self.avail.notes(&self.tabs)
        {
            self.dirty.now = true;
        }
        let status = midimode::status();
        if status != self.midi_status {
            self.midi_status = status;
            self.dirty.now = true;
            if status == midimode::Status::Failed {
                self.toast(
                    format!("Can't play this track as MIDI: {}", midimode::error()),
                    true,
                );
            }
        }
        let pending = self.avail.pending() || self.listed == Instruments::Finding;
        if !self.tabs_shown {
            return pending;
        }
        if playing.is_some() && playing != self.tabs.track {
            self.load_tabs();
        }
        if self.tabs.poll() {
            self.dirty.tabs = true;
            // The notes may have turned out not to be there.
            self.dirty.now = true;
        }
        self.tabs.busy() || pending
    }

    fn tabs_state(&self) -> TabsState {
        let v = &self.tabs;
        let title = self.sheet_track().map(|t| t.1).unwrap_or_default();
        let selected = v.selection();
        let nudged = v.nudged_bars();
        let names = v.tuning_names();
        let custom = v.custom_strings();
        let bases = names[..names.len() - usize::from(!custom.is_empty())].to_vec();
        let mut tunings = names;
        if custom.is_empty() {
            tunings.push("Custom…".to_string());
        }
        // When a chord is played: the next whole millisecond, so playing
        // from it starts in it.
        let at = |ms: f64| ms.max(0.0).ceil() as u64;
        TabsState {
            shown: self.tabs_shown,
            busy: v.busy(),
            message: v.message(),
            parts: v.part_names(),
            part: v.part_index() as u32,
            merge_items: v
                .merge_choices()
                .into_iter()
                .map(|(_, name)| format!("With {name}"))
                .chain(v.is_merged().then(|| "Take this merge apart".to_string()))
                .collect(),
            tunings,
            tuning: v.tuning_index() as u32,
            strings: v.strings(),
            custom: v.is_custom(),
            custom_strings: custom,
            custom_bases: bases,
            max_strings: chippy_engine::tabs::MAX_STRINGS as u32,
            bass_clef: v.clef() == Clef::Bass,
            lines: v
                .lines()
                .iter()
                .map(|l| TabLine {
                    start_ms: at(l.start_ms),
                    end_ms: l.end_ms as u64,
                    label: l.label.clone(),
                    notes: l
                        .cells
                        .iter()
                        .map(|&(x, string, fret, soft)| TabNote {
                            x,
                            string,
                            fret,
                            soft,
                            ms: at(l.chord_at(x).unwrap_or(l.start_ms)),
                        })
                        .collect(),
                    staff: l
                        .staff
                        .iter()
                        .map(|c| StaffChord {
                            x: c.x,
                            ms: at(c.ms),
                            heads: c
                                .heads
                                .iter()
                                .map(|h| StaffHead {
                                    pos: h.pos,
                                    accidental: match h.accidental {
                                        Accidental::None => 0,
                                        Accidental::Sharp => 1,
                                        Accidental::Flat => 2,
                                        Accidental::Natural => 3,
                                    },
                                    side: h.side,
                                    soft: h.soft,
                                })
                                .collect(),
                            hollow: c.hollow,
                            stem: c.stem,
                            up: c.up,
                            flags: c.flags,
                            dotted: c.dotted,
                        })
                        .collect(),
                    marks: l
                        .marks
                        .iter()
                        .map(|&(ms, x)| TabMark {
                            ms: ms.max(0.0) as u64,
                            x,
                        })
                        .collect(),
                    bars: l
                        .segments
                        .iter()
                        .map(|&(x0, x1, i)| TabBar {
                            x0,
                            x1,
                            index: i as u32,
                            line: l.bars.iter().any(|b| b.1 == i),
                            label: (i + 1).to_string(),
                            selected: selected.is_some_and(|(a, b)| (a..=b).contains(&i)),
                            nudged: nudged.contains(&i),
                        })
                        .collect(),
                })
                .collect(),
            detail: v.detail(),
            text: v.text(&title),
            title,
            octave: v.adjust().octave,
            position: v.steps(),
            can_up: v.can_nudge(true),
            can_down: v.can_nudge(false),
            adjusted: v.adjusted(),
            selection: match selected {
                Some((a, b)) if a == b => format!("Bar {}", a + 1),
                Some((a, b)) => format!("Bars {}–{}", a + 1, b + 1),
                None => String::new(),
            },
            has_bars: v.meter().is_some(),
            meter_text: v.meter_text(),
            sigs: TabView::sig_names(),
            sig: v.sig_index() as u32,
            speed: v.speed(),
            meter_adjusted: v.meter_adjusted(),
            mix: v.mix_parts().iter().map(tab_part).collect(),
            can_mute: v.can_mute(),
            any_muted: v.any_muted(),
            fretboard: v.fretboard().map(|f| Fretboard {
                strings: f.strings.clone(),
                frets: f.frets as u32,
                notes: f
                    .notes
                    .iter()
                    .map(|n| FretNote {
                        start_ms: n.start_ms.max(0.0) as u64,
                        end_ms: n.end_ms.max(0.0) as u64,
                        string: n.string,
                        fret: n.fret,
                        name: n.name.clone(),
                        group: n.group as u32,
                    })
                    .collect(),
                groups: f
                    .groups
                    .iter()
                    .map(|&(a, b)| FretGroup {
                        start_ms: a.max(0.0) as u64,
                        end_ms: b.max(0.0) as u64,
                    })
                    .collect(),
            }),
        }
    }

    // ---------------------------------------------------------- settings

    /// A setting the settings screen shows changed: to be saved, and shown.
    fn mark_dirty(&mut self) {
        self.mark_unsaved();
        self.dirty.settings = true;
    }

    /// A setting the settings screen doesn't show changed: only to be saved.
    /// (Its state is slow to make, the ROM files being looked for each time:
    /// not for what follows a finger, as the equalizer's bars do.)
    fn mark_unsaved(&mut self) {
        self.settings_dirty.get_or_insert_with(Instant::now);
    }

    pub fn save_settings(&mut self) {
        self.settings_dirty = None;
        self.settings.volume = self.settings.volume.clamp(0.0, 1.0);
        if let Err(e) = self.settings.save() {
            log::warn!("could not save settings: {e}");
        }
    }

    fn mark_session(&mut self) {
        if self.settings.restore_session {
            self.session_dirty.get_or_insert_with(Instant::now);
        }
    }

    pub fn save_session(&mut self) {
        self.session_dirty = None;
        self.session_saved = Instant::now();
        if !self.settings.restore_session {
            return;
        }
        let session = Session {
            tracks: self.queue.items.iter().map(|i| i.track.clone()).collect(),
            current: self.queue.current,
            position_ms: match self.state {
                State::Stopped => 0,
                _ if !self.started => self.start_ms,
                _ => self.position_ms(),
            },
        };
        if let Err(e) = session.save() {
            log::warn!("could not save the session: {e}");
        }
    }

    /// Brings back the playlist and track of the last session, paused
    /// where it was. Tracks whose files are gone are left out. Returns
    /// where that track is, for the browser to start at.
    fn restore_session(&mut self) -> Option<vfs::Location> {
        let session = Session::load()?;
        let mut tracks = Vec::new();
        let mut current = None;
        for (i, t) in session.tracks.into_iter().enumerate() {
            let file = match &t.loc {
                vfs::Location::Fs(p) => p,
                vfs::Location::Archive { archive, .. } => archive,
            };
            // (One on a share is taken to be: the start doesn't wait for
            // the network.)
            if !files::on_share(file) && !file.is_file() {
                continue;
            }
            if session.current == Some(i) {
                current = Some(tracks.len());
            }
            tracks.push(t);
        }
        if tracks.is_empty() {
            return None;
        }
        // (Not where downloads are kept: that's no folder of the person's.)
        let last = current
            .map(|c| tracks[c].loc.clone())
            .filter(|l| !remote::is_download(&l.vpath()));
        self.set_queue(tracks, current);
        if let Some(c) = current {
            self.play_index_at(c, session.position_ms, true);
        }
        last
    }

    /// Whether every file is shown, and how tracks are decoded: what
    /// listing a folder asks for.
    pub(crate) fn listing(&self) -> (bool, DecodeOptions) {
        (self.settings.show_all_files, self.decode_options())
    }

    fn decode_options(&self) -> DecodeOptions {
        self.settings.decode_options(self.output.rate)
    }

    pub fn set_flag(&mut self, id: &str, v: bool) {
        let s = &mut self.settings;
        match id {
            "show-all" => {
                s.show_all_files = v;
                self.refresh();
            }
            "folder-playlist" => s.open_folder_as_playlist = v,
            "browser-playlist" => s.browser_folder_playlist = v,
            "reset-volume" => s.reset_volume = v,
            "restore-session" => {
                s.restore_session = v;
                if v {
                    self.mark_session();
                } else {
                    self.session_dirty = None;
                    Session::forget();
                }
            }
            "embedded-art" => {
                s.prefer_embedded_art = v;
                self.art_for = None;
                self.load_art();
            }
            "keep-formants" => {
                s.keep_formants = v;
                self.apply_pitch_options();
            }
            "keep-highs" => {
                s.keep_highs = v;
                self.apply_pitch_options();
            }
            "usf-hle" => s.usf_hle = v,
            "gme-accuracy" => s.gme_accuracy = v,
            _ => return,
        }
        self.player.send(Cmd::Options(self.decode_options()));
        self.mark_dirty();
    }

    pub fn step(&mut self, id: &str, d: i32) {
        let s = &mut self.settings;
        match id {
            "default-length" => {
                s.default_length_s = (s.default_length_s as i32 + d * 15).clamp(15, 3600) as u32
            }
            "fade" => s.fade_s = (s.fade_s as i32 + d).clamp(0, 30) as u32,
            "loops" => s.loops = (s.loops + d as f32).clamp(1.0, 10.0),
            "bars" => {
                s.spectrum_bars = (s.spectrum_bars as i32 + d * 4).clamp(8, 96) as u32;
                self.spectrum = Spectrum::new(s.spectrum_bars as usize);
            }
            "start-volume" => {
                let pct = (s.start_volume * 100.0 / 5.0).round() as i32 * 5 + d * 5;
                s.start_volume = pct.clamp(0, 100) as f32 / 100.0;
            }
            _ => return,
        }
        self.player.send(Cmd::Options(self.decode_options()));
        self.mark_dirty();
    }

    pub fn set_theme(&mut self, name: &str) {
        self.settings.theme = name.to_string();
        self.mark_dirty();
    }

    // -------------------------------------------------------------- MIDI

    fn scan_soundfonts(&mut self) {
        self.soundfonts = self
            .settings
            .soundfont_dir
            .as_ref()
            .and_then(|d| std::fs::read_dir(d).ok())
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_file() && formats::extension(&file_name(p)) == "sf2")
                    .collect()
            })
            .unwrap_or_default();
        self.soundfonts.sort_by_key(|p| file_name(p).to_lowercase());
        // The built-in one last, always there (the one used when the folder
        // has none).
        self.soundfonts.push(midi::builtin_soundfont_path());
        if self.soundfont_index().is_none() {
            self.settings.soundfont = self.soundfonts.first().map(|p| file_name(p));
        }
        self.dirty.settings = true;
        self.dirty.now = true;
    }

    fn soundfont_index(&self) -> Option<usize> {
        let name = self.settings.soundfont.as_deref()?;
        self.soundfonts.iter().position(|p| file_name(p) == name)
    }

    pub fn set_soundfont_dir(&mut self, dir: PathBuf) {
        if files::on_share(&dir) {
            self.toast("SoundFonts have to be in a folder on this device", true);
            return;
        }
        if !dir.is_dir() {
            self.toast(format!("{} is not a folder", pretty(&dir)), true);
            return;
        }
        self.settings.soundfont_dir = Some(dir);
        self.settings.soundfont = None;
        self.scan_soundfonts();
        self.load_soundfont();
        self.mark_dirty();
        // (Only the built-in one.)
        if self.soundfonts.len() <= 1 {
            self.toast(
                "No SoundFonts (.sf2) in that folder: the built-in sound plays",
                true,
            );
        }
    }

    pub fn soundfont_use_browser_dir(&mut self) {
        match &self.node {
            Some(Node::Dir(d)) => {
                let d = d.clone();
                self.set_soundfont_dir(d);
            }
            _ => self.toast("SoundFonts have to be in a folder on disk", true),
        }
    }

    // ----------------------------------------------------------- MIDI mode

    fn midi_style(&self) -> Style {
        Style::from_id(&self.settings.midi_style).unwrap_or(Style::Original)
    }

    pub fn toggle_midi_mode(&mut self) {
        self.settings.midi_mode = !self.settings.midi_mode;
        self.apply_midi_mode();
    }

    pub fn set_midi_style(&mut self, i: u32) {
        let style = Style::from_index(i as usize).unwrap_or(Style::Original);
        self.settings.midi_style = style.id().into();
        self.settings.midi_mode = true;
        self.apply_midi_mode();
    }

    fn apply_midi_mode(&mut self) {
        midimode::set(self.settings.midi_mode.then(|| self.midi_style()));
        self.mark_unsaved();
        self.dirty.now = true;
        // Whether muting parts is heard.
        self.dirty.tabs = true;
        if self.settings.midi_mode && self.settings.soundfont.is_none() {
            self.toast(
                "MIDI mode needs a SoundFont: choose a folder of SF2 files in Settings, under MIDI",
                true,
            );
        }
    }

    /// Looks for the ROM files again (the settings show what was found).
    pub fn recheck_roms(&mut self) {
        self.dirty.settings = true;
    }

    /// The folder of ROM files for all of the music; `None` for none.
    pub fn set_rom_dir(&mut self, dir: Option<PathBuf>) {
        if let Some(d) = dir.as_ref().filter(|d| !d.is_dir()) {
            self.toast(format!("{} is not a folder", pretty(d)), true);
            return;
        }
        self.settings.rom_dir = dir;
        chippy_core::roms::set_chosen_dir(self.settings.rom_dir.clone());
        self.mark_dirty();
    }

    pub fn pick_replaygain(&mut self, i: i32) {
        self.settings.replaygain = Mode::from_index(i);
        self.player.send(Cmd::ReplayGain(self.settings.replaygain));
        self.mark_dirty();
    }

    pub fn pick_soundfont(&mut self, i: i32) {
        let Some(p) = self.soundfonts.get(i.max(0) as usize) else {
            return;
        };
        self.settings.soundfont = Some(file_name(p));
        self.mark_dirty();
        self.dirty.now = true;
        self.load_soundfont();
    }

    /// Loads the chosen SoundFont in the background and hands it to the
    /// MIDI player, which switches to it even in the middle of a song.
    fn load_soundfont(&mut self) {
        let id = self.font_request.fetch_add(1, Ordering::SeqCst) + 1;
        self.dirty.settings = true;
        let Some(path) = self.soundfont_index().map(|i| self.soundfonts[i].clone()) else {
            midi::set_soundfont(None, None);
            self.soundfont_status.clear();
            return;
        };
        if let Some(i) = self.font_cache.iter().position(|(p, _)| *p == path) {
            let entry = self.font_cache.remove(i);
            midi::set_soundfont(Some(entry.1.clone()), Some(&path));
            self.font_cache.push(entry);
            self.soundfont_status.clear();
            return;
        }
        midi::soundfont_loading();
        self.soundfont_status = format!("Loading {}…", file_name(&path));
        let (tx, latest) = (self.font_tx.clone(), self.font_request.clone());
        std::thread::Builder::new()
            .name("soundfont".into())
            .spawn(move || {
                chippy_engine::background_thread();
                let result = midi::load_soundfont(&path).map_err(|e| format!("{e:#}"));
                if latest.load(Ordering::SeqCst) == id {
                    match &result {
                        Ok(f) => midi::set_soundfont(Some(f.clone()), Some(&path)),
                        Err(_) => midi::set_soundfont(None, None),
                    }
                }
                let _ = tx.send(FontLoaded { path, result });
            })
            .ok();
    }

    fn font_loaded(&mut self, f: FontLoaded) {
        self.dirty.settings = true;
        match f.result {
            Ok(font) => {
                self.font_cache.retain(|(p, _)| *p != f.path);
                self.font_cache.push((f.path, font));
                // Large SoundFonts take a lot of memory: keep a few.
                if self.font_cache.len() > 3 {
                    self.font_cache.remove(0);
                }
                self.soundfont_status.clear();
            }
            Err(e) => {
                self.soundfont_status = e.clone();
                self.toast(e, true);
            }
        }
    }

    // ------------------------------------------------------ file browser

    fn home_dir(&self) -> PathBuf {
        self.settings
            .music_dir
            .clone()
            .filter(|d| files::on_share(d) || d.is_dir())
            .or_else(paths::home)
            .unwrap_or_else(|| PathBuf::from("/"))
    }

    /// Shows the folder a file is in, with the file selected; the home
    /// folder when it cannot.
    fn show_file(&mut self, loc: &vfs::Location) {
        let file = loc.vpath();
        self.visit(&loc.parent_node().vpath(), true, move |c, ok| {
            if !ok {
                c.go_home();
                return;
            }
            let at = c.shown.iter().position(|&j| c.entries[j].vpath == file);
            if let Some(i) = at {
                c.selected = i as i32;
            }
        });
    }

    /// The music folder a path is in (the deepest, should they nest).
    fn music_dir_of(&self, p: &Path) -> Option<&Path> {
        self.settings
            .music_dirs
            .iter()
            .filter(|d| p.starts_with(d))
            .max_by_key(|d| d.components().count())
            .map(PathBuf::as_path)
    }

    /// The name of what a search looks through: the archive one is inside
    /// of, else the music folder shown ("": the folder shown is in none, so
    /// only below it).
    fn search_place(&self) -> String {
        if let Some(a) = self.node.as_ref().and_then(vfs::archive_of) {
            return a
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
        }
        self.node
            .as_ref()
            .and_then(|n| self.music_dir_of(&n.vpath()))
            .map(music_dir_label)
            .unwrap_or_default()
    }

    pub fn add_music_dir(&mut self, p: PathBuf) {
        // (On a share it has just been read.)
        if !files::on_share(&p) && !p.is_dir() {
            self.toast(format!("{} is not a folder", pretty(&p)), true);
            return;
        }
        if self.settings.music_dirs.contains(&p) {
            self.toast(format!("{} is already a music folder", pretty(&p)), false);
            return;
        }
        self.settings.music_dirs.push(p);
        if self.settings.music_dir.is_none() {
            self.settings.music_dir = self.settings.music_dirs.first().cloned();
        }
        self.mark_dirty();
        self.dirty.browser = true;
        self.toast("Music folder added", false);
    }

    /// Adds the browser's folder (an archive's folder, when in one).
    pub fn use_browser_dir(&mut self) {
        let Some(mut node) = self.node.clone() else {
            return;
        };
        while !matches!(node, Node::Dir(_)) {
            match node.parent() {
                Some(p) => node = p,
                None => break,
            }
        }
        self.add_music_dir(node.vpath());
    }

    pub fn remove_music_dir(&mut self, i: i32) {
        if i < 0 || i as usize >= self.settings.music_dirs.len() {
            return;
        }
        let d = self.settings.music_dirs.remove(i as usize);
        self.dir_places.remove(&d);
        if self.settings.music_dir.as_ref() == Some(&d) {
            self.settings.music_dir = self.settings.music_dirs.first().cloned();
        }
        self.mark_dirty();
        self.dirty.browser = true;
    }

    /// Moves music folder `i` `d` places along the list (up if negative).
    pub fn move_music_dir(&mut self, i: i32, d: i32) {
        if chippy_core::settings::move_item(&mut self.settings.music_dirs, i, d) {
            self.mark_dirty();
            self.dirty.browser = true;
        }
    }

    pub fn set_home_dir(&mut self, i: i32) {
        if let Some(d) = self.settings.music_dirs.get(i.max(0) as usize) {
            self.settings.music_dir = Some(d.clone());
            self.mark_dirty();
            self.dirty.browser = true;
        }
    }

    /// Switches the browser to a music folder: back to where it was in it,
    /// or to its top if it is there already.
    pub fn go_music_dir(&mut self, i: i32) {
        let Some(d) = self.settings.music_dirs.get(i.max(0) as usize).cloned() else {
            return;
        };
        let here = self.node.as_ref().map(Node::vpath);
        let inside = here.as_deref().and_then(|h| self.music_dir_of(h)) == Some(d.as_path());
        let target = if inside {
            d.clone()
        } else {
            self.dir_places
                .get(&d)
                .cloned()
                .unwrap_or_else(|| d.clone())
        };
        let gone_back = target != d;
        self.visit(&target, true, move |c, ok| {
            if !ok && gone_back {
                c.navigate(&d, true);
            }
        });
    }

    pub fn go_home(&mut self) {
        let h = self.home_dir();
        self.visit(&h, true, |c, ok| {
            // A share that is away, at the start: there has to be some
            // folder to go on from.
            let Some(top) = paths::home().filter(|_| !ok && c.node.is_none()) else {
                return;
            };
            let status = std::mem::take(&mut c.status);
            c.navigate(&top, true);
            c.toast(status, true);
        });
    }

    /// Signed in to a share, whose folder `path` is there to show.
    pub fn signed_in(&mut self, path: PathBuf, kept: bool, add: bool) {
        if add {
            self.add_music_dir(path.clone());
        }
        if !kept {
            self.toast(
                "The password could not be encrypted, so it isn't kept: it will be asked for again",
                true,
            );
        }
        self.dirty.settings = true;
        self.navigate(&path, true);
    }

    pub fn signed_out(&mut self) {
        self.dirty.settings = true;
    }

    /// Reads something, then goes on with it: at once, or, when a network
    /// share is read, on a thread of its own, with the engine free
    /// meanwhile. Whatever is asked for next takes its place.
    fn fetch<T: Send + 'static>(
        &mut self,
        on_share: bool,
        read: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(&mut Core, T) + Send + 'static,
    ) {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let was_waiting = self.waiting.take().is_some();
        if !on_share {
            self.dirty.browser |= was_waiting;
            return then(self, read());
        }
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        self.waiting = Some(id);
        self.dirty.browser = true;
        let tx = self.fetched_tx.clone();
        std::thread::spawn(move || {
            // (A panic, in a decoder say, must not leave it waiting.)
            let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(read));
            let then: Then = match read {
                Ok(v) => Box::new(move |c| then(c, v)),
                Err(_) => Box::new(|c| c.toast("That can't be read", true)),
            };
            let _ = tx.send((id, then));
        });
    }

    fn take_fetched(&mut self) {
        while let Ok((id, then)) = self.fetched_rx.try_recv() {
            if self.waiting == Some(id) {
                self.waiting = None;
                self.dirty.browser = true;
                then(self);
            }
        }
    }

    /// Shows a virtual path in the browser.
    pub fn navigate(&mut self, vpath: &Path, push: bool) {
        self.visit(vpath, push, |_, _| ());
    }

    /// Shows a virtual path in the browser, then calls `then` with whether
    /// it could.
    fn visit(
        &mut self,
        vpath: &Path,
        push: bool,
        then: impl FnOnce(&mut Core, bool) + Send + 'static,
    ) {
        self.finding = false;
        let p = vpath.to_path_buf();
        let (show_all, opts) = (self.settings.show_all_files, self.decode_options());
        self.fetch(
            files::on_share(vpath),
            move || {
                let read = vfs::resolve(&p).map_err(|e| (e, false)).and_then(|n| {
                    match vfs::list(&n, show_all, &opts) {
                        Ok(l) => Ok((n, l)),
                        Err(e) => Err((e, true)),
                    }
                });
                (p, read)
            },
            move |c, (p, read)| {
                let ok = match read {
                    Ok((node, entries)) => {
                        c.show(node, entries, push);
                        true
                    }
                    Err((e, found)) => {
                        c.cannot_show(&p, &e, found);
                        false
                    }
                };
                then(c, ok);
            },
        );
    }

    fn cannot_show(&mut self, p: &Path, e: &anyhow::Error, found: bool) {
        let denied = e
            .downcast_ref::<std::io::Error>()
            .is_some_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied);
        if files::on_share(p) {
            let reason = shares::sentence(&format!("{e:#}"));
            self.set_status(reason.clone(), true);
            if denied {
                self.events.push(UiEvent::SignIn {
                    address: pretty(p),
                    user: shares::user_of(p),
                    reason,
                });
            }
        } else if found {
            self.set_status(format!("Cannot open {}: {e:#}", pretty(p)), true);
        } else {
            self.set_status(format!("{e:#}"), true);
        }
    }

    /// Lists a node's entries in the browser.
    fn show(&mut self, node: Node, entries: Vec<Entry>, push: bool) {
        let came_from = self.node.as_ref().map(Node::vpath);
        let vp = node.vpath();
        if push
            && self
                .history
                .get(self.hist_pos)
                .map(|h| h != &vp)
                .unwrap_or(true)
        {
            self.history.truncate(self.hist_pos + 1);
            self.history.push(vp.clone());
            self.hist_pos = self.history.len() - 1;
        }
        if let Some(d) = self.music_dir_of(&vp).map(Path::to_path_buf) {
            self.dir_places.insert(d, vp.clone());
        }
        chippy_core::smb::opened(&vp);
        self.found_open = None;
        self.node = Some(node);
        self.entries = entries;
        self.filter.clear();
        let typed = std::mem::take(&mut self.search);
        self.end_search();
        self.browser_serial += 1;
        self.relist(false);
        // Coming up out of a folder: mark the folder we left.
        self.selected = came_from
            .and_then(|from| {
                self.shown
                    .iter()
                    .position(|&i| from.starts_with(&self.entries[i].vpath))
            })
            .map(|i| i as i32)
            .unwrap_or(-1);
        self.dirty.settings = true;
        if std::mem::take(&mut self.finding) && !typed.is_empty() {
            self.set_search(&typed);
        }
    }

    /// Ctrl+F: the home folder, ready for a search of it.
    pub fn find(&mut self) {
        self.found_open = None;
        self.set_search("");
        let h = self.home_dir();
        self.navigate(&h, true);
        // (A share has yet to answer.)
        self.finding = files::on_share(&h);
    }

    pub fn go_path(&mut self, path: &str) {
        let mut path = path.trim();
        // (A folder taken from the suggestions ends in "/".)
        if path.len() > 1 && !path.ends_with("//") && !path.ends_with(":/") {
            path = path.strip_suffix('/').unwrap_or(path);
        }
        let p = match (path.strip_prefix('~'), paths::home()) {
            (Some(rest), Some(home)) => home.join(rest.trim_start_matches('/')),
            _ => PathBuf::from(path),
        };
        self.navigate(&p, true);
    }

    pub fn refresh(&mut self) {
        if self.in_results {
            self.start_search();
            return;
        }
        if let Some(n) = self.node.clone() {
            let vpath = n.vpath();
            files::refresh(&vpath);
            let (sel, filter, serial) = (self.selected, self.filter.clone(), self.browser_serial);
            self.visit(&vpath, false, move |c, ok| {
                if !ok {
                    return;
                }
                // The same folder: keep the place in it.
                c.browser_serial = serial;
                if !filter.is_empty() {
                    c.filter = filter;
                    c.relist(false);
                }
                c.selected = sel.min(c.shown.len() as i32 - 1);
            });
        }
    }

    pub fn go_up(&mut self) {
        if let Some(p) = self.node.as_ref().and_then(Node::parent) {
            self.navigate(&p.vpath(), true);
        }
    }

    pub fn go_history(&mut self, d: i32) {
        let pos = self.hist_pos as i32 + d;
        if pos < 0 || pos as usize >= self.history.len() {
            return;
        }
        let p = self.history[pos as usize].clone();
        self.visit(&p, false, move |c, ok| {
            if ok {
                c.hist_pos = pos as usize;
            }
        });
    }

    fn set_status(&mut self, text: String, error: bool) {
        self.status = text;
        self.status_error = error;
        self.dirty.browser = true;
    }

    pub fn set_filter(&mut self, t: &str) {
        self.filter = t.to_string();
        self.relist(false);
    }

    /// Lists the entries that pass the filter; `keep_selection` while
    /// search results come in.
    fn relist(&mut self, keep_selection: bool) {
        self.shown = (0..self.entries.len())
            .filter(|&i| vfs::matches_filter(&self.entries[i].name, &self.filter))
            .collect();
        if keep_selection {
            self.selected = self.selected.min(self.shown.len() as i32 - 1);
        } else {
            self.selected = -1;
        }
        let (mut dirs, mut files, mut tracks) = (0, 0, 0);
        for &i in &self.shown {
            match self.entries[i].kind {
                EntryKind::Dir | EntryKind::Archive | EntryKind::Playlist => dirs += 1,
                EntryKind::Track => tracks += 1,
                _ => files += 1,
            }
        }
        let plural =
            |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let mut parts = Vec::new();
        if dirs > 0 {
            parts.push(plural(dirs, "folder", "folders"));
        }
        if files > 0 {
            parts.push(plural(files, "file", "files"));
        }
        if tracks > 0 {
            parts.push(plural(tracks, "track", "tracks"));
        }
        let mut status = parts.join(" · ");
        if self.in_results {
            let shown = self.shown.len();
            let place = self.search_place();
            status = if self.searching {
                format!("Searching… {status}")
            } else if self.entries.is_empty() {
                let within = match place.as_str() {
                    "" => "below this folder".to_string(),
                    p => format!("in {p}"),
                };
                format!("Nothing {within} matches \"{}\"", self.search.trim())
            } else if !self.filter.is_empty() {
                format!("{status} found, {shown} matching the filter")
            } else {
                match place.as_str() {
                    "" => format!("{status} found below this folder"),
                    p => format!("{status} found in {p}"),
                }
            };
            if self.entries.len() >= SEARCH_LIMIT {
                status = format!("{status} (the first {SEARCH_LIMIT})");
            }
        } else if !self.filter.is_empty() {
            status = format!(
                "{status} matching \"{}\" (of {})",
                self.filter,
                self.entries.len()
            );
        }
        self.set_status(status, false);
    }

    // ------------------------------------------------------------ search

    pub fn set_search(&mut self, text: &str) {
        self.search = text.to_string();
        self.dirty.browser = true;
        if text.trim().is_empty() {
            let was = self.in_results;
            self.end_search();
            if let Some(file) = self.found_open.take() {
                if let Some(dir) = file.parent() {
                    self.show_found(dir.to_path_buf(), file.clone());
                    return;
                }
            }
            if was {
                // Back to the folder, keeping the filter.
                self.entries.clear();
                self.browser_serial += 1;
                self.relist(false);
                let (show_all, opts) = (self.settings.show_all_files, self.decode_options());
                if let Some(n) = self.node.clone() {
                    self.fetch(
                        files::on_share(&n.vpath()),
                        move || vfs::list(&n, show_all, &opts),
                        |c, read| {
                            if let Ok(e) = read {
                                c.entries = e;
                                c.browser_serial += 1;
                                c.relist(false);
                            }
                        },
                    );
                }
            }
        } else {
            self.search_due = Some(Instant::now() + Duration::from_millis(300));
        }
    }

    /// Shows the folder of a file opened from a search, with it selected.
    fn show_found(&mut self, dir: PathBuf, file: PathBuf) {
        self.visit(&dir, true, move |c, ok| {
            if !ok {
                return;
            }
            let at = c.shown.iter().position(|&j| c.entries[j].vpath == file);
            if let Some(i) = at {
                c.selected = i as i32;
            }
        });
        // (A share has yet to answer.)
        self.finding = files::on_share(&dir);
    }

    /// Starts the search typed at once (the keyboard's search key).
    pub fn run_search(&mut self) {
        if self.search_due.is_some() {
            self.start_search();
        }
    }

    /// Stops any search; the listing is left as it is.
    fn end_search(&mut self) {
        self.search_gen.fetch_add(1, Ordering::SeqCst);
        self.search_due = None;
        self.searching = false;
        self.in_results = false;
        self.dirty.browser = true;
    }

    fn start_search(&mut self) {
        self.search_due = None;
        let Some(node) = self.node.clone() else {
            return;
        };
        let query = self.search.trim().to_string();
        if query.is_empty() {
            return;
        }
        let top = vfs::search_root(&node, &self.settings.music_dirs);
        self.search_top = top.vpath();
        let gen = self.search_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.in_results = true;
        self.searching = true;
        self.entries.clear();
        self.browser_serial += 1;
        self.relist(false);
        let (tx, current, show_all) = (
            self.search_tx.clone(),
            self.search_gen.clone(),
            self.settings.show_all_files,
        );
        std::thread::spawn(move || {
            chippy_engine::background_thread();
            let mut count = 0;
            vfs::search(&top, &query, show_all, &mut |hits| {
                if current.load(Ordering::SeqCst) != gen {
                    return false;
                }
                count += hits.len();
                let _ = tx.send((gen, Some(hits)));
                count < SEARCH_LIMIT
            });
            let _ = tx.send((gen, None));
        });
    }

    fn take_search_results(&mut self) {
        let gen = self.search_gen.load(Ordering::SeqCst);
        let mut changed = false;
        while let Ok((g, hits)) = self.search_rx.try_recv() {
            if g != gen || !self.in_results {
                continue;
            }
            changed = true;
            match hits {
                Some(h) => {
                    let room = SEARCH_LIMIT.saturating_sub(self.entries.len());
                    self.entries.extend(h.into_iter().take(room));
                }
                None => self.searching = false,
            }
        }
        if changed {
            self.relist(true);
        }
    }

    // ------------------------------------------------------ web addresses

    /// Downloads the file at a web address, or what the page there plays,
    /// to play it once it is here. A download still going on is called off.
    pub fn open_url(&mut self, address: &str, cookies: Option<&str>) {
        let keep = self.queue.items.iter().map(|i| i.track.loc.vpath());
        match remote::Fetch::start(address, cookies, keep.collect()) {
            Ok(f) => self.remote = Some(f),
            Err(e) => self.toast(format!("{e:#}"), true),
        }
        self.remote_shown = None;
        self.dirty.browser = true;
    }

    pub fn cancel_url(&mut self) {
        self.remote = None;
        self.dirty.browser = true;
    }

    fn remote_tick(&mut self) {
        // (An export may still have to read them.)
        if self.export.cancel.is_none() {
            let playlist = self.queue.items.iter().map(|i| &i.track.loc);
            remote::release(playlist, self.node.as_ref());
        }
        let Some(f) = &self.remote else { return };
        // (In steps: each one sends the whole listing.)
        let progress = f.progress().map(|p| (p * 20.0).floor() / 20.0);
        let shown = Some((f.stage(), progress));
        if shown != self.remote_shown {
            self.remote_shown = shown;
            self.dirty.browser = true;
        }
        let Some(result) = f.finished() else { return };
        self.remote = None;
        self.dirty.browser = true;
        match result {
            Ok(loc) => self.open_download(loc),
            Err(e) => self.toast(format!("{e:#}"), true),
        }
    }

    /// Plays a downloaded file on its own; an archive or a file of several
    /// tracks opens in the browser, the tracks playing.
    fn open_download(&mut self, loc: vfs::Location) {
        let tracks = match loc.kind() {
            formats::FileKind::Audio(_) => {
                decode::track_list(&loc, &self.decode_options()).map_or(1, |t| t.len())
            }
            _ => 0,
        };
        if tracks == 1 {
            self.set_queue(vec![TrackRef::file(loc)], Some(0));
            self.play_index(0);
            return;
        }
        self.visit(&loc.vpath(), true, move |c, ok| {
            if !ok {
                let status = c.status.clone();
                c.toast(status, true);
                return;
            }
            // (The app shows the player while it downloads.)
            c.events.push(UiEvent::OpenBrowser);
            if tracks > 1 {
                c.play_listing();
            }
        });
    }

    /// Plays all of what is listed, from its first track.
    fn play_listing(&mut self) {
        if let Some(i) = self.entries.iter().position(|e| e.kind.is_playable()) {
            self.play_from_listing(i, true);
        }
    }

    fn current_track(&self) -> Option<&TrackRef> {
        self.queue
            .current
            .and_then(|c| self.queue.items.get(c))
            .map(|i| &i.track)
    }

    /// A tap on a listed entry: opens folders, plays music.
    pub fn activate(&mut self, shown_index: usize) {
        let Some(&i) = self.shown.get(shown_index) else {
            return;
        };
        let e = self.entries[i].clone();
        match e.kind {
            EntryKind::Dir | EntryKind::Archive => {
                self.navigate(&e.vpath, true);
            }
            // A playlist: its tracks in the browser, all of them playing.
            EntryKind::Playlist => {
                self.visit(&e.vpath, true, |c, ok| {
                    if ok {
                        c.play_listing();
                    }
                });
            }
            EntryKind::Audio => {
                let whole = self.settings.browser_folder_playlist;
                let Some(t) = e.track.clone().filter(|_| e.may_hold_tracks) else {
                    self.play_from_listing(i, whole);
                    return;
                };
                let (opts, serial) = (self.decode_options(), self.browser_serial);
                self.fetch(
                    files::on_share(&e.vpath),
                    move || decode::track_list(&t.loc, &opts).map(|t| t.len()),
                    move |c, tracks| match tracks {
                        Ok(n) if n > 1 => c.navigate(&e.vpath, true),
                        // (Unless another folder is listed by now.)
                        Ok(_) if c.browser_serial == serial => c.play_from_listing(i, whole),
                        Ok(_) => {}
                        Err(err) => c.toast(format!("Cannot open {}: {err:#}", e.name), true),
                    },
                );
            }
            EntryKind::Track => self.play_from_listing(i, self.settings.browser_folder_playlist),
            EntryKind::Image | EntryKind::Other => {
                self.toast(e.not_playable_text(), true);
            }
        }
    }

    /// Plays entry `i` of the listing: alone, or (`whole`) with every
    /// other playable entry of the listing as the playlist, in listed
    /// order (a search result with the rest of its own folder).
    fn play_from_listing(&mut self, i: usize, whole: bool) {
        if self.in_results {
            self.found_open = Some(self.entries[i].vpath.clone());
        }
        if !whole {
            if let Some(t) = self.entries[i].track.clone() {
                self.set_queue(vec![t], Some(0));
                self.play_index(0);
                return;
            }
        }
        let (entries, opts) = (self.entries.clone(), self.decode_options());
        let in_results = self.in_results;
        // In a folder, files holding several tracks stay out of the
        // playlist unless chosen; a playlist's or a file's tracks all play.
        let in_folder = !matches!(self.node, Some(Node::Tracks(_)));
        self.fetch(
            files::on_share(&self.entries[i].vpath),
            move || {
                if in_results {
                    if let Some(found) = folder_of_result(&entries[i], &opts) {
                        return found;
                    }
                }
                let mut tracks = Vec::new();
                let mut current = 0;
                for (j, e) in entries.iter().enumerate() {
                    let joins = e.kind.is_playable()
                        && (j == i || !in_folder || e.plays_with_folder(&opts));
                    if let (true, Some(t)) = (joins, &e.track) {
                        if j == i {
                            current = tracks.len();
                        }
                        tracks.push(t.clone());
                    }
                }
                (tracks, current)
            },
            |c, (tracks, current)| {
                c.set_queue(tracks, Some(current));
                c.play_index(current);
            },
        );
    }

    /// Adds a listed entry (a folder: its music) to the playlist.
    pub fn add_to_queue(&mut self, shown_index: usize) {
        self.add_many_to_queue(&[shown_index]);
    }

    /// Adds listed entries (folders: their music) to the playlist, in
    /// order: the rows picked with a long press.
    pub fn add_many_to_queue(&mut self, shown: &[usize]) {
        self.with_tracks_of(shown, |c, tracks| {
            if tracks.is_empty() {
                c.toast("Nothing to add", true);
                return;
            }
            let n = tracks.len();
            let start = c.queue.len();
            c.queue.append(tracks);
            c.queue_rebuilt();
            c.load_meta_from(start);
            c.toast(
                format!("Added {n} {}", if n == 1 { "track" } else { "tracks" }),
                false,
            );
        });
    }

    /// Plays listed entries (folders: their music) as the playlist, in
    /// order: the rows picked with a long press.
    pub fn play_many(&mut self, shown: &[usize]) {
        self.with_tracks_of(shown, |c, tracks| {
            if tracks.is_empty() {
                c.toast("Nothing to play there", true);
                return;
            }
            c.set_queue(tracks, Some(0));
            c.play_index(0);
        });
    }

    fn listed(&self, shown: &[usize]) -> Vec<Entry> {
        let at = shown.iter().filter_map(|&r| self.shown.get(r));
        at.map(|&i| self.entries[i].clone()).collect()
    }

    /// Goes on with what listed entries add to the playlist.
    fn with_tracks_of(
        &mut self,
        shown: &[usize],
        then: impl FnOnce(&mut Core, Vec<TrackRef>) + Send + 'static,
    ) {
        let (entries, opts) = (self.listed(shown), self.decode_options());
        self.fetch(
            entries.iter().any(|e| files::on_share(&e.vpath)),
            move || entries.iter().flat_map(|e| tracks_of(e, &opts)).collect(),
            then,
        );
    }

    /// Shows a playlist row's file in the browser.
    pub fn reveal(&mut self, i: usize) {
        let Some(item) = self.queue.items.get(i) else {
            return;
        };
        let loc = item.track.loc.clone();
        let sub = item.track.sub;
        let target = if sub.is_some() {
            loc.vpath()
        } else {
            loc.parent_node().vpath()
        };
        self.visit(&target, true, move |c, ok| {
            if !ok {
                return;
            }
            if let Some(pos) = c.shown.iter().position(|&j| {
                c.entries[j]
                    .track
                    .as_ref()
                    .is_some_and(|t| t.loc == loc && (sub.is_none() || t.sub == sub))
            }) {
                c.selected = pos as i32;
            }
            c.events.push(UiEvent::OpenBrowser);
        });
    }

    // ---------------------------------------------------------- playlist

    fn set_queue(&mut self, tracks: Vec<TrackRef>, current: Option<usize>) {
        let now = self.queue.items.iter().map(|i| &i.track);
        self.stems
            .new_playlist(now, current.and_then(|c| tracks.get(c)));
        self.queue.replace(tracks, current);
        self.queue.set_shuffle(self.settings.shuffle);
        self.queue_gen += 1;
        self.queue_rebuilt();
        self.load_meta_from(0);
    }

    /// The playlist changed: what to send, what comes next, the session.
    fn queue_rebuilt(&mut self) {
        self.mark_session();
        self.playlist_changed();
        self.dirty.now = true;
    }

    /// Reads tags for the playlist from `start` on, in the background;
    /// cached tags are filled in at once.
    fn load_meta_from(&mut self, start: usize) {
        let mut todo = Vec::new();
        for i in start..self.queue.len() {
            let t = self.queue.items[i].track.clone();
            if let Some(m) = self.meta_cache.get(&t) {
                self.queue.items[i].meta = Some(m.clone());
            } else {
                todo.push((i, t));
            }
        }
        self.playlist_changed();
        if todo.is_empty() {
            return;
        }
        // The playing track first.
        if let Some(c) = self.queue.current {
            if let Some(p) = todo.iter().position(|(i, _)| *i == c) {
                let x = todo.remove(p);
                todo.insert(0, x);
            }
        }
        let tx = self.meta_tx.clone();
        let generation = self.queue_gen;
        let opts = self.decode_options();
        std::thread::Builder::new()
            .name("tags".into())
            .spawn(move || {
                chippy_engine::background_thread();
                for (i, t) in todo {
                    // A decoder bug on one file must not leave the rest of
                    // the playlist without tags.
                    let m = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        meta::read(&t, &opts)
                    }))
                    .unwrap_or_else(|_| {
                        let mut m = TrackMeta::default();
                        m.fill_gaps(&t);
                        m
                    });
                    if tx.send((generation, i, t, m)).is_err() {
                        return;
                    }
                }
            })
            .ok();
    }

    pub fn remove_from_queue(&mut self, i: usize) {
        if i >= self.queue.len() {
            return;
        }
        let was_current = self.queue.current == Some(i);
        self.queue.remove(i);
        if self.queue.is_empty() {
            self.stems.reset();
        }
        if was_current {
            self.duration_ms = None;
            self.stop();
            self.load_art();
        }
        self.queue_rebuilt();
        self.dirty.browser = true;
    }

    /// Takes several rows out of the playlist: the rows picked with a long
    /// press.
    pub fn remove_many_from_queue(&mut self, rows: &[usize]) {
        let mut rows: Vec<usize> = rows
            .iter()
            .copied()
            .filter(|&r| r < self.queue.len())
            .collect();
        rows.sort_unstable();
        rows.dedup();
        if rows.is_empty() {
            return;
        }
        let was_current = self.queue.current.is_some_and(|c| rows.contains(&c));
        for &r in rows.iter().rev() {
            self.queue.remove(r);
        }
        if self.queue.is_empty() {
            self.stems.reset();
        }
        if was_current {
            self.duration_ms = None;
            self.stop();
            self.load_art();
        }
        self.queue_rebuilt();
        self.dirty.browser = true;
    }

    pub fn clear_queue(&mut self) {
        self.stop();
        self.queue.clear();
        self.stems.reset();
        self.queue_gen += 1;
        self.duration_ms = None;
        self.queue_rebuilt();
        self.dirty.browser = true;
        self.load_art();
    }

    // ---------------------------------------------------------- playback

    pub fn play_index(&mut self, i: usize) {
        self.play_index_at(i, 0, false);
    }

    /// Plays track `i` from `start_ms`, or loads it there paused.
    fn play_index_at(&mut self, i: usize, start_ms: u64, paused: bool) {
        if i >= self.queue.len() {
            return;
        }
        self.resumed = paused;
        self.start_ms = start_ms;
        self.mark_session();
        let item = &self.queue.items[i];
        let track = item.track.clone();
        self.queue.current = Some(i);
        self.generation += 1;
        self.started = false;
        self.duration_ms = item.meta.as_ref().and_then(|m| m.length_ms);
        self.player.send(Cmd::Load {
            track,
            generation: self.generation,
            start_ms,
        });
        self.state = if paused {
            State::Paused
        } else {
            State::Playing
        };
        self.output.shared.lock().unwrap().paused = paused;
        self.reveal_serial += 1;
        self.playlist_changed();
        self.dirty.now = true;
        self.dirty.browser = true;
        self.load_art();
    }

    pub fn play_pause(&mut self) {
        self.mark_session();
        match self.state {
            State::Playing => {
                self.state = State::Paused;
                self.output.shared.lock().unwrap().paused = true;
            }
            State::Paused => {
                self.state = State::Playing;
                self.output.shared.lock().unwrap().paused = false;
            }
            State::Stopped => {
                match self
                    .queue
                    .current
                    .or_else(|| self.queue.next(Repeat::Off, false))
                {
                    Some(i) => self.play_index(i),
                    None => self.events.push(UiEvent::OpenBrowser),
                }
                return;
            }
        }
        self.dirty.now = true;
    }

    pub fn play(&mut self) {
        if self.state != State::Playing {
            self.play_pause();
        }
    }

    pub fn pause(&mut self) {
        if self.state == State::Playing {
            self.play_pause();
        }
    }

    pub fn stop(&mut self) {
        self.player.send(Cmd::Stop);
        self.state = State::Stopped;
        self.started = false;
        self.generation += 1;
        self.output.shared.lock().unwrap().paused = false;
        self.mark_session();
        self.dirty.now = true;
    }

    pub fn next(&mut self, auto: bool) {
        match self.queue.next(self.settings.repeat, auto) {
            Some(i) => self.play_index(i),
            None => self.stop(),
        }
    }

    pub fn previous(&mut self) {
        if self.state != State::Stopped && self.position_ms() > 3000 {
            self.seek(0);
            return;
        }
        if let Some(i) = self.queue.previous(self.settings.repeat) {
            self.play_index(i);
        }
    }

    pub fn seek(&mut self, ms: u64) {
        if self.state == State::Stopped || !self.started {
            return;
        }
        let ms = self
            .duration_ms
            .map(|d| ms.min(d.saturating_sub(250)))
            .unwrap_or(ms);
        // Show the new place at once. (Before the player hears of it: after,
        // this could throw away what it has decoded from there already.)
        let serial = self.output.shared.lock().unwrap().seek(ms);
        self.player.send(Cmd::Seek { ms, serial });
        self.mark_session();
        self.seek_serial += 1;
        self.dirty.now = true;
    }

    pub fn seek_fraction(&mut self, f: f32) {
        if let Some(d) = self.duration_ms {
            self.seek((d as f64 * f.clamp(0.0, 1.0) as f64) as u64);
        }
    }

    pub fn seek_by(&mut self, seconds: i64) {
        let pos = self.position_ms() as i64 + seconds * 1000;
        self.seek(pos.max(0) as u64);
    }

    fn position_ms(&self) -> u64 {
        let s = self.output.shared.lock().unwrap();
        if s.generation != self.generation {
            return 0;
        }
        s.base_ms + s.frames_played * 1000 / self.output.rate as u64
    }

    pub fn set_volume(&mut self, v: f32) {
        self.settings.volume = v.clamp(0.0, 1.0);
        self.muted = false;
        self.apply_volume();
        self.mark_unsaved();
    }

    /// Plays faster or slower, keeping the pitch (snapped to the speeds
    /// offered, a quarter to two).
    pub fn set_speed(&mut self, v: f32) {
        self.speed = chippy_core::settings::snap_speed(v);
        self.output.shared.lock().unwrap().speed = self.speed;
        self.dirty.now = true;
    }

    /// Shifts the pitch by whole semitones, keeping the speed (an octave
    /// at most either way).
    pub fn set_pitch(&mut self, v: i32) {
        self.pitch = chippy_core::settings::clamp_pitch(v);
        self.output.shared.lock().unwrap().semitones = self.pitch;
        self.dirty.now = true;
    }

    /// The Mute Instruments list is shown, or put away.
    pub fn set_instruments_open(&mut self, open: bool) {
        self.instruments_open = open;
        self.look_instruments();
    }

    /// What the playing track's own parts are, as far as found.
    fn look_instruments(&mut self) {
        if !self.instruments_open {
            return;
        }
        let playing = self.sheet_track();
        let playing = playing.as_ref().map(|(t, _, l)| (t, *l));
        let now = self.instruments.look(playing);
        if now != self.listed {
            self.listed = now;
            self.dirty.now = true;
        }
    }

    /// Mutes, solos or lets back in parts of the list under Mute
    /// Instruments.
    pub fn change_instruments(&mut self, f: impl FnOnce(&mut TabView)) {
        f(&mut self.instruments);
        self.look_instruments();
        self.dirty.now = true;
        // (The guitar tab shows the same.)
        self.dirty.tabs = self.tabs_shown;
    }

    /// Mutes instruments, or chooses and downloads the models that tell
    /// them apart.
    pub fn with_stems(&mut self, f: impl FnOnce(&mut Panel)) {
        f(&mut self.stems);
        self.show_stems();
    }

    pub fn delete_stem_model(&mut self, i: usize) {
        if let Err(e) = self.stems.delete(i) {
            self.toast(format!("{e:#}"), true);
        }
        self.show_stems();
    }

    fn show_stems(&mut self) {
        if !self.stems.refresh() {
            return;
        }
        if self.settings.stem_model != self.stems.model() {
            self.settings.stem_model = self.stems.model().into();
            self.mark_unsaved();
        }
        self.dirty.now = true;
        self.dirty.export = true;
    }

    pub fn set_eq_on(&mut self, on: bool) {
        self.settings.eq_on = on;
        self.apply_eq();
        self.mark_unsaved();
    }

    pub fn set_eq_band(&mut self, band: usize, db: i32) {
        self.settings.set_eq_band(band, db);
        self.apply_eq();
        self.mark_unsaved();
    }

    pub fn reset_eq(&mut self) {
        self.settings.eq = Default::default();
        self.apply_eq();
        self.mark_unsaved();
    }

    /// All of Adjustments & Effects back to normal: 1×, ±0, MIDI mode off,
    /// the equalizer flat and off.
    pub fn reset_adjustments(&mut self) {
        self.set_speed(1.0);
        self.set_pitch(0);
        if self.settings.midi_mode {
            self.toggle_midi_mode();
        }
        self.settings.eq = Default::default();
        self.set_eq_on(false);
    }

    /// The equalizer, to the output.
    fn apply_eq(&mut self) {
        self.output.shared.lock().unwrap().eq = self.settings.eq_gains();
        self.dirty.now = true;
    }

    /// How a pitch shift is made: formants kept, highs moved.
    fn apply_pitch_options(&mut self) {
        let mut s = self.output.shared.lock().unwrap();
        s.keep_formants = self.settings.keep_formants;
        s.keep_highs = self.settings.keep_highs;
    }

    pub fn toggle_mute(&mut self) {
        self.muted = !self.muted;
        self.apply_volume();
    }

    fn apply_volume(&mut self) {
        let v = if self.muted {
            0.0
        } else {
            self.settings.volume
        };
        self.output.shared.lock().unwrap().volume = v;
        self.dirty.now = true;
    }

    pub fn toggle_shuffle(&mut self) {
        self.settings.shuffle = !self.settings.shuffle;
        self.queue.set_shuffle(self.settings.shuffle);
        self.dirty.now = true;
        self.mark_unsaved();
    }

    pub fn cycle_repeat(&mut self) {
        self.settings.repeat = self.settings.repeat.next();
        self.dirty.now = true;
        self.mark_unsaved();
    }

    fn load_art(&mut self) {
        let Some(t) = self.current_track().cloned() else {
            if self.art_for.take().is_some() {
                self.art_gen += 1;
                self.art_out = Some(None);
            }
            return;
        };
        // Tracks of one file share their art: no need to look again.
        if self.art_for.as_ref() == Some(&t.loc) {
            return;
        }
        self.art_for = Some(t.loc.clone());
        self.art_gen += 1;
        let (gen, tx, prefer) = (
            self.art_gen,
            self.art_tx.clone(),
            self.settings.prefer_embedded_art,
        );
        // The picture is sent as it is stored (JPEG, PNG...): Android
        // decodes it, at the size it is shown.
        std::thread::Builder::new()
            .name("art".into())
            .spawn(move || {
                chippy_engine::background_thread();
                let art = chippy_core::art::find(&t.loc, prefer).map(|a| a.data);
                let _ = tx.send((gen, art));
            })
            .ok();
    }

    // ------------------------------------------------------------ export

    /// Gets the export dialog ready for one playlist row, or all (None).
    pub fn prepare_export(&mut self, row: Option<usize>) -> bool {
        let rows: Vec<usize> = match row {
            None => (0..self.queue.len()).collect(),
            Some(r) => vec![r],
        };
        self.prepare_export_rows(&rows)
    }

    /// Gets the export dialog ready for playlist rows: those picked with a
    /// long press.
    pub fn prepare_export_rows(&mut self, rows: &[usize]) -> bool {
        if self.export.cancel.is_some() {
            return true;
        }
        let rows: Vec<usize> = rows
            .iter()
            .copied()
            .filter(|&r| r < self.queue.len())
            .collect();
        if rows.is_empty() {
            self.toast("The playlist is empty", true);
            return false;
        }
        let what = if rows.len() == 1 {
            let item = &self.queue.items[rows[0]];
            format!(
                "“{}”",
                item.meta
                    .as_ref()
                    .map(|m| m.title.clone())
                    .filter(|t| !t.is_empty())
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
        self.show_export(what);
        true
    }

    /// Gets the export dialog ready for listed entries of the browser (the
    /// rows picked with a long press): a folder's music, below it too; a
    /// game's songs; a music file.
    pub fn prepare_export_entries(&mut self, shown: &[usize]) {
        if self.export.cancel.is_some() {
            self.events.push(UiEvent::OpenExport);
            return;
        }
        let (entries, opts) = (self.listed(shown), self.decode_options());
        let known: HashMap<TrackRef, TrackMeta> = self
            .queue
            .items
            .iter()
            .filter_map(|i| Some((i.track.clone(), i.meta.clone()?)))
            .collect();
        self.fetch(
            entries.iter().any(|e| files::on_share(&e.vpath)),
            move || {
                let mut tracks: Vec<TrackRef> = Vec::new();
                for e in &entries {
                    let left = MAX_EXPORTED.saturating_sub(tracks.len());
                    tracks.extend(vfs::tracks_for_export(e, &opts, left));
                }
                let with_meta = |t: TrackRef| {
                    let m = known.get(&t).cloned();
                    let m = m.unwrap_or_else(|| meta::read(&t, &opts));
                    (t, m)
                };
                (entries, tracks.into_iter().map(with_meta).collect())
            },
            |c, (entries, tracks)| c.export_entries(&entries, tracks),
        );
    }

    fn export_entries(&mut self, entries: &[Entry], tracks: Vec<(TrackRef, TrackMeta)>) {
        if tracks.is_empty() {
            self.toast("Nothing to export there", true);
            return;
        }
        if tracks.len() >= MAX_EXPORTED {
            self.toast(
                format!("Only the first {MAX_EXPORTED} tracks are exported"),
                true,
            );
        }
        let what = match (&tracks[..], entries) {
            ([(t, m)], _) => format!(
                "“{}”",
                if m.title.is_empty() {
                    t.loc.name()
                } else {
                    m.title.clone()
                }
            ),
            (_, [e]) => format!("“{}” ({} tracks)", e.name, tracks.len()),
            _ => format!("{} tracks", tracks.len()),
        };
        self.forget_export_names();
        self.export.rows.clear();
        self.export.browsed = Some(tracks);
        self.show_export(what);
        self.events.push(UiEvent::OpenExport);
    }

    /// Another set of tracks: the names typed for the last are let go.
    fn forget_export_names(&mut self) {
        self.export.xpn_name.clear();
        self.export.xpn_programs.clear();
        self.export.sf2_name.clear();
    }

    fn show_export(&mut self, what: String) {
        self.export.what = what;
        self.export.status.clear();
        self.export.progress = 0.0;
        self.dirty.export = true;
    }

    /// The rows to export that can go to `format`, with their tags.
    fn export_tracks(&self, format: Format) -> Vec<(TrackRef, TrackMeta)> {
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

    /// The name typed for a new expansion; "" for the default.
    pub fn set_export_xpn_name(&mut self, name: &str) {
        self.export.xpn_name = name.to_string();
        self.dirty.export = true;
    }

    pub fn set_export_dir(&mut self, d: PathBuf) {
        self.settings.export_dir = Some(d);
        self.mark_unsaved();
        self.dirty.export = true;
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

    /// The format to export to: the one chosen, unless that is the notes
    /// (or the samples) and none of the tracks have them.
    fn export_format(&self) -> Format {
        match Format::from_index(self.settings.export_format) {
            // (The MPC's has a dialog of its own: the pads.)
            Format::Xpn => Format::Flac,
            f if self.possible_count(f).0 == 0 => Format::Flac,
            f => f,
        }
    }

    pub fn set_export_format(&mut self, f: ExportFormat) {
        let f = match f {
            ExportFormat::Wav => Format::Wav,
            ExportFormat::Flac => Format::Flac,
            ExportFormat::Mp3 => Format::Mp3,
            ExportFormat::Opus => Format::Opus,
            ExportFormat::Midi => Format::Midi,
            ExportFormat::GuitarPro => Format::GuitarPro,
            ExportFormat::Samples => Format::Samples,
            ExportFormat::Xpn => Format::Xpn,
            ExportFormat::Sf2 => Format::Sf2,
        };
        if self.possible_count(f).0 == 0 {
            return;
        }
        self.settings.export_format = f.index();
        self.mark_unsaved();
        self.dirty.export = true;
    }

    /// Picks the rate to save samples at, from [`export::sample_rates`].
    pub fn set_export_sample_rate(&mut self, i: usize) {
        let rates = export::sample_rates();
        self.settings.export_sample_rate = rates[i.min(rates.len() - 1)];
        self.mark_unsaved();
        self.dirty.export = true;
    }

    pub fn step_export_bitrate(&mut self, d: i32) {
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
        self.mark_unsaved();
        self.dirty.export = true;
    }

    pub fn start_export(&mut self) {
        self.run_export(self.export_format());
    }

    fn run_export(&mut self, format: Format) {
        if self.export.cancel.is_some() {
            return;
        }
        let xpn_into = (format == Format::Xpn).then(|| self.xpn_into()).flatten();
        let sf2_into = (format == Format::Sf2).then(|| self.sf2_into()).flatten();
        let folder = match sf2_into.as_ref() {
            Some(p) => p.parent().map(|d| d.to_path_buf()),
            None => self.settings.export_dir.clone(),
        };
        let Some(folder) = folder else {
            self.toast("Choose a folder first", true);
            return;
        };
        if let Err(e) = std::fs::create_dir_all(&folder) {
            self.toast(format!("Cannot use {}: {e}", pretty(&folder)), true);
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
        let shown = self.tabs.shown_for_export(&tracks, format);
        let cancel = Arc::new(AtomicBool::new(false));
        self.export.cancel = Some(cancel.clone());
        self.export.samples = format.is_samples();
        self.export.xpn = format == Format::Xpn;
        self.export.sf2 = format == Format::Sf2;
        self.export.summary = None;
        self.export.total = tracks.len();
        self.export.index = 0;
        self.export.progress = 0.0;
        self.export.status = "Starting…".into();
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
                        chippy_engine::sf2::Kits::PerSong
                    } else {
                        chippy_engine::sf2::Kits::One
                    },
                    combine: self.settings.export_sf2_combine,
                },
                cut: self.stems.for_export(),
            },
            cancel,
            self.export_tx.clone(),
        );
        self.dirty.export = true;
    }

    pub fn cancel_export(&mut self) {
        if let Some(c) = &self.export.cancel {
            c.store(true, Ordering::Relaxed);
            self.export.status = "Cancelling…".into();
            self.dirty.export = true;
        }
    }

    fn export_progress(&mut self, p: Progress) {
        self.dirty.export = true;
        match p {
            Progress::Track { index, total, name } => {
                self.export.index = index;
                self.export.total = total;
                self.export.status = format!("{} of {}: {}", index + 1, total, name);
                self.export.name = name;
            }
            Progress::Fraction(f) => self.export.progress = f,
            Progress::Summary(s) => self.export.summary = Some(s),
            Progress::Finished {
                written,
                failed,
                cancelled,
            } => {
                self.export.cancel = None;
                self.export.progress = if cancelled { 0.0 } else { 1.0 };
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
                self.export.status = msg.clone();
                self.toast(msg, !failed.is_empty());
            }
        }
    }

    // -------------------------------------------------------- properties

    /// A playlist row's track, for [`track_info`].
    pub fn track_to_show(&self, i: usize) -> Option<(TrackRef, Option<TrackMeta>, DecodeOptions)> {
        let item = self.queue.items.get(i)?;
        Some((item.track.clone(), item.meta.clone(), self.decode_options()))
    }

    /// Where a folder picker should open for a setting.
    pub fn picker_start(&self, which: &str) -> Option<String> {
        let current = match which {
            "soundfont" => self.settings.soundfont_dir.clone(),
            "export" => self.settings.export_dir.clone(),
            "rom" => self.settings.rom_dir.clone(),
            _ => None,
        };
        current
            .filter(|d| d.is_dir())
            .or_else(|| {
                let mut node = self.node.clone();
                while let Some(n) = node {
                    if let Node::Dir(d) = &n {
                        return Some(d.clone()).filter(|d| !files::on_share(d));
                    }
                    node = n.parent();
                }
                None
            })
            .map(|p| p.to_string_lossy().into_owned())
    }

    // ------------------------------------------------------------- clock

    /// Puts a frame where the music is.
    pub fn place(&self, f: &mut Frame) {
        let pos = match self.state {
            State::Stopped => 0,
            _ if !self.started => self.start_ms,
            _ => self.position_ms(),
        };
        f.position_ms = pos;
        f.fraction = self
            .duration_ms
            .filter(|&d| d > 0)
            .map(|d| (pos as f64 / d as f64).min(1.0) as f32)
            .unwrap_or(0.0);
        f.elapsed = format_ms(pos);
    }

    /// What moves on every frame: the position and the spectrum.
    pub fn frame(&mut self) -> Frame {
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32().min(0.1);
        self.last_frame = now;
        let samples = {
            let s = self.output.shared.lock().unwrap();
            let current = s.generation == self.generation;
            (self.state == State::Playing && current).then(|| s.scope_tail(FFT_LEN))
        };
        if samples.is_some() || !self.spectrum.is_still() {
            self.spectrum
                .update(samples.as_deref(), self.output.rate, dt);
        }
        let mut f = Frame {
            position_ms: 0,
            fraction: 0.0,
            elapsed: String::new(),
            bars: self.spectrum.bars.clone(),
            peaks: self.spectrum.peaks.clone(),
        };
        self.place(&mut f);
        f
    }

    /// Takes in what finished in the background and moves playback along;
    /// true while something moves (the clock should tick quickly).
    pub fn tick(&mut self) -> bool {
        let now = Instant::now();
        while let Ok(p) = self.export_rx.try_recv() {
            self.export_progress(p);
        }
        self.remote_tick();
        self.pads_tick();
        self.show_stems();
        self.look_instruments();
        while let Ok(f) = self.font_rx.try_recv() {
            self.font_loaded(f);
        }
        if self.search_due.is_some_and(|t| now >= t) {
            self.start_search();
        }
        self.take_search_results();
        self.take_fetched();

        while let Ok(ev) = self.player.events.try_recv() {
            match ev {
                Event::Started {
                    generation,
                    duration_ms,
                } if generation == self.generation => {
                    self.started = true;
                    self.resumed = false;
                    self.failures = 0;
                    if duration_ms.is_some() {
                        self.duration_ms = duration_ms;
                    }
                    self.dirty.now = true;
                }
                Event::Failed { generation, error } if generation == self.generation => {
                    let name = self
                        .current_track()
                        .map(|t| t.loc.name())
                        .unwrap_or_default();
                    self.toast(format!("Cannot play {name}: {error}"), true);
                    self.failures += 1;
                    if self.resumed {
                        // Brought back from the last session: nothing
                        // starts playing on its own.
                        self.resumed = false;
                        self.failures = 0;
                        self.stop();
                    } else if self.failures < self.queue.len().max(1) {
                        self.next(false);
                    } else {
                        self.failures = 0;
                        self.stop();
                    }
                }
                _ => {}
            }
        }

        while let Ok((generation, i, track, m)) = self.meta_rx.try_recv() {
            // Cached under the track that was read: the playlist may have
            // changed since, and row `i` may now be another track.
            self.meta_cache.insert(track.clone(), m.clone());
            if generation != self.queue_gen {
                continue;
            }
            if let Some(i) = self.queue.row_of(i, &track) {
                self.queue.items[i].meta = Some(m);
                self.dirty.playlist = true;
                // The track playing, or the one after it ("up next").
                let next = self.queue.next(self.settings.repeat, true);
                if self.queue.current == Some(i) || next == Some(i) {
                    self.dirty.now = true;
                }
            }
        }

        while let Ok((gen, data)) = self.art_rx.try_recv() {
            if gen == self.art_gen {
                self.art_out = Some(data);
            }
        }

        // The end of the track.
        let ended = {
            let s = self.output.shared.lock().unwrap();
            if s.underruns != self.underruns {
                log::warn!(
                    "the sound ran dry mid-track ({} times so far): decoding fell behind",
                    s.underruns
                );
                self.underruns = s.underruns;
            }
            s.generation == self.generation
                && self.started
                && self.state == State::Playing
                && s.producer_done
                && s.buffered_frames() == 0
        };
        if ended {
            self.next(true);
        }

        if self
            .settings_dirty
            .is_some_and(|t| now.duration_since(t) > Duration::from_secs(2))
        {
            self.save_settings();
        }
        // The session: soon after a change, and every 15 s while playing
        // (Android may end the app without warning).
        let session_due = self
            .session_dirty
            .is_some_and(|t| now.duration_since(t) > Duration::from_secs(2))
            || (self.state == State::Playing
                && self.settings.restore_session
                && now.duration_since(self.session_saved) > Duration::from_secs(15));
        if session_due {
            self.save_session();
        }
        let tabs_busy = self.tabs_tick();
        self.state == State::Playing
            || tabs_busy
            || self.searching
            || self.waiting.is_some()
            || self.search_due.is_some()
            || self.export.cancel.is_some()
    }

    pub fn shutdown(&mut self) {
        self.save_settings();
        self.save_session();
        self.player.send(Cmd::Stop);
        self.state = State::Stopped;
    }
}

/// A track's lyrics, or what to say without any.
pub fn lyrics(track: TrackRef, title: String) -> LyricsInfo {
    match chippy_core::lyrics::find(&track) {
        Some(l) => LyricsInfo {
            title,
            source: format!(
                "From {}{}",
                l.source,
                if l.synced { " · timed" } else { "" }
            ),
            synced: l.synced,
            lines: l
                .lines
                .into_iter()
                .map(|x| LyricLine {
                    ms: x.ms.map_or(-1, |m| m as i64),
                    text: x.text,
                })
                .collect(),
            message: String::new(),
        },
        None => {
            let name = track.loc.name();
            let (stem, _) = formats::split_name(&name);
            LyricsInfo {
                title,
                source: String::new(),
                synced: false,
                lines: Vec::new(),
                message: format!(
                    "No lyrics found for this track. Put them in a file beside it, \
                     “{stem}.lrc” (timed, so they follow the song) or “{stem}.txt”; \
                     lyrics in the file's own tags are found too."
                ),
            }
        }
    }
}

/// A track's properties, to show; `m`: its tags, if they are read already.
pub fn track_info(t: TrackRef, m: Option<TrackMeta>, opts: &DecodeOptions) -> TrackInfo {
    let m = m.unwrap_or_else(|| meta::read(&t, opts));
    TrackInfo {
        title: if m.title.is_empty() {
            t.loc.name()
        } else {
            m.title.clone()
        },
        fields: info_fields(&t, &m)
            .into_iter()
            .map(|(label, value)| InfoField { label, value })
            .collect(),
    }
}

/// The folder a search result is in as a playlist, and where in it the
/// result is.
fn folder_of_result(e: &Entry, opts: &DecodeOptions) -> Option<(Vec<TrackRef>, usize)> {
    let node = vfs::resolve(e.vpath.parent()?).ok()?;
    let tracks: Vec<TrackRef> = vfs::list(&node, false, opts)
        .ok()?
        .into_iter()
        .filter(|x| x.kind.is_playable() && (x.track == e.track || x.plays_with_folder(opts)))
        .filter_map(|x| x.track)
        .collect();
    let current = tracks.iter().position(|t| Some(t) == e.track.as_ref())?;
    Some((tracks, current))
}

/// What a listed entry adds to the playlist: a music file or track; the
/// music of a folder, archive or playlist.
fn tracks_of(e: &Entry, opts: &DecodeOptions) -> Vec<TrackRef> {
    match e.kind {
        EntryKind::Audio | EntryKind::Track => e.track.clone().into_iter().collect(),
        // A folder's files holding several tracks (or none), and its CD
        // images and game ROMs, stay out, as when playing a folder; a
        // playlist's tracks all go in.
        EntryKind::Dir | EntryKind::Archive | EntryKind::Playlist => vfs::resolve(&e.vpath)
            .and_then(|n| vfs::list(&n, false, opts))
            .map(|l| {
                let whole = e.kind == EntryKind::Playlist;
                l.into_iter()
                    .filter(|x| x.kind.is_playable() && (whole || x.plays_with_folder(opts)))
                    .filter_map(|x| x.track)
                    .collect()
            })
            .unwrap_or_default(),
        _ => Vec::new(),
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
    add("Location", pretty(&t.loc.vpath()));
    let size = match &t.loc {
        vfs::Location::Fs(_) => t.loc.size(),
        vfs::Location::Archive { .. } => t.loc.read().ok().map(|d| d.len() as u64),
    };
    if let Some(size) = size {
        add("File size", human_size(size));
    }
    // Every tag of PSF-family files, including the ones not shown above.
    for (k, v) in chippy_core::psf::tags_of(&t.loc) {
        add(&format!("Tag: {k}"), v);
    }
    f
}
