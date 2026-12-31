//! Muting instruments in any recording: a neural network (Demucs v4 or
//! Spleeter, downloaded when asked for) splits the sound into stems (drums,
//! bass, vocals...), and those muted are left out. Playback works a little
//! ahead of what is heard ([`stage`]); exports go through [`filter`].
//!
//! What is muted is for whatever plays, as the speed and pitch are, and
//! never saved; the model chosen is.

mod fetch;
mod net;
mod panel;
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
        fetch::state(self)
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

static CHOICE: Mutex<(Model, u8)> = Mutex::new((Model::Demucs6, 0));
static GENERATION: AtomicU64 = AtomicU64::new(1);
/// The playback speed, as f32 bits: faster, it needs the stems sooner.
static SPEED: AtomicU32 = AtomicU32::new(0x3f80_0000);
static STATUS: Mutex<Status> = Mutex::new(Status::Off);

/// What playback leaves out, and the model that finds it.
pub fn set(model: Model, muted: u8) {
    let mut c = CHOICE.lock().unwrap();
    if *c != (model, muted) {
        *c = (model, muted);
        GENERATION.fetch_add(1, Ordering::AcqRel);
    }
}

/// The model, and what is muted of what it tells apart: nothing until it is
/// downloaded.
pub fn get() -> (Model, u8) {
    let (model, muted) = *CHOICE.lock().unwrap();
    let muted = model.muted(muted);
    let muted = if muted != 0 && model.installed() {
        muted
    } else {
        0
    };
    (model, muted)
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
    f32::from_bits(SPEED.load(Ordering::Relaxed)).clamp(0.25, 4.0) as f64
}

/// How the muting of what plays is getting on.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Status {
    /// Nothing is muted.
    #[default]
    Off,
    /// The original plays until the first of it is ready.
    Preparing,
    /// Playback waits for it, about this many seconds more if known.
    Waiting(Option<u32>),
    /// Heard.
    On,
    Failed(String),
}

impl Status {
    /// For people; "" when there is nothing to say.
    pub fn text(&self) -> String {
        match self {
            Status::Off | Status::On => String::new(),
            Status::Preparing => "Separating the instruments…".into(),
            Status::Waiting(Some(s)) if *s >= 60 => {
                format!("Separating: plays in about {} min", s.div_ceil(60))
            }
            Status::Waiting(Some(s)) if *s >= 3 => {
                format!("Separating: plays in about {s} s")
            }
            Status::Waiting(_) => "Separating: about to play…".into(),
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
    fn models_by_id() {
        for m in Model::ALL {
            assert_eq!(Model::from_id(m.id()), m);
        }
        assert_eq!(Model::from_id("?"), Model::Demucs6);
    }
}
