//! The application: everything between the UI and the engine. The file
//! browser's state, the playlist, playback, and the settings live here; a
//! 60 Hz timer moves the clock, the spectrum and anything that finished in
//! the background (tags, album art) onto the screen.

use anyhow::Result;
use crossbeam_channel::{Receiver, Sender};
use slint::{
    ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chippy_core::decode::midi;
use chippy_core::meta::{self, format_ms, TrackMeta};
use chippy_core::playlist::Playlist as Queue;
use chippy_core::replaygain::Mode;
use chippy_core::roms::RomState;
use chippy_core::settings::{default_columns, Repeat, Session, Settings};
use chippy_core::vfs::{self, Entry, EntryKind, Node, TrackRef};
use chippy_core::{complete, decode, formats, smb, DecodeOptions};

use crate::art::{self, Picture};
use crate::audio::Output;
use crate::media::{Media, Playback, Request};
use crate::player::{Cmd, Event, Player};
use crate::spectrum::{Spectrum, FFT_LEN};
use crate::update;
use crate::{
    About, Browser, ColumnItem, Crumb, EqBand, Export, FileItem, Info, Lyrics, MainWindow,
    MusicDir, Now, Pads, PlRow, Playlist, Prefs, RomRow, StemItem, StemModel, Stems, Tabs, Theme,
};
use chippy_engine::remote;

mod columns;
mod pads;
mod pills;
mod selection;
mod tools;
mod waiting;
mod window;
use pills::Pills;
use selection::Selection;
use tools::{ExportState, Picked};
use waiting::{Fetched, Key, WaitOn, Waiting};
use window::WinPhase;

/// Opens a page in the browser.
/// The update check (see `update.rs`), for as long as the window lives.
fn start_update_check(ui: &MainWindow) {
    let settings = chippy_core::settings::Settings::path();
    let watch = Rc::new(RefCell::new(update::Watch::new(
        settings.with_file_name("update.json"),
        "singularity098/chippy",
        "Chippy",
        env!("CARGO_PKG_VERSION"),
    )));
    let show = {
        let ui = ui.as_weak();
        let watch = watch.clone();
        Rc::new(move || {
            let Some(ui) = ui.upgrade() else { return };
            let about = ui.global::<About>();
            let shown = watch.borrow_mut().shown();
            about.set_update_check(shown.check);
            about.set_update_status(shown.status.clone().into());
            about.set_update_newer(shown.newer);
            about.set_update_dev(shown.dev);
            about.set_update_notice(shown.notice.into());
        })
    };
    let about = ui.global::<About>();
    about.on_set_update_check({
        let (watch, show) = (watch.clone(), show.clone());
        move |on| {
            watch.borrow_mut().set_enabled(on);
            show();
        }
    });
    about.on_set_update_dev({
        let (watch, show) = (watch.clone(), show.clone());
        move |dev| {
            watch.borrow_mut().set_dev(dev);
            show();
        }
    });
    about.on_check_update_now({
        let (watch, show) = (watch.clone(), show.clone());
        move || {
            watch.borrow_mut().check_now();
            show();
        }
    });
    about.on_open_update({
        let watch = watch.clone();
        move || open_page(&watch.borrow().page_url())
    });
    about.on_dismiss_update({
        let (watch, show) = (watch.clone(), show.clone());
        move || {
            watch.borrow_mut().dismiss();
            show();
        }
    });
    show();
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(500),
        move || {
            if watch.borrow_mut().tick() {
                show();
            }
        },
    );
    std::mem::forget(timer);
}

fn open_page(url: &str) {
    #[cfg(target_os = "windows")]
    let r = std::process::Command::new("explorer").arg(url).spawn();
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("open").arg(url).spawn();
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let r = std::process::Command::new("xdg-open").arg(url).spawn();
    if let Err(e) = r {
        log::warn!("could not open {url}: {e}");
    }
}

#[derive(Default)]
pub struct StartOptions {
    pub fullscreen: Option<bool>,
    pub open: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Stopped,
    Playing,
    Paused,
}

/// Whether a track is on a network share.
fn is_remote_track(t: &TrackRef) -> bool {
    smb::is_remote(&t.loc.vpath())
}

fn ss(s: impl AsRef<str>) -> SharedString {
    SharedString::from(s.as_ref())
}

pub struct App {
    ui: slint::Weak<MainWindow>,
    settings: Settings,
    settings_dirty: Option<Instant>,
    win_phase: WinPhase,
    output: Output,
    /// Times the sound ran dry, as last logged.
    underruns: u64,
    player: Player,
    media: Media,

    // ---- file browser
    node: Option<Node>,
    entries: Vec<Entry>,
    /// Indices into `entries` that pass the filter, as listed.
    shown: Vec<usize>,
    filter: String,
    /// Counts what was asked to finish a typed path: only the last counts.
    suggested: u32,
    history: Vec<PathBuf>,
    hist_pos: usize,
    files: Rc<VecModel<FileItem>>,
    /// The rows of the listing picked (indices into `shown`).
    file_sel: Selection,
    /// Where the browser last was inside each music folder, so switching
    /// back to one returns there.
    dir_places: HashMap<PathBuf, PathBuf>,
    /// The search below the folder: its words, when it is due to start
    /// (shortly after typing stops), and whether the listing shows its
    /// results. Each search has a number; results of older ones are dropped
    /// and their threads stop.
    search: String,
    search_due: Option<Instant>,
    /// The folder searched, which results are shown relative to.
    search_top: PathBuf,
    in_results: bool,
    /// The file last opened from the search results: the browser goes to its
    /// folder once the search is cleared.
    found_open: Option<PathBuf>,
    searching: bool,
    search_gen: Arc<AtomicU64>,
    search_tx: Sender<(u64, Option<Vec<Entry>>)>,
    search_rx: Receiver<(u64, Option<Vec<Entry>>)>,
    /// The music folders' pills (laid out apart from the App).
    pills: Rc<RefCell<Pills>>,
    /// A network share being listed in the background (see waiting.rs):
    /// what to do again when it answers, and what has come in so far.
    waiting: Option<Waiting>,
    fetched: Vec<(Key, Fetched)>,
    nav_retry: Option<(WaitOn, waiting::Retry)>,
    nav_gen: u64,
    nav_tx: Sender<(u64, Key, Fetched)>,
    nav_rx: Receiver<(u64, Key, Fetched)>,

    // ---- playlist
    queue: Queue,
    queue_gen: u64,
    meta_cache: HashMap<TrackRef, TrackMeta>,
    meta_tx: Sender<(u64, usize, TrackRef, TrackMeta)>,
    meta_rx: Receiver<(u64, usize, TrackRef, TrackMeta)>,
    rows: Rc<VecModel<PlRow>>,
    /// The playlist's rows picked.
    row_sel: Selection,
    columns: Rc<VecModel<ColumnItem>>,
    all_columns: Rc<VecModel<ColumnItem>>,
    measure: columns::Measure,
    /// The width each visible column's text needs, and the table's width.
    wanted_widths: Vec<f32>,
    playlist_width: f32,

    // ---- playback
    state: State,
    generation: u64,
    started: bool,
    duration_ms: Option<u64>,
    failures: usize,
    /// The track was brought back from the last session, paused: if it
    /// cannot be played, nothing else starts in its place.
    resumed: bool,
    /// Where the track loading now starts.
    start_ms: u64,
    /// When it started loading, and whether it is taking long enough for a
    /// spinner on its row (a big file coming over the network).
    load_since: Instant,
    load_slow: bool,
    /// The playlist or the place in it changed since the session was saved.
    session_dirty: Option<Instant>,
    session_saved: Instant,
    muted: bool,
    /// Playback speed (1 as it is); every start begins at 1.
    speed: f32,
    /// Pitch shift in semitones (0 as it is); every start begins at 0.
    pitch: i32,
    /// The instruments muted, in what plays and in exports.
    stems: crate::stems::Panel,
    art_tx: Sender<(u64, Option<Picture>)>,
    art_rx: Receiver<(u64, Option<Picture>)>,
    /// The latest request for a picture: older ones' answers are dropped.
    art_gen: u64,
    art_for: Option<vfs::Location>,
    spectrum: Spectrum,
    bars: Rc<VecModel<f32>>,
    peaks: Rc<VecModel<f32>>,
    last_tick: Instant,
    toast_until: Option<Instant>,

    // ---- MIDI
    /// The SF2 files of the SoundFont folder.
    soundfonts: Vec<PathBuf>,
    /// Recently used SoundFonts, kept loaded so switching back is instant.
    font_cache: Vec<(PathBuf, Arc<rustysynth::SoundFont>)>,
    /// Bumped for each load, so only the last one asked for is used.
    font_request: Arc<AtomicU64>,
    font_tx: Sender<FontLoaded>,
    font_rx: Receiver<FontLoaded>,
    /// How typed paths can be finished, with the count asked for.
    suggest_tx: Sender<(u32, Vec<String>)>,
    suggest_rx: Receiver<(u32, Vec<String>)>,

    // ---- dialogs
    #[cfg_attr(target_os = "android", allow(dead_code))]
    pick_tx: Sender<Picked>,
    pick_rx: Receiver<Picked>,
    /// A file picker is showing (one at a time).
    picker_open: bool,
    /// The file at a web address being downloaded, to play.
    remote: Option<remote::Fetch>,
    /// A cookies.txt, for the next address only.
    cookies: Option<PathBuf>,
    export: ExportState,
    export_tx: Sender<crate::export::Progress>,
    export_rx: Receiver<crate::export::Progress>,
    lyrics: tools::LyricsState,
    tabs: tools::TabsState,
    pads: pads::PadsState,
    /// The folder a file was last opened from on a pad.
    pad_dir: Option<PathBuf>,
}

/// A SoundFont finished loading (or failed to).
struct FontLoaded {
    path: PathBuf,
    result: Result<Arc<rustysynth::SoundFont>, String>,
}

macro_rules! on {
    ($app:expr, $target:expr, $method:ident, |$a:ident $(, $arg:ident : $t:ty)*| $body:expr) => {{
        let weak = Rc::downgrade(&$app);
        $target.$method(move |$($arg: $t),*| {
            if let Some(app) = weak.upgrade() {
                match app.try_borrow_mut() {
                    Ok(mut guard) => {
                        let $a: &mut App = &mut guard;
                        $body;
                    }
                    Err(_) => log::warn!("ignored a re-entrant call to {}", stringify!($method)),
                }
            }
        });
    }};
}

impl App {
    pub fn new(ui: &MainWindow, opts: StartOptions) -> Result<Rc<RefCell<App>>> {
        let mut settings = Settings::load();
        // (No picker on the desktop, but it can be set in the settings file.)
        chippy_core::roms::set_chosen_dir(settings.rom_dir.clone());
        if let Some(fs) = opts.fullscreen {
            settings.fullscreen = fs;
        }
        settings.apply_start_volume();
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
        let bands = settings.spectrum_bars as usize;
        let (font_tx, font_rx) = crossbeam_channel::unbounded();
        let (suggest_tx, suggest_rx) = crossbeam_channel::unbounded();
        let (pick_tx, pick_rx) = crossbeam_channel::unbounded();
        let (export_tx, export_rx) = crossbeam_channel::unbounded();
        let (search_tx, search_rx) = crossbeam_channel::unbounded();
        let (nav_tx, nav_rx) = crossbeam_channel::unbounded();

        let stems = crate::stems::Panel::new(&settings.stem_model, settings.stem_gpu);
        let app = App {
            ui: ui.as_weak(),
            settings,
            settings_dirty: None,
            win_phase: WinPhase::Waiting,
            output,
            underruns: 0,
            player,
            media: Media::connect(),
            node: None,
            entries: Vec::new(),
            shown: Vec::new(),
            filter: String::new(),
            suggested: 0,
            history: Vec::new(),
            hist_pos: 0,
            files: Rc::new(VecModel::default()),
            file_sel: Selection::default(),
            dir_places: HashMap::new(),
            search: String::new(),
            search_due: None,
            search_top: PathBuf::new(),
            in_results: false,
            found_open: None,
            searching: false,
            search_gen: Arc::new(AtomicU64::new(0)),
            search_tx,
            search_rx,
            pills: Pills::new(ui),
            waiting: None,
            fetched: Vec::new(),
            nav_retry: None,
            nav_gen: 0,
            nav_tx,
            nav_rx,
            queue: Queue::default(),
            queue_gen: 0,
            meta_cache: HashMap::new(),
            meta_tx,
            meta_rx,
            rows: Rc::new(VecModel::default()),
            row_sel: Selection::default(),
            columns: Rc::new(VecModel::default()),
            all_columns: Rc::new(VecModel::default()),
            measure: columns::Measure::default(),
            wanted_widths: Vec::new(),
            playlist_width: 0.0,
            state: State::Stopped,
            generation: 0,
            started: false,
            duration_ms: None,
            failures: 0,
            resumed: false,
            start_ms: 0,
            load_since: Instant::now(),
            load_slow: false,
            session_dirty: None,
            session_saved: Instant::now(),
            muted: false,
            speed: 1.0,
            pitch: 0,
            stems,
            art_tx,
            art_rx,
            art_gen: 0,
            art_for: None,
            spectrum: Spectrum::new(bands),
            bars: Rc::new(VecModel::from(vec![0.0; bands])),
            peaks: Rc::new(VecModel::from(vec![0.0; bands])),
            last_tick: Instant::now(),
            toast_until: None,
            soundfonts: Vec::new(),
            font_cache: Vec::new(),
            font_request: Arc::new(AtomicU64::new(0)),
            font_tx,
            font_rx,
            suggest_tx,
            suggest_rx,
            pick_tx,
            pick_rx,
            picker_open: false,
            remote: None,
            cookies: None,
            export: ExportState::default(),
            lyrics: Default::default(),
            tabs: tools::TabsState::new(),
            pads: Default::default(),
            pad_dir: None,
            export_tx,
            export_rx,
        };
        let app = Rc::new(RefCell::new(app));
        Self::wire(&app, ui);
        {
            let mut a = app.borrow_mut();
            a.init_ui();
            a.scan_soundfonts();
            a.load_soundfont();
            a.init_midi_mode();
            let last = if opts.open.is_none() && a.settings.restore_session {
                a.restore_session()
            } else {
                None
            };
            if !last.is_some_and(|l| a.show_file(&l)) {
                let start = a.home_dir();
                a.user_nav(WaitOn::Bar, move |a| {
                    a.navigate(&start, true);
                });
            }
            if let Some(p) = opts.open {
                a.open_external(&p);
            }
        }
        // The clock: the position, the spectrum and the meter move on every
        // tick.
        // With nothing moving it ticks only 20 times a second, for what
        // finishes in the background, so an idle window costs no CPU.
        let timer = Rc::new(slint::Timer::default());
        let weak = Rc::downgrade(&app);
        let weak_timer = Rc::downgrade(&timer);
        let busy = std::cell::Cell::new(true);
        timer.start(slint::TimerMode::Repeated, TICK_BUSY, move || {
            let Some(app) = weak.upgrade() else { return };
            let Ok(mut a) = app.try_borrow_mut() else {
                return;
            };
            let now_busy = a.tick();
            if now_busy != busy.replace(now_busy) {
                if let Some(t) = weak_timer.upgrade() {
                    t.set_interval(if now_busy { TICK_BUSY } else { TICK_IDLE });
                }
            }
        });
        // Keep the timer alive as long as the window.
        std::mem::forget(timer);
        Ok(app)
    }

    fn ui(&self) -> MainWindow {
        self.ui.upgrade().expect("window")
    }

    // ------------------------------------------------------------- wiring

    fn wire(app: &Rc<RefCell<App>>, ui: &MainWindow) {
        let b = ui.global::<Browser>();
        on!(app, b, on_activate, |a, i: i32| a
            .activate_picked(i as usize));
        on!(app, b, on_add, |a, i: i32| a.add_picked(i as usize));
        on!(app, b, on_export, |a, i: i32| a.export_picked(i as usize));
        on!(app, b, on_pick, |a, i: i32, ctrl: bool, shift: bool| {
            a.file_sel.click(i as usize, ctrl, shift);
            a.push_file_sel();
        });
        on!(app, b, on_key_to, |a, i: i32, ctrl: bool, shift: bool| {
            a.file_sel.key_to(i as usize, ctrl, shift);
            a.push_file_sel();
        });
        on!(app, b, on_toggle_pick, |a| {
            a.file_sel.toggle_cursor();
            a.push_file_sel();
        });
        on!(app, b, on_pick_all, |a| {
            a.file_sel.all(a.shown.len());
            a.push_file_sel();
        });
        on!(app, b, on_menu_on, |a, i: i32| {
            a.file_sel.menu_on(i as usize);
            a.push_file_sel();
        });
        on!(app, b, on_back, |a| a
            .user_nav(WaitOn::Bar, |a| a.go_history(-1)));
        on!(app, b, on_forward, |a| a
            .user_nav(WaitOn::Bar, |a| a.go_history(1)));
        on!(app, b, on_up, |a| a.user_nav(WaitOn::Bar, |a| a.go_up()));
        on!(app, b, on_refresh, |a| a
            .user_nav(WaitOn::Bar, |a| a.refresh()));
        on!(app, b, on_find, |a| a.find());
        on!(app, b, on_home, |a| {
            let h = a.home_dir();
            a.user_nav(WaitOn::Bar, move |a| {
                a.navigate(&h, true);
            });
        });
        on!(app, b, on_go, |a, t: SharedString| {
            let p = expand(&t);
            a.user_nav(WaitOn::Bar, move |a| {
                a.navigate(&p, true);
            });
        });
        on!(app, b, on_suggest, |a, t: SharedString| a.suggest(&t));
        on!(app, b, on_set_filter, |a, t: SharedString| {
            a.filter = t.to_string();
            a.apply_filter();
        });
        on!(app, b, on_go_music_dir, |a, i: i32| {
            a.user_nav(WaitOn::Pill(i.max(0) as usize), move |a| a.go_music_dir(i))
        });
        on!(app, b, on_set_search, |a, t: SharedString| a.set_search(&t));
        on!(app, b, on_run_search, |a| {
            if a.search_due.is_some() {
                a.start_search();
            }
        });
        on!(app, b, on_toggle_show_all, |a| {
            let v = !a.settings.show_all_files;
            a.set_flag("show-all", v);
        });

        let p = ui.global::<Playlist>();
        on!(app, p, on_play, |a, i: i32| {
            if i >= 0 {
                a.play_index(i as usize);
            }
        });
        on!(app, p, on_remove, |a, i: i32| a.remove_picked(i));
        on!(app, p, on_pick, |a, i: i32, ctrl: bool, shift: bool| {
            a.row_sel.click(i as usize, ctrl, shift);
            a.push_row_sel();
        });
        on!(app, p, on_key_to, |a, i: i32, ctrl: bool, shift: bool| {
            a.row_sel.key_to(i as usize, ctrl, shift);
            a.push_row_sel();
        });
        on!(app, p, on_toggle_pick, |a| {
            a.row_sel.toggle_cursor();
            a.push_row_sel();
        });
        on!(app, p, on_pick_all, |a| {
            a.row_sel.all(a.queue.len());
            a.push_row_sel();
        });
        on!(app, p, on_menu_on, |a, i: i32| {
            a.row_sel.menu_on(i as usize);
            a.push_row_sel();
        });
        on!(app, p, on_clear, |a| a.clear_queue());
        on!(app, p, on_reveal, |a, i: i32| a.reveal(i));
        on!(app, p, on_toggle_column, |a, id: SharedString| a
            .toggle_column(&id));
        on!(app, p, on_resize_column, |a, id: SharedString, w: f32| a
            .resize_column(&id, w));
        on!(app, p, on_show_info, |a, i: i32| a.show_info(i));
        on!(app, p, on_export, |a, i: i32| a.open_export(i));
        on!(app, p, on_open_file, |a| a.pick_open());
        let b = ui.global::<Browser>();
        on!(app, b, on_open_file, |a| a.pick_open());
        on!(app, b, on_open_url, |a, url: SharedString| a.open_url(&url));
        on!(app, b, on_cancel_url, |a| {
            a.remote = None;
            a.show_download();
        });
        on!(app, b, on_use_cookies, |a, on: bool| {
            if on {
                a.choose_cookies();
            } else {
                a.set_cookies(None);
            }
        });
        on!(app, p, on_reset_columns, |a| {
            a.settings.columns = default_columns();
            a.settings.auto_columns = true;
            a.columns_changed();
        });
        on!(app, p, on_toggle_auto_columns, |a| {
            if a.settings.auto_columns {
                a.keep_column_widths();
            } else {
                a.settings.auto_columns = true;
            }
            a.columns_changed();
        });
        // Not at once: this comes while the interface is being laid out,
        // when the application may be in use.
        let weak = Rc::downgrade(app);
        p.on_view_width_changed(move |w| {
            let weak = weak.clone();
            slint::Timer::single_shot(Duration::ZERO, move || {
                if let Some(app) = weak.upgrade() {
                    let mut a = app.borrow_mut();
                    a.playlist_width = w;
                    a.fit_columns();
                }
            });
        });

        let n = ui.global::<Now>();
        on!(app, n, on_play_pause, |a| a.play_pause());
        on!(app, n, on_stop, |a| a.stop());
        on!(app, n, on_next, |a| a.next(false));
        on!(app, n, on_previous, |a| a.previous());
        on!(app, n, on_seek, |a, f: f32| {
            if let Some(d) = a.duration_ms {
                a.seek((d as f64 * f as f64) as u64);
            }
        });
        on!(app, n, on_set_volume, |a, v: f32| a.set_volume(v));
        on!(app, n, on_set_speed, |a, v: f32| a.set_speed(v));
        on!(app, n, on_set_pitch, |a, v: i32| a.set_pitch(v));
        on!(app, n, on_set_eq_on, |a, on: bool| {
            a.settings.eq_on = on;
            a.apply_eq();
            a.mark_dirty();
        });
        on!(app, n, on_set_eq_band, |a, i: i32, db: i32| {
            a.settings.set_eq_band(i.max(0) as usize, db);
            a.apply_eq();
            a.mark_dirty();
        });
        on!(app, n, on_reset_eq, |a| {
            a.settings.eq = Default::default();
            a.apply_eq();
            a.mark_dirty();
        });
        on!(app, n, on_reset_adjustments, |a| a.reset_adjustments());
        let st = ui.global::<Stems>();
        on!(app, st, on_toggle, |a, i: i32| a
            .with_stems(|s| s.toggle(i as usize)));
        on!(app, st, on_toggle_solo, |a, i: i32| a
            .with_stems(|s| s.toggle_solo(i as usize)));
        on!(app, st, on_clear, |a| a.with_stems(|s| s.reset()));
        on!(app, st, on_look, |a| a.look_instruments());
        on!(app, st, on_toggle_part, |a, i: i32| a
            .change_instruments(|v| v.toggle_mute(i.max(0) as usize)));
        on!(app, st, on_toggle_part_solo, |a, i: i32| a
            .change_instruments(|v| v.toggle_solo(i.max(0) as usize)));
        on!(app, st, on_clear_parts, |a| a
            .change_instruments(|v| v.clear_mutes()));
        on!(app, st, on_set_fader, |a, i: i32, at: f32| a
            .with_stems(|s| s.set_fader(i as usize, at)));
        on!(app, st, on_reset_fader, |a, i: i32| a
            .with_stems(|s| s.reset_fader(i as usize)));
        on!(app, st, on_toggle_export, |a, i: i32| a
            .with_stems(|s| s.toggle_export(i as usize)));
        on!(app, st, on_toggle_export_solo, |a, i: i32| a
            .with_stems(|s| s.toggle_export_solo(i as usize)));
        on!(app, st, on_clear_export, |a| a
            .with_stems(|s| s.clear_export()));
        on!(app, st, on_set_split, |a, on: bool| a
            .with_stems(|s| s.set_split(on)));
        on!(app, st, on_pick, |a, i: i32| a
            .with_stems(|s| s.pick(i as usize)));
        on!(app, st, on_cancel, |a, i: i32| a
            .with_stems(|s| s.cancel(i as usize)));
        on!(app, st, on_delete, |a, i: i32| {
            if let Err(e) = a.stems.delete(i as usize) {
                a.toast(&format!("{e:#}"), true);
            }
            a.show_stems();
        });
        on!(app, st, on_pick_gpu, |a| a.with_stems(|s| s.pick_gpu()));
        on!(app, st, on_cancel_gpu, |a| a.with_stems(|s| s.cancel_gpu()));
        on!(app, st, on_delete_gpu, |a| {
            if let Err(e) = a.stems.delete_gpu() {
                a.toast(&format!("{e:#}"), true);
            }
            a.show_stems();
        });
        on!(app, n, on_toggle_mute, |a| {
            a.muted = !a.muted;
            a.apply_volume();
        });
        on!(app, n, on_toggle_shuffle, |a| {
            a.settings.shuffle = !a.settings.shuffle;
            a.queue.set_shuffle(a.settings.shuffle);
            a.ui().global::<Now>().set_shuffle(a.settings.shuffle);
            a.update_now();
            a.mark_dirty();
        });
        on!(app, n, on_cycle_repeat, |a| {
            a.settings.repeat = a.settings.repeat.next();
            a.ui().global::<Now>().set_repeat(a.settings.repeat.index());
            a.update_now();
            a.mark_dirty();
        });
        {
            let weak = Rc::downgrade(app);
            n.on_time_at(move |f| {
                let d = weak
                    .upgrade()
                    .and_then(|a| a.try_borrow().ok().and_then(|a| a.duration_ms));
                ss(format_ms((d.unwrap_or(0) as f64 * f as f64) as u64))
            });
        }

        let about = ui.global::<About>();
        about.set_version(
            update::version_line(
                env!("CARGO_PKG_VERSION"),
                update::build(),
                update::channel(),
            )
            .into(),
        );
        start_update_check(ui);
        about.on_open_page(|| open_page(env!("CARGO_PKG_REPOSITORY")));

        let s = ui.global::<Prefs>();
        let modes = Mode::ALL.map(|m| ss(m.label()));
        s.set_replaygain_modes(ModelRc::new(VecModel::from(modes.to_vec())));
        on!(app, s, on_add_music_dir, |a, t: SharedString| {
            if !t.trim().is_empty() {
                a.add_music_dir(expand(&t));
            }
        });
        on!(app, s, on_remove_music_dir, |a, i: i32| a
            .remove_music_dir(i));
        on!(app, s, on_move_music_dir, |a, i: i32, d: i32| a
            .move_music_dir(i, d));
        on!(app, s, on_set_home_dir, |a, i: i32| {
            if let Some(d) = a.settings.music_dirs.get(i.max(0) as usize) {
                a.settings.music_dir = Some(d.clone());
                a.mark_dirty();
                a.sync_prefs();
            }
        });
        on!(app, s, on_use_browser_dir, |a| {
            if let Some(n) = &a.node {
                // A folder inside an archive cannot be a home: use the
                // archive's folder.
                let mut node = n.clone();
                while !matches!(node, Node::Dir(_)) {
                    match node.parent() {
                        Some(p) => node = p,
                        None => break,
                    }
                }
                a.add_music_dir(node.vpath());
            }
        });
        on!(app, s, on_set_flag, |a, id: SharedString, v: bool| a
            .set_flag(&id, v));
        on!(app, s, on_step, |a, id: SharedString, d: i32| a
            .step(&id, d));
        on!(app, s, on_set_soundfont_dir, |a, t: SharedString| {
            let p = expand(&t);
            if p.is_dir() {
                a.set_soundfont_dir(p);
            } else {
                a.toast(&format!("{} is not a folder", tilde(&p)), true);
                a.sync_prefs();
            }
        });
        on!(app, s, on_soundfont_use_browser_dir, |a| {
            if let Some(Node::Dir(d)) = &a.node {
                let d = d.clone();
                a.set_soundfont_dir(d);
            } else {
                a.toast("SoundFonts have to be in a folder on disk", true);
            }
        });
        on!(app, s, on_pick_soundfont, |a, i: i32| a.pick_soundfont(i));
        on!(app, s, on_pick_replaygain, |a, i: i32| a.pick_replaygain(i));
        on!(app, s, on_recheck_roms, |a| a.sync_roms());
        on!(app, s, on_choose_dir, |a, which: SharedString| a
            .choose_dir(&which));

        let info = ui.global::<Info>();
        on!(app, info, on_close, |a| a.close_info());
        let ex = ui.global::<Export>();
        on!(app, ex, on_set_format, |a, i: i32| a.set_export_format(i));
        on!(app, ex, on_step_bitrate, |a, d: i32| a
            .step_export_bitrate(d));
        on!(app, ex, on_set_sample_rate, |a, i: i32| a
            .set_export_sample_rate(i));
        on!(app, ex, on_choose_folder, |a| a.choose_dir("export"));
        on!(app, ex, on_choose_xpn, |a| a.choose_xpn());
        on!(app, ex, on_xpn_new, |a| a.xpn_new());
        on!(app, ex, on_xpn_name_edited, |a, t: SharedString| a
            .set_xpn_name(&t));
        on!(app, ex, on_choose_sf2, |a| a.choose_sf2());
        on!(app, ex, on_sf2_new, |a| a.sf2_new());
        on!(app, ex, on_sf2_name_edited, |a, t: SharedString| a
            .set_sf2_name(&t));
        on!(app, ex, on_set_sf2_midi, |a, v: bool| a
            .set_sf2_option("midi", v));
        on!(app, ex, on_set_sf2_kit_per_track, |a, v: bool| a
            .set_sf2_option("kits", v));
        on!(app, ex, on_set_sf2_combine, |a, v: bool| a
            .set_sf2_option("combine", v));
        on!(app, ex, on_start, |a| {
            let f = a.export_format();
            a.start_export(f)
        });
        on!(app, ex, on_cancel, |a| a.cancel_export());
        on!(app, ex, on_close, |a| a.close_export());
        on!(app, ex, on_open_pads, |a| a.open_pads());
        let pd = ui.global::<Pads>();
        on!(app, pd, on_hit, |a, slot: i32| a.pad_hit(slot));
        on!(app, pd, on_release, |a, slot: i32| a.pad_release(slot));
        on!(app, pd, on_swap, |a, from: i32, to: i32| a
            .pad_swap(from, to));
        on!(app, pd, on_rename, |a, slot: i32, t: SharedString| a
            .pad_rename(slot, &t));
        on!(app, pd, on_delete, |a, slot: i32| a.pad_delete(slot));
        on!(app, pd, on_open_file, |a, slot: i32| a.pad_open(slot));
        on!(app, pd, on_set_program, |a, i: i32| a.pads_program(i));
        on!(app, pd, on_program_name_edited, |a, t: SharedString| a
            .set_program_name(&t));
        on!(app, pd, on_set_bank, |a, b: i32| a.pad_bank(b));
        on!(app, pd, on_toggle, |a, slot: i32| a.pad_toggle(slot));
        on!(app, pd, on_choose_all, |a, on: bool| a.pads_choose_all(on));
        on!(app, pd, on_export, |a| a.export_pads());
        on!(app, pd, on_close, |a| a.close_pads());
        // (These answer whether the key plays a pad.)
        let weak = Rc::downgrade(app);
        pd.on_key_down(move |t| {
            weak.upgrade()
                .and_then(|a| a.try_borrow_mut().ok().map(|mut a| a.pad_key_down(&t)))
                .unwrap_or(false)
        });
        let weak = Rc::downgrade(app);
        pd.on_key_up(move |t| {
            weak.upgrade()
                .and_then(|a| a.try_borrow_mut().ok().map(|mut a| a.pad_key_up(&t)))
                .unwrap_or(false)
        });
        on!(app, n, on_cycle_soundfont, |a, d: i32| a.cycle_soundfont(d));
        on!(app, n, on_show_lyrics, |a| a.show_lyrics());
        on!(app, n, on_show_tabs, |a| a.show_tabs());
        on!(app, n, on_toggle_midi_mode, |a| a.toggle_midi_mode());
        on!(app, n, on_set_midi_style, |a, i: i32| a.set_midi_style(i));
        let ly = ui.global::<Lyrics>();
        on!(app, ly, on_close, |a| a.close_lyrics());
        on!(app, ly, on_seek_line, |a, i: i32| a.seek_lyrics_line(i));
        let tb = ui.global::<Tabs>();
        on!(app, tb, on_close, |a| a.close_tabs());
        on!(app, tb, on_step_part, |a, d: i32| a.step_tab_part(d));
        on!(app, tb, on_set_part, |a, i: i32| a.set_tab_part(i));
        on!(app, tb, on_merge, |a, i: i32| a.merge_tab_part(i));
        on!(app, tb, on_set_tuning, |a, i: i32| a.set_tab_tuning(i));
        on!(app, tb, on_set_width, |a, w: i32| a.set_tab_width(w));
        on!(app, tb, on_shift_octave, |a, d: i32| a.shift_tab_octave(d));
        on!(app, tb, on_nudge, |a, d: i32| a.nudge_tab(d));
        on!(app, tb, on_reset_adjust, |a| a.reset_tab_adjust());
        on!(app, tb, on_seek_line, |a, i: i32| a.seek_tab_line(i));
        on!(app, tb, on_select_bar, |a, i: i32, extend: bool| a
            .select_tab_bar(i, extend));
        on!(app, tb, on_seek_bar, |a, i: i32| a.seek_tab_bar(i));
        on!(app, tb, on_seek_to, |a, ms: i32| a.seek_tab_to(ms));
        on!(app, tb, on_custom_from, |a, i: i32| a
            .custom_tab_tuning(|v| v.custom_from(i.max(0) as usize)));
        on!(app, tb, on_custom_shift, |a, d: i32| a
            .custom_tab_tuning(|v| v.custom_shift(d)));
        on!(app, tb, on_custom_shift_string, |a, i: i32, d: i32| a
            .custom_tab_tuning(
                |v| v.custom_shift_string(i.max(0) as usize, d)
            ));
        on!(app, tb, on_custom_add, |a, high: bool| a
            .custom_tab_tuning(|v| v.custom_add(high)));
        on!(app, tb, on_custom_remove, |a, high: bool| a
            .custom_tab_tuning(|v| v.custom_remove(high)));
        on!(app, tb, on_set_sig, |a, i: i32| a.set_tab_sig(i));
        on!(app, tb, on_step_speed, |a, d: i32| a.step_tab_speed(d));
        on!(app, tb, on_shift_bars, |a, d: i32| a.shift_tab_bars(d));
        on!(app, tb, on_reset_meter, |a| a.reset_tab_meter());
        on!(app, tb, on_save, |a| a.save_tab());
        on!(app, tb, on_toggle_mute, |a, i: i32| a.toggle_tab_mute(i));
        on!(app, tb, on_toggle_solo, |a, i: i32| a.toggle_tab_solo(i));
        on!(app, tb, on_clear_mutes, |a| a.clear_tab_mutes());
        on!(app, s, on_set_theme, |a, i: i32| {
            let names: Vec<String> = a
                .ui()
                .global::<Theme>()
                .get_names()
                .iter()
                .map(|s| s.to_string())
                .collect();
            if let Some(n) = names.get(i as usize) {
                a.settings.theme = n.clone();
                a.ui().global::<Theme>().set_index(i);
                a.sync_prefs();
                a.mark_dirty();
            }
        });

        #[cfg(not(target_os = "android"))]
        on!(app, ui, on_start_drag, |a| {
            a.with_winit(|w| {
                let _ = w.drag_window();
            });
            a.release_pointer();
        });
        on!(app, ui, on_browser_resized, |a, w: f32| {
            a.settings.browser_width = w;
            a.mark_dirty();
        });
        #[cfg(not(target_os = "android"))]
        on!(app, ui, on_start_resize, |a, dir: SharedString| {
            use slint::winit_030::winit::window::ResizeDirection as D;
            let d = match dir.as_str() {
                "n" => D::North,
                "s" => D::South,
                "e" => D::East,
                "w" => D::West,
                "ne" => D::NorthEast,
                "nw" => D::NorthWest,
                "se" => D::SouthEast,
                _ => D::SouthWest,
            };
            a.with_winit(|w| {
                let _ = w.drag_resize_window(d);
            });
            a.release_pointer();
        });
        on!(app, ui, on_minimize_window, |a| a
            .ui()
            .window()
            .set_minimized(true));
        on!(app, ui, on_toggle_maximize, |a| {
            let ui = a.ui();
            let m = !ui.window().is_maximized();
            if m {
                // The size and place to come back to.
                a.remember_window();
            }
            ui.window().set_maximized(m);
            ui.set_window_maximized(m);
            a.settings.maximized = m;
            a.mark_dirty();
        });
        on!(app, ui, on_close_window, |a| {
            a.remember_window();
            let _ = slint::quit_event_loop();
        });
        on!(app, ui, on_zoom_by, |a, d: i32| a.zoom_by(d));
        on!(app, ui, on_rescaled, |a| a.apply_zoom());
        on!(app, ui, on_toggle_fullscreen, |a| {
            let v = !a.settings.fullscreen;
            a.set_fullscreen(v);
        });
        on!(app, ui, on_seek_by, |a, s: i32| {
            let pos = a.position_ms() as i64 + s as i64 * 1000;
            a.seek(pos.max(0) as u64);
        });
        on!(app, ui, on_volume_by, |a, d: f32| {
            let v = a.settings.volume + d;
            a.set_volume(v);
        });

        // Pointer moves and presses, before any element sees them: a panel
        // brought in by hovering goes when the pointer leaves it.
        #[cfg(not(target_os = "android"))]
        {
            use slint::winit_030::winit::event::{ElementState, MouseButton, WindowEvent};
            use slint::winit_030::winit::keyboard::{Key, KeyCode, ModifiersState, PhysicalKey};
            use slint::winit_030::{EventResult, WinitWindowAccessor};
            let weak = ui.as_weak();
            let mut cursor = (0.0f32, 0.0f32);
            let mut modifiers = ModifiersState::empty();
            let mut wheel_zoom = 0.0f32;
            ui.window().on_winit_window_event(move |w, e| {
                // (Slint's scale: the system's times the zoom.)
                let scale = || w.scale_factor();
                if matches!(
                    e,
                    WindowEvent::CursorMoved { .. }
                        | WindowEvent::MouseInput { .. }
                        | WindowEvent::MouseWheel { .. }
                        | WindowEvent::KeyboardInput { .. }
                        | WindowEvent::Touch(_)
                        | WindowEvent::Resized(_)
                        | WindowEvent::Focused(_)
                ) {
                    crate::note_input();
                }
                match e {
                    WindowEvent::CursorMoved { position, .. } => {
                        let s = scale();
                        cursor = (position.x as f32 / s, position.y as f32 / s);
                        CURSOR.with(|c| c.set(cursor));
                        if let Some(ui) = weak.upgrade() {
                            ui.invoke_pointer_moved(cursor.0, cursor.1);
                        }
                    }
                    WindowEvent::MouseInput {
                        state: ElementState::Pressed,
                        button,
                        ..
                    } => {
                        if let Some(ui) = weak.upgrade() {
                            // A mouse: lists no longer scroll by dragging.
                            ui.global::<Theme>().set_finger(false);
                            ui.invoke_pointer_pressed(cursor.0, cursor.1);
                            // Its side buttons: Back and Forward in the
                            // file browser, while that is open.
                            if ui.get_left_pos() > 0.0 {
                                let b = ui.global::<Browser>();
                                match button {
                                    MouseButton::Back => b.invoke_back(),
                                    MouseButton::Forward => b.invoke_forward(),
                                    _ => {}
                                }
                            }
                        }
                    }
                    WindowEvent::MouseWheel { delta, .. } => {
                        if let Some(ui) = weak.upgrade() {
                            ui.global::<Theme>().set_finger(false);
                            if modifiers.control_key() && !modifiers.alt_key() {
                                // Ctrl+wheel zooms, a step per notch (a
                                // touchpad's pixels add up to notches).
                                use slint::winit_030::winit::event::MouseScrollDelta;
                                let y = match delta {
                                    MouseScrollDelta::LineDelta(_, y) => *y,
                                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 50.0,
                                };
                                wheel_zoom += y;
                                let steps = wheel_zoom.trunc();
                                if steps != 0.0 {
                                    wheel_zoom -= steps;
                                    ui.invoke_zoom_by(steps as i32);
                                }
                                return EventResult::PreventDefault;
                            }
                        }
                    }
                    WindowEvent::Touch(t) => {
                        // A touch screen comes as touches, not mouse
                        // presses (winit drops the mouse presses the system
                        // makes of them). While fingers are in use, lists
                        // scroll by dragging, as on a phone. Set before
                        // Slint sees the touch.
                        if let Some(ui) = weak.upgrade() {
                            ui.global::<Theme>().set_finger(true);
                            if t.phase == slint::winit_030::winit::event::TouchPhase::Started {
                                let s = scale();
                                ui.invoke_pointer_pressed(
                                    t.location.x as f32 / s,
                                    t.location.y as f32 / s,
                                );
                            }
                        }
                    }
                    WindowEvent::Moved(_) | WindowEvent::Resized(_) => window::window_changed(),
                    WindowEvent::ScaleFactorChanged { .. } => {
                        // The system's scale changed (another screen, or
                        // its settings): the zoom goes on top once Slint has
                        // taken the new scale.
                        let weak = weak.clone();
                        slint::Timer::single_shot(Duration::ZERO, move || {
                            if let Some(ui) = weak.upgrade() {
                                ui.invoke_rescaled();
                            }
                        });
                    }
                    WindowEvent::ModifiersChanged(m) => modifiers = m.state(),
                    WindowEvent::KeyboardInput { event, .. }
                        if event.state == ElementState::Pressed
                            && modifiers.control_key()
                            && !modifiers.alt_key() =>
                    {
                        // Zoom: Ctrl+plus, Ctrl+minus, Ctrl+0 (here, so
                        // they work whatever has the keyboard focus).
                        let d = match (&event.logical_key, event.physical_key) {
                            (_, PhysicalKey::Code(KeyCode::NumpadAdd)) => Some(1),
                            (_, PhysicalKey::Code(KeyCode::NumpadSubtract)) => Some(-1),
                            (_, PhysicalKey::Code(KeyCode::Numpad0)) => Some(0),
                            (Key::Character(c), _) => match c.as_str() {
                                "+" | "=" => Some(1),
                                "-" | "_" => Some(-1),
                                "0" => Some(0),
                                _ => None,
                            },
                            _ => None,
                        };
                        if let Some(d) = d {
                            if let Some(ui) = weak.upgrade() {
                                ui.invoke_zoom_by(d);
                            }
                            return EventResult::PreventDefault;
                        }
                    }
                    WindowEvent::DroppedFile(path) => {
                        // Files dropped on the window play like files opened
                        // from outside.
                        DROPPED.with(|d| d.borrow_mut().push(path.clone()));
                    }
                    _ => {}
                }
                EventResult::Propagate
            });
        }
        ui.window().on_close_requested({
            let weak = Rc::downgrade(app);
            move || {
                if let Some(app) = weak.upgrade() {
                    if let Ok(mut a) = app.try_borrow_mut() {
                        a.remember_window();
                    }
                }
                slint::CloseRequestResponse::HideWindow
            }
        });
    }

    /// Once the window manager has taken over a move or a resize, the
    /// button's release goes to it, not to us: without one, the element
    /// pressed would keep the pointer and the window would ignore the mouse.
    #[cfg(not(target_os = "android"))]
    fn release_pointer(&self) {
        let (x, y) = CURSOR.with(|c| c.get());
        let position = slint::LogicalPosition::new(x, y);
        let weak = self.ui.clone();
        // After the press being handled now has been delivered.
        slint::Timer::single_shot(Duration::ZERO, move || {
            let Some(ui) = weak.upgrade() else { return };
            let w = ui.window();
            w.dispatch_event(slint::platform::WindowEvent::PointerReleased {
                position,
                button: slint::platform::PointerEventButton::Left,
            });
            w.dispatch_event(slint::platform::WindowEvent::PointerExited);
        });
    }

    #[cfg(not(target_os = "android"))]
    fn with_winit(&self, f: impl FnOnce(&slint::winit_030::winit::window::Window)) {
        use slint::winit_030::WinitWindowAccessor;
        self.ui().window().with_winit_window(f);
    }

    fn init_ui(&mut self) {
        let ui = self.ui();
        ui.global::<Browser>()
            .set_items(ModelRc::from(self.files.clone()));
        let p = ui.global::<Playlist>();
        p.set_rows(ModelRc::from(self.rows.clone()));
        p.set_columns(ModelRc::from(self.columns.clone()));
        p.set_all_columns(ModelRc::from(self.all_columns.clone()));
        let n = ui.global::<Now>();
        n.set_bars(ModelRc::from(self.bars.clone()));
        n.set_peaks(ModelRc::from(self.peaks.clone()));
        n.set_volume(self.settings.volume);
        n.set_speed(self.speed);
        n.set_speed_text(ss(chippy_core::settings::speed_label(self.speed)));
        n.set_pitch(self.pitch);
        n.set_pitch_text(ss(chippy_core::settings::pitch_label(self.pitch)));
        self.apply_pitch_options();
        self.apply_eq();
        n.set_shuffle(self.settings.shuffle);
        n.set_repeat(self.settings.repeat.index());
        self.queue.set_shuffle(self.settings.shuffle);
        let theme = ui.global::<Theme>();
        let idx = theme
            .get_names()
            .iter()
            .position(|n| n == self.settings.theme.as_str())
            .unwrap_or(0);
        theme.set_index(idx as i32);
        // The window comes back as it was (its size and place, maximised or
        // fullscreen) once it is on screen: see `window_tick`. Its size is
        // set before it shows, too: otherwise Slint first sizes it to its
        // preferred size, and that resize could land after ours.
        #[cfg(not(target_os = "android"))]
        ui.window().set_size(slint::LogicalSize::new(
            self.settings.window_width as f32,
            self.settings.window_height as f32,
        ));
        ui.set_fullscreen(self.settings.fullscreen);
        ui.set_hover_left(self.settings.hover_opens_browser);
        ui.set_hover_right(
            self.settings
                .hover_opens_settings
                .unwrap_or(self.settings.hover_opens_browser),
        );
        ui.set_browser_width(self.settings.browser_width);
        ui.global::<About>()
            .set_device(ss(&self.output.device_name));
        ui.global::<About>()
            .set_config_path(ss(chippy_core::settings::Settings::path().to_string_lossy()));
        ui.global::<Prefs>()
            .set_rom_files(ss(chippy_core::roms::settings_text()));
        self.columns_changed();
        self.sync_prefs();
        self.update_now();
    }

    /// Looks for the ROM files again and shows what was found.
    fn sync_roms(&self) {
        let rows: Vec<RomRow> = chippy_core::roms::status(&self.settings.music_dirs)
            .into_iter()
            .map(|r| RomRow {
                name: ss(format!("{} ({})", r.name, r.size)),
                what: ss(r.what),
                status: ss(r.state_text()),
                state: match r.state {
                    RomState::Missing => 0,
                    RomState::Good => 1,
                    RomState::Unknown => 2,
                },
            })
            .collect();
        self.ui()
            .global::<Prefs>()
            .set_roms(ModelRc::new(VecModel::from(rows)));
    }

    fn sync_prefs(&self) {
        // Cheap: a few folder listings. Catches music folders changing.
        self.sync_roms();
        let ui = self.ui();
        let p = ui.global::<Prefs>();
        let s = &self.settings;
        let here = self.node.as_ref().map(Node::vpath);
        let current = here.as_deref().and_then(|h| self.music_dir_of(h));
        let dirs: Vec<MusicDir> = s
            .music_dirs
            .iter()
            .map(|d| MusicDir {
                label: ss(Some(file_name(d))
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| tilde(d))),
                path: ss(tilde(d)),
                remote: smb::is_remote(d),
                home: s.music_dir.as_ref() == Some(d),
                current: current == Some(d.as_path()),
                waiting: false,
                x: 0.0,
                line: 0,
            })
            .collect();
        {
            let mut pills = self.pills.borrow_mut();
            let waiting = match &self.waiting {
                Some(w) => w.pill(),
                None => None,
            };
            let mut dirs = dirs;
            for (i, d) in dirs.iter_mut().enumerate() {
                d.waiting = waiting == Some(i);
            }
            pills.set(dirs);
            p.set_music_dirs(ModelRc::from(pills.model.clone()));
        }
        p.set_browser_dir(ss(here.as_deref().map(tilde).unwrap_or_default()));
        ui.global::<Browser>()
            .set_search_place(ss(self.search_place()));
        p.set_show_all(s.show_all_files);
        p.set_single_click(s.single_click);
        p.set_hover_browser(s.hover_opens_browser);
        p.set_hover_settings(s.hover_opens_settings.unwrap_or(s.hover_opens_browser));
        p.set_folder_playlist(s.open_folder_as_playlist);
        p.set_browser_playlist(s.browser_folder_playlist);
        p.set_restore_session(s.restore_session);
        p.set_keep_formants(s.keep_formants);
        p.set_keep_highs(s.keep_highs);
        p.set_reset_volume(s.reset_volume);
        p.set_start_volume(ss(format!("{}%", (s.start_volume * 100.0).round())));
        p.set_replaygain(s.replaygain.index());
        p.set_embedded_art(s.prefer_embedded_art);
        p.set_usf_hle(s.usf_hle);
        p.set_gme_accuracy(s.gme_accuracy);
        p.set_fullscreen(s.fullscreen);
        p.set_native_wayland(s.native_wayland);
        p.set_single_instance(s.single_instance);
        p.set_default_length(ss(format_ms(s.default_length_s as u64 * 1000)));
        p.set_fade(ss(format!("{} s", s.fade_s)));
        p.set_loops(ss(format!("{}", s.loops)));
        p.set_bars(ss(format!("{}", s.spectrum_bars)));
        self.sync_zoom_pref();
        p.set_soundfont_dir(ss(s
            .soundfont_dir
            .as_ref()
            .map(|d| tilde(d))
            .unwrap_or_default()));
        let names: Vec<SharedString> = self.soundfonts.iter().map(|f| ss(file_name(f))).collect();
        p.set_soundfonts(ModelRc::new(VecModel::from(names)));
        p.set_soundfont(self.soundfont_index().map(|i| i as i32).unwrap_or(-1));
        ui.global::<Now>().set_soundfont(ss(s
            .soundfont
            .as_deref()
            .map(|n| formats::split_name(n).0)
            .unwrap_or("")));
        let theme = ui.global::<Theme>();
        p.set_theme(theme.get_index());
        let b = ui.global::<Browser>();
        b.set_show_all(s.show_all_files);
        b.set_single_click(s.single_click);
        ui.set_hover_left(s.hover_opens_browser);
        ui.set_hover_right(s.hover_opens_settings.unwrap_or(s.hover_opens_browser));
    }

    fn mark_dirty(&mut self) {
        self.settings_dirty.get_or_insert_with(Instant::now);
    }

    fn save_settings(&mut self) {
        self.settings_dirty = None;
        if let Err(e) = self.settings.save() {
            log::warn!("could not save settings: {e}");
        }
    }

    fn mark_session(&mut self) {
        if self.settings.restore_session {
            self.session_dirty.get_or_insert_with(Instant::now);
        }
    }

    fn save_session(&mut self) {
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
    ///
    /// Nothing on a network share is touched, so starting Chippy doesn't
    /// spin up its disks: if any track is on one, the playlist is left
    /// empty, before any file is looked at.
    fn restore_session(&mut self) -> Option<vfs::Location> {
        let session = Session::load()?;
        if session.tracks.iter().any(is_remote_track) {
            return None;
        }
        let mut tracks = Vec::new();
        let mut current = None;
        for (i, t) in session.tracks.into_iter().enumerate() {
            let exists = match &t.loc {
                vfs::Location::Fs(p) => p.is_file(),
                vfs::Location::Archive { archive, .. } => archive.is_file(),
            };
            if !exists {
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

    fn decode_options(&self) -> DecodeOptions {
        self.settings.decode_options(self.output.rate)
    }

    fn set_flag(&mut self, id: &str, v: bool) {
        let s = &mut self.settings;
        match id {
            "show-all" => {
                s.show_all_files = v;
                self.refresh();
            }
            "single-click" => s.single_click = v,
            "hover-browser" => {
                // (The settings' side stays as it was.)
                s.hover_opens_settings.get_or_insert(s.hover_opens_browser);
                s.hover_opens_browser = v;
            }
            "hover-settings" => s.hover_opens_settings = Some(v),
            "folder-playlist" => s.open_folder_as_playlist = v,
            "reset-volume" => s.reset_volume = v,
            "browser-playlist" => s.browser_folder_playlist = v,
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
            "single-instance" => {
                s.single_instance = v;
                self.sync_prefs();
                self.mark_dirty();
                return;
            }
            "native-wayland" => {
                s.native_wayland = v;
                self.sync_prefs();
                self.mark_dirty();
                self.toast("Takes effect when Chippy is next started", false);
                return;
            }
            "fullscreen" => {
                self.set_fullscreen(v);
                return;
            }
            _ => {}
        }
        self.player.send(Cmd::Options(self.decode_options()));
        self.sync_prefs();
        self.mark_dirty();
    }

    fn step(&mut self, id: &str, d: i32) {
        if id == "zoom" {
            self.zoom_by(d);
            return;
        }
        let s = &mut self.settings;
        match id {
            "default-length" => {
                s.default_length_s = (s.default_length_s as i32 + d * 15).clamp(15, 3600) as u32
            }
            "fade" => s.fade_s = (s.fade_s as i32 + d).clamp(0, 30) as u32,
            "loops" => s.loops = (s.loops + d as f32).clamp(1.0, 10.0),
            "start-volume" => {
                let pct = (s.start_volume * 100.0 / 5.0).round() as i32 * 5 + d * 5;
                s.start_volume = pct.clamp(0, 100) as f32 / 100.0;
            }
            "bars" => {
                s.spectrum_bars = (s.spectrum_bars as i32 + d * 4).clamp(8, 96) as u32;
                let n = s.spectrum_bars as usize;
                self.spectrum = Spectrum::new(n);
                self.bars.set_vec(vec![0.0; n]);
                self.peaks.set_vec(vec![0.0; n]);
            }
            _ => {}
        }
        self.player.send(Cmd::Options(self.decode_options()));
        self.sync_prefs();
        self.mark_dirty();
    }

    fn set_fullscreen(&mut self, fs: bool) {
        let ui = self.ui();
        if fs {
            self.remember_window();
            ui.window().set_fullscreen(true);
        } else {
            let w = ui.window();
            w.set_fullscreen(false);
            if self.settings.maximized {
                w.set_maximized(true);
                ui.set_window_maximized(true);
            } else {
                w.set_size(self.normal_size());
                #[cfg(not(target_os = "android"))]
                if let Some((x, y)) = self.saved_place() {
                    w.set_position(slint::PhysicalPosition::new(x, y));
                }
            }
        }
        self.settings.fullscreen = fs;
        ui.set_fullscreen(fs);
        self.sync_prefs();
        self.mark_dirty();
    }

    fn remember_window(&mut self) {
        let ui = self.ui();
        let w = ui.window();
        if !self.settings.fullscreen && !w.is_fullscreen() && !w.is_minimized() {
            self.settings.maximized = w.is_maximized();
            if !w.is_maximized() {
                let size = w.size().to_logical(self.system_scale());
                self.settings.window_width = size.width.round() as u32;
                self.settings.window_height = size.height.round() as u32;
                // Wayland does not tell where windows are (it reads 0, 0).
                let p = w.position();
                if !cfg!(target_os = "android") && (p.x != 0 || p.y != 0) {
                    self.settings.window_x = Some(p.x);
                    self.settings.window_y = Some(p.y);
                }
            }
        }
    }

    pub fn shutdown(&mut self) {
        self.settings.volume = self.settings.volume.clamp(0.0, 1.0);
        self.save_settings();
        self.save_session();
        self.player.send(Cmd::Stop);
    }

    fn toast(&mut self, text: &str, error: bool) {
        let ui = self.ui();
        ui.set_toast(ss(text));
        ui.set_toast_error(error);
        self.toast_until =
            Some(Instant::now() + Duration::from_millis(if error { 5000 } else { 2500 }));
    }

    // ----------------------------------------------------------------- MIDI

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
        // The one chosen is gone (or none was): take the first.
        if self.soundfont_index().is_none() {
            self.settings.soundfont = self.soundfonts.first().map(|p| file_name(p));
        }
        self.sync_prefs();
    }

    fn soundfont_index(&self) -> Option<usize> {
        let name = self.settings.soundfont.as_deref()?;
        self.soundfonts.iter().position(|p| file_name(p) == name)
    }

    fn set_soundfont_dir(&mut self, dir: PathBuf) {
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

    fn pick_replaygain(&mut self, i: i32) {
        self.settings.replaygain = Mode::from_index(i);
        self.player.send(Cmd::ReplayGain(self.settings.replaygain));
        self.sync_prefs();
        self.mark_dirty();
    }

    fn pick_soundfont(&mut self, i: i32) {
        let Some(p) = self.soundfonts.get(i.max(0) as usize) else {
            return;
        };
        self.settings.soundfont = Some(file_name(p));
        self.mark_dirty();
        self.sync_prefs();
        self.load_soundfont();
    }

    fn cycle_soundfont(&mut self, d: i32) {
        let n = self.soundfonts.len() as i32;
        // Only the built-in one: nothing to step to.
        if n <= 1 {
            self.toast(
                "Only the built-in sound: choose a folder of SoundFonts in Settings, under MIDI",
                false,
            );
            return;
        }
        let i = self
            .soundfont_index()
            .map(|i| i as i32)
            .unwrap_or(-d.signum());
        self.pick_soundfont((i + d).rem_euclid(n));
        let name = self.settings.soundfont.clone().unwrap_or_default();
        self.toast(
            &format!("SoundFont: {}", formats::split_name(&name).0),
            false,
        );
    }

    /// Loads the chosen SoundFont in the background and hands it to the
    /// MIDI player, which switches to it even in the middle of a song.
    fn load_soundfont(&mut self) {
        let id = self.font_request.fetch_add(1, Ordering::SeqCst) + 1;
        let Some(path) = self.soundfont_index().map(|i| self.soundfonts[i].clone()) else {
            midi::set_soundfont(None, None);
            self.ui()
                .global::<Prefs>()
                .set_soundfont_status(SharedString::new());
            return;
        };
        if let Some(i) = self.font_cache.iter().position(|(p, _)| *p == path) {
            let entry = self.font_cache.remove(i);
            midi::set_soundfont(Some(entry.1.clone()), Some(&path));
            self.font_cache.push(entry);
            self.ui()
                .global::<Prefs>()
                .set_soundfont_status(SharedString::new());
            return;
        }
        midi::soundfont_loading();
        self.ui()
            .global::<Prefs>()
            .set_soundfont_status(ss(format!("Loading {}…", file_name(&path))));
        let (tx, latest) = (self.font_tx.clone(), self.font_request.clone());
        std::thread::Builder::new()
            .name("soundfont".into())
            .spawn(move || {
                crate::background_thread();
                let result = midi::load_soundfont(&path).map_err(|e| format!("{e:#}"));
                // Only the last SoundFont asked for plays.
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
        let ui = self.ui();
        let p = ui.global::<Prefs>();
        match f.result {
            Ok(font) => {
                self.font_cache.retain(|(p, _)| *p != f.path);
                self.font_cache.push((f.path, font));
                // Large SoundFonts take a lot of memory: keep a few.
                if self.font_cache.len() > 3 {
                    self.font_cache.remove(0);
                }
                p.set_soundfont_status(SharedString::new());
            }
            Err(e) => {
                p.set_soundfont_status(ss(&e));
                self.toast(&e, true);
            }
        }
    }

    // -------------------------------------------------------- file browser

    /// Offers how the path being typed can be finished.
    fn suggest(&mut self, typed: &str) {
        self.suggested += 1;
        let (asked, typed) = (self.suggested, typed.to_string());
        let (all, opts) = (self.settings.show_all_files, self.decode_options());
        // (A share can take a while to answer.)
        let tx = self.suggest_tx.clone();
        std::thread::spawn(move || {
            let found = complete::completions(&typed, home().as_deref(), all, &opts, 8);
            let _ = tx.send((asked, found));
        });
    }

    fn home_dir(&self) -> PathBuf {
        self.settings
            .music_dir
            .clone()
            .filter(|d| smb::is_url(d) || d.is_dir())
            .or_else(home)
            .unwrap_or_else(|| PathBuf::from(std::path::MAIN_SEPARATOR_STR))
    }

    /// Shows the folder a file is in, with the file selected. Returns
    /// false when it cannot.
    fn show_file(&mut self, loc: &vfs::Location) -> bool {
        if !self.navigate(&loc.parent_node().vpath(), true) {
            return false;
        }
        let file = loc.vpath();
        if let Some(i) = self
            .shown
            .iter()
            .position(|&j| self.entries[j].vpath == file)
        {
            self.select_file(i as i32);
        }
        true
    }

    /// The music folder a path is in (the deepest, should they nest).
    fn music_dir_of(&self, p: &Path) -> Option<&Path> {
        // Shares compare by URL: their local folder may move.
        let key = |p: &Path| {
            smb::url_of(p)
                .map(PathBuf::from)
                .unwrap_or_else(|| p.to_path_buf())
        };
        let p = key(p);
        self.settings
            .music_dirs
            .iter()
            .filter(|d| p.starts_with(key(d)))
            .max_by_key(|d| d.components().count())
            .map(PathBuf::as_path)
    }

    /// The name of what a search looks through: the archive one is inside
    /// of, else the music folder shown ("": the folder shown is in none, so
    /// only below it).
    fn search_place(&self) -> String {
        if let Some(a) = self.node.as_ref().and_then(vfs::archive_of) {
            return file_name(a);
        }
        self.node
            .as_ref()
            .and_then(|n| self.music_dir_of(&n.vpath()))
            .map(|d| {
                Some(file_name(d))
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| tilde(d))
            })
            .unwrap_or_default()
    }

    fn add_music_dir(&mut self, p: PathBuf) {
        // A network share is kept as its smb:// URL (also one picked or
        // browsed to in its mount), and mounted to check it.
        let p = if smb::is_url(&p) {
            p
        } else {
            smb::url_of(&p).map(PathBuf::from).unwrap_or(p)
        };
        if smb::is_url(&p) {
            match smb::local(&p) {
                Ok(l) if l.is_dir() => {}
                Ok(_) => {
                    self.toast(&format!("{} is not a folder", tilde(&p)), true);
                    return;
                }
                Err(e) => {
                    self.toast(&format!("{e:#}"), true);
                    return;
                }
            }
        } else if !p.is_dir() {
            self.toast(&format!("{} is not a folder", tilde(&p)), true);
            return;
        }
        if self.settings.music_dirs.contains(&p) {
            self.toast(&format!("{} is already a music folder", tilde(&p)), false);
            return;
        }
        self.settings.music_dirs.push(p);
        if self.settings.music_dir.is_none() {
            self.settings.music_dir = self.settings.music_dirs.first().cloned();
        }
        self.mark_dirty();
        self.sync_prefs();
        self.toast("Music folder added", false);
    }

    fn remove_music_dir(&mut self, i: i32) {
        if i < 0 || i as usize >= self.settings.music_dirs.len() {
            return;
        }
        let d = self.settings.music_dirs.remove(i as usize);
        self.dir_places.remove(&d);
        if self.settings.music_dir.as_ref() == Some(&d) {
            self.settings.music_dir = self.settings.music_dirs.first().cloned();
        }
        self.mark_dirty();
        self.sync_prefs();
    }

    /// Moves music folder `i` `d` places along the list (up if negative).
    fn move_music_dir(&mut self, i: i32, d: i32) {
        if chippy_core::settings::move_item(&mut self.settings.music_dirs, i, d) {
            self.mark_dirty();
            self.sync_prefs();
        }
    }

    /// Switches the browser to a music folder: back to where it was in it,
    /// or to its top if it is there already.
    fn go_music_dir(&mut self, i: i32) {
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
        if !self.navigate(&target, true) && target != d {
            self.navigate(&d, true);
        }
    }

    /// Shows a virtual path in the browser. Returns false when it cannot.
    /// A folder on a network share, asked for by the person, is listed in
    /// the background (see waiting.rs): false until it comes in.
    fn navigate(&mut self, vpath: &Path, push: bool) -> bool {
        let (node, entries) = match self.listing(vpath) {
            None => return false,
            Some(Ok(l)) => l,
            Some(Err(e)) => {
                self.set_status(&e, true);
                return false;
            }
        };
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
        smb::opened(&vp);
        self.found_open = None;
        self.node = Some(node);
        self.entries = entries;
        self.filter.clear();
        self.end_search();
        let ui = self.ui();
        let b = ui.global::<Browser>();
        b.set_filter(SharedString::new());
        b.set_search(SharedString::new());
        b.set_folder_serial(b.get_folder_serial() + 1);
        self.apply_filter();
        // Coming up out of a folder: select the folder we left.
        let sel = came_from
            .and_then(|from| {
                self.shown
                    .iter()
                    .position(|&i| from.starts_with(&self.entries[i].vpath))
            })
            .map(|i| i as i32)
            .unwrap_or(-1);
        self.select_file(sel);
        self.sync_prefs();
        true
    }

    fn refresh(&mut self) {
        if self.in_results {
            self.start_search();
            return;
        }
        if let Some(n) = self.node.clone() {
            let sel = self.ui().global::<Browser>().get_selected();
            let filter = self.filter.clone();
            if self.navigate(&n.vpath(), false) {
                if !filter.is_empty() {
                    self.filter = filter.clone();
                    self.ui().global::<Browser>().set_filter(ss(&filter));
                    self.apply_filter();
                }
                self.select_file(sel.min(self.shown.len() as i32 - 1));
            }
        }
    }

    fn go_up(&mut self) {
        if let Some(p) = self.node.as_ref().and_then(Node::parent) {
            self.navigate(&p.vpath(), true);
        }
    }

    fn go_history(&mut self, d: i32) {
        let pos = self.hist_pos as i32 + d;
        if pos < 0 || pos as usize >= self.history.len() {
            return;
        }
        let p = self.history[pos as usize].clone();
        if self.navigate(&p, false) {
            self.hist_pos = pos as usize;
            self.update_nav_buttons();
        }
    }

    fn update_nav_buttons(&self) {
        let ui = self.ui();
        let b = ui.global::<Browser>();
        b.set_can_back(self.hist_pos > 0);
        b.set_can_forward(self.hist_pos + 1 < self.history.len());
        b.set_can_up(self.node.as_ref().and_then(Node::parent).is_some());
    }

    fn set_status(&self, text: &str, error: bool) {
        let ui = self.ui();
        let b = ui.global::<Browser>();
        b.set_status(ss(text));
        b.set_status_error(error);
    }

    fn apply_filter(&mut self) {
        self.relist(false);
    }

    /// Lists the entries that pass the filter; `keep_selection` while
    /// search results come in.
    fn relist(&mut self, keep_selection: bool) {
        self.shown = (0..self.entries.len())
            .filter(|&i| vfs::matches_filter(&self.entries[i].name, &self.filter))
            .collect();
        self.rebuild_files();
        let ui = self.ui();
        let b = ui.global::<Browser>();
        if keep_selection {
            self.file_sel.limit(self.shown.len());
            self.push_file_sel();
        } else {
            self.select_file(if self.filter.is_empty() || self.shown.is_empty() {
                -1
            } else {
                0
            });
        }
        if let Some(n) = &self.node {
            let vp = n.vpath();
            b.set_path(ss(tilde(&vp)));
            b.set_remote(smb::is_remote(&vp));
            b.set_title(ss(n.display_name()));
            let crumbs: Vec<Crumb> = crumbs(&vp)
                .into_iter()
                .map(|(label, path, sep)| Crumb {
                    label: ss(label),
                    path: ss(path.to_string_lossy()),
                    sep,
                })
                .collect();
            b.set_crumbs(ModelRc::new(VecModel::from(crumbs)));
        }
        self.update_nav_buttons();
        let (mut dirs, mut files, mut tracks) = (0, 0, 0);
        for &i in &self.shown {
            match self.entries[i].kind {
                EntryKind::Dir | EntryKind::Archive | EntryKind::Playlist => dirs += 1,
                EntryKind::Track => tracks += 1,
                _ => files += 1,
            }
        }
        let mut parts = Vec::new();
        let plural =
            |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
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
        self.set_status(&status, false);
    }

    // ------------------------------------------------------------ search

    /// Ctrl+F: the home folder, ready for a search of it.
    fn find(&mut self) {
        self.found_open = None;
        self.ui()
            .global::<Browser>()
            .set_search(SharedString::new());
        self.set_search("");
        let h = self.home_dir();
        self.go_keeping_search(h, None);
    }

    /// Shows folder `dir`, with `file` selected. What is typed in the search
    /// box while a share answers stays.
    fn go_keeping_search(&mut self, dir: PathBuf, file: Option<PathBuf>) {
        self.user_nav(WaitOn::Bar, move |a| {
            let typed = a.ui().global::<Browser>().get_search();
            if !a.navigate(&dir, true) {
                return;
            }
            let at = |f: &PathBuf| a.shown.iter().position(|&j| a.entries[j].vpath == *f);
            if let Some(i) = file.as_ref().and_then(at) {
                a.select_file(i as i32);
            }
            if !typed.is_empty() {
                a.ui().global::<Browser>().set_search(typed.clone());
                a.set_search(&typed);
            }
        });
    }

    fn set_search(&mut self, text: &str) {
        self.search = text.to_string();
        if text.trim().is_empty() {
            let was = self.in_results;
            self.end_search();
            if let Some(file) = self.found_open.take() {
                if let Some(dir) = file.parent() {
                    self.go_keeping_search(dir.to_path_buf(), Some(file.clone()));
                    return;
                }
            }
            if was {
                // Back to the folder, keeping the filter.
                if let Some(n) = &self.node {
                    if let Ok(e) =
                        vfs::list(n, self.settings.show_all_files, &self.decode_options())
                    {
                        self.entries = e;
                    }
                }
                self.apply_filter();
            }
        } else {
            self.search_due = Some(Instant::now() + Duration::from_millis(300));
        }
    }

    /// Stops any search; the listing is left as it is.
    fn end_search(&mut self) {
        self.search_gen.fetch_add(1, Ordering::SeqCst);
        self.search_due = None;
        self.searching = false;
        self.in_results = false;
        let ui = self.ui();
        let b = ui.global::<Browser>();
        b.set_searching(false);
        b.set_in_results(false);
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
        let ui = self.ui();
        let b = ui.global::<Browser>();
        b.set_in_results(true);
        b.set_searching(true);
        b.set_folder_serial(b.get_folder_serial() + 1);
        self.apply_filter();
        let (tx, current, show_all) = (
            self.search_tx.clone(),
            self.search_gen.clone(),
            self.settings.show_all_files,
        );
        std::thread::spawn(move || {
            crate::background_thread();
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

    /// Takes in what the search found since the last tick.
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
                None => {
                    self.searching = false;
                    self.ui().global::<Browser>().set_searching(false);
                }
            }
        }
        if changed {
            self.relist(true);
        }
    }

    fn current_track(&self) -> Option<&TrackRef> {
        self.queue
            .current
            .and_then(|c| self.queue.items.get(c))
            .map(|i| &i.track)
    }

    fn rebuild_files(&mut self) {
        let playing = self.current_track().cloned();
        let top = self.search_top.clone();
        let items: Vec<FileItem> = self
            .shown
            .iter()
            .map(|&i| {
                let e = &self.entries[i];
                let (stem, ext) = match e.kind {
                    EntryKind::Dir | EntryKind::Track => (e.name.as_str(), ""),
                    _ => formats::split_name(&e.name),
                };
                let kind = match e.kind {
                    EntryKind::Dir => 0,
                    EntryKind::Archive => 1,
                    EntryKind::Audio if e.may_hold_tracks => 3,
                    EntryKind::Audio => 2,
                    EntryKind::Track => 4,
                    EntryKind::Image => 5,
                    EntryKind::Other => 6,
                    EntryKind::Playlist => 7,
                };
                let detail = match e.kind {
                    // Search results: the folder each was found in.
                    _ if self.in_results => found_in(Some(&top), &e.vpath),
                    EntryKind::Track => e.length_ms.map(format_ms).unwrap_or_default(),
                    EntryKind::Image | EntryKind::Other => human_size(e.size),
                    _ => String::new(),
                };
                let is_playing = playing.as_ref().is_some_and(|p| {
                    e.track
                        .as_ref()
                        .is_some_and(|t| t.loc == p.loc && (t.sub.is_none() || t.sub == p.sub))
                });
                FileItem {
                    stem: ss(stem),
                    ext: ss(ext),
                    kind,
                    detail: ss(detail),
                    playing: is_playing,
                    picked: false,
                    waiting: (is_playing && self.load_slow)
                        || self.waiting_row() == Some(e.vpath.as_path()),
                }
            })
            .collect();
        let mut items = items;
        for (i, it) in items.iter_mut().enumerate() {
            it.picked = self.file_sel.contains(i);
        }
        self.files.set_vec(items);
    }

    fn activate(&mut self, shown_index: usize) {
        let Some(&i) = self.shown.get(shown_index) else {
            return;
        };
        // What it opens from a network share may come in the background:
        // then this is done again, for the same entry. (A multi-track
        // file's tracks share its path: the track tells them apart.)
        let vpath = self.entries[i].vpath.clone();
        let again = (vpath.clone(), self.entries[i].track.clone());
        self.user_nav(WaitOn::Row(vpath), move |a| {
            if let Some(i) = a
                .entries
                .iter()
                .position(|e| e.vpath == again.0 && e.track == again.1)
            {
                a.open_entry(i);
            }
        });
    }

    fn open_entry(&mut self, i: usize) {
        let e = self.entries[i].clone();
        match e.kind {
            EntryKind::Dir | EntryKind::Archive => {
                self.navigate(&e.vpath, true);
            }
            EntryKind::Playlist => self.open_playlist(&e.vpath),
            EntryKind::Audio => {
                if e.may_hold_tracks {
                    let loc = &e.track.as_ref().unwrap().loc;
                    match self.track_count(&e.vpath, loc) {
                        None => return,
                        Some(Ok(n)) if n > 1 => {
                            self.navigate(&e.vpath, true);
                            return;
                        }
                        Some(Ok(_)) => {}
                        Some(Err(err)) => {
                            self.toast(&format!("Cannot open {}: {err}", e.name), true);
                            return;
                        }
                    }
                }
                self.play_from_listing(i, self.settings.browser_folder_playlist);
            }
            EntryKind::Track => self.play_from_listing(i, self.settings.browser_folder_playlist),
            EntryKind::Image | EntryKind::Other => {
                self.toast(&e.not_playable_text(), true);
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
        if self.in_results {
            let e = &self.entries[i];
            let folder = e
                .vpath
                .parent()
                .and_then(|p| vfs::resolve(p).ok())
                .and_then(|n| vfs::list(&n, false, &self.decode_options()).ok());
            if let Some(list) = folder {
                let opts = self.decode_options();
                let tracks: Vec<TrackRef> = list
                    .iter()
                    .filter(|x| {
                        x.kind.is_playable() && (x.track == e.track || x.plays_with_folder(&opts))
                    })
                    .filter_map(|x| x.track.clone())
                    .collect();
                if let Some(current) = tracks.iter().position(|t| Some(t) == e.track.as_ref()) {
                    self.set_queue(tracks, Some(current));
                    self.play_index(current);
                    return;
                }
            }
        }
        // In a folder, files holding several tracks stay out of the
        // playlist unless chosen; a playlist's or a file's tracks all play.
        let in_folder = !matches!(self.node, Some(Node::Tracks(_)));
        let opts = self.decode_options();
        let mut tracks = Vec::new();
        let mut current = 0;
        for (j, e) in self.entries.iter().enumerate() {
            let joins =
                e.kind.is_playable() && (j == i || !in_folder || e.plays_with_folder(&opts));
            if let (true, Some(t)) = (joins, &e.track) {
                if j == i {
                    current = tracks.len();
                }
                tracks.push(t.clone());
            }
        }
        self.set_queue(tracks, Some(current));
        self.play_index(current);
    }

    /// Adds row `shown_index` of the listing to the playlist: every row
    /// picked, if it is one of them.
    fn add_picked(&mut self, shown_index: usize) {
        let rows = if self.file_sel.contains(shown_index) {
            self.file_sel.rows()
        } else {
            vec![shown_index]
        };
        let tracks: Vec<TrackRef> = rows.iter().flat_map(|&r| self.tracks_of(r)).collect();
        if tracks.is_empty() {
            self.toast("Nothing to add", true);
            return;
        }
        let n = tracks.len();
        let start = self.queue.len();
        self.queue.append(tracks);
        self.rebuild_rows();
        self.load_meta_from(start);
        self.toast(
            &format!("Added {n} {}", if n == 1 { "track" } else { "tracks" }),
            false,
        );
    }

    /// Opens the export dialog for row `shown_index` of the listing (all
    /// the rows picked, when it is one of them): a folder's music, below it
    /// too, a game's songs, a music file.
    fn export_picked(&mut self, shown_index: usize) {
        let rows = if self.file_sel.contains(shown_index) {
            self.file_sel.rows()
        } else {
            vec![shown_index]
        };
        let opts = self.decode_options();
        let mut tracks: Vec<TrackRef> = Vec::new();
        for &r in &rows {
            let Some(&i) = self.shown.get(r) else {
                continue;
            };
            let left = EXPORT_MAX.saturating_sub(tracks.len());
            tracks.extend(vfs::tracks_for_export(&self.entries[i], &opts, left));
        }
        let name = match &rows[..] {
            [r] => self
                .shown
                .get(*r)
                .map(|&i| self.entries[i].name.clone())
                .unwrap_or_default(),
            _ => format!("{} picked", rows.len()),
        };
        if tracks.len() >= EXPORT_MAX {
            self.toast(
                &format!("Only the first {EXPORT_MAX} tracks are exported"),
                true,
            );
        }
        self.open_export_tracks(tracks, &name);
    }

    /// Opens row `shown_index` of the listing; when it is one of several
    /// rows picked, plays them all (folders with their music), as the
    /// playlist.
    fn activate_picked(&mut self, shown_index: usize) {
        if self.file_sel.len() < 2 || !self.file_sel.contains(shown_index) {
            self.activate(shown_index);
            return;
        }
        let rows = self.file_sel.rows();
        let tracks: Vec<TrackRef> = rows.iter().flat_map(|&r| self.tracks_of(r)).collect();
        if tracks.is_empty() {
            self.toast("Nothing to play there", true);
            return;
        }
        self.set_queue(tracks, Some(0));
        self.play_index(0);
    }

    /// What row `shown_index` of the listing adds to the playlist: a music
    /// file or track; the music of a folder, archive or playlist.
    fn tracks_of(&self, shown_index: usize) -> Vec<TrackRef> {
        let Some(&i) = self.shown.get(shown_index) else {
            return Vec::new();
        };
        let e = self.entries[i].clone();
        match e.kind {
            EntryKind::Audio | EntryKind::Track => e.track.into_iter().collect(),
            // A folder's files holding several tracks (or none), and its
            // CD images and game ROMs, stay out, as when playing a folder;
            // a playlist's tracks all go in.
            EntryKind::Dir | EntryKind::Archive | EntryKind::Playlist => vfs::resolve(&e.vpath)
                .and_then(|n| vfs::list(&n, false, &self.decode_options()))
                .map(|l| {
                    let opts = self.decode_options();
                    let whole = e.kind == EntryKind::Playlist;
                    l.into_iter()
                        .filter(|x| x.kind.is_playable() && (whole || x.plays_with_folder(&opts)))
                        .filter_map(|x| x.track)
                        .collect()
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    /// Picks row `i` of the listing alone (none, for -1).
    fn select_file(&mut self, i: i32) {
        self.file_sel
            .one((i >= 0 && (i as usize) < self.shown.len()).then_some(i as usize));
        self.push_file_sel();
    }

    /// Shows which rows of the listing are picked.
    fn push_file_sel(&mut self) {
        self.file_sel.limit(self.shown.len());
        for i in 0..self.files.row_count() {
            let Some(mut it) = self.files.row_data(i) else {
                continue;
            };
            let picked = self.file_sel.contains(i);
            if it.picked != picked {
                it.picked = picked;
                self.files.set_row_data(i, it);
            }
        }
        let ui = self.ui();
        let b = ui.global::<Browser>();
        b.set_selected(self.file_sel.cursor().map(|c| c as i32).unwrap_or(-1));
        b.set_picked_count(self.file_sel.len() as i32);
    }

    /// Shows which rows of the playlist are picked.
    fn push_row_sel(&mut self) {
        self.row_sel.limit(self.queue.len());
        for i in 0..self.rows.row_count() {
            let Some(mut it) = self.rows.row_data(i) else {
                continue;
            };
            let picked = self.row_sel.contains(i);
            if it.picked != picked {
                it.picked = picked;
                self.rows.set_row_data(i, it);
            }
        }
        let ui = self.ui();
        let p = ui.global::<Playlist>();
        p.set_selected(self.row_sel.cursor().map(|c| c as i32).unwrap_or(-1));
        p.set_picked_count(self.row_sel.len() as i32);
    }

    /// Shows a playlist's tracks in the browser and plays them all, from
    /// the first.
    fn open_playlist(&mut self, vpath: &Path) {
        if self.navigate(vpath, true) {
            if let Some(i) = self.entries.iter().position(|e| e.kind.is_playable()) {
                self.play_from_listing(i, true);
            }
        }
    }

    /// Plays a file given from outside (command line, drag and drop).
    pub fn open_external(&mut self, path: &Path) {
        let path = std::fs::canonicalize(path)
            .map(crate::desktop::plain_path)
            .unwrap_or_else(|_| path.to_path_buf());
        let node = match vfs::resolve(&path) {
            Ok(n) => n,
            Err(e) => {
                self.toast(&format!("{e:#}"), true);
                return;
            }
        };
        match node {
            Node::Dir(_) | Node::ArchiveDir { .. } => {
                self.navigate(&path, true);
            }
            Node::Tracks(loc) if loc.kind() == formats::FileKind::Playlist => {
                self.stems.reset();
                self.open_playlist(&path);
            }
            Node::Tracks(loc) => {
                self.stems.reset();
                let is_multi = decode::track_list(&loc, &self.decode_options())
                    .map(|t| t.len() > 1)
                    .unwrap_or(false);
                if is_multi {
                    // A multi-track file: queue its tracks.
                    if self.navigate(&path, true) {
                        self.play_from_listing(
                            self.entries
                                .iter()
                                .position(|e| e.kind.is_playable())
                                .unwrap_or(0),
                            true,
                        );
                    }
                    return;
                }
                if self.settings.open_folder_as_playlist {
                    let parent = loc.parent_node().vpath();
                    if self.navigate(&parent, true) {
                        if let Some(i) = self
                            .entries
                            .iter()
                            .position(|e| e.track.as_ref().is_some_and(|t| t.loc == loc))
                        {
                            self.play_from_listing(i, true);
                            return;
                        }
                    }
                }
                self.set_queue(vec![TrackRef::file(loc)], Some(0));
                self.play_index(0);
            }
        }
    }

    // ------------------------------------------------------ web addresses

    /// Downloads the file at a web address, or what the page there plays,
    /// to play it once it is here. A download still going on is called off.
    fn open_url(&mut self, address: &str) {
        let keep = self.queue.items.iter().map(|i| i.track.loc.vpath());
        let cookies = self.cookies.as_ref().map(std::fs::read);
        let started = match cookies.transpose() {
            Ok(c) => {
                let c = c.map(|c| String::from_utf8_lossy(&c).into_owned());
                remote::Fetch::start(address, c.as_deref(), keep.collect())
            }
            Err(e) => Err(anyhow::anyhow!("Cannot read the cookies.txt: {e}")),
        };
        match started {
            Ok(f) => {
                self.remote = Some(f);
                // The player shows how it is getting on.
                self.ui().invoke_close_left();
            }
            Err(e) => self.toast(&format!("{e:#}"), true),
        }
        self.show_download();
    }

    fn set_cookies(&mut self, file: Option<PathBuf>) {
        let name = file.as_ref().and_then(|f| f.file_name());
        let name = name.map(|n| n.to_string_lossy().into_owned());
        let ui = self.ui();
        ui.global::<Browser>()
            .set_cookies(ss(name.unwrap_or_default()));
        self.cookies = file;
    }

    /// Shows how the download goes, if there is one.
    fn show_download(&self) {
        let text = self.remote.as_ref().map(|f| match f.progress() {
            Some(p) => format!("{} · {}%", f.stage(), (p * 100.0) as u32),
            None => format!("{}…", f.stage()),
        });
        let ui = self.ui();
        ui.global::<Browser>()
            .set_downloading(ss(text.unwrap_or_default()));
    }

    fn remote_tick(&mut self) {
        // (An export may still have to read them.)
        if self.export.cancel.is_none() {
            let playlist = self.queue.items.iter().map(|i| &i.track.loc);
            remote::release(playlist, self.node.as_ref());
        }
        let Some(f) = &self.remote else { return };
        let finished = f.finished();
        if let Some(result) = finished {
            self.remote = None;
            match result {
                Ok(loc) => {
                    self.open_download(loc);
                    self.set_cookies(None);
                    let ui = self.ui();
                    let b = ui.global::<Browser>();
                    b.set_url_opened(b.get_url_opened() + 1);
                }
                Err(e) => self.toast(&format!("{e:#}"), true),
            }
        }
        self.show_download();
    }

    /// Plays a downloaded file on its own; an archive or a file of several
    /// tracks opens in the browser as any other does.
    fn open_download(&mut self, loc: vfs::Location) {
        let single = matches!(loc.kind(), formats::FileKind::Audio(_))
            && !decode::track_list(&loc, &self.decode_options()).is_ok_and(|t| t.len() > 1);
        if single {
            self.set_queue(vec![TrackRef::file(loc)], Some(0));
            self.play_index(0);
        } else {
            self.open_external(&loc.vpath());
            self.ui().invoke_open_left();
        }
    }

    fn reveal(&mut self, i: i32) {
        let Some(item) = self.queue.items.get(i.max(0) as usize) else {
            return;
        };
        let loc = item.track.loc.clone();
        let sub = item.track.sub;
        let target = if sub.is_some() {
            loc.vpath()
        } else {
            loc.parent_node().vpath()
        };
        if self.navigate(&target, true) {
            if let Some(pos) = self.shown.iter().position(|&j| {
                self.entries[j]
                    .track
                    .as_ref()
                    .is_some_and(|t| t.loc == loc && (sub.is_none() || t.sub == sub))
            }) {
                self.select_file(pos as i32);
            }
            self.ui().invoke_open_left();
        }
    }

    // ------------------------------------------------------------ playlist

    fn set_queue(&mut self, tracks: Vec<TrackRef>, current: Option<usize>) {
        let now = self.queue.items.iter().map(|i| &i.track);
        self.stems
            .new_playlist(now, current.and_then(|c| tracks.get(c)));
        self.queue.replace(tracks, current);
        self.row_sel.clear();
        self.queue.set_shuffle(self.settings.shuffle);
        self.queue_gen += 1;
        self.rebuild_rows();
        self.load_meta_from(0);
    }

    /// Reads tags for the playlist from `start` on, in the background;
    /// cached tags are filled in at once.
    fn load_meta_from(&mut self, start: usize) {
        let mut todo = Vec::new();
        for i in start..self.queue.len() {
            let t = self.queue.items[i].track.clone();
            if let Some(m) = self.meta_cache.get(&t) {
                self.queue.items[i].meta = Some(m.clone());
                self.update_row(i);
            } else {
                todo.push((i, t));
            }
        }
        if todo.is_empty() {
            self.update_summary();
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
                crate::background_thread();
                for (i, t) in todo {
                    // A decoder bug on one file must not leave the rest of
                    // the playlist without tags.
                    let m = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        meta::read(&t, &opts)
                    }))
                    .unwrap_or_else(|_| {
                        let mut m = meta::TrackMeta::default();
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

    fn row_for(&self, i: usize) -> PlRow {
        let item = &self.queue.items[i];
        let cells: Vec<SharedString> = self
            .settings
            .columns
            .iter()
            .filter(|c| c.visible)
            .map(|c| match &item.meta {
                Some(m) => ss(m.column(&c.id)),
                None if c.id == "title" => ss(item.track.loc.name()),
                None => SharedString::new(),
            })
            .collect();
        let (title, detail) = match &item.meta {
            Some(m) => {
                let detail: Vec<String> = [m.column("artist"), m.column("length")]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect();
                let title = Some(m.column("title"))
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| item.track.loc.name());
                (ss(title), ss(detail.join(" · ")))
            }
            None => (ss(item.track.loc.name()), SharedString::new()),
        };
        PlRow {
            cells: ModelRc::new(VecModel::from(cells)),
            playing: self.queue.current == Some(i),
            pending: item.meta.is_none(),
            picked: self.row_sel.contains(i),
            title,
            detail,
        }
    }

    fn rebuild_rows(&mut self) {
        self.mark_session();
        self.row_sel.limit(self.queue.len());
        let rows: Vec<PlRow> = (0..self.queue.len()).map(|i| self.row_for(i)).collect();
        self.wanted_widths = self
            .columns
            .iter()
            .map(|c| self.measure.header(&c.title))
            .collect();
        for r in &rows {
            widen(&mut self.wanted_widths, &self.measure, r);
        }
        self.rows.set_vec(rows);
        self.fit_columns();
        self.push_row_sel();
        let ui = self.ui();
        let p = ui.global::<Playlist>();
        p.set_playing(self.queue.current.map(|c| c as i32).unwrap_or(-1));
        self.update_summary();
        // What comes next may have changed.
        self.update_now();
    }

    fn update_row(&mut self, i: usize) {
        if i < self.rows.row_count() {
            let row = self.row_for(i);
            let wider = widen(&mut self.wanted_widths, &self.measure, &row);
            self.rows.set_row_data(i, row);
            if wider {
                self.fit_columns();
            }
        }
    }

    /// Gives the columns the widths their text needs, when they are
    /// automatic.
    fn fit_columns(&mut self) {
        if !self.settings.auto_columns
            || self.playlist_width <= 0.0
            || self.wanted_widths.len() != self.columns.row_count()
        {
            return;
        }
        let title = self.columns.iter().position(|c| c.id == "title");
        // (8 px stay free at the end, as when they are set by hand.)
        let widths = columns::fit(&self.wanted_widths, self.playlist_width - 8.0, title);
        for (i, w) in widths.into_iter().enumerate() {
            let mut item = self.columns.row_data(i).unwrap();
            if item.width != w {
                item.width = w;
                self.columns.set_row_data(i, item);
            }
        }
        self.update_others_width();
    }

    /// Automatic widths off: the columns stay as they are now.
    fn keep_column_widths(&mut self) {
        self.settings.auto_columns = false;
        for item in self.columns.iter() {
            if let Some(c) = self.settings.columns.iter_mut().find(|c| item.id == c.id) {
                c.width = item.width;
            }
        }
        self.ui().global::<Playlist>().set_auto_columns(false);
    }

    fn update_summary(&self) {
        let n = self.queue.len();
        let total: u64 = self
            .queue
            .items
            .iter()
            .filter_map(|i| i.meta.as_ref()?.length_ms)
            .sum();
        let text = if n == 0 {
            String::new()
        } else {
            format!(
                "{n} {} · {}",
                if n == 1 { "track" } else { "tracks" },
                format_ms(total)
            )
        };
        self.ui().global::<Playlist>().set_summary(ss(text));
    }

    /// Takes row `i` out of the playlist: every row picked, if it is one
    /// of them.
    fn remove_picked(&mut self, i: i32) {
        if i < 0 || i as usize >= self.queue.len() {
            return;
        }
        let i = i as usize;
        let rows = if self.row_sel.contains(i) {
            self.row_sel.rows()
        } else {
            vec![i]
        };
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
        // The row that took the first one's place.
        let next = rows[0].min(self.queue.len().saturating_sub(1));
        self.row_sel.one((!self.queue.is_empty()).then_some(next));
        self.rebuild_rows();
    }

    fn clear_queue(&mut self) {
        self.stop();
        self.queue.clear();
        self.stems.reset();
        self.row_sel.clear();
        self.queue_gen += 1;
        self.rebuild_rows();
        self.duration_ms = None;
        self.update_now();
        self.load_art();
        self.rebuild_files();
    }

    fn columns_changed(&mut self) {
        let items = |visible_only: bool| -> Vec<ColumnItem> {
            self.settings
                .columns
                .iter()
                .filter(|c| !visible_only || c.visible)
                .map(|c| ColumnItem {
                    id: ss(&c.id),
                    title: ss(meta::COLUMNS
                        .iter()
                        .find(|x| x.0 == c.id)
                        .map(|x| x.1)
                        .unwrap_or("")),
                    width: c.width,
                    visible: c.visible,
                    right: matches!(
                        c.id.as_str(),
                        "track" | "length" | "samplerate" | "bitrate" | "channels" | "year"
                    ),
                })
                .collect()
        };
        self.columns.set_vec(items(true));
        self.all_columns.set_vec(items(false));
        self.ui()
            .global::<Playlist>()
            .set_auto_columns(self.settings.auto_columns);
        self.update_others_width();
        self.rebuild_rows();
        self.mark_dirty();
    }

    fn update_others_width(&self) {
        let w: f32 = self
            .columns
            .iter()
            .filter(|c| c.id != "title")
            .map(|c| c.width)
            .sum();
        self.ui().global::<Playlist>().set_others_width(w);
    }

    fn toggle_column(&mut self, id: &str) {
        let visible = self.settings.columns.iter().filter(|c| c.visible).count();
        if let Some(c) = self.settings.columns.iter_mut().find(|c| c.id == id) {
            if c.visible && visible == 1 {
                return;
            }
            c.visible = !c.visible;
        }
        self.columns_changed();
    }

    fn resize_column(&mut self, id: &str, w: f32) {
        let w = w.clamp(36.0, 1200.0);
        if self.settings.auto_columns {
            self.keep_column_widths();
        }
        if let Some(c) = self.settings.columns.iter_mut().find(|c| c.id == id) {
            c.width = w;
        }
        for m in [&self.columns, &self.all_columns] {
            for r in 0..m.row_count() {
                let mut item = m.row_data(r).unwrap();
                if item.id == id {
                    item.width = w;
                    m.set_row_data(r, item);
                }
            }
        }
        self.update_others_width();
        self.mark_dirty();
    }

    // ------------------------------------------------------------ playback

    fn play_index(&mut self, i: usize) {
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
        let old = self.queue.current;
        self.queue.current = Some(i);
        self.generation += 1;
        self.started = false;
        self.load_since = Instant::now();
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
        if let Some(o) = old {
            if o < self.queue.len() {
                self.update_row(o);
            }
        }
        self.update_row(i);
        let ui = self.ui();
        let p = ui.global::<Playlist>();
        p.set_playing(i as i32);
        p.set_reveal_serial(p.get_reveal_serial() + 1);
        self.update_now();
        self.load_art();
        self.rebuild_files();
    }

    fn play_pause(&mut self) {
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
                let sel = self.ui().global::<Playlist>().get_selected();
                let i = if sel >= 0 {
                    Some(sel as usize)
                } else {
                    self.queue
                        .current
                        .or_else(|| self.queue.next(Repeat::Off, false))
                };
                match i {
                    Some(i) => self.play_index(i),
                    None => self.ui().invoke_open_left(),
                }
                return;
            }
        }
        self.update_now();
    }

    fn stop(&mut self) {
        self.player.send(Cmd::Stop);
        self.state = State::Stopped;
        self.started = false;
        self.generation += 1;
        self.output.shared.lock().unwrap().paused = false;
        self.update_now();
    }

    fn next(&mut self, auto: bool) {
        match self.queue.next(self.settings.repeat, auto) {
            Some(i) => self.play_index(i),
            None => {
                self.stop();
            }
        }
    }

    fn previous(&mut self) {
        if self.state != State::Stopped && self.position_ms() > 3000 {
            self.seek(0);
            return;
        }
        if let Some(i) = self.queue.previous(self.settings.repeat) {
            self.play_index(i);
        }
    }

    fn seek(&mut self, ms: u64) {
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
        self.media.moved();
        self.mark_session();
    }

    fn position_ms(&self) -> u64 {
        let s = self.output.shared.lock().unwrap();
        if s.generation != self.generation {
            return 0;
        }
        s.base_ms + s.frames_played * 1000 / self.output.rate as u64
    }

    fn set_volume(&mut self, v: f32) {
        self.settings.volume = v.clamp(0.0, 1.0);
        self.muted = false;
        self.apply_volume();
        self.mark_dirty();
    }

    /// Plays faster or slower, keeping the pitch (snapped to the speeds
    /// offered, a quarter to two).
    fn set_speed(&mut self, v: f32) {
        self.speed = chippy_core::settings::snap_speed(v);
        self.output.shared.lock().unwrap().speed = self.speed;
        let ui = self.ui();
        let n = ui.global::<Now>();
        n.set_speed(self.speed);
        n.set_speed_text(ss(chippy_core::settings::speed_label(self.speed)));
    }

    /// Shifts the pitch by whole semitones, keeping the speed (an octave
    /// at most either way).
    fn set_pitch(&mut self, v: i32) {
        self.pitch = chippy_core::settings::clamp_pitch(v);
        self.output.shared.lock().unwrap().semitones = self.pitch;
        let ui = self.ui();
        let n = ui.global::<Now>();
        n.set_pitch(self.pitch);
        n.set_pitch_text(ss(chippy_core::settings::pitch_label(self.pitch)));
    }

    /// All of Adjustments & Effects back to normal: 1×, ±0, MIDI mode off,
    /// the equalizer flat and off.
    fn reset_adjustments(&mut self) {
        self.set_speed(1.0);
        self.set_pitch(0);
        if self.settings.midi_mode {
            self.toggle_midi_mode();
        }
        self.settings.eq = Default::default();
        self.settings.eq_on = false;
        self.apply_eq();
        self.mark_dirty();
    }

    fn with_stems(&mut self, f: impl FnOnce(&mut crate::stems::Panel)) {
        f(&mut self.stems);
        self.show_stems();
    }

    /// Shows which instruments are muted, and the models, if any of it
    /// changed.
    fn show_stems(&mut self) {
        if !self.stems.refresh() {
            return;
        }
        if self.settings.stem_model != self.stems.model() {
            self.settings.stem_model = self.stems.model().into();
            self.mark_dirty();
        }
        if self.settings.stem_gpu != self.stems.gpu() {
            self.settings.stem_gpu = self.stems.gpu();
            self.mark_dirty();
        }
        let v = self.stems.view();
        // (Changed in place: a list open stays as it is.)
        fn put<T: Clone + 'static>(rows: Vec<T>, now: ModelRc<T>) -> ModelRc<T> {
            if now.row_count() != rows.len() {
                return ModelRc::new(VecModel::from(rows));
            }
            for (i, r) in rows.into_iter().enumerate() {
                now.set_row_data(i, r);
            }
            now
        }
        let rows = |rows: &[crate::stems::Row], now: ModelRc<StemItem>| {
            let rows: Vec<StemItem> = rows
                .iter()
                .map(|r| StemItem {
                    name: ss(r.name),
                    icon_line: ss(r.icon.0),
                    icon_solid: ss(r.icon.1),
                    muted: r.muted,
                    soloed: r.soloed,
                    playing: r.playing,
                    fader: r.fader,
                    level: ss(&r.level),
                })
                .collect();
            put(rows, now)
        };
        let model = |m: &crate::stems::ModelRow| StemModel {
            name: ss(m.name),
            detail: ss(&m.detail),
            size: ss(&m.size),
            installed: m.installed,
            chosen: m.chosen,
            progress: m.progress.unwrap_or(-1.0),
            failed: m.failed,
        };
        let models: Vec<StemModel> = v.models.iter().map(model).collect();
        let gpu: Vec<StemModel> = v.gpu.iter().map(model).collect();
        let ui = self.ui();
        let s = ui.global::<Stems>();
        s.set_items(rows(&v.rows, s.get_items()));
        s.set_text(ss(&v.text));
        s.set_set(v.set);
        s.set_status(ss(&v.status));
        s.set_failed(v.failed);
        s.set_device(ss(v.device));
        s.set_device_text(ss(&v.device_text));
        s.set_export_items(rows(&v.export_rows, s.get_export_items()));
        s.set_split(v.split);
        s.set_export_text(ss(&v.export_text));
        s.set_export_set(v.export_set);
        s.set_models(put(models, s.get_models()));
        s.set_gpu(put(gpu, s.get_gpu()));
        s.set_ready(v.ready);
    }

    /// The equalizer, to the output and the panel.
    fn apply_eq(&mut self) {
        self.output.shared.lock().unwrap().eq = self.settings.eq_gains();
        let ui = self.ui();
        let n = ui.global::<Now>();
        n.set_eq_on(self.settings.eq_on);
        n.set_eq_active(self.settings.eq_active());
        let bands = self.settings.eq.iter().enumerate().map(|(i, &db)| EqBand {
            label: ss(chippy_core::settings::EQ_LABELS[i]),
            gain: db,
            text: ss(chippy_core::settings::eq_label(db)),
        });
        // (Kept rows, or the bar being dragged would be made anew.)
        use slint::Model;
        let model = n.get_eq_bands();
        if model.row_count() == self.settings.eq.len() {
            for (i, b) in bands.enumerate() {
                if model.row_data(i).as_ref() != Some(&b) {
                    model.set_row_data(i, b);
                }
            }
        } else {
            n.set_eq_bands(ModelRc::new(VecModel::from(bands.collect::<Vec<_>>())));
        }
    }

    /// How a pitch shift is made: formants kept, highs moved.
    fn apply_pitch_options(&mut self) {
        let mut s = self.output.shared.lock().unwrap();
        s.keep_formants = self.settings.keep_formants;
        s.keep_highs = self.settings.keep_highs;
    }

    fn apply_volume(&mut self) {
        let v = if self.muted {
            0.0
        } else {
            self.settings.volume
        };
        self.output.shared.lock().unwrap().volume = v;
        self.media.set_volume(self.settings.volume);
        let ui = self.ui();
        let n = ui.global::<Now>();
        n.set_volume(self.settings.volume);
        n.set_muted(self.muted);
    }

    /// The bottom bar's and art panel's text, from the current track.
    fn update_now(&mut self) {
        let ui = self.ui();
        let n = ui.global::<Now>();
        let item = self.queue.current.and_then(|c| self.queue.items.get(c));
        n.set_state(match self.state {
            State::Stopped => 0,
            State::Playing => 1,
            State::Paused => 2,
        });
        n.set_has_track(item.is_some());
        match item {
            Some(item) => {
                let m = item.meta.clone().unwrap_or_else(|| {
                    let mut m = TrackMeta::default();
                    m.fill_gaps(&item.track);
                    m
                });
                n.set_title(ss(&m.title));
                n.set_artist(ss(&m.artist));
                n.set_album(ss(&m.album));
                let mut info = vec![m.format.clone()];
                if !m.system.is_empty() {
                    info.push(m.system.clone());
                }
                if let Some(r) = m.sample_rate {
                    info.push(format!("{:.1} kHz", r as f64 / 1000.0));
                }
                if let Some(b) = m.bitrate_kbps {
                    info.push(format!("{b} kbps"));
                }
                if !m.year.is_empty() {
                    info.push(m.year.clone());
                }
                n.set_info(ss(info
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join("  ·  ")));
                if self.duration_ms.is_none() {
                    self.duration_ms = m.length_ms;
                }
                ui.set_subtitle(ss(tilde(&item.track.loc.vpath())));
                n.set_midi(decode::plays_through_soundfont(&item.track.loc));
            }
            None => {
                n.set_title(SharedString::new());
                n.set_artist(SharedString::new());
                n.set_album(SharedString::new());
                n.set_info(SharedString::new());
                ui.set_subtitle(SharedString::new());
                n.set_midi(false);
            }
        }
        if self.state == State::Stopped {
            n.set_position(0.0);
            n.set_elapsed(ss("0:00"));
        }
        n.set_total(ss(self
            .duration_ms
            .map(format_ms)
            .unwrap_or_else(|| "–:––".into())));
        n.set_seekable(self.state != State::Stopped && self.duration_ms.is_some());
        // The phone's "up next" line.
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
        ui.set_up_next(ss(up_next));
        let (title, artist, album) = (n.get_title(), n.get_artist(), n.get_album());
        self.media.show(&title, &artist, &album, self.duration_ms);
        let pos = self.position_ms();
        self.media.set_playback(
            match self.state {
                State::Stopped => Playback::Stopped,
                State::Playing => Playback::Playing,
                State::Paused => Playback::Paused,
            },
            pos,
        );
    }

    /// Media keys and the desktop's player controls.
    fn media_request(&mut self, r: Request) {
        match r {
            Request::Play => {
                if self.state != State::Playing {
                    self.play_pause();
                }
            }
            Request::Pause => {
                if self.state == State::Playing {
                    self.play_pause();
                }
            }
            Request::Toggle => self.play_pause(),
            Request::Next => self.next(false),
            Request::Previous => self.previous(),
            Request::Stop => self.stop(),
            Request::SeekBy(s) => {
                let pos = self.position_ms() as i64 + s * 1000;
                self.seek(pos.max(0) as u64);
            }
            Request::SeekTo(ms) => self.seek(ms),
            Request::Volume(v) => self.set_volume(v),
            Request::Raise => {
                let ui = self.ui();
                ui.window().set_minimized(false);
                let _ = ui.show();
            }
            Request::Quit => {
                self.remember_window();
                let _ = slint::quit_event_loop();
            }
            Request::Back => {
                // Closes what is open (a panel, the playlist, a dialog);
                // with nothing open the app goes to the background, still
                // playing, as Android players do.
                self.ui().invoke_back();
            }
            Request::Refresh => self.refresh(),
            Request::Folder(which, dir) => {
                let picked = match (which.as_str(), dir) {
                    (_, None) => Picked::Nothing(None),
                    ("music", Some(d)) => Picked::MusicDir(d),
                    ("soundfont", Some(d)) => Picked::SoundfontDir(d),
                    (_, Some(d)) => Picked::ExportDir(d),
                };
                self.picked(picked);
            }
        }
    }

    fn load_art(&mut self) {
        let Some(t) = self.current_track().cloned() else {
            self.art_for = None;
            self.art_gen += 1;
            self.ui().global::<Now>().set_has_art(false);
            self.media.set_art(None);
            return;
        };
        // Tracks of one file share their art: no need to look again.
        if self.art_for.as_ref() == Some(&t.loc) {
            return;
        }
        self.art_for = Some(t.loc.clone());
        self.art_gen += 1;
        art::load(
            t.loc,
            self.settings.prefer_embedded_art,
            self.art_gen,
            self.art_tx.clone(),
        );
    }

    // --------------------------------------------------------------- clock

    /// Moves everything along; true while something on screen moves (the
    /// clock wants to tick quickly).
    fn tick(&mut self) -> bool {
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f32().min(0.1);
        self.last_tick = now;

        #[cfg(not(target_os = "android"))]
        self.window_tick(now);

        // Files dropped on the window.
        // (Each file arrives as an event of its own, all in one go.)
        let dropped: Vec<PathBuf> = DROPPED.with(|d| d.borrow_mut().drain(..).collect());
        if !dropped.is_empty() {
            self.open_paths(dropped);
        }

        while let Ok(p) = self.pick_rx.try_recv() {
            self.picked(p);
        }
        self.remote_tick();
        while let Ok((asked, found)) = self.suggest_rx.try_recv() {
            if asked != self.suggested {
                continue;
            }
            if let Some(ui) = self.ui.upgrade() {
                let found: Vec<SharedString> = found.iter().map(ss).collect();
                let found = ModelRc::new(VecModel::from(found));
                ui.global::<Browser>().set_suggestions(found);
            }
        }
        while let Ok(p) = self.export_rx.try_recv() {
            self.export_progress(p);
        }
        self.pads_tick();
        self.show_stems();
        self.show_parts_set();

        while let Ok(f) = self.font_rx.try_recv() {
            self.font_loaded(f);
        }

        if self.search_due.is_some_and(|t| now >= t) {
            self.start_search();
        }
        self.take_search_results();
        self.wait_tick(now);

        while let Ok(r) = self.media.requests.try_recv() {
            self.media_request(r);
        }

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
                    self.update_now();
                }
                Event::Failed { generation, error } if generation == self.generation => {
                    let name = self
                        .current_track()
                        .map(|t| t.loc.name())
                        .unwrap_or_default();
                    self.toast(&format!("Cannot play {name}: {error}"), true);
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

        let mut meta_changed = false;
        while let Ok((generation, i, track, m)) = self.meta_rx.try_recv() {
            // Cached under the track that was read: the playlist may have
            // changed since, and row `i` may now be another track.
            self.meta_cache.insert(track.clone(), m.clone());
            if generation != self.queue_gen {
                continue;
            }
            if let Some(i) = self.queue.row_of(i, &track) {
                self.queue.items[i].meta = Some(m);
                self.update_row(i);
                meta_changed = true;
                // The track playing, or the one after it ("up next").
                let next = self.queue.next(self.settings.repeat, true);
                if self.queue.current == Some(i) || next == Some(i) {
                    self.update_now();
                }
            }
        }
        if meta_changed {
            self.update_summary();
        }

        while let Ok((generation, pic)) = self.art_rx.try_recv() {
            if generation != self.art_gen {
                // For a track that was skipped past.
                continue;
            }
            let ui = self.ui();
            let n = ui.global::<Now>();
            match pic {
                Some(p) => {
                    let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                        &p.rgba, p.width, p.height,
                    );
                    n.set_art(Image::from_rgba8(buf));
                    n.set_art_aspect(p.width as f32 / p.height.max(1) as f32);
                    n.set_has_art(true);
                    self.media.set_art(p.small.as_deref());
                }
                None => {
                    n.set_has_art(false);
                    self.media.set_art(None);
                }
            }
        }

        // Track end, position, spectrum.
        let (ended, pos_ms, samples) = {
            let s = self.output.shared.lock().unwrap();
            let current = s.generation == self.generation;
            let ended = current
                && self.started
                && self.state == State::Playing
                && s.producer_done
                && s.buffered_frames() == 0;
            let pos = if current {
                s.base_ms + s.frames_played * 1000 / self.output.rate as u64
            } else {
                0
            };
            let samples = (self.state == State::Playing && current).then(|| s.scope_tail(FFT_LEN));
            if s.underruns != self.underruns {
                log::warn!(
                    "the sound ran dry mid-track ({} times so far): decoding fell behind",
                    s.underruns
                );
                self.underruns = s.underruns;
            }
            (ended, pos, samples)
        };
        if ended {
            self.next(true);
            return true;
        }
        // A track slow to start (a big file coming over the network): a
        // spinner on its row in the browser.
        let slow = self.state != State::Stopped
            && !self.started
            && now.duration_since(self.load_since) >= waiting::SPIN_AFTER;
        if slow != self.load_slow {
            self.load_slow = slow;
            self.rebuild_files();
        }
        self.sheets_tick(pos_ms);
        let ui = self.ui();
        let n = ui.global::<Now>();
        if self.state != State::Stopped && self.started {
            n.set_elapsed(ss(format_ms(pos_ms)));
            if let Some(d) = self.duration_ms.filter(|&d| d > 0) {
                n.set_position((pos_ms as f64 / d as f64).min(1.0) as f32);
            }
        }
        if samples.is_some() || !self.spectrum.is_still() {
            self.spectrum
                .update(samples.as_deref(), self.output.rate, dt);
            for (i, (&b, &p)) in self
                .spectrum
                .bars
                .iter()
                .zip(&self.spectrum.peaks)
                .enumerate()
            {
                if i < self.bars.row_count() {
                    self.bars.set_row_data(i, b);
                    self.peaks.set_row_data(i, p);
                }
            }
        }

        if self.toast_until.is_some_and(|t| now >= t) {
            self.toast_until = None;
            ui.set_toast(SharedString::new());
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
        self.state == State::Playing
            || self.searching
            || self.search_due.is_some()
            || !self.spectrum.is_still()
    }
}

/// At most this many search results are listed.
const SEARCH_LIMIT: usize = 5000;
/// The most tracks one export from the file browser takes.
const EXPORT_MAX: usize = 2000;

/// Where a search result is, below the folder searched ("." for right
/// there).
fn found_in(here: Option<&Path>, vpath: &Path) -> String {
    let parent = vpath.parent().unwrap_or(vpath);
    match here.and_then(|h| parent.strip_prefix(h).ok()) {
        Some(p) if p.as_os_str().is_empty() => String::new(),
        Some(p) => p.to_string_lossy().into_owned(),
        None => tilde(parent),
    }
}

/// How often the clock ticks while something moves (8 ms keeps up with
/// 120 Hz screens; at 16 ms the clock and spectrum moved only on every
/// other frame), and while nothing does.
const TICK_BUSY: Duration = Duration::from_millis(8);
const TICK_IDLE: Duration = Duration::from_millis(50);

thread_local! {
    /// Where the pointer is, in logical pixels.
    static CURSOR: std::cell::Cell<(f32, f32)> = const { std::cell::Cell::new((0.0, 0.0)) };
    static DROPPED: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
}

/// Expands a leading `~` to the home folder.
fn expand(s: &str) -> PathBuf {
    let mut s = s.trim();
    // (A folder taken from the suggestions ends in "/".)
    if s.len() > 1 && !s.ends_with("//") && !s.ends_with(":/") {
        s = s.strip_suffix('/').unwrap_or(s);
    }
    if let Some(rest) = s.strip_prefix('~') {
        if let Some(home) = home() {
            return home.join(rest.trim_start_matches(['/', '\\']));
        }
    }
    PathBuf::from(s)
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The user's home folder ($HOME; on Windows the profile folder).
fn home() -> Option<PathBuf> {
    std::env::home_dir().filter(|h| h.components().count() > 1)
}

/// A path with the home folder written as `~`.
fn tilde(p: &Path) -> String {
    // A network share's path as its smb:// URL.
    if let Some(u) = smb::url_of(p) {
        return u;
    }
    match home().and_then(|h| p.strip_prefix(&h).ok().map(Path::to_path_buf)) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~{}{}", std::path::MAIN_SEPARATOR, rest.to_string_lossy()),
        None => p.to_string_lossy().into_owned(),
    }
}

/// The levels of a path, for the path bar: (label, path, after a "/").
/// The home folder is one level, `~`; so is a Windows drive (`C:\`).
fn crumbs(p: &Path) -> Vec<(String, PathBuf, bool)> {
    use std::path::Component;
    // A web page, whose sound is held in memory: no folders lead to it.
    if chippy_core::archive::is_web(p) {
        return vec![(p.to_string_lossy().into_owned(), p.to_path_buf(), false)];
    }
    // In a network share: its smb://host/share, then the folders in it.
    if let Some(u) = smb::url_of(p).and_then(|u| smb::Url::parse(&u)) {
        let depth = u.path.split('/').filter(|s| !s.is_empty()).count();
        let mut top = p.to_path_buf();
        for _ in 0..depth {
            top.pop();
        }
        let mut out = vec![(u.share_url(), top.clone(), false)];
        for part in u.path.split('/').filter(|s| !s.is_empty()) {
            top.push(part);
            out.push((part.to_string(), top.clone(), true));
        }
        return out;
    }
    let mut out: Vec<(String, PathBuf, bool)> = Vec::new();
    let mut acc = PathBuf::new();
    let home = home();
    for c in p.components() {
        acc.push(c.as_os_str());
        match c {
            Component::RootDir => match out.last_mut() {
                // `C:` and its root are one level, `C:\`.
                Some(drive) => {
                    drive.0.push('\\');
                    drive.1 = acc.clone();
                }
                None => out.push(("/".to_string(), acc.clone(), false)),
            },
            Component::Prefix(pre) => out.push((
                pre.as_os_str().to_string_lossy().into_owned(),
                acc.clone(),
                false,
            )),
            _ => {
                if home.as_deref() == Some(acc.as_path()) {
                    out.clear();
                    out.push(("~".to_string(), acc.clone(), false));
                    continue;
                }
                // No "/" straight after the root.
                let sep = !matches!(out.last(), Some((l, _, _)) if l == "/" || l.ends_with('\\'));
                out.push((
                    c.as_os_str().to_string_lossy().into_owned(),
                    acc.clone(),
                    sep,
                ));
            }
        }
    }
    out
}

fn human_size(n: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

/// Widens `wanted` to what `row`'s cells need; whether any grew.
fn widen(wanted: &mut [f32], measure: &columns::Measure, row: &PlRow) -> bool {
    let mut wider = false;
    for (w, cell) in wanted.iter_mut().zip(row.cells.iter()) {
        let need = measure.cell(&cell);
        if need > *w {
            *w = need;
            wider = true;
        }
    }
    wider
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_bar() {
        std::env::set_var("HOME", "/home/me");
        assert_eq!(tilde(Path::new("/home/me/music")), "~/music");
        assert_eq!(tilde(Path::new("/home/me")), "~");
        assert_eq!(tilde(Path::new("/srv/x")), "/srv/x");
        let share = Path::new("/run/user/1000/kio-fuse-Ab12Cd/smb/nas/music/NES/a b");
        assert_eq!(tilde(share), "smb://nas/music/NES/a b");
        let c = crumbs(share);
        assert_eq!(
            c.iter().map(|x| (x.0.as_str(), x.2)).collect::<Vec<_>>(),
            [("smb://nas/music", false), ("NES", true), ("a b", true)]
        );
        assert_eq!(
            c[0].1,
            PathBuf::from("/run/user/1000/kio-fuse-Ab12Cd/smb/nas/music")
        );
        assert_eq!(c[2].1, share);
        let c = crumbs(Path::new("/home/me/music/nes.zip"));
        let labels: Vec<&str> = c.iter().map(|x| x.0.as_str()).collect();
        assert_eq!(labels, ["~", "music", "nes.zip"]);
        assert_eq!(c[1].1, PathBuf::from("/home/me/music"));
        let c = crumbs(Path::new("/srv/x"));
        assert_eq!(
            c.iter().map(|x| (x.0.as_str(), x.2)).collect::<Vec<_>>(),
            [("/", false), ("srv", false), ("x", true)]
        );
    }

    #[cfg(windows)]
    #[test]
    fn path_bar_drives() {
        let c = crumbs(Path::new(r"D:\Music\nes.zip"));
        assert_eq!(
            c.iter().map(|x| (x.0.as_str(), x.2)).collect::<Vec<_>>(),
            [(r"D:\", false), ("Music", false), ("nes.zip", true)]
        );
        assert_eq!(c[0].1, PathBuf::from(r"D:\"));
        assert_eq!(c[1].1, PathBuf::from(r"D:\Music"));
    }
}
