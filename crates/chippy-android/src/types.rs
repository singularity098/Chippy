//! What the engine tells the Kotlin side: plain records, one per part of
//! the screen, sent whole whenever that part changes (see `Listener`).

/// What a listed entry is, for its icon and what a tap does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FileKind {
    Folder,
    Archive,
    /// A music file.
    Audio,
    /// A music file that may hold several tracks (opens as a folder).
    MultiTrack,
    /// One track of a multi-track file (or of a playlist).
    Track,
    /// A playlist file (M3U, PLS): opens as a folder of its tracks.
    Playlist,
    Image,
    Other,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FileItem {
    /// The name without its extension (tracks and folders: all of it).
    pub stem: String,
    /// The extension, lower case, without the dot ("" if none shown).
    pub ext: String,
    pub kind: FileKind,
    /// The length (tracks), the size (other files), or where a search
    /// result was found.
    pub detail: String,
    /// It is the track playing.
    pub playing: bool,
}

/// One level of the path above the listing.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Crumb {
    pub label: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct MusicDir {
    /// The folder's name.
    pub label: String,
    /// Where it is, written for people ("Internal storage/Music").
    pub path: String,
    /// The browser starts here (its home button).
    pub home: bool,
    /// The browser is in it now.
    pub current: bool,
    /// It is on a network share.
    pub remote: bool,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SignedIn {
    pub server: String,
    pub user: String,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct BrowserState {
    /// The folder (or archive, or multi-track file) listed.
    pub title: String,
    pub crumbs: Vec<Crumb>,
    pub items: Vec<FileItem>,
    /// "12 folders · 3 tracks", or what went wrong.
    pub status: String,
    pub status_error: bool,
    pub can_up: bool,
    pub can_back: bool,
    pub can_forward: bool,
    pub filter: String,
    pub search: String,
    /// The music folder the listed one is in, which a search looks through
    /// ("": none of them, so only below the folder).
    pub search_place: String,
    /// A search is still looking.
    pub searching: bool,
    /// The listing shows search results, not the folder.
    pub in_results: bool,
    pub music_dirs: Vec<MusicDir>,
    /// The entry to bring into view and mark (the folder just left, a track
    /// revealed from the playlist); -1 for none.
    pub selected: i32,
    /// Changes whenever another folder is listed (scroll back to the top,
    /// or to `selected`).
    pub serial: u64,
    /// What is at a web address, on its way here.
    pub download: Option<Download>,
    /// A network share is being read; the listing is still the last one.
    pub waiting: bool,
}

/// How to run the yt-dlp in the APK.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct YtdlpPrograms {
    pub program: String,
    pub args: Vec<String>,
    pub env: std::collections::HashMap<String, String>,
    pub qjs: String,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Download {
    /// "Downloading Song.mp3".
    pub text: String,
    /// 0..1, if the server says how much there is.
    pub progress: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PlRow {
    /// Its own number, which stays its own as other rows go.
    pub id: u64,
    pub title: String,
    /// "Artist · 2:31".
    pub detail: String,
    pub playing: bool,
    /// Its tags are still being read.
    pub pending: bool,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PlaylistState {
    pub rows: Vec<PlRow>,
    /// The row playing; -1 for none.
    pub playing: i32,
    /// "24 tracks · 1:02:13".
    pub summary: String,
    /// Changes whenever another track starts (bring it into view).
    pub reveal_serial: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PlayState {
    Stopped,
    Playing,
    Paused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum MidiState {
    /// Plays as it is.
    Off,
    /// Its notes can't be played as MIDI.
    Unsupported,
    /// Finding the notes (the chip plays meanwhile).
    Preparing,
    Playing,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RepeatMode {
    Off,
    All,
    One,
}

/// A band of the equalizer: its frequency, gain in dB, and how that reads.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct EqBand {
    pub label: String,
    pub gain: i32,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct NowState {
    pub state: PlayState,
    pub has_track: bool,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// "NSF  ·  NES  ·  44.1 kHz".
    pub info: String,
    /// Where the track is, written for people.
    pub location: String,
    /// "2:31", or "–:––" when not known.
    pub total: String,
    pub duration_ms: Option<u64>,
    pub seekable: bool,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    /// The title of the track after this one ("" if none).
    pub up_next: String,
    /// The track is MIDI: it plays through the SoundFont, MIDI mode or not.
    pub midi: bool,
    /// The SoundFont in use (MIDI), without its extension.
    pub soundfont: String,
    /// The track has lyrics to show.
    pub has_lyrics: bool,
    /// The track's notes can be found, for a guitar tab.
    pub has_notes: bool,
    /// MIDI mode: chiptunes whose notes can be found play them as MIDI
    /// through the SoundFont, in one of `midi_styles` (instruments).
    pub midi_mode: bool,
    pub midi_style: u32,
    pub midi_styles: Vec<String>,
    /// What the playing track does about it.
    pub midi_state: MidiState,
    pub volume: f32,
    pub muted: bool,
    /// Playback speed, 0.25 to 2 (the pitch kept), and as shown ("1×").
    pub speed: f32,
    pub speed_text: String,
    /// Pitch shift in semitones, -12 to 12 (the speed kept), and as shown
    /// ("±0", "+2", "−3").
    pub pitch: i32,
    pub pitch_text: String,
    /// The equalizer (saved): on or off, and its bands low to high.
    pub eq_on: bool,
    pub eq_bands: Vec<EqBand>,
    /// The instruments muted in what plays, and the models that tell them
    /// apart.
    pub stems: StemsState,
    /// Where playback is, as this state was sent (for the media session).
    pub position_ms: u64,
    /// Changes with every seek (the media session is told afresh).
    pub seek_serial: u64,
}

/// An instrument a model tells apart in a recording.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct StemRow {
    pub name: String,
    /// Its M and S buttons, lit or not.
    pub muted: bool,
    pub soloed: bool,
    /// Heard: not muted, and in the solo if there is one.
    pub playing: bool,
    /// Where its fader is (0..1), and what it says ("+3 dB").
    pub fader: f32,
    pub level: String,
    /// Its icon, on a 24 × 24 grid: a stroked path and a filled one.
    pub icon_line: String,
    pub icon_solid: String,
}

/// A model that tells instruments apart, to choose or download.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct StemModelRow {
    pub name: String,
    /// What it is good for, or how its download failed.
    pub detail: String,
    /// "136 MB".
    pub size: String,
    pub installed: bool,
    pub chosen: bool,
    /// 0..1 while it downloads.
    pub progress: Option<f32>,
    pub failed: bool,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct StemsState {
    /// The track's own parts, where they can be muted without separating
    /// anything: 0 none, 1 being found, 2 listed in `parts`.
    pub direct: u8,
    pub parts: Vec<TabPart>,
    /// Any of them is muted or soloed.
    pub parts_set: bool,
    pub rows: Vec<StemRow>,
    /// "No drums", "All playing".
    pub text: String,
    /// Something is muted or soloed, or its fader moved.
    pub any_muted: bool,
    /// How it is getting on; "" when there is nothing to say.
    pub status: String,
    pub failed: bool,
    /// "GPU" or "CPU": where what plays is being separated; "" while nothing
    /// is.
    pub device: String,
    /// The same in a sentence.
    pub device_text: String,
    pub models: Vec<StemModelRow>,
    /// A model is downloaded: the instruments can be muted.
    pub ready: bool,
}

/// What moves on every display frame.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Frame {
    pub position_ms: u64,
    /// 0..1 of the track; 0 when its length is not known.
    pub fraction: f32,
    pub elapsed: String,
    /// The spectrum: bar heights and their peak caps, 0..1.
    pub bars: Vec<f32>,
    pub peaks: Vec<f32>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SettingsState {
    pub music_dirs: Vec<MusicDir>,
    /// The servers of network shares that a login is kept for.
    pub servers: Vec<SignedIn>,
    /// The browser's folder, written for people ("" if none).
    pub browser_dir: String,
    pub show_all: bool,
    pub folder_playlist: bool,
    /// Playing from the browser brings the rest of the listing along.
    pub browser_playlist: bool,
    pub restore_session: bool,
    /// Through a pitch shift: the formants kept, and the highs moved
    /// rather than scaled.
    pub keep_formants: bool,
    pub keep_highs: bool,
    /// Every start begins at `start_volume` ("50%").
    pub reset_volume: bool,
    pub start_volume: String,
    /// 0 off, 1 by track, 2 by album.
    pub replaygain: i32,
    pub embedded_art: bool,
    pub usf_hle: bool,
    pub gme_accuracy: bool,
    /// The steppers' values, as shown ("2:30", "8 s", "2", "32").
    pub default_length: String,
    pub fade: String,
    pub loops: String,
    pub bars: String,
    pub soundfont_dir: String,
    pub soundfonts: Vec<String>,
    /// Index into `soundfonts`; -1 for none.
    pub soundfont: i32,
    /// "Loading GeneralUser.sf2…", an error, or "".
    pub soundfont_status: String,
    /// The theme's name (the looks themselves are in Kotlin).
    pub theme: String,
    pub version: String,
    pub device: String,
    pub config_path: String,
    /// What ROM files Chippy can use, and where they go.
    pub rom_files: String,
    /// The folder of ROM files chosen, written for people ("" if none).
    pub rom_dir: String,
    /// Each ROM, and whether it was found in the music folders.
    pub roms: Vec<RomRow>,
}

/// A ROM file's line in the settings.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct RomRow {
    /// "coleco.rom (8 KB)", what it is for, and whether it was found.
    pub name: String,
    pub what: String,
    pub status: String,
    /// 0 not found, 1 found with a good checksum, 2 found, checksum unknown.
    pub state: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ExportFormat {
    Wav,
    Flac,
    Mp3,
    Opus,
    Midi,
    /// The notes as tab, for Guitar Pro.
    GuitarPro,
    /// The samples the tracks play, as WAV files (a folder a track).
    Samples,
    /// The samples as an MPC expansion (.xpn), a drum program a track (from
    /// the pads; the state's only while it is being saved).
    Xpn,
    /// The samples as a SoundFont (.sf2): each instrument and drum once.
    Sf2,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ExportState {
    /// "“Title”" or "12 tracks": what the dialog would export.
    pub what: String,
    pub format: ExportFormat,
    /// Some track's notes can be found (else MIDI is greyed out).
    pub midi_ok: bool,
    /// "Only 3 of the 12 tracks can be…" when only some can.
    pub midi_note: String,
    /// Some track's samples can be ripped (else Samples is greyed out).
    pub samples_ok: bool,
    /// "Only 3 of the 12 tracks can be..." when only some can.
    pub samples_note: String,
    /// The rates samples can be saved at: "Native", "44.1 kHz"...
    pub sample_rates: Vec<String>,
    /// The one chosen (an index into `sample_rates`).
    pub sample_rate: u32,
    /// "Lossless and compressed, 16-bit."
    pub format_detail: String,
    /// kbps, for MP3 and Opus.
    pub bitrate: u32,
    pub folder: String,
    pub running: bool,
    /// 0..1.
    pub progress: f32,
    pub status: String,
    /// The MPC expansions in the export folder, to add to (file names).
    pub xpn_files: Vec<String>,
    /// The one chosen to add to; "" for a new expansion.
    pub xpn_into: String,
    /// A new expansion's name (its file's and title), as typed; "" for
    /// `xpn_name_default`.
    pub xpn_name: String,
    pub xpn_name_default: String,
    /// The sample pads, while they are open.
    pub pads: Option<PadsState>,
    /// The SoundFonts in the export folder, to add to (file names); the
    /// one chosen ("" for a new one), and what that does.
    pub sf2_files: Vec<String>,
    pub sf2_into: String,
    pub sf2_detail: String,
    /// A new SoundFont's name, as typed; "" for `sf2_name_default`.
    pub sf2_name: String,
    pub sf2_name_default: String,
    /// How many games the tracks are from (a SoundFont each, unless
    /// combined).
    pub sf2_games: u32,
    /// Each track as MIDI too; a drum kit a track; the games in one.
    pub sf2_midi: bool,
    pub sf2_kit_per_track: bool,
    pub sf2_combine: bool,
    /// The instruments left out of the sound, and "No drums".
    pub stems: Vec<StemRow>,
    pub stems_text: String,
    /// A file for each instrument that isn't left out.
    pub stems_split: bool,
}

/// The MPC export: the samples of each track being exported, a program
/// each, on banks of 4×4 pads, to play, move about, rename, replace and
/// choose.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PadsState {
    /// The tracks, and the one whose pads are shown.
    pub programs: Vec<String>,
    pub program: u32,
    /// Its program's name, as typed; "" for `program_name_default`.
    pub program_name: String,
    pub program_name_default: String,
    /// "Ripping the samples…" or what went wrong; "" once they are ready.
    pub status: String,
    pub ready: bool,
    /// "A", "B"...
    pub banks: Vec<String>,
    pub bank: u32,
    /// The bank shown: its 16 pads, the top row first.
    pub pads: Vec<PadItem>,
    pub chosen: u32,
    /// "12 of 20 samples chosen".
    pub chosen_text: String,
}

/// A pad, as shown.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PadItem {
    /// Its place among all the pads (bank after bank), for the engine's
    /// pad calls.
    pub slot: u32,
    /// "A13": its bank and number (pad 1 at the bottom left).
    pub label: String,
    /// The sample on it ("Acoustic Snare (A4)"); "" for an empty pad.
    pub name: String,
    /// 0 empty, 1 a drum (or sound), 2 an instrument.
    pub kind: u8,
    pub chosen: bool,
    /// An instrument's root note ("C#2"), "" for a drum.
    pub note: String,
    /// It loops (plays while held).
    pub looped: bool,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct LyricLine {
    /// When it is sung, ms; -1 for untimed lyrics.
    pub ms: i64,
    pub text: String,
}

/// The playing track's lyrics.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct LyricsInfo {
    pub title: String,
    /// "From Song.lrc · timed"; "" when none were found.
    pub source: String,
    /// The lines are timed: the current one can be followed.
    pub synced: bool,
    pub lines: Vec<LyricLine>,
    /// Why there are none (and where to put them).
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TabNote {
    /// Across the line, 0..1.
    pub x: f32,
    /// 0 is the lowest string.
    pub string: u8,
    pub fret: u8,
    /// Played softer than the notes around it (an echo): shown in
    /// brackets, dimmer.
    pub soft: bool,
    /// When its chord is played, to play from it.
    pub ms: u64,
}

/// A note head on the staff (standard notation).
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct StaffHead {
    /// 0 the staff's bottom line, 1 the space above it, 8 the top line;
    /// ledger lines below 0 and above 8.
    pub pos: i32,
    /// 0 none, 1 sharp, 2 flat, 3 natural.
    pub accidental: u8,
    /// Set beside the stem (a second): -1 left, 1 right, 0 on it.
    pub side: i8,
    /// Played softer (an echo): drawn dimmer.
    pub soft: bool,
}

/// A chord (or a single note) on the staff, under its fret numbers.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct StaffChord {
    /// Across the line, 0..1: where the tab has it.
    pub x: f32,
    /// When it is played, to play from it.
    pub ms: u64,
    /// Lowest first.
    pub heads: Vec<StaffHead>,
    /// Whole and half notes have hollow heads.
    pub hollow: bool,
    /// Whole notes have none.
    pub stem: bool,
    /// Its stem goes up from the heads (else down).
    pub up: bool,
    /// Eighths have one, sixteenths two, thirty-seconds three.
    pub flags: u8,
    pub dotted: bool,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TabLine {
    pub start_ms: u64,
    pub end_ms: u64,
    /// "1:04".
    pub label: String,
    pub notes: Vec<TabNote>,
    /// Where the playhead is when, in time order: straight between them.
    pub marks: Vec<TabMark>,
    /// The bars across the line.
    pub bars: Vec<TabBar>,
    /// The line in standard notation.
    pub staff: Vec<StaffChord>,
}

/// A bar across a line of tab: from `x0` to `x1` (0..1), with its bar line
/// at `x0` if it starts on this line.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TabBar {
    pub x0: f32,
    pub x1: f32,
    pub index: u32,
    pub line: bool,
    /// Its number, "12".
    pub label: String,
    /// Chosen, to nudge along the neck on its own.
    pub selected: bool,
    /// Nudged on its own.
    pub nudged: bool,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TabMark {
    pub ms: u64,
    /// Across the line, 0..1.
    pub x: f32,
}

/// The guitar tab of the playing track.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TabsState {
    pub shown: bool,
    pub title: String,
    /// Working out the notes.
    pub busy: bool,
    /// Why there is no tab ("" if there is one, or it is being made).
    pub message: String,
    /// The pitched parts' names, and the one shown.
    pub parts: Vec<String>,
    pub part: u32,
    /// What the shown part can be merged with ("With Pulse 2 · ..."), and
    /// if it is a merge, a way to take it apart: see `merge_tab_part`.
    pub merge_items: Vec<String>,
    /// The tunings to choose from, ending with "Custom…" (which makes a
    /// tuning of one's own from the one in use) until there is one.
    pub tunings: Vec<String>,
    pub tuning: u32,
    /// String names, lowest first.
    pub strings: Vec<String>,
    /// A tuning of the player's own is in use.
    pub custom: bool,
    /// Its strings with their octaves ("E2"), lowest first; empty until
    /// there is one.
    pub custom_strings: Vec<String>,
    /// The tunings it can be started again from.
    pub custom_bases: Vec<String>,
    /// The most strings it can have.
    pub max_strings: u32,
    /// Standard notation is written on the bass clef (else the treble).
    pub bass_clef: bool,
    pub lines: Vec<TabLine>,
    /// "Moved down an octave to fit."
    pub detail: String,
    /// The tab as text, to copy.
    pub text: String,
    /// Moved by hand, for this track and part (until the app closes):
    /// octaves up (down if negative), and steps up the neck (of the chosen
    /// bars, if any are).
    pub octave: i32,
    pub position: i32,
    /// Whether it can be moved further up, or down, the neck.
    pub can_up: bool,
    pub can_down: bool,
    /// Something to put back (the part, or the chosen bars).
    pub adjusted: bool,
    /// The bars chosen to nudge on their own: "Bar 12", "Bars 3–5"; "".
    pub selection: String,
    /// There are bars (they could be found).
    pub has_bars: bool,
    /// "4/4, ♩ = 120 · guessed from the notes".
    pub meter_text: String,
    /// The time signatures to choose from ("As found" first), and the one
    /// used.
    pub sigs: Vec<String>,
    pub sig: u32,
    /// The beat made faster (by powers of two) or slower.
    pub speed: i32,
    /// The bars were changed by hand.
    pub meter_adjusted: bool,
    /// Every part, to mute and solo: those shown as tab (in the order of
    /// `parts`), then the drums.
    pub mix: Vec<TabPart>,
    /// Muting is heard (the track plays through the SoundFont: a MIDI or
    /// tab file, or a chiptune in MIDI mode).
    pub can_mute: bool,
    pub any_muted: bool,
    /// The shown part on the fretboard, through the song.
    pub fretboard: Option<Fretboard>,
}

/// A row of the guitar tab's list of parts.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TabPart {
    pub name: String,
    /// What it is played on, "Electric guitar".
    pub kind: String,
    /// Its icon, on a 24 × 24 grid: a stroked path and a filled one.
    pub icon_line: String,
    pub icon_solid: String,
    /// Its index among the parts shown as tab (-1 for the drums, which
    /// can't be).
    pub pick: i32,
    pub muted: bool,
    pub soloed: bool,
    /// Heard, as muting and soloing leave it.
    pub audible: bool,
    /// Muting it is heard (not drums found across a chip's voices, as the
    /// chip plays them).
    pub can_mute: bool,
}

/// The shown part's notes on the neck, each in a group (a bar, or a line
/// of tab without bars): at a moment, the fretboard shows the notes of the
/// group playing, those sounding lit.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Fretboard {
    /// String names, lowest first.
    pub strings: Vec<String>,
    pub frets: u32,
    pub notes: Vec<FretNote>,
    /// Where each group starts and ends (ms), in time order.
    pub groups: Vec<FretGroup>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FretNote {
    pub start_ms: u64,
    pub end_ms: u64,
    /// 0 is the lowest string.
    pub string: u8,
    pub fret: u8,
    /// "Bb".
    pub name: String,
    pub group: u32,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FretGroup {
    pub start_ms: u64,
    pub end_ms: u64,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct InfoField {
    pub label: String,
    pub value: String,
}

/// A track's properties.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TrackInfo {
    pub title: String,
    pub fields: Vec<InfoField>,
}

/// Something to show once.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum UiEvent {
    Toast {
        text: String,
        error: bool,
    },
    /// Show the file browser (a track revealed, a downloaded archive, or
    /// play with nothing to play).
    OpenBrowser,
    /// Show the export dialog: what [`Engine::prepare_export_entries`] was
    /// asked for is ready.
    OpenExport,
    /// A share wants a login (another one, if `user` is signed in): ask for
    /// it, then call [`Engine::open_share`].
    SignIn {
        address: String,
        user: String,
        /// What the server said.
        reason: String,
    },
}
