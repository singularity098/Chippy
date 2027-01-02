//! Muting instruments in any recording: a neural network (Demucs v4 or
//! Spleeter, downloaded when asked for) splits the sound into stems (drums,
//! bass, vocals...), and those muted are left out. Playback works a little
//! ahead of what is heard ([`stage`]); exports go through [`filter`].
//!
//! Each also has a fader, to play it louder or quieter ([`Levels`]).
//!
//! Both last as long as the playlist does ([`Panel::reset`]), and are never
//! saved; the model chosen is.

mod fetch;
mod net;
mod panel;
mod probe;
pub(crate) mod stage;

pub use fetch::{cancel_download, delete, download, Download};
pub use panel::{Cut, ModelRow, Panel, Row, View};
pub use stage::{filter, split, Stage, Step};

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Mutex;

/// The rate the models work at, and what comes out of them.
pub const RATE: u32 = 44_100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stem {
    Drums,
    Bass,
    Vocals,
    Guitar,
    Piano,
    Other,
}

impl Stem {
    /// As listed.
    pub const ALL: [Stem; 6] = [
        Stem::Drums,
        Stem::Bass,
        Stem::Vocals,
        Stem::Guitar,
        Stem::Piano,
        Stem::Other,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Stem::Drums => "Drums",
            Stem::Bass => "Bass",
            Stem::Vocals => "Vocals",
            Stem::Guitar => "Guitar",
            Stem::Piano => "Piano",
            Stem::Other => "Everything else",
        }
    }

    /// Its bit in a set of stems.
    pub fn bit(self) -> u8 {
        1 << self as u8
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Model {
    /// Demucs v4 with guitar and piano (htdemucs_6s).
    #[default]
    Demucs6,
    /// Demucs v4 (htdemucs).
    Demucs4,
    Spleeter,
}

impl Model {
    pub const ALL: [Model; 3] = [Model::Demucs6, Model::Demucs4, Model::Spleeter];

    /// What the settings keep it as.
    pub fn id(self) -> &'static str {
        match self {
            Model::Demucs6 => "demucs6",
            Model::Demucs4 => "demucs4",
            Model::Spleeter => "spleeter",
        }
    }

    pub fn from_id(id: &str) -> Model {
        Self::ALL
            .into_iter()
            .find(|m| m.id() == id)
            .unwrap_or_default()
    }

    pub fn name(self) -> &'static str {
        match self {
            Model::Demucs6 => "Demucs v4, 6 instruments",
            Model::Demucs4 => "Demucs v4, 4 instruments",
            Model::Spleeter => "Spleeter",
        }
    }

    /// What it is good for, in a few words.
    pub fn detail(self) -> &'static str {
        match self {
            Model::Demucs6 => "Guitar and piano too, less cleanly",
            Model::Demucs4 => "The cleanest drums, bass and vocals",
            Model::Spleeter => "Much faster, rougher: for slower devices",
        }
    }

    /// The stems it splits into, in the order it gives them.
    pub fn stems(self) -> &'static [Stem] {
        use Stem::*;
        match self {
            Model::Demucs6 => &[Drums, Bass, Other, Vocals, Guitar, Piano],
            Model::Demucs4 => &[Drums, Bass, Other, Vocals],
            Model::Spleeter => &[Vocals, Drums, Bass, Other],
        }
    }

    /// The same, as listed.
    pub fn listed(self) -> impl Iterator<Item = Stem> {
        Stem::ALL
            .into_iter()
            .filter(move |s| self.stems().contains(s))
    }

    fn mask(self) -> u8 {
        self.stems().iter().map(|s| s.bit()).sum()
    }

    /// Those of the stems in `muted` that it tells apart.
    pub fn muted(self, muted: u8) -> u8 {
        muted & self.mask()
    }

    /// It is downloaded, with what runs it.
    pub fn installed(self) -> bool {
        fetch::installed(self)
    }

    /// "136 MB", with what runs it if that isn't there yet.
    pub fn size_text(self) -> String {
        format!("{} MB", fetch::to_download(self).div_ceil(1_000_000))
    }

    /// Its download, while it goes on (or how it failed).
    pub fn download(self) -> Option<Download> {
        fetch::state(fetch::What::Model(self))
    }
}

/// "Without drums and bass", "Only vocals", or "All playing".
pub fn muted_text(model: Model, muted: u8) -> String {
    let muted = model.muted(muted);
    if muted == 0 {
        return "All playing".into();
    }
    let names = |on: bool| -> Vec<String> {
        model
            .listed()
            .filter(|s| (muted & s.bit() != 0) == on)
            .map(|s| s.name().to_lowercase())
            .collect()
    };
    let (out, kept) = (names(true), names(false));
    match kept.len() {
        0 => "All muted".into(),
        1 => format!("Only {}", kept[0]),
        _ if out.len() == 1 => format!("No {}", out[0]),
        _ => format!("No {}", out.join(", ")),
    }
}

/// The quietest a fader goes: nothing of it is heard. The loudest: 12 dB.
pub const SILENT: i8 = -60;
pub const LOUDEST: i8 = 12;
/// Where 0 dB is on a fader (0..1).
const UNITY: f32 = 0.75;

/// How loud a fader at `at` (0..1) has a stem, in whole dB: even steps
/// above 0 dB, and below it ever bigger ones down to [`SILENT`].
pub fn fader_db(at: f32) -> i8 {
    // (It catches at 0.)
    if (at - UNITY).abs() < 0.015 {
        return 0;
    }
    let db = if at > UNITY {
        (at.min(1.0) - UNITY) / (1.0 - UNITY) * LOUDEST as f32
    } else {
        40.0 * (at.max(1e-4) / UNITY).log10()
    };
    db.round().max(SILENT as f32) as i8
}

/// Where the fader is for that.
pub fn fader_at(db: i8) -> f32 {
    match db {
        SILENT => 0.0,
        0.. => UNITY + (1.0 - UNITY) * db as f32 / LOUDEST as f32,
        _ => UNITY * 10f32.powf(db as f32 / 40.0),
    }
}

/// "+3 dB", "−∞ dB".
pub fn db_text(db: i8) -> String {
    match db {
        SILENT => "−∞ dB".into(),
        0 => "0 dB".into(),
        1.. => format!("+{db} dB"),
        _ => format!("−{} dB", -db),
    }
}

/// How loud each stem plays: those muted, and the faders. By default as
/// they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Levels {
    /// The bits of those muted, wherever their faders are.
    pub muted: u8,
    /// The bits of those soloed: while there are any, they alone are heard.
    pub solo: u8,
    db: [i8; 6],
}

impl Levels {
    pub const fn without(muted: u8) -> Levels {
        Levels {
            muted,
            solo: 0,
            db: [0; 6],
        }
    }

    pub fn set(&mut self, stem: Stem, db: i8) {
        self.db[stem as usize] = db.clamp(SILENT, LOUDEST);
    }

    pub fn db(&self, stem: Stem) -> i8 {
        self.db[stem as usize]
    }

    /// Left out: those muted, or all but those soloed.
    fn silences(&self, stem: Stem) -> bool {
        match self.solo {
            0 => self.muted & stem.bit() != 0,
            solo => solo & stem.bit() == 0,
        }
    }

    /// The bits of those `model` leaves out.
    pub fn left_out(&self, model: Model) -> u8 {
        let l = self.of(model);
        model
            .listed()
            .filter(|s| l.silences(*s))
            .map(Stem::bit)
            .sum()
    }

    /// What it is multiplied by.
    fn gain(&self, stem: Stem) -> f32 {
        match self.db(stem) {
            _ if self.silences(stem) => 0.0,
            SILENT => 0.0,
            0 => 1.0,
            db => 10f32.powf(db as f32 / 20.0),
        }
    }

    /// All of them as they are.
    pub fn plain(&self) -> bool {
        *self == Levels::default()
    }

    /// Those of the stems that `model` tells apart.
    fn of(mut self, model: Model) -> Levels {
        self.muted = model.muted(self.muted);
        // (A solo of one it doesn't know would leave nothing.)
        self.solo = model.muted(self.solo);
        for s in Stem::ALL {
            if !model.stems().contains(&s) {
                self.db[s as usize] = 0;
            }
        }
        self
    }
}

/// "No drums", "Drums +3 dB", "No drums, levels changed", or "All playing".
pub fn levels_text(model: Model, levels: &Levels) -> String {
    let levels = levels.of(model);
    let out = levels.left_out(model);
    let moved: Vec<Stem> = model
        .listed()
        .filter(|s| levels.db(*s) != 0 && out & s.bit() == 0)
        .collect();
    match (moved.as_slice(), out) {
        ([], _) => muted_text(model, out),
        ([s], 0) => format!("{} {}", s.name(), db_text(levels.db(*s))),
        (_, 0) => "Levels changed".into(),
        _ => format!("{}, levels changed", muted_text(model, out)),
    }
}

static CHOICE: Mutex<(Model, Levels)> = Mutex::new((Model::Demucs6, Levels::without(0)));
static GENERATION: AtomicU64 = AtomicU64::new(1);
/// The playback speed, as f32 bits: faster, it needs the stems sooner.
static SPEED: AtomicU32 = AtomicU32::new(0x3f80_0000);
static STATUS: Mutex<Status> = Mutex::new(Status::Off);

/// How loud playback has each stem, and the model that finds them.
pub fn set(model: Model, levels: Levels) {
    let mut c = CHOICE.lock().unwrap();
    if *c != (model, levels) {
        *c = (model, levels);
        GENERATION.fetch_add(1, Ordering::AcqRel);
    }
}

/// The model, and how loud each stem it tells apart is: as they are until it
/// is downloaded.
pub fn get() -> (Model, Levels) {
    let (model, levels) = *CHOICE.lock().unwrap();
    let levels = levels.of(model);
    let there = !levels.plain() && model.installed();
    (model, if there { levels } else { Levels::default() })
}

/// Bumped each time that may have changed.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

fn changed() {
    GENERATION.fetch_add(1, Ordering::AcqRel);
}

pub(crate) fn set_speed(speed: f32) {
    SPEED.store(speed.to_bits(), Ordering::Relaxed);
}

fn speed() -> f64 {
    f32::from_bits(SPEED.load(Ordering::Relaxed)).clamp(0.25, 100.0) as f64
}

/// How the muting of what plays is getting on.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Status {
    /// Everything plays as it is.
    #[default]
    Off,
    /// The original plays until enough of it is ready, about this many
    /// seconds more if known.
    Preparing(Option<u32>),
    /// Heard.
    On,
    /// Paused, this much of the rest (percent) is ready to be heard.
    Ahead(u8),
    Failed(String),
}

impl Status {
    /// For people; "" when there is nothing to say.
    pub fn text(&self) -> String {
        match self {
            Status::Off | Status::On => String::new(),
            Status::Preparing(Some(s)) if *s >= 60 => {
                format!("Separating the instruments · about {} min", s.div_ceil(60))
            }
            Status::Preparing(Some(s)) if *s >= 3 => {
                format!("Separating the instruments · about {s} s")
            }
            Status::Ahead(percent) => {
                format!("Separating the rest of the track · {percent}%")
            }
            Status::Preparing(_) => "Separating the instruments…".into(),
            Status::Failed(e) => format!("Couldn't separate this: {e}"),
        }
    }
}

pub fn status() -> Status {
    STATUS.lock().unwrap().clone()
}

pub(crate) fn set_status(s: Status) {
    let mut now = STATUS.lock().unwrap();
    if *now != s {
        *now = s;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_is_muted() {
        let (d, b, v) = (Stem::Drums.bit(), Stem::Bass.bit(), Stem::Vocals.bit());
        let m = Model::Demucs4;
        assert_eq!(muted_text(m, 0), "All playing");
        assert_eq!(muted_text(m, d), "No drums");
        assert_eq!(muted_text(m, d | b), "No drums, bass");
        assert_eq!(muted_text(m, m.mask() & !v), "Only vocals");
        assert_eq!(muted_text(m, 0xff), "All muted");
        // It doesn't know a guitar from the rest.
        assert_eq!(muted_text(m, Stem::Guitar.bit()), "All playing");
    }

    #[test]
    fn solo_wins_over_mute() {
        let (d, b, v) = (Stem::Drums.bit(), Stem::Bass.bit(), Stem::Vocals.bit());
        let m = Model::Demucs4;
        let mut l = Levels::without(v);
        l.solo = v;
        assert_eq!(levels_text(m, &l), "Only vocals");
        assert_eq!((l.gain(Stem::Vocals), l.gain(Stem::Drums)), (1.0, 0.0));
        l.solo = v | d;
        assert_eq!(l.left_out(m), b | Stem::Other.bit());
        // Out of the solo, what was muted stays muted.
        l.solo = 0;
        assert_eq!(l.left_out(m), v);
        // A solo of one it doesn't know is none.
        l.solo = Stem::Guitar.bit();
        assert_eq!(l.of(m).left_out(m), v);
        assert_eq!(l.of(m).gain(Stem::Drums), 1.0);
    }

    #[test]
    fn faders_go_from_silent_to_12_db() {
        for db in SILENT..=LOUDEST {
            // (Some of the lowest share a place.)
            assert!((fader_db(fader_at(db)) - db).abs() <= 1, "{db}");
        }
        assert_eq!((fader_db(0.0), fader_db(0.75), fader_db(1.0)), (-60, 0, 12));
        assert_eq!((fader_db(-1.0), fader_db(2.0)), (-60, 12));
        let m = Model::Demucs4;
        let mut l = Levels::default();
        l.set(Stem::Bass, 40);
        assert_eq!(levels_text(m, &l), "Bass +12 dB");
        l.muted = Stem::Bass.bit();
        assert_eq!(levels_text(m, &l), "No bass");
        l.set(Stem::Vocals, -3);
        assert_eq!(levels_text(m, &l), "No bass, levels changed");
        // It doesn't know a guitar from the rest.
        let mut l = Levels::default();
        l.set(Stem::Guitar, SILENT);
        assert_eq!(levels_text(m, &l), "All playing");
        assert!(l.of(m).plain() && !l.of(Model::Demucs6).plain());
    }

    #[test]
    fn models_by_id() {
        for m in Model::ALL {
            assert_eq!(Model::from_id(m.id()), m);
        }
        assert_eq!(Model::from_id("?"), Model::Demucs6);
    }
}
