//! Sample pads: the samples ripped from a track (see
//! [`chippy_core::notes::rip`]) laid out on banks of 4×4 pads, as on a
//! drum machine, to be played live, moved about, renamed, replaced by
//! sounds from files ([`load_file`]) and chosen for an MPC expansion.
//!
//! The pads play straight into the sound output ([`mix`], from its
//! callback), not through the second of sound the player queues ahead, so
//! a pad sounds the moment it is hit, over whatever is playing (or
//! nothing). A sample without a loop plays through once; a looped one
//! keeps playing while its pad is held, then fades. Hitting a pad again
//! starts it over.
//!
//! Pads are numbered as on an MPC: pad 1 at the bottom left, pad 16 at the
//! top right, banks A, B, C... of 16 each.

use anyhow::{bail, Result};
use chippy_core::decode::DecodeOptions;
use chippy_core::notes::rip::{self, Ripped};
use chippy_core::notes::SamplePcm;
use chippy_core::{Location, TrackRef};
use crossbeam_channel::Receiver;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Pads in a bank.
pub const BANK: usize = 16;
/// Banks an MPC program has (A to H).
const MPC_BANKS: usize = crate::xpn::PADS / BANK;
/// The longest file a pad takes, in seconds.
const MAX_FILE_S: u32 = 5 * 60;

/// The keys that play the pads, in the order the pads are shown (top row
/// first, left to right): the 4×4 block at the left of a keyboard, laid
/// out as the pads are.
pub const KEYS: [char; BANK] = [
    '1', '2', '3', '4', 'q', 'w', 'e', 'r', 'a', 's', 'd', 'f', 'z', 'x', 'c', 'v',
];

/// A sample a pad holds: one ripped from the track, or a file's sound.
#[derive(Clone)]
pub struct Sample {
    pub ripped: Ripped,
    /// The right side, if it is stereo (a file's; `ripped` has the left):
    /// as long, at the same rate, with the same loop.
    right: Option<Arc<SamplePcm>>,
    /// What to call it on the MPC, exactly: as typed, or a file's name.
    /// None: named after what it was ripped as, and its program.
    pub name: Option<String>,
}

impl From<Ripped> for Sample {
    fn from(ripped: Ripped) -> Sample {
        Sample {
            ripped,
            right: None,
            name: None,
        }
    }
}

impl Sample {
    /// Its sound at `rate`: the left (or only) side, the right one, and
    /// where its loop starts.
    fn render(&self, rate: u32) -> (Vec<f32>, Option<Vec<f32>>, Option<usize>) {
        let (left, _, loop_start) = rip::render(&self.ripped, Some(rate));
        let right = self.right.as_ref().map(|s| {
            let side = Ripped {
                sound: s.clone(),
                ..self.ripped.clone()
            };
            rip::render(&side, Some(rate)).0
        });
        (left, right, loop_start)
    }

    /// It as a 16-bit WAV file at `rate`, its length in frames, and where
    /// its loop starts.
    pub fn wav(&self, rate: u32) -> (Vec<u8>, usize, Option<usize>) {
        let (left, right, loop_start) = self.render(rate);
        let wav = rip::sample_wav(&self.ripped, &left, right.as_deref(), rate, loop_start);
        (wav, left.len(), loop_start)
    }

    /// Made ready to play at `rate`.
    fn sound(&self, rate: u32) -> Sound {
        let (left, right, loop_start) = self.render(rate);
        Sound {
            pcm: Arc::new(left),
            right: right.map(Arc::new),
            loop_start,
        }
    }
}

/// A sample ready to play at the output's rate.
pub struct Sound {
    pcm: Arc<Vec<f32>>,
    /// The right side, if it is stereo.
    right: Option<Arc<Vec<f32>>>,
    loop_start: Option<usize>,
}

/// The samples of a track, as ripped and as they play.
pub struct Kit {
    samples: Vec<Sample>,
    sounds: Vec<Sound>,
}

/// Rips the samples of `track` in the background and makes them ready to
/// play at `rate` Hz.
pub fn load(track: TrackRef, rate: u32) -> Receiver<Result<Kit>> {
    in_background("ripping the samples crashed", move || {
        let samples: Vec<Sample> = rip::rip(&track.loc, track.sub)?
            .into_iter()
            .map(Sample::from)
            .collect();
        let sounds = samples.iter().map(|s| s.sound(rate)).collect();
        Ok(Kit { samples, sounds })
    })
}

/// Reads the sound of `path` (a WAV, or anything else Chippy plays) in the
/// background, for a pad, ready to play at `rate` Hz too. It is named for
/// the file.
pub fn load_file(
    path: PathBuf,
    opts: DecodeOptions,
    rate: u32,
) -> Receiver<Result<(Sample, Sound)>> {
    in_background("reading the file crashed", move || {
        let sample = read_file(&path, &opts)?;
        let sound = sample.sound(rate);
        Ok((sample, sound))
    })
}

fn read_file(path: &Path, opts: &DecodeOptions) -> Result<Sample> {
    let track = TrackRef::file(Location::Fs(path.to_path_buf()));
    let Some((pcm, rate)) = crate::export::decode_whole(&track, opts, MAX_FILE_S)? else {
        bail!("it is longer than {} minutes", MAX_FILE_S / 60);
    };
    if pcm.is_empty() {
        bail!("it holds no sound");
    }
    let frames = pcm.as_chunks::<2>().0;
    let mut left: Vec<f32> = frames.iter().map(|f| f[0]).collect();
    let mut right = frames
        .iter()
        .any(|f| f[0] != f[1])
        .then(|| frames.iter().map(|f| f[1]).collect::<Vec<f32>>());
    // A sample's loop runs to its end: what is after a WAV's is left out.
    let loop_start = wav_loop(path)
        .filter(|&(start, end)| start < end && end < left.len())
        .map(|(start, end)| {
            left.truncate(end + 1);
            if let Some(r) = &mut right {
                r.truncate(end + 1);
            }
            start
        });
    let side = |pcm| {
        Arc::new(SamplePcm {
            pcm,
            loop_start,
            rate: rate as f64,
        })
    };
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let name = match crate::xpn::safe(&stem) {
        n if n.is_empty() => "Sample".to_string(),
        n => n,
    };
    Ok(Sample {
        ripped: Ripped {
            name: name.clone(),
            drum: true,
            sound: side(left),
            rate: rate as f64,
            root_key: None,
            drum_key: None,
            program: None,
            uses: 0,
            adsr: None,
        },
        right: right.map(side),
        name: Some(name),
    })
}

/// The first loop a WAV file's `smpl` chunk gives: its first and last
/// frames. None for a file without one (or that isn't a WAV).
fn wav_loop(path: &Path) -> Option<(usize, usize)> {
    let mut f = std::io::BufReader::new(std::fs::File::open(path).ok()?);
    let mut head = [0u8; 12];
    f.read_exact(&mut head).ok()?;
    if &head[..4] != b"RIFF" || &head[8..] != b"WAVE" {
        return None;
    }
    loop {
        let mut chunk = [0u8; 8];
        f.read_exact(&mut chunk).ok()?;
        let len = u32::from_le_bytes(chunk[4..].try_into().ok()?);
        if &chunk[..4] == b"smpl" {
            // Nine numbers, then six for each loop.
            let mut v = [0u8; 60];
            f.read_exact(v.get_mut(..60).filter(|_| len >= 60)?).ok()?;
            let at = |i: usize| u32::from_le_bytes([v[i], v[i + 1], v[i + 2], v[i + 3]]) as usize;
            return (at(28) > 0).then(|| (at(44), at(48)));
        }
        f.seek(SeekFrom::Current(len as i64 + (len % 2) as i64))
            .ok()?;
    }
}

/// Runs `f` on a thread of its own, for its result; `crashed` is what is
/// said if it panics.
fn in_background<T: Send + 'static>(
    crashed: &'static str,
    f: impl FnOnce() -> Result<T> + Send + 'static,
) -> Receiver<Result<T>> {
    let (tx, rx) = crossbeam_channel::bounded(1);
    let spawned = std::thread::Builder::new()
        .name("pads".into())
        .spawn(move || {
            crate::background_thread();
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
                .unwrap_or_else(|_| Err(anyhow::anyhow!(crashed)));
            let _ = tx.send(result);
        });
    if let Err(e) = spawned {
        let (tx, rx2) = crossbeam_channel::bounded(1);
        let _ = tx.send(Err(e.into()));
        return rx2;
    }
    rx
}

/// What a pad holds, for showing it.
#[derive(Clone, Debug, PartialEq)]
pub struct PadView {
    /// "A13": its bank and number.
    pub label: String,
    /// The sample on it, if any.
    pub sample: Option<PadSample>,
}

/// A sample as a pad shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct PadSample {
    /// Its index among the kit's.
    pub index: usize,
    /// The name typed for it (or its file's), or what it was ripped as,
    /// without its number, kind or root note ("Acoustic Snare").
    pub name: String,
    /// A drum (or a sound), not an instrument.
    pub drum: bool,
    /// Chosen for export.
    pub chosen: bool,
    /// An instrument's root note ("C#2"), "" for a drum.
    pub note: String,
    /// It loops (plays while held).
    pub looped: bool,
}

/// A kit laid out on pads: which sample each pad holds, and which samples
/// are chosen for export (all of them, to begin with).
pub struct Board {
    pub track: TrackRef,
    pub kit: Kit,
    /// For each pad (bank after bank, pad 1 first in each), its sample.
    slots: Vec<Option<usize>>,
    chosen: Vec<bool>,
}

impl Board {
    pub fn new(track: TrackRef, kit: Kit) -> Board {
        let n = kit.samples.len();
        let ripped: Vec<&Ripped> = kit.samples.iter().map(|s| &s.ripped).collect();
        let slots = layout(&ripped);
        let mut board = Board {
            track,
            kit,
            slots,
            chosen: vec![true; n],
        };
        board.keep_a_bank_free();
        board
    }

    /// There is always an empty bank after the last one in use, to move or
    /// open samples onto (as far as an MPC has banks).
    fn keep_a_bank_free(&mut self) {
        let last = self.slots.len() - BANK;
        if self.banks() < MPC_BANKS && self.slots[last..].iter().any(|s| s.is_some()) {
            self.slots.resize(self.slots.len() + BANK, None);
        }
    }

    pub fn banks(&self) -> usize {
        self.slots.len() / BANK
    }

    /// The sample on pad `slot`, if any.
    pub fn sample_at(&self, slot: usize) -> Option<usize> {
        self.slots.get(slot).copied().flatten()
    }

    /// Bank `bank`'s pads in the order they are shown: the top row first
    /// (pads 13 to 16), left to right. Each comes with its slot.
    pub fn shown(&self, bank: usize) -> Vec<(usize, PadView)> {
        let letter = bank_name(bank);
        (0..BANK)
            .map(|i| {
                let pad = shown_pad(i);
                let slot = bank * BANK + pad;
                let sample = self.sample_at(slot).map(|s| {
                    let sample = &self.kit.samples[s];
                    let r = &sample.ripped;
                    let note = r
                        .root_key
                        .map(|k| chippy_core::notes::key_name(k.round().clamp(0.0, 127.0) as u8))
                        .unwrap_or_default();
                    let name = sample.name.clone().unwrap_or_else(|| {
                        let name = short_name(&r.name);
                        match name.strip_suffix(&format!(" ({note})")) {
                            Some(n) => n.to_string(),
                            None => name,
                        }
                    });
                    PadSample {
                        index: s,
                        name,
                        drum: r.drum,
                        chosen: self.chosen[s],
                        note,
                        looped: r.sound.loop_start.is_some(),
                    }
                });
                (
                    slot,
                    PadView {
                        label: format!("{letter}{:02}", pad + 1),
                        sample,
                    },
                )
            })
            .collect()
    }

    /// Moves the sample on pad `from` to pad `to`, and the one there (if
    /// any) to `from`.
    pub fn swap(&mut self, from: usize, to: usize) {
        if from < self.slots.len() && to < self.slots.len() {
            self.slots.swap(from, to);
            self.keep_a_bank_free();
        }
    }

    /// Names the sample on pad `slot`: exactly what it is called on the
    /// MPC. Blank: back to its own name.
    pub fn rename(&mut self, slot: usize, name: &str) {
        if let Some(s) = self.sample_at(slot) {
            let name = crate::xpn::safe(name);
            self.kit.samples[s].name = (!name.is_empty()).then_some(name);
        }
    }

    /// Takes the sample off pad `slot`.
    pub fn delete(&mut self, slot: usize) {
        if let Some(s) = self.slots.get_mut(slot) {
            *s = None;
            stop(slot);
        }
    }

    /// Puts a sample read from a file on pad `slot`, in place of the one
    /// there.
    pub fn put(&mut self, slot: usize, sample: Sample, sound: Sound) {
        if slot < self.slots.len() {
            stop(slot);
            self.slots[slot] = Some(self.kit.samples.len());
            self.kit.samples.push(sample);
            self.kit.sounds.push(sound);
            self.chosen.push(true);
            self.keep_a_bank_free();
        }
    }

    /// Chooses sample `s` for export, or leaves it out.
    pub fn toggle(&mut self, s: usize) {
        if let Some(c) = self.chosen.get_mut(s) {
            *c = !*c;
        }
    }

    pub fn choose_all(&mut self, on: bool) {
        self.chosen.fill(on);
    }

    /// How many of the samples on the pads are chosen, of how many.
    pub fn chosen_count(&self) -> (usize, usize) {
        let on_pads = || self.slots.iter().flatten();
        (
            on_pads().filter(|&&s| self.chosen[s]).count(),
            on_pads().count(),
        )
    }

    /// The samples chosen, in pad order, each with its pad.
    pub fn picked(&self) -> Vec<(Sample, usize)> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(slot, s)| {
                let s = (*s)?;
                self.chosen[s].then(|| (self.kit.samples[s].clone(), slot))
            })
            .collect()
    }

    /// Plays the sample on pad `slot`.
    pub fn hit(&self, slot: usize) {
        if let Some(s) = self.sample_at(slot) {
            hit(slot, &self.kit.sounds[s]);
        }
    }
}

/// The drums an MPC kit keeps in the bottom rows, a column each, left to
/// right: kick, snare, closed hi-hat, open hi-hat (General MIDI keys).
const COLUMNS: [&[u8]; 4] = [&[35, 36], &[38, 40], &[42, 44], &[46]];

/// Where the samples go to begin with, as on an MPC: the drums from the
/// bottom up, the instruments (the samples that aren't drums) on the top
/// rows, to play in a keys mode.
///
/// In bank A's bottom row go the kick (pad 1), snare, closed and open
/// hi-hat, the most used of each; a second of each on the row above. The
/// other drums follow, in their order, from pad 9 on, then on the bottom
/// rows' pads left empty, then on the next banks (from pad 1 on, in a kit
/// without those drums). The instruments take bank A's top row, left to
/// right, then the rows below it, as many as they need, if the drums leave
/// room for them there; if not, they start on the top row of a bank of
/// their own after the drums'.
fn layout(ripped: &[&Ripped]) -> Vec<Option<usize>> {
    let (instruments, drums): (Vec<usize>, Vec<usize>) =
        (0..ripped.len()).partition(|&i| !ripped[i].drum);
    let rows = instruments.len().div_ceil(4);
    // Room in bank A above the drums, or a bank of their own.
    let (mut slots, start) = match (rows <= 4)
        .then(|| drum_slots(ripped, &drums, rows * 4))
        .filter(|s| s.len() == BANK)
    {
        Some(s) => (s, 0),
        None => {
            let s = drum_slots(ripped, &drums, 0);
            let start = if drums.is_empty() { 0 } else { s.len() };
            (s, start)
        }
    };
    for (k, &i) in instruments.iter().enumerate() {
        // Top row first, left to right, bank after bank.
        let (bank, at) = (k / BANK, k % BANK);
        let slot = start + bank * BANK + (3 - at / 4) * 4 + at % 4;
        if slots.len() <= slot {
            slots.resize((slot / BANK + 1) * BANK, None);
        }
        slots[slot] = Some(i);
    }
    slots
}

/// Where the drums `drums` (indices into `ripped`) go (see [`layout`]),
/// keeping bank A's top `keep` pads free: a bank's pads for each bank
/// they take, at least one.
fn drum_slots(ripped: &[&Ripped], drums: &[usize], keep: usize) -> Vec<Option<usize>> {
    let banks = (drums.len() + keep).div_ceil(BANK).max(1);
    let mut slots = vec![None; banks * BANK];
    let kept = |s: usize| s < BANK && s + keep >= BANK;
    let mut placed = vec![false; ripped.len()];
    for (col, keys) in COLUMNS.iter().enumerate() {
        let mut these: Vec<usize> = drums
            .iter()
            .copied()
            .filter(|&i| ripped[i].drum_key.is_some_and(|k| keys.contains(&k)))
            .collect();
        these.sort_by_key(|&i| std::cmp::Reverse(ripped[i].uses));
        for (row, &i) in these.iter().take(2).enumerate() {
            let s = row * 4 + col;
            if !kept(s) {
                slots[s] = Some(i);
                placed[i] = true;
            }
        }
    }
    // (No such drums: everything from pad 1 on.)
    let start = if placed.contains(&true) { 8 } else { 0 };
    let free: Vec<usize> = (start..BANK)
        .chain(0..start)
        .chain(BANK..slots.len())
        .filter(|&s| !kept(s) && slots[s].is_none())
        .collect();
    let mut free = free.into_iter();
    for &i in drums.iter().filter(|&&i| !placed[i]) {
        if let Some(s) = free.next() {
            slots[s] = Some(i);
        }
    }
    // Banks left empty dropped.
    while slots.len() > BANK && slots[slots.len() - BANK..].iter().all(|s| s.is_none()) {
        slots.truncate(slots.len() - BANK);
    }
    slots
}

/// Where a track's samples go on the pads to begin with (see [`layout`]):
/// for each pad, bank after bank, the index of its sample.
pub fn arrange(ripped: &[Ripped]) -> Vec<Option<usize>> {
    layout(&ripped.iter().collect::<Vec<_>>())
}

/// "A", "B"... "Z", then "AA"...
pub fn bank_name(bank: usize) -> String {
    let letter = |i: usize| char::from(b'A' + (i % 26) as u8);
    if bank < 26 {
        letter(bank).to_string()
    } else {
        format!("{}{}", letter(bank / 26 - 1), letter(bank))
    }
}

/// The pad (0 for pad 1) shown at place `i` of a bank, counted from the
/// top left: pad 1 is at the bottom left.
pub fn shown_pad(i: usize) -> usize {
    (3 - i / 4) * 4 + i % 4
}

/// A ripped sample's name without its number: "Drum - Acoustic Snare".
fn unnumbered(name: &str) -> &str {
    match name.split_once(' ') {
        Some((n, rest)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => rest,
        _ => name,
    }
}

/// A ripped sample's name without its number or kind: "Acoustic Snare".
pub(crate) fn short_name(name: &str) -> String {
    let name = unnumbered(name);
    name.split_once(" - ")
        .map_or(name, |(_, rest)| rest)
        .to_string()
}

// ------------------------------------------------------------- playing

/// How long a pad takes to fade when let go (or cut off), in seconds.
const FADE_S: f32 = 0.03;
/// A looped sample plays at least this long, however briefly it is hit.
const MIN_HOLD_S: f32 = 0.25;
/// Pads sounding at once, at most (the oldest gives way).
const VOICES: usize = 32;
/// The pads' level against the music.
const LEVEL: f32 = 0.7;

struct Voice {
    pad: usize,
    pcm: Arc<Vec<f32>>,
    right: Option<Arc<Vec<f32>>>,
    loop_start: Option<usize>,
    pos: usize,
    /// Frames played.
    age: usize,
    held: bool,
    /// 1 while sounding, falling to 0 as it fades.
    level: f32,
    fading: bool,
}

static PLAYING: Mutex<Vec<Voice>> = Mutex::new(Vec::new());

fn hit(pad: usize, sound: &Sound) {
    let mut v = PLAYING.lock().unwrap();
    for old in v.iter_mut().filter(|o| o.pad == pad) {
        old.fading = true;
    }
    if v.len() >= VOICES {
        v.remove(0);
    }
    v.push(Voice {
        pad,
        pcm: sound.pcm.clone(),
        right: sound.right.clone(),
        loop_start: sound.loop_start,
        pos: 0,
        age: 0,
        held: true,
        level: 1.0,
        fading: false,
    });
}

/// Lets go of pad `slot`: a looped sample on it fades out.
pub fn release(slot: usize) {
    for v in PLAYING.lock().unwrap().iter_mut().filter(|v| v.pad == slot) {
        v.held = false;
    }
}

/// Fades out pad `slot`, looped or not.
fn stop(slot: usize) {
    for v in PLAYING.lock().unwrap().iter_mut().filter(|v| v.pad == slot) {
        v.fading = true;
    }
}

/// Fades out every pad.
pub fn stop_all() {
    for v in PLAYING.lock().unwrap().iter_mut() {
        v.held = false;
        v.fading = true;
    }
}

/// Adds the pads sounding to `out` (interleaved stereo at `rate` Hz), at
/// `gain`. Called by the sound output: it never waits for the lock (the
/// pads are left out of a block, rather than the block late).
pub(crate) fn mix(out: &mut [f32], rate: u32, gain: f32) -> bool {
    let Ok(mut voices) = PLAYING.try_lock() else {
        return false;
    };
    if voices.is_empty() {
        return false;
    }
    let step = 1.0 / (FADE_S * rate as f32).max(1.0);
    let min_hold = (MIN_HOLD_S * rate as f32) as usize;
    let gain = gain * LEVEL;
    for v in voices.iter_mut() {
        for f in out.as_chunks_mut::<2>().0 {
            if v.loop_start.is_some() && !v.held && v.age >= min_hold {
                v.fading = true;
            }
            if v.fading {
                v.level -= step;
                if v.level <= 0.0 {
                    v.level = 0.0;
                    break;
                }
            }
            let Some(&x) = v.pcm.get(v.pos) else {
                v.level = 0.0;
                break;
            };
            let right = v.right.as_ref().and_then(|r| r.get(v.pos).copied());
            let gain = v.level * gain;
            f[0] += x * gain;
            f[1] += right.unwrap_or(x) * gain;
            v.pos += 1;
            v.age += 1;
            if v.pos >= v.pcm.len() {
                if let Some(l) = v.loop_start.filter(|&l| l < v.pcm.len()) {
                    v.pos = l;
                }
            }
        }
    }
    voices.retain(|v| v.level > 0.0);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ripped(name: &str, drum: bool) -> Ripped {
        Ripped {
            name: name.into(),
            drum,
            sound: Arc::new(SamplePcm {
                pcm: vec![0.5; 100],
                loop_start: None,
                rate: 8000.0,
            }),
            rate: 8000.0,
            root_key: None,
            drum_key: None,
            program: None,
            uses: 1,
            adsr: None,
        }
    }

    fn drum(key: u8, uses: usize) -> Ripped {
        let mut r = ripped("01 Drum - x", true);
        r.drum_key = Some(key);
        r.uses = uses;
        r
    }

    #[test]
    fn lays_drums_out_as_on_an_mpc() {
        let r = vec![
            ripped("01 Instrument - Bass", false),
            drum(38, 5),
            drum(36, 2),
            drum(42, 9),
            drum(36, 7),
            drum(36, 1),
            drum(46, 3),
            ripped("08 Instrument - Lead", false),
        ];
        let s = arrange(&r);
        assert_eq!(s.len(), 16);
        // The busier kick on pad 1, the other above it; snare, hats.
        assert_eq!(
            &s[..8],
            &[
                Some(4),
                Some(1),
                Some(3),
                Some(6),
                Some(2),
                None,
                None,
                None
            ]
        );
        // The other drum from pad 9 on; the instruments on the top row.
        assert_eq!(&s[8..10], &[Some(5), None]);
        assert_eq!(&s[12..], &[Some(0), Some(7), None, None]);
    }

    #[test]
    fn puts_the_instruments_on_the_top_rows() {
        // A kick and twelve instruments: the kick on pad 1, the instruments
        // on the three rows above, top row first.
        let mut r: Vec<Ripped> = (0..12)
            .map(|_| ripped("01 Instrument - x", false))
            .collect();
        r.push(drum(36, 1));
        let s = arrange(&r);
        assert_eq!(s.len(), 16);
        assert_eq!(&s[..4], &[Some(12), None, None, None]);
        assert_eq!(&s[12..], &[Some(0), Some(1), Some(2), Some(3)]);
        assert_eq!(&s[4..8], &[Some(8), Some(9), Some(10), Some(11)]);
        // Instruments alone: from bank A's top row down.
        let s = arrange(&r[..5]);
        assert_eq!(s.len(), 16);
        assert_eq!(&s[12..], &[Some(0), Some(1), Some(2), Some(3)]);
        assert_eq!(s[8], Some(4));
    }

    #[test]
    fn gives_the_instruments_a_bank_of_their_own_when_bank_a_is_full() {
        let mut r: Vec<Ripped> = (0..15)
            .map(|_| ripped("01 Instrument - x", false))
            .collect();
        r.push(drum(36, 1));
        let s = arrange(&r);
        assert_eq!(s.len(), 32);
        assert_eq!(s[0], Some(15));
        assert!(s[1..16].iter().all(|x| x.is_none()));
        // Bank B's top row first.
        assert_eq!(&s[28..], &[Some(0), Some(1), Some(2), Some(3)]);
        assert_eq!(s[16..].iter().filter(|x| x.is_some()).count(), 15);
    }

    fn kit(n: usize) -> Kit {
        let ripped: Vec<Ripped> = (0..n)
            .map(|i| ripped(&format!("{:02} Drum - Snare {i}", i + 1), true))
            .collect();
        let samples: Vec<Sample> = ripped.into_iter().map(Sample::from).collect();
        let sounds = samples.iter().map(|s| s.sound(8000)).collect();
        Kit { samples, sounds }
    }

    fn track() -> TrackRef {
        TrackRef {
            loc: chippy_core::vfs::Location::Fs("/x/tune.spc".into()),
            sub: None,
        }
    }

    #[test]
    fn lays_samples_out_from_pad_one() {
        let b = Board::new(track(), kit(20));
        // Two banks in use, and an empty one after them.
        assert_eq!(b.banks(), 3);
        let shown = b.shown(0);
        // The bottom left is pad 1, holding the first sample.
        assert_eq!(shown[12].0, 0);
        assert_eq!(shown[12].1.label, "A01");
        let s = shown[12].1.sample.as_ref().unwrap();
        assert_eq!(
            (s.index, s.name.as_str(), s.drum, s.chosen),
            (0, "Snare 0", true, true)
        );
        // The top right is pad 16.
        assert_eq!(shown[3].1.label, "A16");
        let b2 = b.shown(1);
        assert_eq!(b2[12].1.label, "B01");
        assert_eq!(b2[12].1.sample.as_ref().unwrap().index, 16);
        // Bank B's pad 5 onwards is empty.
        assert_eq!(b2[8].1.sample, None);
    }

    /// The names of the samples picked, as shown, with their pads.
    fn picked(b: &Board) -> Vec<(usize, String)> {
        b.picked()
            .into_iter()
            .map(|(s, slot)| (slot, s.name.unwrap_or(s.ripped.name)))
            .collect()
    }

    #[test]
    fn exports_what_is_chosen_in_pad_order() {
        let mut b = Board::new(track(), kit(3));
        b.swap(0, 5);
        b.toggle(1);
        assert_eq!(b.chosen_count(), (2, 3));
        assert_eq!(
            picked(&b),
            [
                (2, "03 Drum - Snare 2".to_string()),
                (5, "01 Drum - Snare 0".to_string())
            ]
        );
        b.choose_all(false);
        assert!(b.picked().is_empty());
    }

    #[test]
    fn renames_and_deletes_samples() {
        let mut b = Board::new(track(), kit(2));
        b.rename(0, "  Big: Snare ");
        // As shown on the pad, and as saved.
        let name = |b: &Board| b.shown(0)[12].1.sample.as_ref().unwrap().name.clone();
        assert_eq!(name(&b), "Big_ Snare");
        assert_eq!(b.picked()[0].0.name.as_deref(), Some("Big_ Snare"));
        b.rename(0, "");
        assert_eq!(name(&b), "Snare 0");
        assert_eq!(b.picked()[0].0.name, None);
        b.delete(0);
        assert_eq!(b.sample_at(0), None);
        assert_eq!(b.chosen_count(), (1, 1));
        assert_eq!(picked(&b), [(1, "02 Drum - Snare 1".to_string())]);
    }

    #[test]
    fn opens_a_file_on_a_pad() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("My Clap.wav");
        let r = Ripped {
            rate: 32_000.0,
            ..ripped("x", true)
        };
        let left: Vec<f32> = (0..3000).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
        let right: Vec<f32> = left.iter().map(|x| -x).collect();
        let wav = rip::sample_wav(&r, &left, Some(&right), 32_000, Some(1000));
        std::fs::write(&path, wav).unwrap();
        let load = |p: &Path| {
            load_file(p.to_path_buf(), DecodeOptions::default(), 32_000)
                .recv()
                .unwrap()
        };
        let (sample, sound) = load(&path).unwrap();
        assert_eq!(sample.name.as_deref(), Some("My Clap"));
        // Stereo, whole, with its loop.
        assert_eq!(sound.pcm.len(), 3000);
        assert_eq!(sound.loop_start, Some(1000));
        let r = sound.right.as_ref().unwrap();
        assert!((sound.pcm[500] + r[500]).abs() < 1e-3);
        assert!((sound.pcm[500] - left[500]).abs() < 1e-3);
        let (wav, frames, loop_start) = sample.wav(32_000);
        assert_eq!((frames, loop_start), (3000, Some(1000)));
        assert_eq!(u16::from_le_bytes([wav[22], wav[23]]), 2);

        // In place of a sample, and on the empty bank (another follows).
        let mut b = Board::new(track(), kit(1));
        assert_eq!(b.banks(), 2);
        let (s2, d2) = load(&path).unwrap();
        b.put(0, sample, sound);
        b.put(20, s2, d2);
        assert_eq!(b.banks(), 3);
        assert_eq!(b.chosen_count(), (2, 2));
        assert_eq!(
            picked(&b),
            [(0, "My Clap".to_string()), (20, "My Clap".to_string())]
        );

        let text = dir.path().join("notes.wav");
        std::fs::write(&text, "not a sound").unwrap();
        assert!(load(&text).is_err());
    }

    #[test]
    fn names_banks() {
        assert_eq!(bank_name(0), "A");
        assert_eq!(bank_name(25), "Z");
        assert_eq!(bank_name(26), "AA");
        assert_eq!(unnumbered("07 Drum - Kick"), "Drum - Kick");
        assert_eq!(unnumbered("Kick"), "Kick");
    }

    #[test]
    fn plays_once_and_loops_while_held() {
        let pcm = Arc::new(vec![1.0f32; 10]);
        let one = Sound {
            pcm: pcm.clone(),
            right: None,
            loop_start: None,
        };
        let looped = Sound {
            pcm,
            right: None,
            loop_start: Some(5),
        };
        // (Shares the lock with any other test that plays pads.)
        PLAYING.lock().unwrap().clear();
        hit(1000, &one);
        let mut out = vec![0f32; 40];
        assert!(mix(&mut out, 48_000, 1.0));
        assert!(out[..20].iter().all(|&x| x > 0.0));
        assert!(out[20..].iter().all(|&x| x == 0.0));
        assert!(PLAYING.lock().unwrap().iter().all(|v| v.pad != 1000));

        hit(1001, &looped);
        let mut out = vec![0f32; 400];
        mix(&mut out, 48_000, 1.0);
        assert!(out.iter().all(|&x| x > 0.0));
        release(1001);
        // Fades once let go (after the shortest hold).
        let mut out = vec![0f32; 48_000];
        mix(&mut out, 48_000, 1.0);
        assert!(PLAYING.lock().unwrap().iter().all(|v| v.pad != 1001));
    }
}
