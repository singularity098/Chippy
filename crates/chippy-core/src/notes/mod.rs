//! Notes from chiptunes: what each channel of the sound chip plays, worked
//! out from the writes the tune makes to the chip's registers.
//!
//! Most chiptune formats hold no notes, only the game's sound driver (NSF,
//! SPC) or a log of its register writes (VGM, GYM). Watching those writes
//! gives each channel's pitch and when it starts and stops sounding, which
//! [`Voice`] turns into notes. How exact the result is depends on the chip:
//!
//! * NES, Genesis (YM2612 and SN76489): the registers hold the frequency,
//!   so the notes are exact.
//! * SNES: the DSP plays samples, and its pitch register only says how fast.
//!   The note also depends on the pitch the sample was recorded at, which
//!   [`spc`] measures from the sample itself.

use anyhow::{bail, Result};

use crate::vfs::Location;

mod brr;
mod chips;
mod gba;
pub mod gm;
pub mod instrument;
pub mod midi;
mod module;
mod nds;
mod nes;
mod nesdrums;
mod nesx;
mod pcm;
mod psx;
mod sampled;
mod sdat;
mod sgc;
pub(crate) mod sid;
pub mod smf;
mod spc;
pub mod style;
mod vgm;
pub mod voices;
mod wsr;

pub mod rip;

pub use spc::{SampleInfo, SamplePcm};

// The notes, bars and tab themselves live in the `tablature` crate, shared
// with anything else that works with tab; they are re-exported here so the
// rest of Chippy finds them where it always has.
pub use tablature::{gp5, key_name, musicxml, score, staff, tab, Note, Part};

/// Beats and bars ([`tablature::meter`]), and [`meter::find`] to get them
/// for a transcribed track.
pub mod meter {
    pub use tablature::meter::*;

    use super::Transcription;

    /// The bars of a track: as its file says, or worked out from its notes.
    pub fn find(t: &Transcription, end_ms: f64) -> Option<Meter> {
        match &t.meter {
            Some(m) => Some(m.clone()),
            None => guess(&t.parts, end_ms),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Transcription {
    pub system: String,
    pub parts: Vec<Part>,
    /// Each instrument sample the tune uses (on the chips that play
    /// samples, and in modules), with its measured pitch and its sound.
    pub samples: Vec<SampleInfo>,
    /// Things worth knowing about how good the result is.
    pub notes: Vec<String>,
    /// Where the bars fall, when the file says (MIDI files, and tracker
    /// modules' rows and patterns); see [`meter::find`].
    pub meter: Option<meter::Meter>,
}

/// Finds the notes in `loc` (subtrack `sub` of a multi-track file), over its
/// first `max_ms` milliseconds, or its own length.
pub fn transcribe(loc: &Location, sub: Option<u32>, max_ms: Option<u64>) -> Result<Transcription> {
    let name = loc.name();
    let ext = crate::formats::extension(&name);
    let track = sub.unwrap_or(0);
    let mut t = match ext.as_str() {
        "nsf" | "nsfe" => nes::transcribe(loc, track, max_ms)?,
        "spc" => spc::transcribe(loc, max_ms)?,
        "vgm" | "vgz" | "gym" => vgm::transcribe(loc, max_ms)?,
        "ay" | "gbs" | "hes" | "kss" | "sap" => chips::transcribe_gme(loc, &ext, track, max_ms)?,
        "sgc" => sgc::transcribe(loc, sub, max_ms)?,
        "wsr" => wsr::transcribe(loc, sub, max_ms)?,
        e if PLAYSTATION.contains(&e) => psx::transcribe(loc, max_ms)?,
        "2sf" | "mini2sf" => nds::transcribe(loc, max_ms)?,
        "gsf" | "minigsf" => gba::transcribe(loc, max_ms)?,
        "gba" => gba::transcribe_rom(loc, track, max_ms)?,
        "sdat" | "nds" => sdat::transcribe(loc, sub, max_ms)?,
        e if crate::formats::SID.contains(&e) => sid::transcribe(loc, sub, max_ms)?,
        e if crate::formats::MODULES.contains(&e) => module::transcribe(loc, max_ms)?,
        e if crate::formats::TAB.contains(&e) => {
            let mut t = from_song(crate::decode::tabfile::read(loc)?);
            if let Some(max) = max_ms {
                t.cut(max as f64);
            }
            t
        }
        e if crate::formats::MIDI.contains(&e) => {
            let data = loc.read()?;
            let mut t = smf::read(&crate::decode::dosmidi::to_smf(&data, track)?)?;
            if let Some(max) = max_ms {
                t.cut(max as f64);
            }
            t
        }
        _ => bail!("can't find the notes in .{ext} files"),
    };
    t.parts.retain(|p| !p.notes.is_empty());
    Ok(t)
}

/// PlayStation and PlayStation 2 formats, read through their SPUs.
const PLAYSTATION: &[&str] = &[
    "psf", "minipsf", "psf1", "minipsf1", "psf2", "minipsf2", "spu",
];

/// Whether [`transcribe`] can find the notes of a file with this name.
pub fn supported(name: &str) -> bool {
    let ext = crate::formats::extension(name);
    let e = ext.as_str();
    matches!(
        e,
        "nsf"
            | "nsfe"
            | "spc"
            | "vgm"
            | "vgz"
            | "gym"
            | "ay"
            | "gbs"
            | "hes"
            | "kss"
            | "sap"
            | "sgc"
            | "wsr"
            | "2sf"
            | "mini2sf"
            | "gsf"
            | "minigsf"
            | "gba"
            | "sdat"
            | "nds"
    ) || PLAYSTATION.contains(&e)
        || crate::formats::SID.contains(&e)
        || crate::formats::MODULES.contains(&e)
        || crate::formats::MIDI.contains(&e)
        || crate::formats::TAB.contains(&e)
}

/// A song read from a tab file as a transcription: its parts, each on the
/// strings it is written for, and its bars as the file has them.
pub fn from_song(song: tablature::Song) -> Transcription {
    Transcription {
        system: song.format,
        parts: song.parts,
        samples: Vec::new(),
        notes: Vec::new(),
        meter: Some(song.meter),
    }
}

impl Transcription {
    /// Drops what starts after `ms`, and ends what is still sounding there.
    pub fn cut(&mut self, ms: f64) {
        for p in &mut self.parts {
            p.retain_notes(|n| n.start_ms < ms);
            for n in &mut p.notes {
                n.dur_ms = n.dur_ms.min(ms - n.start_ms);
            }
            p.programs.retain(|(t, _)| *t < ms);
            p.pans.retain(|(t, _)| *t < ms);
        }
    }

    /// When the last note ends, ms.
    pub fn end_ms(&self) -> f64 {
        self.parts
            .iter()
            .flat_map(|p| p.notes.iter())
            .map(|n| n.start_ms + n.dur_ms)
            .fold(0.0, f64::max)
    }
}

/// The note nearest a frequency, as a fractional MIDI note number.
pub(crate) fn hz_to_key(hz: f64) -> f64 {
    69.0 + 12.0 * (hz / 440.0).log2()
}

/// How far a held note's pitch must move (in semitones) before it counts as
/// a new note rather than vibrato.
const SPLIT: f64 = 0.75;
/// A pitch change this soon after an attack retunes that note: drivers often
/// key a voice on and set its pitch a moment apart.
const SETTLE_MS: f64 = 4.0;
/// Notes reached by sliding that are shorter than this are folded into the
/// note before them (vibrato and slides passing through), as are slides
/// back to the same note.
const MIN_LEGATO_MS: f64 = 30.0;

/// Turns one channel's pitch and on/off changes into notes. Each channel
/// plays one note at a time.
#[derive(Default)]
pub(crate) struct Voice {
    cur: Option<Note>,
    notes: Vec<Note>,
}

impl Voice {
    fn key_of(pitch: f64) -> Option<u8> {
        let k = pitch.round();
        (0.0..=127.0).contains(&k).then_some(k as u8)
    }

    /// A new note starts (an attack), at `pitch` (a fractional MIDI key).
    pub fn attack(&mut self, t: f64, pitch: f64, velocity: u8) {
        self.release(t);
        if let Some(key) = Self::key_of(pitch) {
            self.cur = Some(Note {
                start_ms: t,
                dur_ms: 0.0,
                key,
                velocity: velocity.clamp(1, 127),
                legato: false,
            });
        }
    }

    /// The sounding note's pitch is now `pitch`.
    pub fn pitch(&mut self, t: f64, pitch: f64) {
        let Some(cur) = &mut self.cur else { return };
        if (pitch - cur.key as f64).abs() < SPLIT {
            return;
        }
        let Some(key) = Self::key_of(pitch) else {
            return self.release(t);
        };
        if t - cur.start_ms <= SETTLE_MS && !cur.legato {
            cur.key = key;
            return;
        }
        let velocity = cur.velocity;
        self.release(t);
        self.cur = Some(Note {
            start_ms: t,
            dur_ms: 0.0,
            key,
            velocity,
            legato: true,
        });
    }

    pub fn velocity(&mut self, velocity: u8) {
        if let Some(cur) = &mut self.cur {
            cur.velocity = cur.velocity.max(velocity.clamp(1, 127));
        }
    }

    /// The note started at `start` (ms) is this loud after all, if it is
    /// the one sounding.
    pub fn set_velocity(&mut self, start: f64, velocity: u8) {
        if let Some(cur) = self.cur.as_mut().filter(|c| c.start_ms == start) {
            cur.velocity = velocity.clamp(1, 127);
        }
    }

    pub fn sounding(&self) -> bool {
        self.cur.is_some()
    }

    /// The sounding note (if any) stops.
    pub fn release(&mut self, t: f64) {
        if let Some(mut n) = self.cur.take() {
            n.dur_ms = (t - n.start_ms).max(0.0);
            if n.dur_ms > 0.0 {
                self.notes.push(n);
            }
        }
    }

    pub fn finish(mut self, t: f64) -> Vec<Note> {
        self.release(t);
        let mut out: Vec<Note> = Vec::with_capacity(self.notes.len());
        for n in self.notes {
            if let Some(prev) = out.last_mut() {
                let joined = (prev.start_ms + prev.dur_ms - n.start_ms).abs() < 0.01;
                if n.legato && joined && (n.dur_ms < MIN_LEGATO_MS || n.key == prev.key) {
                    prev.dur_ms += n.dur_ms;
                    continue;
                }
            }
            out.push(n);
        }
        out
    }
}

/// Takes the notes that start at `times` (ms, in order) out of `notes`,
/// with the notes slid to from them: a sample found to be a drum after all
/// (see [`instrument::hidden_kick`]). Their velocities, in order.
pub(crate) fn take_notes_at(notes: &mut Vec<Note>, times: &[f64]) -> Vec<u8> {
    let mut taken = Vec::new();
    let mut taking = false;
    notes.retain(|n| {
        if times.iter().any(|&t| (t - n.start_ms).abs() < 0.5) {
            taken.push(n.velocity);
            taking = true;
            return false;
        }
        if !(taking && n.legato) {
            taking = false;
        }
        !taking
    });
    taken
}

/// Drum hits, from noise channels and samples.
#[derive(Default)]
pub(crate) struct Drums {
    notes: Vec<Note>,
}

impl Drums {
    pub fn hit(&mut self, t: f64, key: u8, velocity: u8) {
        self.notes.push(Note {
            start_ms: t,
            dur_ms: 60.0,
            key,
            velocity: velocity.clamp(1, 127),
            legato: false,
        });
    }

    pub fn finish(mut self) -> Vec<Note> {
        self.notes
            .sort_by(|a, b| a.start_ms.total_cmp(&b.start_ms).then(a.key.cmp(&b.key)));
        self.notes
    }
}

/// Writes `data` to a file called `name` and finds its notes (tests).
#[cfg(test)]
pub(crate) fn transcribe_bytes(
    name: &str,
    data: &[u8],
    sub: Option<u32>,
    ms: u64,
) -> Transcription {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(name);
    std::fs::write(&path, data).unwrap();
    let loc = match crate::vfs::resolve(&path).unwrap() {
        crate::vfs::Node::Tracks(l) => l,
        n => panic!("{n:?}"),
    };
    transcribe(&loc, sub, Some(ms)).unwrap()
}

/// The part called `name` (tests).
#[cfg(test)]
pub(crate) fn part<'a>(t: &'a Transcription, name: &str) -> &'a Part {
    t.parts.iter().find(|p| p.name == name).unwrap_or_else(|| {
        panic!(
            "no part {name}: {:?}",
            t.parts.iter().map(|p| &p.name).collect::<Vec<_>>()
        )
    })
}

/// A part's notes as (key, start in 10 ms steps) (tests).
#[cfg(test)]
pub(crate) fn keys_at(p: &Part) -> Vec<(u8, i64)> {
    p.notes
        .iter()
        .map(|n| (n.key, (n.start_ms / 10.0).round() as i64))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_a_drums_notes_out_with_their_slides() {
        let n = |t: f64, key: u8, legato: bool| Note {
            start_ms: t,
            dur_ms: 10.0,
            key,
            velocity: 90,
            legato,
        };
        let mut notes = vec![
            n(0.0, 40, false),
            n(10.0, 37, false),
            n(20.0, 38, true),
            n(30.0, 41, false),
        ];
        let taken = take_notes_at(&mut notes, &[10.0]);
        assert_eq!(taken, vec![90]);
        let keys: Vec<u8> = notes.iter().map(|n| n.key).collect();
        assert_eq!(keys, vec![40, 41]);
    }

    #[test]
    fn voice_turns_changes_into_notes() {
        let mut v = Voice::default();
        v.attack(0.0, 60.1, 100);
        v.pitch(10.0, 60.4); // vibrato: same note
        v.pitch(100.0, 62.0); // a slide to a new note
        v.release(200.0);
        v.attack(250.0, 64.0, 90);
        v.pitch(251.0, 67.0); // pitch set just after the key-on
        let notes = v.finish(300.0);
        let keys: Vec<_> = notes.iter().map(|n| (n.key, n.legato)).collect();
        assert_eq!(keys, vec![(60, false), (62, true), (67, false)]);
        assert_eq!(notes[0].dur_ms, 100.0);
        assert_eq!(notes[1].dur_ms, 100.0);
    }

    #[test]
    fn short_slides_fold_into_the_note_before() {
        let mut v = Voice::default();
        v.attack(0.0, 60.0, 100);
        v.pitch(100.0, 61.0);
        v.pitch(110.0, 60.0);
        let notes = v.finish(200.0);
        assert_eq!(notes.len(), 1);
        assert_eq!((notes[0].key, notes[0].dur_ms), (60, 200.0));
    }

    #[test]
    fn hz_to_key_finds_a4() {
        assert!((hz_to_key(440.0) - 69.0).abs() < 1e-9);
    }
}
