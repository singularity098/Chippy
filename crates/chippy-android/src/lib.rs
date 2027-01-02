//! Chippy for Android: the engine the Jetpack Compose app drives, exposed
//! to Kotlin through UniFFI (`io.github.singularity098.chippy.core`).
//!
//! The UI calls [`Engine`]'s methods (from any thread); the engine tells it
//! what changed through its [`Listener`], one whole record per part of the
//! screen. A thread of the engine's own (the clock) takes in what finishes
//! in the background — tags, album art, search results, the end of a track
//! — so playback carries on while the app is in the background. What moves
//! on every display frame (the position, the spectrum) the UI asks for
//! itself, with [`Engine::frame`].

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

#[cfg(target_os = "android")]
mod android_context;
mod core;
mod paths;
mod shares;
mod types;

pub use shares::Vault;
pub use types::*;

uniffi::setup_scaffolding!();

/// How the engine tells the UI what changed. Called from the engine's
/// threads, never at the same time; an implementation must not call back
/// into the engine (it should only hand the record to the UI thread).
#[uniffi::export(callback_interface)]
pub trait Listener: Send + Sync {
    fn browser(&self, state: BrowserState);
    fn playlist(&self, state: PlaylistState);
    fn now(&self, state: NowState);
    fn settings(&self, state: SettingsState);
    fn export(&self, state: ExportState);
    fn tabs(&self, state: TabsState);
    /// The current track's picture as stored (JPEG, PNG...); None when it
    /// has none.
    fn art(&self, data: Option<Vec<u8>>);
    fn event(&self, event: UiEvent);
}

#[derive(uniffi::Object)]
pub struct Engine {
    core: Mutex<core::Core>,
    /// Held while delivering, so records arrive in the order they were
    /// made, whichever thread made them.
    listener: Mutex<Box<dyn Listener>>,
    /// The last frame, for when the engine is busy (reading a folder).
    last_frame: Mutex<Option<Frame>>,
}

/// How often the clock ticks while something moves, and while nothing
/// does.
const TICK_BUSY: Duration = Duration::from_millis(20);
const TICK_IDLE: Duration = Duration::from_millis(80);

#[uniffi::export]
impl Engine {
    /// Starts the engine: the sound output, the player, the settings and
    /// the last session. `data_dir` is the app's private folder (settings,
    /// the session); `storage_dir` the shared storage the browser starts in
    /// (`/storage/emulated/0`); `vault` encrypts the network shares' logins,
    /// which are kept in `data_dir`. One engine per process.
    #[uniffi::constructor]
    pub fn new(
        data_dir: String,
        storage_dir: String,
        vault: Box<dyn Vault>,
        listener: Box<dyn Listener>,
    ) -> Arc<Engine> {
        init_logging();
        let data = PathBuf::from(&data_dir);
        std::env::set_var("CHIPPY_HOME", &data);
        std::env::set_var("TMPDIR", data.join("tmp"));
        let _ = std::fs::create_dir_all(data.join("tmp"));
        std::env::set_var("HOME", &storage_dir);
        shares::start(&data, vault);

        let engine = Arc::new(Engine {
            core: Mutex::new(core::Core::new()),
            listener: Mutex::new(listener),
            last_frame: Mutex::new(None),
        });
        engine.act(|_| ());
        let weak: Weak<Engine> = Arc::downgrade(&engine);
        std::thread::Builder::new()
            .name("clock".into())
            .spawn(move || clock(weak))
            .expect("thread");
        engine
    }

    // ------------------------------------------------------------ browser

    /// A tap on a listed entry: opens folders, plays music.
    pub fn activate(&self, index: u32) {
        self.act(|c| c.activate(index as usize));
    }
    /// Adds a listed entry (a folder: its music) to the playlist.
    pub fn add_to_playlist(&self, index: u32) {
        self.act(|c| c.add_to_queue(index as usize));
    }
    /// Adds several listed entries (picked with a long press) to the
    /// playlist, in order.
    pub fn add_many_to_playlist(&self, indices: Vec<u32>) {
        let rows: Vec<usize> = indices.into_iter().map(|i| i as usize).collect();
        self.act(|c| c.add_many_to_queue(&rows));
    }
    /// Plays several listed entries (picked with a long press) as the
    /// playlist, in order.
    pub fn play_many(&self, indices: Vec<u32>) {
        let rows: Vec<usize> = indices.into_iter().map(|i| i as usize).collect();
        self.act(|c| c.play_many(&rows));
    }
    pub fn go_up(&self) {
        self.act(|c| c.go_up());
    }
    pub fn go_back(&self) {
        self.act(|c| c.go_history(-1));
    }
    pub fn go_forward(&self) {
        self.act(|c| c.go_history(1));
    }
    /// Ctrl+F: the home folder, ready for a search of it.
    pub fn find(&self) {
        self.act(|c| c.find());
    }

    pub fn go_home(&self) {
        self.act(|c| c.go_home());
    }
    pub fn go_path(&self, path: String) {
        self.act(|c| c.go_path(&path));
    }
    /// How the path being typed can be finished (see `complete`). Reads a
    /// folder, so not to be asked on the UI's thread.
    pub fn complete(&self, text: String) -> Vec<String> {
        let (all, opts) = self.lock().listing();
        let home = paths::home();
        chippy_core::complete::completions(&text, home.as_deref(), all, &opts, 6)
    }
    /// Downloads the file at a web address, or the sound of what the page
    /// there plays, and plays it; how it goes is in
    /// [`BrowserState::download`]. `cookies`: a cookies.txt's text, or "".
    pub fn open_url(&self, address: String, cookies: String) {
        let cookies = Some(cookies.as_str()).filter(|c| !c.is_empty());
        self.act(|c| c.open_url(&address, cookies));
    }
    /// Says where yt-dlp comes from.
    pub fn set_ytdlp(&self, source: Box<dyn YtdlpSource>) {
        chippy_engine::ytdlp::set_supply(Box::new(Supply(source)));
    }
    pub fn cancel_url(&self) {
        self.act(|c| c.cancel_url());
    }
    pub fn go_music_dir(&self, index: u32) {
        self.act(|c| c.go_music_dir(index as i32));
    }
    pub fn refresh(&self) {
        self.act(|c| c.refresh());
    }
    pub fn set_filter(&self, text: String) {
        self.act(|c| c.set_filter(&text));
    }
    /// The search below the folder; it starts shortly after typing stops.
    pub fn set_search(&self, text: String) {
        self.act(|c| c.set_search(&text));
    }
    /// Starts the search at once.
    pub fn run_search(&self) {
        self.act(|c| c.run_search());
    }

    // ----------------------------------------------------------- playlist

    pub fn play_row(&self, index: u32) {
        self.act(|c| c.play_index(index as usize));
    }
    pub fn remove_row(&self, index: u32) {
        self.act(|c| c.remove_from_queue(index as usize));
    }
    /// Takes several rows (picked with a long press) out of the playlist.
    pub fn remove_rows(&self, indices: Vec<u32>) {
        let rows: Vec<usize> = indices.into_iter().map(|i| i as usize).collect();
        self.act(|c| c.remove_many_from_queue(&rows));
    }
    pub fn clear_playlist(&self) {
        self.act(|c| c.clear_queue());
    }
    /// Shows a row's file in the browser (and asks the UI to open it).
    pub fn reveal_row(&self, index: u32) {
        self.act(|c| c.reveal(index as usize));
    }
    pub fn track_info(&self, index: u32) -> Option<TrackInfo> {
        // (Read without holding up the engine: it may be on a share.)
        let (track, meta, opts) = self.lock().track_to_show(index as usize)?;
        Some(core::track_info(track, meta, &opts))
    }

    // ----------------------------------------------------------- playback

    pub fn play_pause(&self) {
        self.act(|c| c.play_pause());
    }
    pub fn play(&self) {
        self.act(|c| c.play());
    }
    pub fn pause(&self) {
        self.act(|c| c.pause());
    }
    pub fn stop(&self) {
        self.act(|c| c.stop());
    }
    pub fn next(&self) {
        self.act(|c| c.next(false));
    }
    pub fn previous(&self) {
        self.act(|c| c.previous());
    }
    pub fn seek_to(&self, ms: u64) {
        self.act(|c| c.seek(ms));
    }
    /// 0..1 of the track.
    pub fn seek_fraction(&self, fraction: f32) {
        self.act(|c| c.seek_fraction(fraction));
    }
    pub fn seek_by(&self, seconds: i64) {
        self.act(|c| c.seek_by(seconds));
    }
    pub fn set_volume(&self, volume: f32) {
        self.act(|c| c.set_volume(volume));
    }
    /// 0.25 to 2, in quarters; the pitch is kept.
    pub fn set_speed(&self, speed: f32) {
        self.act(|c| c.set_speed(speed));
    }
    /// -12 to 12 semitones; the speed is kept.
    pub fn set_pitch(&self, semitones: i32) {
        self.act(|c| c.set_pitch(semitones));
    }
    /// The equalizer on or off (its bands are kept).
    pub fn set_eq_on(&self, on: bool) {
        self.act(|c| c.set_eq_on(on));
    }
    /// Sets band `band` of the equalizer, in dB (-12 to 12).
    pub fn set_eq_band(&self, band: u32, db: i32) {
        self.act(|c| c.set_eq_band(band as usize, db));
    }
    /// All bands back to 0.
    pub fn reset_eq(&self) {
        self.act(|c| c.reset_eq());
    }
    /// Speed, pitch, MIDI mode and the equalizer back to normal.
    pub fn reset_adjustments(&self) {
        self.act(|c| c.reset_adjustments());
    }
    /// Mutes instrument `index` of [`StemsState::rows`] in what plays, or
    /// lets it back in.
    pub fn toggle_stem(&self, index: u32) {
        self.act(|c| c.with_stems(|s| s.toggle(index as usize)));
    }
    /// Solos it, or takes it out of the solo.
    pub fn toggle_stem_solo(&self, index: u32) {
        self.act(|c| c.with_stems(|s| s.toggle_solo(index as usize)));
    }
    /// Moves the fader of instrument `index` (0..1: silent to +12 dB).
    pub fn set_stem_fader(&self, index: u32, at: f32) {
        self.act(|c| c.with_stems(|s| s.set_fader(index as usize, at)));
    }
    /// Puts it back to 0 dB.
    pub fn reset_stem_fader(&self, index: u32) {
        self.act(|c| c.with_stems(|s| s.reset_fader(index as usize)));
    }
    /// Every instrument plays, as loud as it is.
    pub fn clear_stems(&self) {
        self.act(|c| c.with_stems(|s| s.reset()));
    }
    /// The same for exports.
    pub fn toggle_export_stem(&self, index: u32) {
        self.act(|c| c.with_stems(|s| s.toggle_export(index as usize)));
    }
    pub fn toggle_export_stem_solo(&self, index: u32) {
        self.act(|c| c.with_stems(|s| s.toggle_export_solo(index as usize)));
    }
    pub fn clear_export_stems(&self) {
        self.act(|c| c.with_stems(|s| s.clear_export()));
    }
    /// Exports have a file for each instrument, rather than one.
    pub fn set_export_split(&self, on: bool) {
        self.act(|c| c.with_stems(|s| s.set_split(on)));
    }
    /// Chooses model `index` of [`StemsState::models`], or downloads it if
    /// it isn't there.
    pub fn pick_stem_model(&self, index: u32) {
        self.act(|c| c.with_stems(|s| s.pick(index as usize)));
    }
    pub fn cancel_stem_model(&self, index: u32) {
        self.act(|c| c.with_stems(|s| s.cancel(index as usize)));
    }
    pub fn delete_stem_model(&self, index: u32) {
        self.act(|c| c.delete_stem_model(index as usize));
    }
    pub fn toggle_mute(&self) {
        self.act(|c| c.toggle_mute());
    }
    pub fn toggle_shuffle(&self) {
        self.act(|c| c.toggle_shuffle());
    }
    pub fn cycle_repeat(&self) {
        self.act(|c| c.cycle_repeat());
    }

    /// The position and the spectrum, for this display frame. Called on
    /// the UI thread: it never waits for the engine (busy reading a large
    /// folder, say), and gives the last frame again instead.
    pub fn frame(&self) -> Frame {
        let core = match self.core.try_lock() {
            Ok(c) => Some(c),
            Err(std::sync::TryLockError::Poisoned(e)) => Some(e.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => None,
        };
        let mut core = match core {
            Some(c) => c,
            None => match self.last_frame().clone() {
                Some(f) => return f,
                None => self.lock(),
            },
        };
        let f = core.frame();
        *self.last_frame() = Some(f.clone());
        f
    }

    // ----------------------------------------------------------- settings

    /// A switch in Settings: "show-all", "folder-playlist",
    /// "browser-playlist", "restore-session", "reset-volume",
    /// "keep-formants", "keep-highs",
    /// "embedded-art", "usf-hle", "gme-accuracy".
    pub fn set_flag(&self, id: String, on: bool) {
        self.act(|c| c.set_flag(&id, on));
    }
    /// A stepper in Settings: "default-length", "fade", "loops", "bars",
    /// "start-volume".
    pub fn step(&self, id: String, delta: i32) {
        self.act(|c| c.step(&id, delta));
    }
    /// ReplayGain: 0 off, 1 by track, 2 by album.
    pub fn pick_replaygain(&self, index: u32) {
        self.act(|c| c.pick_replaygain(index as i32));
    }
    pub fn set_theme(&self, name: String) {
        self.act(|c| c.set_theme(&name));
    }
    pub fn add_music_dir(&self, path: String) {
        self.act(|c| c.add_music_dir(PathBuf::from(path)));
    }
    /// Adds the browser's folder as a music folder.
    pub fn add_browser_dir(&self) {
        self.act(|c| c.use_browser_dir());
    }
    /// Signs in to a network share (`nas/music`, `smb://nas/music`; no user:
    /// as a guest), keeps the login if it works, and shows the share in the
    /// browser; with `add`, as a music folder. Gives back what went wrong.
    /// Waits for the server: not on the thread the other calls are made on.
    pub fn open_share(
        &self,
        address: String,
        user: String,
        password: String,
        add: bool,
    ) -> Option<String> {
        match shares::sign_in(&address, &user, &password) {
            Ok((path, kept)) => {
                self.act(|c| c.signed_in(path, kept, add));
                None
            }
            Err(e) => Some(e),
        }
    }
    /// Forgets the login for a server.
    pub fn sign_out(&self, server: String) {
        shares::sign_out(&server);
        self.act(|c| c.signed_out());
    }
    pub fn remove_music_dir(&self, index: u32) {
        self.act(|c| c.remove_music_dir(index as i32));
    }
    /// Moves music folder `index` `delta` places along the list (up if
    /// negative).
    pub fn move_music_dir(&self, index: u32, delta: i32) {
        self.act(|c| c.move_music_dir(index as i32, delta));
    }
    pub fn set_home_dir(&self, index: u32) {
        self.act(|c| c.set_home_dir(index as i32));
    }
    pub fn set_soundfont_dir(&self, path: String) {
        self.act(|c| c.set_soundfont_dir(PathBuf::from(path)));
    }
    pub fn soundfont_browser_dir(&self) {
        self.act(|c| c.soundfont_use_browser_dir());
    }
    pub fn pick_soundfont(&self, index: u32) {
        self.act(|c| c.pick_soundfont(index as i32));
    }
    /// Sets the folder of ROM files ("" for none).
    pub fn set_rom_dir(&self, path: String) {
        self.act(|c| c.set_rom_dir((!path.is_empty()).then(|| PathBuf::from(path))));
    }
    /// Looks for the ROM files again.
    pub fn recheck_roms(&self) {
        self.act(|c| c.recheck_roms());
    }
    /// MIDI mode on or off (the playing track crossfades).
    pub fn toggle_midi_mode(&self) {
        self.act(|c| c.toggle_midi_mode());
    }
    /// MIDI mode on, with the instruments of style `index` (of
    /// `NowState.midi_styles`).
    pub fn set_midi_style(&self, index: u32) {
        self.act(|c| c.set_midi_style(index));
    }
    /// Where the folder picker for a setting ("music", "soundfont",
    /// "export") should open.
    pub fn picker_start(&self, which: String) -> Option<String> {
        self.lock().picker_start(&which)
    }

    // ------------------------------------------------------------- export

    /// Gets the export dialog ready for a playlist row, or the whole
    /// playlist (None). False when there is nothing to export.
    pub fn prepare_export(&self, row: Option<u32>) -> bool {
        self.act(|c| c.prepare_export(row.map(|r| r as usize)))
    }
    /// Gets the export dialog ready for playlist rows (those picked).
    pub fn prepare_export_rows(&self, rows: Vec<u32>) -> bool {
        let rows: Vec<usize> = rows.into_iter().map(|r| r as usize).collect();
        self.act(|c| c.prepare_export_rows(&rows))
    }
    /// Gets the export dialog ready for listed entries of the browser
    /// (those picked): a folder's music, below it too; a game's songs. Then
    /// comes [`UiEvent::OpenExport`], if there is something to export.
    pub fn prepare_export_entries(&self, rows: Vec<u32>) {
        let rows: Vec<usize> = rows.into_iter().map(|r| r as usize).collect();
        self.act(|c| c.prepare_export_entries(&rows))
    }
    /// Adds the export to the SoundFont `name` (one of the export state's
    /// `sf2_files`); "" for a new one.
    pub fn set_export_sf2_into(&self, name: String) {
        self.act(|c| c.set_export_sf2_into(&name));
    }
    /// The name typed for a new SoundFont.
    pub fn set_export_sf2_name(&self, name: String) {
        self.act(|c| c.set_export_sf2_name(&name));
    }
    /// The SoundFont export's switches: "midi", "kits" (a kit a track),
    /// "combine" (the games in one).
    pub fn set_export_sf2_option(&self, which: String, on: bool) {
        self.act(|c| c.set_export_sf2_option(&which, on));
    }
    pub fn set_export_format(&self, format: ExportFormat) {
        self.act(|c| c.set_export_format(format));
    }
    pub fn step_export_bitrate(&self, delta: i32) {
        self.act(|c| c.step_export_bitrate(delta));
    }
    /// Picks the rate to save samples at: an index into the export state's
    /// `sample_rates`.
    pub fn set_export_sample_rate(&self, index: u32) {
        self.act(|c| c.set_export_sample_rate(index as usize));
    }
    /// Adds the export to the MPC expansion `name` (one of the export
    /// state's `xpn_files`); "" for a new expansion.
    pub fn set_export_xpn_into(&self, name: String) {
        self.act(|c| c.set_export_xpn_into(&name));
    }
    /// The name typed for a new MPC expansion (its file's and title); ""
    /// for the default.
    pub fn set_export_xpn_name(&self, name: String) {
        self.act(|c| c.set_export_xpn_name(&name));
    }
    pub fn set_export_dir(&self, path: String) {
        self.act(|c| c.set_export_dir(PathBuf::from(path)));
    }
    pub fn start_export(&self) {
        self.act(|c| c.start_export());
    }
    pub fn cancel_export(&self) {
        self.act(|c| c.cancel_export());
    }

    // -------------------------------------------------------- sample pads

    /// Opens the sample pads for the tracks being exported to the MPC, a
    /// program each (shown in the export state's `pads`).
    pub fn open_pads(&self) {
        self.act(|c| c.open_pads());
    }
    pub fn close_pads(&self) {
        self.act(|c| c.close_pads());
    }
    /// Shows the pads of another of the tracks (the pads' `programs`).
    pub fn pads_program(&self, i: u32) {
        self.act(|c| c.pads_program(i as usize));
    }
    /// The name typed for the program shown; "" for the default.
    pub fn set_program_name(&self, name: String) {
        self.act(|c| c.set_program_name(&name));
    }
    /// Names the sample on pad `slot`, exactly as the MPC will show it; ""
    /// for its own name.
    pub fn pad_rename(&self, slot: u32, name: String) {
        self.act(|c| c.pad_rename(slot as usize, &name));
    }
    pub fn pad_delete(&self, slot: u32) {
        self.act(|c| c.pad_delete(slot as usize));
    }
    /// Notes that a file is being picked for pad `slot` of the program
    /// shown: `pad_file` brings it.
    pub fn pad_pick(&self, slot: u32) {
        self.act(|c| c.pad_pick(slot as usize));
    }
    /// Reads the file at `path` (a copy of what was picked, deleted once
    /// read) onto the pad `pad_pick` named.
    pub fn pad_file(&self, path: String) {
        self.act(|c| c.pad_file(PathBuf::from(path)));
    }
    /// Plays pad `slot` (a pad's `slot`): at once, over whatever plays.
    pub fn pad_hit(&self, slot: u32) {
        self.act(|c| c.pad_hit(slot as usize));
    }
    /// Lets go of pad `slot`: a looped sample on it fades out.
    pub fn pad_release(&self, slot: u32) {
        self.act(|c| c.pad_release(slot as usize));
    }
    /// Moves the sample on pad `from` to pad `to` (and the one there back).
    pub fn pad_swap(&self, from: u32, to: u32) {
        self.act(|c| c.pad_swap(from as usize, to as usize));
    }
    pub fn pad_bank(&self, bank: u32) {
        self.act(|c| c.pad_bank(bank as usize));
    }
    /// Chooses the sample on pad `slot` for export, or leaves it out.
    pub fn pad_toggle(&self, slot: u32) {
        self.act(|c| c.pad_toggle(slot as usize));
    }
    pub fn pads_choose_all(&self, on: bool) {
        self.act(|c| c.pads_choose_all(on));
    }
    /// Exports the tracks to the expansion, as their pads have them.
    pub fn export_pads(&self) {
        self.act(|c| c.export_pads());
    }

    // ---------------------------------------------------- lyrics and tabs

    /// The playing track's lyrics (None: nothing is playing).
    pub fn lyrics(&self) -> Option<LyricsInfo> {
        let (track, title) = self.lock().track_with_lyrics()?;
        Some(core::lyrics(track, title))
    }

    /// Shows the guitar tab of the playing track (and of each track after
    /// it), sent through [`Listener::tabs`] as it is worked out.
    pub fn open_tabs(&self) {
        self.act(|c| c.open_tabs());
    }

    pub fn close_tabs(&self) {
        self.act(|c| c.close_tabs());
    }

    pub fn set_tab_part(&self, index: u32) {
        self.act(|c| c.set_tab_part(index as usize));
    }

    /// Item `index` of [`TabsState::merge_items`]: the shown part merged
    /// with another into a new part, or (the last item, for a merge) taken
    /// apart.
    pub fn merge_tab_part(&self, index: u32) {
        self.act(|c| c.merge_tab_part(index as usize));
    }

    /// The Mute Instruments list is shown, or put away.
    pub fn set_instruments_open(&self, open: bool) {
        self.act(|c| c.set_instruments_open(open));
    }

    /// Mutes row `index` of [`StemsState::parts`], or lets it back in.
    pub fn toggle_instrument_mute(&self, index: u32) {
        self.act(|c| c.change_instruments(|v| v.toggle_mute(index as usize)));
    }

    /// Solos row `index` of [`StemsState::parts`], or takes it out.
    pub fn toggle_instrument_solo(&self, index: u32) {
        self.act(|c| c.change_instruments(|v| v.toggle_solo(index as usize)));
    }

    pub fn clear_instruments(&self) {
        self.act(|c| c.change_instruments(|v| v.clear_mutes()));
    }

    /// Mutes row `index` of [`TabsState::mix`], or lets it back in.
    pub fn toggle_tab_mute(&self, index: u32) {
        self.act(|c| c.toggle_tab_mute(index as usize));
    }

    /// Solos row `index` of [`TabsState::mix`] (with any others soloed),
    /// or takes it out of the solo.
    pub fn toggle_tab_solo(&self, index: u32) {
        self.act(|c| c.toggle_tab_solo(index as usize));
    }

    /// Nothing muted or soloed.
    pub fn clear_tab_mutes(&self) {
        self.act(|c| c.clear_tab_mutes());
    }

    /// Item `index` of [`TabsState::tunings`]: a tuning, or "Custom…".
    pub fn set_tab_tuning(&self, index: u32) {
        self.act(|c| c.set_tab_tuning(index as usize));
    }

    /// Starts the player's own tuning again from item `index` of
    /// [`TabsState::custom_bases`].
    pub fn tab_custom_from(&self, index: u32) {
        self.act(|c| c.tab_custom(|v| v.custom_from(index as usize)));
    }

    /// Every string of the player's own tuning `d` half steps higher (lower
    /// if negative).
    pub fn tab_custom_shift(&self, d: i32) {
        self.act(|c| c.tab_custom(|v| v.custom_shift(d)));
    }

    /// String `index` (0 the lowest) of the player's own tuning `d` half
    /// steps higher (lower if negative).
    pub fn tab_custom_shift_string(&self, index: u32, d: i32) {
        self.act(|c| c.tab_custom(|v| v.custom_shift_string(index as usize, d)));
    }

    /// A string more on the player's own tuning, a fourth above the highest
    /// (`high`) or below the lowest.
    pub fn tab_custom_add(&self, high: bool) {
        self.act(|c| c.tab_custom(|v| v.custom_add(high)));
    }

    /// The highest (`high`) or lowest string off the player's own tuning.
    pub fn tab_custom_remove(&self, high: bool) {
        self.act(|c| c.tab_custom(|v| v.custom_remove(high)));
    }

    /// Shows the tab `d` octaves higher (lower if negative), for this
    /// track and part until the app closes.
    pub fn shift_tab_octave(&self, d: i32) {
        self.act(|c| c.shift_tab_octave(d));
    }

    /// Moves the tab's fingering `d` steps up the neck (down if negative):
    /// the lowest-fretted notes onto another string, played higher up.
    pub fn nudge_tab(&self, d: i32) {
        self.act(|c| c.nudge_tab(d));
    }

    /// The tab back as it fits best (the chosen bars, if any are).
    pub fn reset_tab_adjust(&self) {
        self.act(|c| c.reset_tab_adjust());
    }

    /// Chooses bar `index` to nudge along the neck on its own (again:
    /// none); with `extend`, the bars from the one chosen before to it.
    pub fn select_tab_bar(&self, index: u32, extend: bool) {
        self.act(|c| c.select_tab_bar(index as usize, extend));
    }

    pub fn clear_tab_selection(&self) {
        self.act(|c| c.clear_tab_selection());
    }

    /// Plays from the start of bar `index`.
    pub fn seek_tab_bar(&self, index: u32) {
        self.act(|c| c.seek_tab_bar(index as usize));
    }

    /// The time signature, as one of [`TabsState::sigs`] (0: as found).
    pub fn set_tab_sig(&self, index: u32) {
        self.act(|c| c.set_tab_sig(index as usize));
    }

    /// The beat twice as fast (1) or half as fast (-1).
    pub fn step_tab_speed(&self, d: i32) {
        self.act(|c| c.step_tab_speed(d));
    }

    /// The bar lines a beat later (1) or earlier (-1).
    pub fn shift_tab_bars(&self, d: i32) {
        self.act(|c| c.shift_tab_bars(d));
    }

    /// The bars back as found.
    pub fn reset_tab_meter(&self) {
        self.act(|c| c.reset_tab_meter());
    }

    /// Saves every part as tab in bars, in the export folder: Guitar Pro
    /// 5.
    pub fn save_tab(&self) {
        self.act(|c| c.save_tab());
    }

    /// How many fret numbers (a digit and its padding) fit across a line
    /// of the tab as shown: the lines are laid out to that width.
    pub fn set_tab_width(&self, digits: f32) {
        self.act(|c| c.set_tab_width(digits));
    }

    // ---------------------------------------------------------- lifecycle

    /// Saves the settings and the session now (the app is leaving the
    /// screen, and Android may end it without warning).
    pub fn save(&self) {
        self.act(|c| {
            c.save_settings();
            c.save_session();
        });
    }

    /// Saves everything and stops playback, for good.
    pub fn shutdown(&self) {
        self.act(|c| c.shutdown());
    }
}

impl Engine {
    fn lock(&self) -> MutexGuard<'_, core::Core> {
        // A panic elsewhere must not leave the app unable to do anything.
        self.core.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The frame shown last. (Taken after the engine's state, or without
    /// it: never the state after this.)
    fn last_frame(&self) -> MutexGuard<'_, Option<Frame>> {
        self.last_frame.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Runs `f` on the engine's state, then sends the UI what it changed.
    fn act<R>(&self, f: impl FnOnce(&mut core::Core) -> R) -> R {
        let mut core = self.lock();
        let r = f(&mut core);
        // The frame kept for when the state is busy is where the music is
        // now: after a seek, the old place would show for a moment.
        if let Some(last) = self.last_frame().as_mut() {
            core.place(last);
        }
        let out = core.take_outbox();
        // Take the listener before letting go of the state, so whatever
        // changes next is delivered after this.
        let listener = self.listener.lock().unwrap_or_else(|e| e.into_inner());
        drop(core);
        deliver(&**listener, out);
        r
    }
}

/// yt-dlp in the APK, asked for when an address first needs it.
#[uniffi::export(callback_interface)]
pub trait YtdlpSource: Send + Sync {
    /// Unpacks the programs (slow the first time), fetching the newest
    /// yt-dlp if `renew`; nothing when that failed. Not on the UI's thread.
    fn programs(&self, renew: bool) -> Option<YtdlpPrograms>;
}

struct Supply(Box<dyn YtdlpSource>);

impl chippy_engine::ytdlp::Supply for Supply {
    fn programs(&self, renew: bool) -> Option<chippy_engine::ytdlp::Programs> {
        let p = self.0.programs(renew)?;
        Some(chippy_engine::ytdlp::Programs {
            program: p.program.into(),
            args: p.args,
            env: p.env.into_iter().collect(),
            qjs: Some(p.qjs.into()),
        })
    }
}

fn deliver(l: &dyn Listener, out: core::Outbox) {
    if let Some(s) = out.browser {
        l.browser(s);
    }
    if let Some(s) = out.playlist {
        l.playlist(s);
    }
    if let Some(s) = out.now {
        l.now(s);
    }
    if let Some(s) = out.settings {
        l.settings(s);
    }
    if let Some(s) = out.export {
        l.export(s);
    }
    if let Some(s) = out.tabs {
        l.tabs(s);
    }
    if let Some(a) = out.art {
        l.art(a);
    }
    for e in out.events {
        l.event(e);
    }
}

/// The engine's clock: runs until the engine is dropped.
fn clock(engine: Weak<Engine>) {
    let mut interval = TICK_BUSY;
    loop {
        std::thread::sleep(interval);
        let Some(e) = engine.upgrade() else { return };
        let busy = e.act(|c| c.tick());
        interval = if busy { TICK_BUSY } else { TICK_IDLE };
    }
}

fn init_logging() {
    #[cfg(target_os = "android")]
    {
        android_logger::init_once(
            android_logger::Config::default()
                .with_max_level(log::LevelFilter::Info)
                .with_tag("chippy"),
        );
        std::panic::set_hook(Box::new(|info| {
            log::error!("panic: {info}");
        }));
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = env_logger::try_init();
    }
}
