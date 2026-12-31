//! Exporting tracks to audio files: WAV, FLAC, MP3 or Opus, one file per
//! track, tagged. Tracks are decoded exactly as they play (looping
//! chiptunes end at their length, with the fade), on a thread of their own.
//! Or to the notes, for the formats whose notes can be found (see
//! `chippy_core::notes`): MIDI along the track's bars, or tab in bars as
//! Guitar Pro 5. The track shown in the guitar tab view goes
//! out as it shows it (its bars and fingering as put right by hand). Or to
//! the instrument and drum samples the track plays, for the formats that
//! hold them (see `chippy_core::notes::rip`): a folder of WAV files a
//! track, at the rate the tune plays each or a standard one. Or to an MPC
//! expansion (`.xpn`, see [`crate::xpn`]): a drum program of each track's
//! samples, as laid out on the pads ([`crate::pads`]), in a new expansion
//! or added to one made before. Or to a
//! SoundFont (`.sf2`, see [`crate::sf2`]): every track's samples, each
//! once, as instruments and drum kits, a SoundFont a game (or one for
//! them all, or added to one made before), with each track as MIDI
//! playing on it.

use crate::stems::{Cut, Stem};
use anyhow::{anyhow, bail, Context, Result};
use chippy_core::decode::{open_decoder, DecodeOptions, Decoder};
use chippy_core::notes::meter::{self, Meter};
use chippy_core::notes::score::Score;
use chippy_core::{notes, TrackMeta, TrackRef};
use crossbeam_channel::Sender;
use std::collections::HashMap;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::player::Resample;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Wav,
    Flac,
    Mp3,
    Opus,
    /// The notes, not the sound (see `chippy_core::notes`).
    Midi,
    /// The notes as tab, for Guitar Pro.
    GuitarPro,
    /// The samples the track plays, as WAV files in a folder.
    Samples,
    /// The samples as drum programs of an MPC expansion (see
    /// [`crate::xpn`]), one for the whole export.
    Xpn,
    /// The samples as a SoundFont (see [`crate::sf2`]), one a game.
    Sf2,
}

impl Format {
    /// By the number the settings keep it as (5 was MusicXML).
    pub fn from_index(i: u32) -> Format {
        match i {
            0 => Format::Wav,
            2 => Format::Mp3,
            3 => Format::Opus,
            4 => Format::Midi,
            6 => Format::GuitarPro,
            7 => Format::Samples,
            8 => Format::Xpn,
            9 => Format::Sf2,
            _ => Format::Flac,
        }
    }
    pub fn index(self) -> u32 {
        match self {
            Format::Wav => 0,
            Format::Flac => 1,
            Format::Mp3 => 2,
            Format::Opus => 3,
            Format::Midi => 4,
            Format::GuitarPro => 6,
            Format::Samples => 7,
            Format::Xpn => 8,
            Format::Sf2 => 9,
        }
    }
    /// The notes rather than the sound: only for tracks whose notes can be
    /// found.
    pub fn is_notes(self) -> bool {
        matches!(self, Format::Midi | Format::GuitarPro)
    }
    /// The samples rather than the sound: only for tracks that hold them.
    pub fn is_samples(self) -> bool {
        matches!(self, Format::Samples | Format::Xpn | Format::Sf2)
    }
    /// Whether `track` can be exported to this format.
    pub fn possible(self, track: &TrackRef) -> bool {
        if self.is_notes() {
            midi_possible(track)
        } else if self.is_samples() {
            samples_possible(track)
        } else {
            true
        }
    }
    /// What it is for, in a few words.
    pub fn detail(self) -> &'static str {
        match self {
            Format::Wav => "Uncompressed, 16-bit.",
            Format::Flac => "Lossless and compressed, 16-bit.",
            Format::Mp3 => "Lossy; plays everywhere.",
            Format::Opus => "Lossy; best quality for its size.",
            Format::Midi => "The notes, in bars, with instruments guessed.",
            Format::GuitarPro => "The notes as tab, for Guitar Pro, TuxGuitar and others.",
            Format::Samples => {
                "The instrument and drum samples, as 16-bit WAV files with their loops and root notes."
            }
            Format::Xpn => {
                "The samples as MPC drum programs, a track each, in an expansion for an MPC or Kaia."
            }
            Format::Sf2 => {
                "The samples as a SoundFont: each instrument and drum once, however many tracks play it."
            }
        }
    }
    pub fn extension(self) -> &'static str {
        match self {
            Format::Wav => "wav",
            Format::Flac => "flac",
            Format::Mp3 => "mp3",
            Format::Opus => "opus",
            Format::Midi => "mid",
            Format::GuitarPro => "gp5",
            // A folder.
            Format::Samples => "",
            Format::Xpn => "xpn",
            Format::Sf2 => "sf2",
        }
    }
}

pub struct Job {
    pub tracks: Vec<(TrackRef, TrackMeta)>,
    pub folder: PathBuf,
    pub format: Format,
    pub kbps: u32,
    /// The rate to save samples at (`Format::Samples`); 0 for each one's
    /// own (the rate the tune plays it at).
    pub sample_rate: u32,
    pub opts: DecodeOptions,
    /// Tracks set up by hand in the tab view: their bars, and their tab.
    pub shown: Vec<Shown>,
    /// `Format::Xpn`: the tracks laid out on the pads by hand; the others
    /// are as the pads start out.
    pub pads: Vec<PadPick>,
    /// `Format::Xpn`: the expansion to add the tracks' programs to, rather
    /// than a new one in `folder`.
    pub xpn_into: Option<PathBuf>,
    /// `Format::Xpn`, a new expansion: its name (its file's and title), as
    /// typed; `None` (or blank) for [`xpn_defaults`]'.
    pub xpn_name: Option<String>,
    /// `Format::Xpn`: the tracks' programs' names, as typed; none (or
    /// blank) for [`xpn_defaults`]'.
    pub xpn_programs: HashMap<TrackRef, String>,
    /// `Format::Sf2`: how to make the SoundFont.
    pub sf2: Sf2Options,
    /// The sound (not the notes or samples) without some instruments, or
    /// with a file for each (see [`crate::stems`]).
    pub cut: Option<Cut>,
}

impl Job {
    /// What is done with the instruments, if anything.
    fn cut(&self) -> Option<Cut> {
        let sound = !self.format.is_notes() && !self.format.is_samples();
        self.cut
            .filter(|c| sound && (c.split || c.model.muted(c.muted) != 0))
    }

    /// The files each track makes: one, or one for each of these.
    fn parts(&self) -> Vec<Option<Stem>> {
        match self.cut() {
            Some(c) if c.split => c
                .model
                .listed()
                .filter(|s| c.muted & s.bit() == 0)
                .map(Some)
                .collect(),
            _ => vec![None],
        }
    }
}

/// How an export to a SoundFont goes.
#[derive(Clone, Debug)]
pub struct Sf2Options {
    /// The SoundFont to add to, rather than a new one in the folder.
    pub into: Option<PathBuf>,
    /// A new one's name, as typed (blank: the game's).
    pub name: String,
    /// Each track as a MIDI file too, playing on the SoundFont.
    pub midi: bool,
    pub kits: crate::sf2::Kits,
    /// Several games' tracks in one SoundFont, rather than one a game.
    pub combine: bool,
}

impl Default for Sf2Options {
    fn default() -> Self {
        Sf2Options {
            into: None,
            name: String::new(),
            midi: true,
            kits: crate::sf2::Kits::One,
            combine: false,
        }
    }
}

/// The samples chosen on the pads for one track, with their pads
/// ([`crate::pads::Board::picked`]).
pub struct PadPick {
    pub track: TrackRef,
    pub pads: Vec<(crate::pads::Sample, usize)>,
}

/// A track as the guitar tab view shows it.
pub struct Shown {
    pub track: TrackRef,
    pub meter: Option<Meter>,
    pub score: Option<Score>,
}

pub enum Progress {
    /// Track `index` of `total` has started (several are exported at once).
    Track {
        index: usize,
        total: usize,
        name: String,
    },
    /// How far through the whole export (0..1).
    Fraction(f32),
    /// What came of it, to show with the result ("Secret of Mana.sf2: 30
    /// tracks · 96 samples..."), when there is more to say than the count.
    Summary(String),
    Finished {
        written: usize,
        failed: Vec<String>,
        cancelled: bool,
    },
}

/// Longest a track may run, should a decoder never end.
const MAX_SECONDS: u64 = 3 * 60 * 60;

pub fn spawn(job: Job, cancel: Arc<AtomicBool>, tx: Sender<Progress>) {
    std::thread::Builder::new()
        .name("export".into())
        .spawn(move || run(job, &cancel, &tx))
        .ok();
}

/// How many tracks are exported at once: one per core but one (left for
/// playback), at most 8.
fn workers(tracks: usize) -> usize {
    let cores = std::thread::available_parallelism().map_or(2, |n| n.get());
    cores.saturating_sub(1).clamp(1, 8).min(tracks.max(1))
}

/// Decoders with a single emulator for the whole program: their tracks are
/// exported one at a time.
fn one_at_a_time(track: &TrackRef) -> bool {
    use chippy_core::formats::{Codec, FileKind};
    matches!(track.loc.kind(), FileKind::Audio(Codec::Wsr))
}

fn run(job: Job, cancel: &Arc<AtomicBool>, tx: &Sender<Progress>) {
    if job.format == Format::Xpn {
        return run_xpn(job, cancel, tx);
    }
    if job.format == Format::Sf2 {
        return run_sf2(job, cancel, tx);
    }
    use std::sync::atomic::{AtomicU32, AtomicUsize};
    use std::sync::Mutex;
    let total = job.tracks.len();
    let width = total.to_string().len().max(2);
    // Named up front, in the playlist's order, whichever finishes first.
    let mut used = std::collections::HashSet::new();
    let sources = Sources::of(&job.tracks);
    let parts = job.parts();
    let names: Vec<Vec<PathBuf>> = job
        .tracks
        .iter()
        .enumerate()
        .map(|(i, (_, meta))| {
            parts
                .iter()
                .map(|part| {
                    let name = file_name(i, width, meta, *part, job.format, &mut used, |name| {
                        sources.has(&job.folder, name)
                    });
                    job.folder.join(name)
                })
                .collect()
        })
        .collect();
    let next = AtomicUsize::new(0);
    // Each track's fraction done, as f32 bits.
    let done: Vec<AtomicU32> = (0..total).map(|_| AtomicU32::new(0)).collect();
    let sent = Mutex::new(0.0f32);
    let report = |i: usize, f: f32| {
        done[i].store(f.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        let all = done
            .iter()
            .map(|d| f32::from_bits(d.load(Ordering::Relaxed)))
            .sum::<f32>()
            / total.max(1) as f32;
        let mut last = sent.lock().unwrap();
        if all - *last >= 0.005 || all >= 1.0 {
            *last = all;
            let _ = tx.send(Progress::Fraction(all));
        }
    };
    let results: Mutex<Vec<(usize, Result<()>)>> = Mutex::new(Vec::new());
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    std::thread::scope(|s| {
        // (The separation takes every core by itself: another track is only
        // got ready meanwhile.)
        let most = if job.cut().is_some() { 2 } else { 8 };
        for _ in 0..workers(total).min(most) {
            s.spawn(|| {
                crate::background_thread();
                loop {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some((track, meta)) = job.tracks.get(i) else {
                        break;
                    };
                    let _one = one_at_a_time(track)
                        .then(|| ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner()));
                    let _ = tx.send(Progress::Track {
                        index: i,
                        total,
                        name: meta.title.clone(),
                    });
                    let paths = &names[i];
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        export_track(track, meta, paths, &job, cancel, &|f| report(i, f))
                    }))
                    .unwrap_or_else(|_| Err(anyhow!("the decoder crashed")));
                    if result.is_err() {
                        for path in paths {
                            let _ = std::fs::remove_file(path);
                        }
                    }
                    report(i, 1.0);
                    results.lock().unwrap().push((i, result));
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort_by_key(|(i, _)| *i);
    let cancelled = cancel.load(Ordering::Relaxed);
    let (mut written, mut failed) = (0, Vec::new());
    for (i, r) in results {
        match r {
            Ok(()) => written += parts.len(),
            Err(e) if !cancelled => {
                let title = &job.tracks[i].1.title;
                log::warn!("export of {title} failed: {e:#}");
                failed.push(format!("{title}: {e:#}"));
            }
            Err(_) => {}
        }
    }
    let _ = tx.send(Progress::Finished {
        written,
        failed,
        cancelled,
    });
}

/// The files an export's tracks are read from, which it must not write
/// over: exporting an album into its own folder can give a track the name
/// it has there already.
struct Sources(std::collections::HashSet<String>);

impl Sources {
    fn of(tracks: &[(TrackRef, TrackMeta)]) -> Sources {
        use chippy_core::formats::{Codec, FileKind};
        use chippy_core::vfs::Location;
        let mut files = std::collections::HashSet::new();
        for (t, _) in tracks {
            // (One file can hold hundreds of the tracks.)
            files.insert(&t.loc);
        }
        let on_disk = |loc: &Location| match loc {
            Location::Fs(p) => Self::key(p),
            Location::Archive { archive, .. } => Self::key(archive),
        };
        let mut out = std::collections::HashSet::new();
        for loc in files {
            out.extend(on_disk(loc));
            if matches!(loc.kind(), FileKind::Audio(Codec::Disc)) {
                let named = chippy_core::decode::disc::sources(loc);
                out.extend(named.iter().filter_map(on_disk));
            }
        }
        Sources(out)
    }

    /// The file a path leads to, in lower case (some file systems don't
    /// tell the cases apart); `None` when there is no such file.
    fn key(p: &Path) -> Option<String> {
        let p = std::fs::canonicalize(p).ok()?;
        Some(p.to_string_lossy().to_lowercase())
    }

    /// Whether writing `name` in `folder` would write over one of them.
    fn has(&self, folder: &Path, name: &str) -> bool {
        Self::key(&folder.join(name)).is_some_and(|k| self.0.contains(&k))
    }
}

/// The longest a name made from a title may be, in bytes: file systems
/// allow 255, and a number and an extension go around it.
const MAX_NAME: usize = 200;

/// A title made safe to name a file with (up to 120 characters).
pub fn safe_name(title: &str) -> String {
    let title: String = title
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let title = title.trim().trim_end_matches('.');
    let mut len = 0;
    let cut: String = title
        .chars()
        .take(120)
        .take_while(|c| {
            len += c.len_utf8();
            len <= MAX_NAME
        })
        .collect();
    // (Windows drops a space or a dot at the end of a folder's name.)
    cut.trim_end_matches([' ', '.']).to_string()
}

/// "07 Title.flac" ("07 Title (Drums).flac" for a part), made safe for file systems, unique in the export and
/// not one that `taken` says can't be used.
fn file_name(
    i: usize,
    width: usize,
    meta: &TrackMeta,
    part: Option<Stem>,
    format: Format,
    used: &mut std::collections::HashSet<String>,
    taken: impl Fn(&str) -> bool,
) -> String {
    let title = safe_name(&meta.title);
    let base = if title.is_empty() {
        format!("{:0width$}", i + 1)
    } else {
        format!("{:0width$} {title}", i + 1)
    };
    let base = match part {
        Some(part) => format!("{base} ({})", part.name()),
        None => base,
    };
    let ext = match format.extension() {
        "" => String::new(),
        e => format!(".{e}"),
    };
    let mut name = format!("{base}{ext}");
    let mut n = 2;
    while taken(&name) || !used.insert(name.to_lowercase()) {
        name = format!("{base} ({n}){ext}");
        n += 1;
    }
    name
}

/// Decoded audio at the rate an encoder needs.
struct Pcm {
    decoder: Box<dyn Decoder>,
    resample: Option<Resample>,
    rate: u32,
    buf: Vec<f32>,
    out: Vec<f32>,
    out_pos: usize,
    done: bool,
    frames_in: u64,
    expected: Option<u64>,
    in_rate: u32,
}

impl Pcm {
    /// `rate`: the rate wanted, or None for the decoder's own.
    /// `cut`: instruments to leave out, until it is cancelled.
    fn open(
        track: &TrackRef,
        opts: &DecodeOptions,
        rate: Option<u32>,
        cut: Option<(Cut, &Arc<AtomicBool>)>,
    ) -> Result<Pcm> {
        let mut opts = opts.clone();
        if let Some(r) = rate {
            // Emulated formats render at this rate directly.
            opts.sample_rate = r;
        }
        let decoder = match cut {
            Some((cut, cancel)) => {
                let decoder = Self::decoder(track, opts, true)?;
                crate::stems::filter(decoder, cut.model, cut.muted, cancel.clone())?
            }
            None => Self::decoder(track, opts, false)?,
        };
        Self::of(decoder, rate)
    }

    fn decoder(track: &TrackRef, mut opts: DecodeOptions, cut: bool) -> Result<Box<dyn Decoder>> {
        if cut {
            opts.sample_rate = crate::stems::RATE;
        }
        // The WonderSwan core is shared with playback, which may still be
        // letting go of it.
        let mut tries = 0;
        loop {
            match open_decoder(track, &opts) {
                Err(e) if tries < 20 && format!("{e}").contains("another WonderSwan") => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                r => return r,
            }
        }
    }

    /// `rate`: as for [`Pcm::open`].
    fn of(decoder: Box<dyn Decoder>, rate: Option<u32>) -> Result<Pcm> {
        let in_rate = decoder.sample_rate();
        let rate = rate.unwrap_or(in_rate);
        let resample = if rate != in_rate {
            Some(Resample::new(in_rate, rate)?)
        } else {
            None
        };
        let expected = decoder.duration_ms().map(|ms| ms * in_rate as u64 / 1000);
        Ok(Pcm {
            decoder,
            resample,
            rate,
            buf: vec![0.0; 4096 * 2],
            out: Vec::new(),
            out_pos: 0,
            done: false,
            frames_in: 0,
            expected,
            in_rate,
        })
    }

    fn fraction(&self) -> f32 {
        match self.expected {
            Some(e) if e > 0 => (self.frames_in as f64 / e as f64).min(1.0) as f32,
            _ => 0.0,
        }
    }

    /// The next stereo samples (interleaved), or None at the end.
    fn next_chunk(&mut self) -> Result<Option<&[f32]>> {
        loop {
            if self.out_pos < self.out.len() {
                let s = &self.out[self.out_pos..];
                self.out_pos = self.out.len();
                return Ok(Some(s));
            }
            if self.done {
                return Ok(None);
            }
            self.out.clear();
            self.out_pos = 0;
            let n = if self.frames_in > MAX_SECONDS * self.in_rate as u64 {
                0
            } else {
                self.decoder.read(&mut self.buf)?
            };
            self.frames_in += n as u64;
            match (&mut self.resample, n) {
                (Some(r), 0) => {
                    r.flush(&mut self.out);
                    self.done = true;
                }
                (None, 0) => self.done = true,
                (Some(r), n) => r.push(&self.buf[..n * 2], &mut self.out),
                (None, n) => self.out.extend_from_slice(&self.buf[..n * 2]),
            }
        }
    }
}

/// All of a track's sound (interleaved stereo) and its rate, for a pad;
/// None if it is longer than `max_s` seconds.
pub(crate) fn decode_whole(
    track: &TrackRef,
    opts: &DecodeOptions,
    max_s: u32,
) -> Result<Option<(Vec<f32>, u32)>> {
    let mut pcm = Pcm::open(track, opts, None, None)?;
    let most = max_s as usize * pcm.rate as usize * 2;
    let mut all = Vec::new();
    while let Some(chunk) = pcm.next_chunk()? {
        all.extend_from_slice(chunk);
        if all.len() > most {
            return Ok(None);
        }
    }
    Ok(Some((all, pcm.rate)))
}

fn to_i16(s: f32) -> i16 {
    (s.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

/// How far through a track (0..1).
type Fraction<'a> = dyn Fn(f32) + Sync + 'a;

fn export_track(
    track: &TrackRef,
    meta: &TrackMeta,
    paths: &[PathBuf],
    job: &Job,
    cancel: &Arc<AtomicBool>,
    progress: &Fraction,
) -> Result<()> {
    // (A part for each file; only the sound has several.)
    let [path, ..] = paths else {
        bail!("every instrument is muted");
    };
    let shown = job.shown.iter().find(|s| &s.track == track);
    match job.format {
        Format::Midi => write_midi(track, meta, path, shown),
        Format::GuitarPro => write_tab(track, meta, path, shown),
        Format::Samples => write_samples(track, path, job.sample_rate, cancel, progress),
        _ => match job.cut() {
            Some(cut) if cut.split => export_parts(track, meta, paths, cut, job, cancel, progress),
            _ => export_audio(track, meta, path, job, cancel, progress),
        },
    }
}

/// A track's instruments, each to a file of its own.
fn export_parts(
    track: &TrackRef,
    meta: &TrackMeta,
    paths: &[PathBuf],
    cut: Cut,
    job: &Job,
    cancel: &Arc<AtomicBool>,
    progress: &Fraction,
) -> Result<()> {
    let wanted: Vec<Stem> = job.parts().into_iter().flatten().collect();
    let decoder = Pcm::decoder(track, job.opts.clone(), true)?;
    let decoders = crate::stems::split(decoder, cut.model, &wanted, cancel.clone())?;
    // Written side by side, as they come out of the one separation.
    std::thread::scope(|s| {
        let writers: Vec<_> = decoders
            .into_iter()
            .zip(&wanted)
            .zip(paths)
            .map(|((decoder, part), path)| {
                s.spawn(move || {
                    crate::background_thread();
                    let mut meta = meta.clone();
                    if !meta.title.is_empty() {
                        meta.title = format!("{} ({})", meta.title, part.name());
                    }
                    let pcm = Pcm::of(decoder, wanted_rate(job.format))?;
                    write_audio(pcm, &meta, path, job, cancel, progress)
                })
            })
            .collect();
        // (All waited for, whichever fails.)
        let results: Vec<Result<()>> = writers
            .into_iter()
            .map(|w| {
                w.join()
                    .unwrap_or_else(|_| Err(anyhow!("the encoder crashed")))
            })
            .collect();
        results.into_iter().collect()
    })
}

/// The rate a format's encoder needs, or `None` for the track's own.
fn wanted_rate(format: Format) -> Option<u32> {
    match format {
        Format::Mp3 => Some(44_100),
        Format::Opus => Some(48_000),
        _ => None,
    }
}

fn export_audio(
    track: &TrackRef,
    meta: &TrackMeta,
    path: &Path,
    job: &Job,
    cancel: &Arc<AtomicBool>,
    progress: &Fraction,
) -> Result<()> {
    let cut = job.cut().map(|cut| (cut, cancel));
    let rate = wanted_rate(job.format);
    let mut pcm = Pcm::open(track, &job.opts, rate, cut)?;
    // MP3 takes 48 kHz as is.
    if job.format == Format::Mp3 && pcm.in_rate == 48_000 && pcm.resample.is_some() {
        pcm = Pcm::open(track, &job.opts, Some(48_000), cut)?;
    }
    write_audio(pcm, meta, path, job, cancel, progress)
}

fn write_audio(
    mut pcm: Pcm,
    meta: &TrackMeta,
    path: &Path,
    job: &Job,
    cancel: &Arc<AtomicBool>,
    progress: &Fraction,
) -> Result<()> {
    let mut last = 0.0f32;
    let mut report = |pcm: &Pcm| -> Result<()> {
        if cancel.load(Ordering::Relaxed) {
            bail!("cancelled");
        }
        let f = pcm.fraction();
        if f - last >= 0.01 || f < last {
            last = f;
            progress(f);
        }
        Ok(())
    };
    match job.format {
        Format::Wav => write_wav(&mut pcm, path, &mut report)?,
        Format::Flac => write_flac(&mut pcm, path, meta, &mut report)?,
        Format::Mp3 => write_mp3(&mut pcm, path, job.kbps, &mut report)?,
        Format::Opus => write_opus(&mut pcm, path, job.kbps, meta, &mut report)?,
        _ => bail!("the notes are not audio"),
    }
    // FLAC and Opus carry their tags from the start.
    if matches!(job.format, Format::Wav | Format::Mp3) {
        if let Err(e) = write_tags(path, meta) {
            log::warn!("could not tag {}: {e:#}", path.display());
        }
    }
    Ok(())
}

/// Whether a track's samples can be ripped.
pub fn samples_possible(track: &TrackRef) -> bool {
    notes::rip::supported(&track.loc.name())
}

/// The rates samples can be saved at: 0 (each one's own), then the
/// standard ones.
pub fn sample_rates() -> Vec<u32> {
    std::iter::once(0).chain(notes::rip::RATES).collect()
}

/// A rate as the export dialog shows it, in kHz: "Native", "44.1".
pub fn sample_rate_label(rate: u32) -> String {
    match rate {
        0 => "Native".into(),
        r if r % 1000 == 0 => format!("{}", r / 1000),
        r => format!("{}", r as f64 / 1000.0),
    }
}

/// The samples a track plays, ripped into the folder `dir` as WAV files at
/// `rate` (0: each at its own).
fn write_samples(
    track: &TrackRef,
    dir: &Path,
    rate: u32,
    cancel: &AtomicBool,
    progress: &Fraction,
) -> Result<()> {
    let ripped = notes::rip::rip(&track.loc, track.sub)?;
    progress(0.5);
    let made = !dir.exists();
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let result = (|| {
        for (i, r) in ripped.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                bail!("cancelled");
            }
            let path = dir.join(format!("{}.wav", r.name));
            notes::rip::write_wav(&path, r, (rate > 0).then_some(rate))?;
            progress(0.5 + 0.5 * (i + 1) as f32 / ripped.len() as f32);
        }
        Ok(())
    })();
    if result.is_err() && made {
        let _ = std::fs::remove_dir_all(dir);
    }
    result
}

/// The expansion named `name` in `folder`, never over a file there
/// already ("Name (2).xpn").
pub fn xpn_path(folder: &Path, name: &str) -> PathBuf {
    let base = match safe_name(
        name.trim()
            .trim_end_matches(".xpn")
            .trim_end_matches(".XPN"),
    ) {
        s if s.is_empty() => "Samples".to_string(),
        s => s,
    };
    let mut path = folder.join(format!("{base}.xpn"));
    let mut n = 2;
    while path.exists() {
        path = folder.join(format!("{base} ({n}).xpn"));
        n += 1;
    }
    path
}

/// The names an export of `tracks` to an MPC expansion gets unless others
/// are typed: the expansion's (the game, or the first track's title), and
/// each track's program's.
pub fn xpn_defaults(tracks: &[(TrackRef, TrackMeta)]) -> (String, Vec<String>) {
    (
        xpn_title(tracks),
        tracks.iter().map(|(t, m)| program_name(t, m)).collect(),
    )
}

/// The title of the expansion at `path`.
pub fn xpn_title_of(path: &Path) -> Option<String> {
    crate::xpn::title_of(path)
}

fn xpn_title(tracks: &[(TrackRef, TrackMeta)]) -> String {
    let albums: std::collections::HashSet<&str> = tracks
        .iter()
        .map(|(_, m)| m.album.trim())
        .filter(|a| !a.is_empty())
        .collect();
    let first = tracks.first().map(|(t, m)| {
        if m.title.trim().is_empty() {
            t.loc.name()
        } else {
            m.title.trim().to_string()
        }
    });
    match (albums.len(), tracks.first()) {
        (1, Some((_, m))) => m.album.trim().to_string(),
        _ => first.unwrap_or_else(|| "Samples".into()),
    }
}

/// A track's program name: its game, then its title ("Secret of Mana -
/// Mystic Invasion"), or only its title when the game isn't known.
fn program_name(track: &TrackRef, meta: &TrackMeta) -> String {
    let title = if meta.title.trim().is_empty() {
        track.loc.name()
    } else {
        meta.title.trim().to_string()
    };
    let album = meta.album.trim();
    if !album.is_empty() && album != title {
        format!("{album} - {title}")
    } else {
        title
    }
}

/// An export to an MPC expansion: every track's samples ripped (or taken
/// as laid out on the pads), then saved as one expansion, a program each.
fn run_xpn(job: Job, cancel: &AtomicBool, tx: &Sender<Progress>) {
    crate::background_thread();
    let total = job.tracks.len();
    let typed = |s: Option<&String>| {
        s.map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let mut programs = Vec::new();
    let mut failed = Vec::new();
    for (i, (track, meta)) in job.tracks.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let _ = tx.send(Progress::Track {
            index: i,
            total,
            name: meta.title.clone(),
        });
        let name = typed(job.xpn_programs.get(track)).unwrap_or_else(|| program_name(track, meta));
        let picked = job.pads.iter().find(|p| &p.track == track);
        let program = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match picked {
            Some(p) if p.pads.is_empty() => Err(anyhow!("no samples are chosen on the pads")),
            Some(p) => Ok(crate::xpn::Program {
                name: name.clone(),
                pads: p.pads.clone(),
            }),
            None => notes::rip::rip(&track.loc, track.sub)
                .map(|r| crate::xpn::Program::from_ripped(&name, r)),
        }))
        .unwrap_or_else(|_| Err(anyhow!("ripping the samples crashed")));
        match program {
            Ok(p) => programs.push(p),
            Err(e) => {
                log::warn!("samples of {} not ripped: {e:#}", meta.title);
                failed.push(format!("{}: {e:#}", meta.title));
            }
        }
        let _ = tx.send(Progress::Fraction(
            0.9 * (i + 1) as f32 / total.max(1) as f32,
        ));
    }
    let cancelled = cancel.load(Ordering::Relaxed);
    let mut written = 0;
    if !cancelled && !programs.is_empty() {
        let (path, title, merge) = match &job.xpn_into {
            Some(p) => (p.clone(), xpn_title(&job.tracks), true),
            None => {
                let title = typed(job.xpn_name.as_ref()).unwrap_or_else(|| xpn_title(&job.tracks));
                (xpn_path(&job.folder, &title), title, false)
            }
        };
        match crate::xpn::write(&path, &title, &programs, merge) {
            Ok(_) => written = programs.len(),
            Err(e) => {
                log::warn!("saving {} failed: {e:#}", path.display());
                failed.push(format!("{}: {e:#}", path.display()));
            }
        }
    }
    let _ = tx.send(Progress::Fraction(1.0));
    let _ = tx.send(Progress::Finished {
        written,
        failed,
        cancelled,
    });
}

/// The SoundFont named `name` in `folder`, never over a file there
/// already ("Name (2).sf2").
pub fn sf2_path(folder: &Path, name: &str) -> PathBuf {
    let base = match safe_name(
        name.trim()
            .trim_end_matches(".sf2")
            .trim_end_matches(".SF2"),
    ) {
        s if s.is_empty() => "Samples".to_string(),
        s => s,
    };
    let mut path = folder.join(format!("{base}.sf2"));
    let mut n = 2;
    while path.exists() {
        path = folder.join(format!("{base} ({n}).sf2"));
        n += 1;
    }
    path
}

/// The name a SoundFont made of `tracks` gets unless another is typed:
/// their game's, or the first track's title.
pub fn sf2_default_name(tracks: &[(TrackRef, TrackMeta)]) -> String {
    xpn_title(tracks)
}

/// How many games `tracks` are from (by their game tags; those without
/// one count as one more): the SoundFonts an export makes unless they are
/// combined.
pub fn sf2_games(tracks: &[(TrackRef, TrackMeta)]) -> usize {
    sf2_groups(tracks).len()
}

/// The tracks by game, in the order the games first come: their indices.
fn sf2_groups(tracks: &[(TrackRef, TrackMeta)]) -> Vec<Vec<usize>> {
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    for (i, (_, m)) in tracks.iter().enumerate() {
        let game = m.album.trim().to_lowercase();
        match groups.iter_mut().find(|(g, _)| *g == game) {
            Some((_, v)) => v.push(i),
            None => groups.push((game, vec![i])),
        }
    }
    groups.into_iter().map(|(_, v)| v).collect()
}

/// What the SoundFont at `path` holds: its name, presets and drums.
pub fn sf2_describe(path: &Path) -> Option<(String, usize, usize)> {
    crate::sf2::describe(path)
}

/// A file named `name`.`ext` in `folder` that isn't there yet.
fn fresh_path(folder: &Path, name: &str, ext: &str) -> PathBuf {
    let base = match safe_name(name) {
        s if s.is_empty() => "Track".to_string(),
        s => s,
    };
    let mut path = folder.join(format!("{base}.{ext}"));
    let mut n = 2;
    while path.exists() {
        path = folder.join(format!("{base} ({n}).{ext}"));
        n += 1;
    }
    path
}

/// A track ripped for a SoundFont: its samples, and its notes for MIDI.
struct Sf2Track {
    song: crate::sf2::Song,
    notes: Option<notes::Transcription>,
}

/// One track's samples, with its notes when they are to be MIDI too.
fn sf2_rip(track: &TrackRef, meta: &TrackMeta, job: &Job) -> Result<Sf2Track> {
    let name = if meta.title.trim().is_empty() {
        track.loc.name()
    } else {
        meta.title.trim().to_string()
    };
    if !notes::rip::supported(&track.loc.name()) {
        bail!(
            "samples can't be ripped from .{} files",
            track.loc.extension()
        );
    }
    let t = notes::transcribe(&track.loc, track.sub, meta.length_ms)?;
    let ripped = notes::rip::rip_transcribed(&t)?.0;
    Ok(Sf2Track {
        song: crate::sf2::Song { name, ripped },
        notes: (job.sf2.midi && !t.parts.is_empty()).then_some(t),
    })
}

/// An export to SoundFonts: every track's samples ripped (several at
/// once), then a SoundFont a game (or one for all, or the one added to),
/// and each track as MIDI playing on it.
fn run_sf2(job: Job, cancel: &AtomicBool, tx: &Sender<Progress>) {
    use std::sync::atomic::AtomicUsize;
    use std::sync::Mutex;
    let total = job.tracks.len();
    let next = AtomicUsize::new(0);
    let finished = AtomicUsize::new(0);
    let results: Mutex<Vec<(usize, Result<Sf2Track>)>> = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..workers(total) {
            s.spawn(|| {
                crate::background_thread();
                loop {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some((track, meta)) = job.tracks.get(i) else {
                        break;
                    };
                    let _ = tx.send(Progress::Track {
                        index: i,
                        total,
                        name: meta.title.clone(),
                    });
                    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        sf2_rip(track, meta, &job)
                    }))
                    .unwrap_or_else(|_| Err(anyhow!("ripping the samples crashed")));
                    let done = finished.fetch_add(1, Ordering::Relaxed) + 1;
                    let _ = tx.send(Progress::Fraction(0.9 * done as f32 / total.max(1) as f32));
                    results.lock().unwrap().push((i, r));
                }
            });
        }
    });
    let cancelled = cancel.load(Ordering::Relaxed);
    let mut results = results.into_inner().unwrap();
    results.sort_by_key(|(i, _)| *i);
    let mut failed = Vec::new();
    let mut ripped: Vec<Option<Sf2Track>> = (0..total).map(|_| None).collect();
    for (i, r) in results {
        match r {
            Ok(t) => ripped[i] = Some(t),
            Err(e) if !cancelled => {
                let title = &job.tracks[i].1.title;
                log::warn!("samples of {title} not ripped: {e:#}");
                failed.push(format!("{title}: {e:#}"));
            }
            Err(_) => {}
        }
    }
    let mut written = 0;
    let mut summaries = Vec::new();
    if !cancelled {
        let _ = tx.send(Progress::Track {
            index: total.saturating_sub(1),
            total,
            name: "Building the SoundFont…".into(),
        });
        // One SoundFont a game, unless they go in one.
        let groups = if job.sf2.into.is_some() || job.sf2.combine {
            vec![(0..total).collect()]
        } else {
            sf2_groups(&job.tracks)
        };
        let one = groups.len() == 1;
        for group in groups {
            let members: Vec<usize> = group.into_iter().filter(|&i| ripped[i].is_some()).collect();
            if members.is_empty() {
                continue;
            }
            let tracks: Vec<(TrackRef, TrackMeta)> =
                members.iter().map(|&i| job.tracks[i].clone()).collect();
            let typed = job.sf2.name.trim();
            let name = if one && !typed.is_empty() {
                typed.trim_end_matches(".sf2").to_string()
            } else {
                sf2_default_name(&tracks)
            };
            let (path, into) = match &job.sf2.into {
                Some(p) => (p.clone(), Some(p.as_path())),
                None => (sf2_path(&job.folder, &name), None),
            };
            let songs: Vec<crate::sf2::Song> = members
                .iter()
                .map(|&i| {
                    let t = ripped[i].as_mut().unwrap();
                    crate::sf2::Song {
                        name: t.song.name.clone(),
                        ripped: std::mem::take(&mut t.song.ripped),
                    }
                })
                .collect();
            let added = match crate::sf2::save(&path, into, &name, &songs, job.sf2.kits) {
                Ok(a) => a,
                Err(e) => {
                    log::warn!("saving {} failed: {e:#}", path.display());
                    failed.push(format!("{}: {e:#}", path.display()));
                    continue;
                }
            };
            written += members.len();
            let file = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            summaries.push(format!("{file}: {}", added.summary(members.len())));
            if !job.sf2.midi {
                continue;
            }
            // Each track as MIDI beside it, playing on it.
            let folder = path.parent().unwrap_or(&job.folder).to_path_buf();
            for (k, &i) in members.iter().enumerate() {
                let Some(t) = ripped[i].as_ref().and_then(|t| t.notes.as_ref()) else {
                    continue;
                };
                let (_, meta) = &job.tracks[i];
                let end = t.end_ms().max(meta.length_ms.unwrap_or(0) as f64);
                let m = meter::find(t, end);
                let bytes =
                    notes::midi::write_mapped(t, &meta.title, m.as_ref(), Some(&added.remaps[k]));
                let title = ripped[i]
                    .as_ref()
                    .map(|t| t.song.name.clone())
                    .unwrap_or_default();
                let mid = fresh_path(&folder, &title, "mid");
                if let Err(e) = std::fs::write(&mid, bytes) {
                    failed.push(format!("{}: {e}", mid.display()));
                }
            }
        }
    }
    if !summaries.is_empty() {
        let _ = tx.send(Progress::Summary(summaries.join("; ")));
    }
    let _ = tx.send(Progress::Fraction(1.0));
    let _ = tx.send(Progress::Finished {
        written,
        failed,
        cancelled,
    });
}

/// Whether a track's notes can be exported as MIDI.
pub fn midi_possible(track: &TrackRef) -> bool {
    notes::supported(&track.loc.name())
}

/// The notes of a tune as a MIDI file, over the length it plays for, in
/// its bars; a MIDI file is copied as it is (unless its bars were changed
/// by hand).
fn write_midi(
    track: &TrackRef,
    meta: &TrackMeta,
    path: &Path,
    shown: Option<&Shown>,
) -> Result<()> {
    let by_hand = shown.and_then(|s| s.meter.as_ref());
    let bytes = match track.loc.extension().as_str() {
        "mid" | "midi" | "kar" | "smf" if by_hand.is_none() => track.loc.read()?.to_vec(),
        // MIDI in other clothes (DMX MUS, XMIDI, HMP...): the MIDI file it
        // makes.
        e if by_hand.is_none() && chippy_core::formats::MIDI.contains(&e) => {
            let data = track.loc.read()?;
            chippy_core::decode::dosmidi::to_smf(&data, track.sub.unwrap_or(0))?.into_owned()
        }
        _ => {
            let t = notes::transcribe(&track.loc, track.sub, meta.length_ms)?;
            if t.parts.is_empty() {
                bail!("no notes found");
            }
            let end = t.end_ms().max(meta.length_ms.unwrap_or(0) as f64);
            match by_hand.cloned().or_else(|| meter::find(&t, end)) {
                Some(m) => notes::midi::write_in(&t, &meta.title, &m),
                None => notes::midi::write(&t, &meta.title),
            }
        }
    };
    std::fs::write(path, bytes).with_context(|| format!("cannot write {}", path.display()))
}

/// The notes of a tune as tab in bars, for Guitar Pro 5.
fn write_tab(track: &TrackRef, meta: &TrackMeta, path: &Path, shown: Option<&Shown>) -> Result<()> {
    let score = match shown.and_then(|s| s.score.clone()) {
        Some(s) => s,
        None => {
            let t = notes::transcribe(&track.loc, track.sub, meta.length_ms)?;
            let end = t.end_ms().max(meta.length_ms.unwrap_or(0) as f64);
            let m =
                meter::find(&t, end).ok_or_else(|| anyhow!("too few notes to find the bars"))?;
            crate::tabs::default_score(&t, &meta.title, &m)
                .ok_or_else(|| anyhow!("no notes found"))?
        }
    };
    if score.is_empty() {
        bail!("no notes found");
    }
    write_notes(&score, path)
}

/// Writes `score` to `path` as Guitar Pro 5.
pub fn write_notes(score: &Score, path: &Path) -> Result<()> {
    std::fs::write(path, notes::gp5::write(score))
        .with_context(|| format!("cannot write {}", path.display()))
}

type Report<'a> = dyn FnMut(&Pcm) -> Result<()> + 'a;

fn write_wav(pcm: &mut Pcm, path: &Path, report: &mut Report) -> Result<()> {
    let file =
        std::fs::File::create(path).with_context(|| format!("cannot write {}", path.display()))?;
    let mut w = BufWriter::new(file);
    let rate = pcm.rate;
    let header = |w: &mut BufWriter<std::fs::File>, data: u32| -> std::io::Result<()> {
        w.write_all(b"RIFF")?;
        w.write_all(&36u32.saturating_add(data).to_le_bytes())?;
        w.write_all(b"WAVEfmt ")?;
        w.write_all(&16u32.to_le_bytes())?;
        w.write_all(&1u16.to_le_bytes())?;
        w.write_all(&2u16.to_le_bytes())?;
        w.write_all(&rate.to_le_bytes())?;
        w.write_all(&(rate * 4).to_le_bytes())?;
        w.write_all(&4u16.to_le_bytes())?;
        w.write_all(&16u16.to_le_bytes())?;
        w.write_all(b"data")?;
        w.write_all(&data.to_le_bytes())
    };
    header(&mut w, 0)?;
    let mut bytes: u64 = 0;
    while let Some(chunk) = pcm.next_chunk()? {
        for &s in chunk {
            w.write_all(&to_i16(s).to_le_bytes())?;
        }
        bytes += chunk.len() as u64 * 2;
        report(pcm)?;
    }
    if bytes > u32::MAX as u64 - 36 {
        bail!("too long for a WAV file");
    }
    w.seek(SeekFrom::Start(0))?;
    header(&mut w, bytes as u32)?;
    w.flush()?;
    Ok(())
}

/// The FLAC file being written, for libFLAC's callbacks.
struct FlacOut {
    file: BufWriter<std::fs::File>,
    error: Option<std::io::Error>,
}

mod flac_io {
    use super::FlacOut;
    use libflac_sys as ffi;
    use std::io::{Seek, SeekFrom, Write};
    use std::os::raw::c_void;

    pub unsafe extern "C" fn write(
        _: *const ffi::FLAC__StreamEncoder,
        buffer: *const ffi::FLAC__byte,
        bytes: usize,
        _samples: u32,
        _frame: u32,
        out: *mut c_void,
    ) -> ffi::FLAC__StreamEncoderWriteStatus {
        let out = &mut *(out as *mut FlacOut);
        let data = std::slice::from_raw_parts(buffer, bytes);
        match out.file.write_all(data) {
            Ok(()) => ffi::FLAC__STREAM_ENCODER_WRITE_STATUS_OK,
            Err(e) => {
                out.error = Some(e);
                ffi::FLAC__STREAM_ENCODER_WRITE_STATUS_FATAL_ERROR
            }
        }
    }

    pub unsafe extern "C" fn seek(
        _: *const ffi::FLAC__StreamEncoder,
        offset: ffi::FLAC__uint64,
        out: *mut c_void,
    ) -> ffi::FLAC__StreamEncoderSeekStatus {
        let out = &mut *(out as *mut FlacOut);
        match out.file.seek(SeekFrom::Start(offset)) {
            Ok(_) => ffi::FLAC__STREAM_ENCODER_SEEK_STATUS_OK,
            Err(e) => {
                out.error = Some(e);
                ffi::FLAC__STREAM_ENCODER_SEEK_STATUS_ERROR
            }
        }
    }

    pub unsafe extern "C" fn tell(
        _: *const ffi::FLAC__StreamEncoder,
        offset: *mut ffi::FLAC__uint64,
        out: *mut c_void,
    ) -> ffi::FLAC__StreamEncoderTellStatus {
        let out = &mut *(out as *mut FlacOut);
        match out.file.stream_position() {
            Ok(p) => {
                *offset = p;
                ffi::FLAC__STREAM_ENCODER_TELL_STATUS_OK
            }
            Err(e) => {
                out.error = Some(e);
                ffi::FLAC__STREAM_ENCODER_TELL_STATUS_ERROR
            }
        }
    }
}

/// libFLAC's encoder and the metadata blocks it writes, freed on drop.
struct FlacEncoder {
    enc: *mut libflac_sys::FLAC__StreamEncoder,
    blocks: Vec<*mut libflac_sys::FLAC__StreamMetadata>,
}

impl Drop for FlacEncoder {
    fn drop(&mut self) {
        use libflac_sys as ffi;
        unsafe {
            ffi::FLAC__stream_encoder_delete(self.enc);
            for &b in &self.blocks {
                ffi::FLAC__metadata_object_delete(b);
            }
        }
    }
}

/// Seek points every this many seconds.
const SEEK_POINT_S: u64 = 10;

/// Encodes with libFLAC, the reference encoder, at its default level (5):
/// STREAMINFO with the total length and the MD5 of the audio, a seek table
/// (a point every 10 s), the tags, and padding so tags can be changed
/// later without rewriting the file.
fn write_flac(pcm: &mut Pcm, path: &Path, meta: &TrackMeta, report: &mut Report) -> Result<()> {
    use libflac_sys as ffi;
    use std::ffi::CString;
    let file =
        std::fs::File::create(path).with_context(|| format!("cannot write {}", path.display()))?;
    let mut out = Box::new(FlacOut {
        file: BufWriter::with_capacity(1 << 16, file),
        error: None,
    });
    let enc = unsafe { ffi::FLAC__stream_encoder_new() };
    if enc.is_null() {
        bail!("the FLAC encoder could not start");
    }
    let mut e = FlacEncoder {
        enc,
        blocks: Vec::new(),
    };
    let rate = pcm.rate;
    // The length the decoder expects, at the output rate; the seek table's
    // points past the real end are left as placeholders.
    let estimate = pcm
        .expected
        .map(|f| f * rate as u64 / pcm.in_rate.max(1) as u64)
        .unwrap_or(0);
    unsafe {
        let ok = ffi::FLAC__stream_encoder_set_channels(enc, 2) != 0
            && ffi::FLAC__stream_encoder_set_bits_per_sample(enc, 16) != 0
            && ffi::FLAC__stream_encoder_set_sample_rate(enc, rate) != 0
            && ffi::FLAC__stream_encoder_set_compression_level(enc, 5) != 0
            && ffi::FLAC__stream_encoder_set_total_samples_estimate(enc, estimate) != 0;
        if !ok {
            bail!("the FLAC encoder refused its settings");
        }
        // Several tracks are encoded at once already.
        ffi::FLAC__stream_encoder_set_num_threads(enc, 1);

        let comments = ffi::FLAC__metadata_object_new(ffi::FLAC__METADATA_TYPE_VORBIS_COMMENT);
        if comments.is_null() {
            bail!("out of memory");
        }
        e.blocks.push(comments);
        let vendor = CString::new(format!("Chippy {}", env!("CARGO_PKG_VERSION")))?;
        let mut entry: ffi::FLAC__StreamMetadata_VorbisComment_Entry = std::mem::zeroed();
        entry.entry = vendor.as_ptr() as *mut u8;
        entry.length = vendor.as_bytes().len() as u32;
        ffi::FLAC__metadata_object_vorbiscomment_set_vendor_string(comments, entry, 1);
        for (k, v) in vorbis_comments(meta) {
            let (Ok(k), Ok(v)) = (CString::new(k), CString::new(v)) else {
                continue;
            };
            let mut entry: ffi::FLAC__StreamMetadata_VorbisComment_Entry = std::mem::zeroed();
            if ffi::FLAC__metadata_object_vorbiscomment_entry_from_name_value_pair(
                &mut entry,
                k.as_ptr(),
                v.as_ptr(),
            ) != 0
            {
                // The block takes the entry over (copy = false).
                ffi::FLAC__metadata_object_vorbiscomment_append_comment(comments, entry, 0);
            }
        }

        let seektable = ffi::FLAC__metadata_object_new(ffi::FLAC__METADATA_TYPE_SEEKTABLE);
        if seektable.is_null() {
            bail!("out of memory");
        }
        e.blocks.push(seektable);
        // A little past the expected end, should the track run longer.
        let span = estimate + estimate / 10 + 60 * rate as u64;
        ffi::FLAC__metadata_object_seektable_template_append_spaced_points_by_samples(
            seektable,
            (SEEK_POINT_S * rate as u64) as u32,
            span,
        );

        let padding = ffi::FLAC__metadata_object_new(ffi::FLAC__METADATA_TYPE_PADDING);
        if padding.is_null() {
            bail!("out of memory");
        }
        (*padding).length = 4096;
        e.blocks.push(padding);
        ffi::FLAC__stream_encoder_set_metadata(enc, e.blocks.as_mut_ptr(), e.blocks.len() as u32);

        let status = ffi::FLAC__stream_encoder_init_stream(
            enc,
            Some(flac_io::write),
            Some(flac_io::seek),
            Some(flac_io::tell),
            None,
            (&mut *out as *mut FlacOut).cast(),
        );
        if status != ffi::FLAC__STREAM_ENCODER_INIT_STATUS_OK {
            bail!("the FLAC encoder could not start ({status})");
        }
    }
    let mut samples: Vec<i32> = Vec::new();
    let mut failure = None;
    loop {
        let chunk = match pcm.next_chunk() {
            Ok(Some(c)) => c,
            Ok(None) => break,
            Err(err) => {
                failure = Some(err);
                break;
            }
        };
        samples.clear();
        samples.extend(chunk.iter().map(|&s| to_i16(s) as i32));
        let ok = unsafe {
            ffi::FLAC__stream_encoder_process_interleaved(
                enc,
                samples.as_ptr(),
                (samples.len() / 2) as u32,
            )
        };
        if ok == 0 {
            failure = Some(match out.error.take() {
                Some(io) => {
                    anyhow::Error::from(io).context(format!("cannot write {}", path.display()))
                }
                None => anyhow!("the FLAC encoder failed (state {})", unsafe {
                    ffi::FLAC__stream_encoder_get_state(enc)
                }),
            });
            break;
        }
        if let Err(err) = report(pcm) {
            failure = Some(err);
            break;
        }
    }
    // Writes the last frame and goes back to fill in STREAMINFO (length,
    // MD5) and the seek table.
    let finished = unsafe { ffi::FLAC__stream_encoder_finish(enc) } != 0;
    if let Some(err) = failure {
        return Err(err);
    }
    if !finished {
        if let Some(io) = out.error.take() {
            return Err(io).with_context(|| format!("cannot write {}", path.display()));
        }
        bail!("the FLAC encoder could not finish the file");
    }
    out.file.flush()?;
    Ok(())
}

fn mp3_bitrate(kbps: u32) -> mp3lame_encoder::Bitrate {
    use mp3lame_encoder::Bitrate as B;
    match kbps {
        0..=96 => B::Kbps96,
        97..=128 => B::Kbps128,
        129..=160 => B::Kbps160,
        161..=192 => B::Kbps192,
        193..=224 => B::Kbps224,
        225..=256 => B::Kbps256,
        _ => B::Kbps320,
    }
}

fn write_mp3(pcm: &mut Pcm, path: &Path, kbps: u32, report: &mut Report) -> Result<()> {
    use mp3lame_encoder::{Builder, FlushNoGap, InterleavedPcm, Quality};
    let err = |e: &dyn std::fmt::Debug| anyhow!("MP3 encoder: {e:?}");
    let mut b = Builder::new().ok_or_else(|| anyhow!("MP3 encoder unavailable"))?;
    b.set_num_channels(2).map_err(|e| err(&e))?;
    b.set_sample_rate(pcm.rate).map_err(|e| err(&e))?;
    b.set_brate(mp3_bitrate(kbps)).map_err(|e| err(&e))?;
    // LAME's recommended setting (-q 2, its "-h"): Best (-q 0) takes
    // several times longer for no difference anyone can hear.
    b.set_quality(Quality::NearBest).map_err(|e| err(&e))?;
    b.set_to_write_vbr_tag(true).map_err(|e| err(&e))?;
    let mut enc = b.build().map_err(|e| err(&e))?;
    let file =
        std::fs::File::create(path).with_context(|| format!("cannot write {}", path.display()))?;
    let mut w = BufWriter::new(file);
    let mut out: Vec<u8> = Vec::new();
    let mut samples: Vec<i16> = Vec::new();
    while let Some(chunk) = pcm.next_chunk()? {
        samples.clear();
        samples.extend(chunk.iter().map(|&s| to_i16(s)));
        out.clear();
        out.reserve(mp3lame_encoder::max_required_buffer_size(samples.len() / 2));
        let n = enc
            .encode(InterleavedPcm(&samples), out.spare_capacity_mut())
            .map_err(|e| err(&e))?;
        unsafe { out.set_len(n) };
        w.write_all(&out)?;
        report(pcm)?;
    }
    out.clear();
    out.reserve(7200);
    let n = enc
        .flush::<FlushNoGap>(out.spare_capacity_mut())
        .map_err(|e| err(&e))?;
    unsafe { out.set_len(n) };
    w.write_all(&out)?;
    // LAME left room for its Info (Xing) frame at the start: the frame count,
    // the seek table and the encoder delay and padding (for gapless play).
    out.clear();
    out.reserve(enc.lame_tag_size().max(1));
    if enc.lame_tag_encode_to_vec(&mut out).is_some() {
        w.seek(SeekFrom::Start(0))?;
        w.write_all(&out)?;
    }
    w.flush()?;
    Ok(())
}

/// The OpusTags comments of a track.
fn vorbis_comments(meta: &TrackMeta) -> Vec<(String, String)> {
    let mut c = Vec::new();
    let mut add = |k: &str, v: &str| {
        if !v.trim().is_empty() {
            c.push((k.to_string(), v.to_string()));
        }
    };
    add("TITLE", &meta.title);
    add("ARTIST", &meta.artist);
    add("ALBUM", &meta.album);
    add("DATE", &meta.year);
    add("GENRE", &meta.genre);
    add("COMMENT", &meta.comment);
    add("COPYRIGHT", &meta.copyright);
    if let Some(n) = meta.track_no {
        add("TRACKNUMBER", &n.to_string());
    }
    c
}

fn write_opus(
    pcm: &mut Pcm,
    path: &Path,
    kbps: u32,
    meta: &TrackMeta,
    report: &mut Report,
) -> Result<()> {
    use ogg::writing::{PacketWriteEndInfo, PacketWriter};
    const FRAME: usize = 960; // 20 ms at 48 kHz
    let mut enc = opus::Encoder::new(48_000, opus::Channels::Stereo, opus::Application::Audio)
        .map_err(|e| anyhow!("Opus encoder: {e}"))?;
    enc.set_bitrate(opus::Bitrate::Bits(kbps.clamp(32, 256) as i32 * 1000))
        .map_err(|e| anyhow!("Opus encoder: {e}"))?;
    let pre_skip = enc.get_lookahead().unwrap_or(312).max(0) as u16;

    let file =
        std::fs::File::create(path).with_context(|| format!("cannot write {}", path.display()))?;
    let mut w = PacketWriter::new(BufWriter::new(file));
    let serial: u32 = rand_serial();

    let mut head = b"OpusHead".to_vec();
    head.push(1);
    head.push(2);
    head.extend(pre_skip.to_le_bytes());
    head.extend(48_000u32.to_le_bytes());
    head.extend(0i16.to_le_bytes());
    head.push(0);
    w.write_packet(head, serial, PacketWriteEndInfo::EndPage, 0)?;

    let mut tags = b"OpusTags".to_vec();
    let vendor = format!("Chippy {}", env!("CARGO_PKG_VERSION"));
    tags.extend((vendor.len() as u32).to_le_bytes());
    tags.extend(vendor.as_bytes());
    let comments = vorbis_comments(meta);
    tags.extend((comments.len() as u32).to_le_bytes());
    for (k, v) in comments {
        let s = format!("{k}={v}");
        tags.extend((s.len() as u32).to_le_bytes());
        tags.extend(s.as_bytes());
    }
    w.write_packet(tags, serial, PacketWriteEndInfo::EndPage, 0)?;

    let mut pending: Vec<f32> = Vec::new();
    let mut packet = vec![0u8; 4000];
    let mut granule: u64 = pre_skip as u64;
    let mut real_frames: u64 = 0;
    let mut finished = false;
    // Encode whole 20 ms frames; the last is padded with silence, and the
    // granule position of the last page marks where the music ends.
    let mut queued: Option<Vec<u8>> = None;
    while !finished {
        while pending.len() < FRAME * 2 {
            match pcm.next_chunk()? {
                Some(c) => {
                    real_frames += c.len() as u64 / 2;
                    pending.extend_from_slice(c);
                }
                None => {
                    finished = true;
                    break;
                }
            }
            report(pcm)?;
        }
        if finished && pending.is_empty() {
            break;
        }
        pending.resize(pending.len().max(FRAME * 2), 0.0);
        let n = enc
            .encode_float(&pending[..FRAME * 2], &mut packet)
            .map_err(|e| anyhow!("Opus encoder: {e}"))?;
        pending.drain(..FRAME * 2);
        granule += FRAME as u64;
        if let Some(p) = queued.take() {
            w.write_packet(
                p,
                serial,
                PacketWriteEndInfo::NormalPacket,
                granule - FRAME as u64,
            )?;
        }
        queued = Some(packet[..n].to_vec());
        if finished && pending.is_empty() {
            break;
        }
    }
    let end = pre_skip as u64 + real_frames;
    let p = match queued {
        Some(p) => p,
        None => {
            // Not a single frame: one of silence.
            let silence = vec![0f32; FRAME * 2];
            let n = enc
                .encode_float(&silence, &mut packet)
                .map_err(|e| anyhow!("Opus encoder: {e}"))?;
            packet[..n].to_vec()
        }
    };
    w.write_packet(
        p,
        serial,
        PacketWriteEndInfo::EndStream,
        end.max(pre_skip as u64),
    )?;
    w.inner_mut().flush()?;
    Ok(())
}

fn rand_serial() -> u32 {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() ^ d.as_secs() as u32)
        .unwrap_or(0x5eed);
    t.wrapping_mul(2_654_435_761)
}

/// Tags WAV, FLAC and MP3 files with lofty.
fn write_tags(path: &Path, meta: &TrackMeta) -> Result<()> {
    use lofty::config::WriteOptions;
    use lofty::prelude::*;
    use lofty::tag::{ItemKey, Tag};
    let mut file = lofty::read_from_path(path)?;
    let tag_type = file.primary_tag_type();
    let mut tag = Tag::new(tag_type);
    if !meta.title.is_empty() {
        tag.set_title(meta.title.clone());
    }
    if !meta.artist.is_empty() {
        tag.set_artist(meta.artist.clone());
    }
    if !meta.album.is_empty() {
        tag.set_album(meta.album.clone());
    }
    if !meta.genre.is_empty() {
        tag.set_genre(meta.genre.clone());
    }
    if !meta.comment.is_empty() {
        tag.set_comment(meta.comment.clone());
    }
    if let Some(n) = meta.track_no {
        tag.set_track(n);
    }
    if let Ok(y) = meta.year.trim().get(..4).unwrap_or("").parse::<u32>() {
        tag.insert_text(ItemKey::Year, y.to_string());
        tag.insert_text(ItemKey::RecordingDate, meta.year.trim().to_string());
    }
    if !meta.copyright.is_empty() {
        tag.insert_text(ItemKey::CopyrightMessage, meta.copyright.clone());
    }
    file.insert_tag(tag);
    file.save_to_path(path, WriteOptions::default())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stems;

    /// A 2 s, 44.1 kHz stereo sine WAV.
    fn tone(path: &Path) {
        let rate = 44_100u32;
        let mut pcm = Vec::new();
        for i in 0..rate * 2 {
            let s =
                ((i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin() * 12_000.0) as i16;
            pcm.extend(s.to_le_bytes());
            pcm.extend(s.to_le_bytes());
        }
        let mut f = b"RIFF".to_vec();
        f.extend((36 + pcm.len() as u32).to_le_bytes());
        f.extend(b"WAVEfmt ");
        f.extend(16u32.to_le_bytes());
        f.extend(1u16.to_le_bytes());
        f.extend(2u16.to_le_bytes());
        f.extend(rate.to_le_bytes());
        f.extend((rate * 4).to_le_bytes());
        f.extend(4u16.to_le_bytes());
        f.extend(16u16.to_le_bytes());
        f.extend(b"data");
        f.extend((pcm.len() as u32).to_le_bytes());
        f.extend(pcm);
        std::fs::write(path, f).unwrap();
    }

    #[test]
    fn exports_every_format_with_tags() {
        use lofty::prelude::*;
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("tone.wav");
        tone(&src);
        let track = TrackRef::file(chippy_core::Location::Fs(src));
        let meta = TrackMeta {
            title: "Tone".into(),
            artist: "Tester".into(),
            album: "Tests".into(),
            track_no: Some(3),
            ..Default::default()
        };
        for format in [Format::Flac, Format::Mp3, Format::Opus, Format::Wav] {
            let out = dir.path().join(format.extension());
            std::fs::create_dir(&out).unwrap();
            let (tx, rx) = crossbeam_channel::unbounded();
            let job = Job {
                tracks: vec![(track.clone(), meta.clone())],
                folder: out.clone(),
                format,
                kbps: 160,
                sample_rate: 0,
                opts: DecodeOptions::default(),
                shown: Vec::new(),
                pads: Vec::new(),
                xpn_into: None,
                xpn_name: None,
                xpn_programs: HashMap::new(),
                sf2: Sf2Options::default(),
                cut: None,
            };
            run(job, &Arc::default(), &tx);
            let finished = rx.try_iter().find_map(|p| match p {
                Progress::Finished {
                    written, failed, ..
                } => Some((written, failed)),
                _ => None,
            });
            assert_eq!(finished, Some((1, vec![])), "{format:?}");
            let file = out.join(format!("01 Tone.{}", format.extension()));
            let tagged = lofty::read_from_path(&file).unwrap();
            let secs = tagged.properties().duration().as_secs_f32();
            assert!((secs - 2.0).abs() < 0.1, "{format:?}: {secs} s");
            let tag = tagged
                .primary_tag()
                .or(tagged.first_tag())
                .unwrap_or_else(|| {
                    panic!(
                        "{format:?}: no tags, {:?}",
                        tagged
                            .tags()
                            .iter()
                            .map(|t| t.tag_type())
                            .collect::<Vec<_>>()
                    )
                });
            assert_eq!(tag.title().as_deref(), Some("Tone"), "{format:?}");
            assert_eq!(tag.artist().as_deref(), Some("Tester"), "{format:?}");
            assert_eq!(tag.track(), Some(3), "{format:?}");
        }
    }

    /// (The stand-in network's drums are the upper half of the wave.)
    #[test]
    fn leaves_instruments_out_of_the_sound() {
        let _one = stems::stage::tests::alone(0);
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("tone.wav");
        tone(&src);
        let track = TrackRef::file(chippy_core::Location::Fs(src));
        let out = dir.path().join("out");
        std::fs::create_dir(&out).unwrap();
        let (tx, rx) = crossbeam_channel::unbounded();
        let job = Job {
            tracks: vec![(track, TrackMeta::default())],
            folder: out.clone(),
            format: Format::Wav,
            kbps: 160,
            sample_rate: 0,
            opts: DecodeOptions::default(),
            shown: Vec::new(),
            pads: Vec::new(),
            xpn_into: None,
            xpn_name: None,
            xpn_programs: HashMap::new(),
            sf2: Sf2Options::default(),
            cut: Some(Cut {
                model: stems::Model::Demucs4,
                muted: stems::Stem::Drums.bit(),
                split: false,
            }),
        };
        run(job, &Arc::default(), &tx);
        let finished = rx.try_iter().find_map(|p| match p {
            Progress::Finished {
                written, failed, ..
            } => Some((written, failed)),
            _ => None,
        });
        assert_eq!(finished, Some((1, vec![])));
        let file = std::fs::read_dir(&out).unwrap().next().unwrap().unwrap();
        let chippy_core::vfs::Node::Tracks(loc) = chippy_core::vfs::resolve(&file.path()).unwrap()
        else {
            panic!("not a track");
        };
        let mut dec =
            chippy_core::open_decoder(&TrackRef::file(loc), &DecodeOptions::default()).unwrap();
        let (mut top, mut bottom, mut frames) = (0f32, 0f32, 0);
        let mut buf = vec![0f32; 4096];
        loop {
            let n = dec.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            frames += n;
            for s in &buf[..n * 2] {
                top = top.max(*s);
                bottom = bottom.min(*s);
            }
        }
        assert!(top < 0.01 && bottom < -0.05, "{top} {bottom}");
        assert!((frames as i64 - 88_200).abs() < 2_000, "{frames}");
    }

    /// (The stand-in network's drums and bass are the two halves of the
    /// wave, and the rest silence.)
    #[test]
    fn splits_the_sound_into_a_file_for_each_instrument() {
        use lofty::prelude::*;
        let _one = stems::stage::tests::alone(0);
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("tone.wav");
        tone(&src);
        let track = TrackRef::file(chippy_core::Location::Fs(src));
        let meta = TrackMeta {
            title: "Tone".into(),
            ..Default::default()
        };
        for format in [Format::Wav, Format::Flac, Format::Mp3, Format::Opus] {
            let export = |muted: u8, folder: &Path| {
                std::fs::create_dir_all(folder).unwrap();
                let (tx, rx) = crossbeam_channel::unbounded();
                let job = Job {
                    tracks: vec![(track.clone(), meta.clone())],
                    folder: folder.to_path_buf(),
                    format,
                    kbps: 160,
                    sample_rate: 0,
                    opts: DecodeOptions::default(),
                    shown: Vec::new(),
                    pads: Vec::new(),
                    xpn_into: None,
                    xpn_name: None,
                    xpn_programs: HashMap::new(),
                    sf2: Sf2Options::default(),
                    cut: Some(Cut {
                        model: stems::Model::Demucs6,
                        muted,
                        split: true,
                    }),
                };
                run(job, &Arc::default(), &tx);
                let mut names: Vec<String> = std::fs::read_dir(folder)
                    .unwrap()
                    .map(|f| f.unwrap().file_name().into_string().unwrap())
                    .collect();
                names.sort();
                let finished = rx.try_iter().find_map(|p| match p {
                    Progress::Finished {
                        written, failed, ..
                    } => Some((written, failed.len())),
                    _ => None,
                });
                (names, finished.unwrap())
            };
            let ext = format.extension();
            let out = dir.path().join(ext);
            let (names, finished) = export(0, &out);
            let want = [
                "Bass",
                "Drums",
                "Everything else",
                "Guitar",
                "Piano",
                "Vocals",
            ]
            .map(|p| format!("01 Tone ({p}).{ext}"));
            assert_eq!(names, want);
            assert_eq!(finished, (6, 0));
            for name in &names {
                let file = lofty::read_from_path(out.join(name)).unwrap();
                let secs = file.properties().duration().as_secs_f32();
                assert!((secs - 2.0).abs() < 0.1, "{name}: {secs} s");
                let title = file.primary_tag().or(file.first_tag()).unwrap().title();
                assert!(name.contains(&*title.unwrap()), "{name}");
            }
            // Only those checked; none at all is a failure.
            let some = dir.path().join(format!("{ext}2"));
            let (names, finished) = export(!stems::Stem::Drums.bit(), &some);
            assert_eq!(names, [format!("01 Tone (Drums).{ext}")]);
            assert_eq!(finished, (1, 0));
            let (names, finished) = export(!0, &dir.path().join(format!("{ext}3")));
            assert!(names.is_empty());
            assert_eq!(finished, (0, 1));
        }
        // Each has its own instrument.
        let range = |name: &str| {
            let path = dir.path().join("wav").join(format!("01 Tone ({name}).wav"));
            let track = TrackRef::file(chippy_core::Location::Fs(path));
            let (sound, _) = decode_whole(&track, &DecodeOptions::default(), 10)
                .unwrap()
                .unwrap();
            sound
                .iter()
                .fold((0f32, 0f32), |(lo, hi), s| (lo.min(*s), hi.max(*s)))
        };
        let ((a, b), (c, d)) = (range("Drums"), range("Bass"));
        assert!(
            a > -0.01 && b > 0.05 && c < -0.05 && d < 0.01,
            "{a} {b} {c} {d}"
        );
        assert_eq!(range("Piano"), (0.0, 0.0));
    }

    #[test]
    fn exports_a_modules_samples_to_a_folder() {
        let src = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../third_party/libxmp/test-dev/data/Gaffeltruck.mod");
        let track = TrackRef::file(chippy_core::Location::Fs(src));
        assert!(Format::Samples.possible(&track));
        let dir = tempfile::tempdir().unwrap();
        let meta = TrackMeta {
            title: "Gaffeltruck".into(),
            ..Default::default()
        };
        for rate in [0, 44_100] {
            let out = dir.path().join(rate.to_string());
            std::fs::create_dir(&out).unwrap();
            let (tx, rx) = crossbeam_channel::unbounded();
            let job = Job {
                tracks: vec![(track.clone(), meta.clone())],
                folder: out.clone(),
                format: Format::Samples,
                kbps: 160,
                sample_rate: rate,
                opts: DecodeOptions::default(),
                shown: Vec::new(),
                pads: Vec::new(),
                xpn_into: None,
                xpn_name: None,
                xpn_programs: HashMap::new(),
                sf2: Sf2Options::default(),
                cut: None,
            };
            run(job, &Arc::default(), &tx);
            let finished = rx.try_iter().find_map(|p| match p {
                Progress::Finished {
                    written, failed, ..
                } => Some((written, failed)),
                _ => None,
            });
            assert_eq!(finished, Some((1, vec![])), "{rate}");
            let wavs: Vec<_> = std::fs::read_dir(out.join("01 Gaffeltruck"))
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect();
            assert!(wavs.len() > 2, "{wavs:?}");
            for w in &wavs {
                let f = std::fs::read(w).unwrap();
                assert_eq!(&f[8..12], b"WAVE");
                let hz = u32::from_le_bytes(f[24..28].try_into().unwrap());
                if rate > 0 {
                    assert_eq!(hz, rate, "{w:?}");
                }
            }
        }
    }

    #[test]
    fn exports_samples_to_an_expansion_and_adds_to_it() {
        let src = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../third_party/libxmp/test-dev/data/Gaffeltruck.mod");
        let track = TrackRef::file(chippy_core::Location::Fs(src));
        assert!(Format::Xpn.possible(&track));
        let dir = tempfile::tempdir().unwrap();
        let meta = TrackMeta {
            title: "Gaffeltruck".into(),
            ..Default::default()
        };
        let job = |into: Option<PathBuf>| Job {
            tracks: vec![(track.clone(), meta.clone())],
            folder: dir.path().to_path_buf(),
            format: Format::Xpn,
            kbps: 160,
            sample_rate: 0,
            opts: DecodeOptions::default(),
            shown: Vec::new(),
            pads: Vec::new(),
            xpn_into: into,
            xpn_name: None,
            xpn_programs: HashMap::new(),
            sf2: Sf2Options::default(),
            cut: None,
        };
        let finished = |rx: crossbeam_channel::Receiver<Progress>| {
            rx.try_iter().find_map(|p| match p {
                Progress::Finished {
                    written, failed, ..
                } => Some((written, failed)),
                _ => None,
            })
        };
        let (tx, rx) = crossbeam_channel::unbounded();
        run(job(None), &Arc::default(), &tx);
        assert_eq!(finished(rx), Some((1, vec![])));
        let path = dir.path().join("Gaffeltruck.xpn");
        assert_eq!(crate::xpn::programs_in(&path).unwrap(), ["Gaffeltruck"]);
        // Again into the same expansion: a second program.
        let (tx, rx) = crossbeam_channel::unbounded();
        run(job(Some(path.clone())), &Arc::default(), &tx);
        assert_eq!(finished(rx), Some((1, vec![])));
        assert_eq!(
            crate::xpn::programs_in(&path).unwrap(),
            ["Gaffeltruck", "Gaffeltruck (2)"]
        );
        // A new export doesn't overwrite it.
        assert_eq!(
            xpn_path(
                dir.path(),
                &xpn_defaults(&[(track.clone(), meta.clone())]).0
            ),
            dir.path().join("Gaffeltruck (2).xpn")
        );
        // A track of a known game: "Game - Track".
        let mana = TrackMeta {
            title: "Mystic Invasion".into(),
            album: "Secret of Mana".into(),
            ..Default::default()
        };
        assert_eq!(
            xpn_defaults(&[(track.clone(), mana)]),
            (
                "Secret of Mana".to_string(),
                vec!["Secret of Mana - Mystic Invasion".to_string()]
            )
        );
        // Names typed for the expansion and the program.
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut named = job(None);
        named.xpn_name = Some(" My Kits ".into());
        named.xpn_programs.insert(track.clone(), "Truck kit".into());
        run(named, &Arc::default(), &tx);
        assert_eq!(finished(rx), Some((1, vec![])));
        let path = dir.path().join("My Kits.xpn");
        assert_eq!(crate::xpn::programs_in(&path).unwrap(), ["Truck kit"]);
        assert_eq!(crate::xpn::title_of(&path).as_deref(), Some("My Kits"));
    }

    #[test]
    fn exports_a_games_samples_to_one_soundfont_with_midi() {
        let src = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../third_party/libxmp/test-dev/data/Gaffeltruck.mod");
        let track = TrackRef::file(chippy_core::Location::Fs(src));
        assert!(Format::Sf2.possible(&track));
        let dir = tempfile::tempdir().unwrap();
        let meta = |title: &str| TrackMeta {
            title: title.into(),
            album: "Truck Game".into(),
            ..Default::default()
        };
        // The same tune twice: its samples are kept once.
        let job = |into: Option<PathBuf>, titles: &[&str]| Job {
            tracks: titles.iter().map(|t| (track.clone(), meta(t))).collect(),
            folder: dir.path().to_path_buf(),
            format: Format::Sf2,
            kbps: 160,
            sample_rate: 0,
            opts: DecodeOptions::default(),
            shown: Vec::new(),
            pads: Vec::new(),
            xpn_into: None,
            xpn_name: None,
            xpn_programs: HashMap::new(),
            sf2: Sf2Options {
                into,
                ..Default::default()
            },
            cut: None,
        };
        let (tx, rx) = crossbeam_channel::unbounded();
        run(job(None, &["Title", "Title again"]), &Arc::default(), &tx);
        let progress: Vec<Progress> = rx.try_iter().collect();
        let summary = progress.iter().find_map(|p| match p {
            Progress::Summary(s) => Some(s.clone()),
            _ => None,
        });
        let finished = progress.iter().find_map(|p| match p {
            Progress::Finished {
                written, failed, ..
            } => Some((*written, failed.clone())),
            _ => None,
        });
        assert_eq!(finished, Some((2, vec![])));
        let path = dir.path().join("Truck Game.sf2");
        let font = crate::sf2::Font::read(&path).unwrap();
        let once = font.samples.len();
        assert!(once > 0);
        let summary = summary.unwrap();
        assert!(summary.starts_with("Truck Game.sf2: 2 tracks"), "{summary}");
        assert!(summary.contains(&format!("{once} new")), "{summary}");
        // The MIDI files beside it play on it.
        for name in ["Title.mid", "Title again.mid"] {
            let bytes = std::fs::read(dir.path().join(name)).unwrap();
            let mut cur = std::io::Cursor::new(bytes);
            assert!(rustysynth::MidiFile::new(&mut cur).is_ok());
        }
        let bytes = std::fs::read(&path).unwrap();
        let mut cur = std::io::Cursor::new(bytes);
        assert!(rustysynth::SoundFont::new(&mut cur).is_ok());
        // Added to again: nothing new, and the MIDI files don't overwrite.
        let (tx, rx) = crossbeam_channel::unbounded();
        run(job(Some(path.clone()), &["Title"]), &Arc::default(), &tx);
        let summary = rx.try_iter().find_map(|p| match p {
            Progress::Summary(s) => Some(s),
            _ => None,
        });
        assert!(summary.unwrap().contains("0 new"));
        assert_eq!(crate::sf2::Font::read(&path).unwrap().samples.len(), once);
        assert!(dir.path().join("Title (2).mid").exists());
        // Two games: a SoundFont each, unless combined.
        let other = TrackMeta {
            title: "Other".into(),
            album: "Other Game".into(),
            ..Default::default()
        };
        let both = [(track.clone(), meta("Title")), (track.clone(), other)];
        assert_eq!(sf2_games(&both), 2);
    }

    #[test]
    fn names_are_safe_and_unique() {
        let mut used = Default::default();
        let m = TrackMeta {
            title: "A/B: C?".into(),
            ..Default::default()
        };
        assert_eq!(
            file_name(0, 2, &m, None, Format::Flac, &mut used, |_| false),
            "01 A_B_ C_.flac"
        );
        let m = TrackMeta {
            title: "a_b_ c_".into(),
            ..Default::default()
        };
        assert_eq!(
            file_name(0, 2, &m, None, Format::Flac, &mut used, |_| false),
            "01 a_b_ c_ (2).flac"
        );
        // One that is taken already.
        assert_eq!(
            file_name(0, 2, &m, None, Format::Flac, &mut Default::default(), |n| n
                == "01 a_b_ c_.flac"),
            "01 a_b_ c_ (2).flac"
        );
    }

    #[test]
    fn long_names_fit_in_a_file_name() {
        assert_eq!(safe_name(&"a".repeat(300)).len(), 120);
        // Three bytes a character: 120 of them are too many.
        let long = safe_name(&"曲".repeat(300));
        assert!(long.len() <= MAX_NAME && long.chars().count() > 60);
        // Nothing left dangling where it was cut.
        assert_eq!(safe_name(&format!("{} b", "a".repeat(119))).len(), 119);
        let dir = tempfile::tempdir().unwrap();
        let m = TrackMeta {
            title: "曲".repeat(300),
            ..Default::default()
        };
        let name = file_name(
            0,
            4,
            &m,
            None,
            Format::GuitarPro,
            &mut Default::default(),
            |_| false,
        );
        std::fs::write(dir.path().join(name), b"x").unwrap();
    }

    /// A job writing `tracks` (each with its title) into `folder`.
    fn wav_job(folder: &Path, tracks: &[(&Path, &str)]) -> Job {
        let meta = |t: &str| TrackMeta {
            title: t.into(),
            ..Default::default()
        };
        Job {
            tracks: tracks
                .iter()
                .map(|(p, t)| {
                    let loc = chippy_core::Location::Fs(p.to_path_buf());
                    (TrackRef::file(loc), meta(t))
                })
                .collect(),
            folder: folder.to_path_buf(),
            format: Format::Wav,
            kbps: 0,
            sample_rate: 0,
            opts: DecodeOptions::default(),
            shown: Vec::new(),
            pads: Vec::new(),
            xpn_into: None,
            xpn_name: None,
            xpn_programs: HashMap::new(),
            sf2: Sf2Options::default(),
            cut: None,
        }
    }

    fn written(job: Job) -> (usize, Vec<String>) {
        let (tx, rx) = crossbeam_channel::unbounded();
        run(job, &Arc::default(), &tx);
        rx.try_iter()
            .find_map(|p| match p {
                Progress::Finished {
                    written, failed, ..
                } => Some((written, failed)),
                _ => None,
            })
            .unwrap()
    }

    #[test]
    fn exporting_into_the_albums_own_folder_leaves_it_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mut wav = b"RIFF".to_vec();
        let pcm = [1u8; 4 * 4410];
        wav.extend((36 + pcm.len() as u32).to_le_bytes());
        wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
        wav.extend(44_100u32.to_le_bytes());
        wav.extend((44_100u32 * 4).to_le_bytes());
        wav.extend(b"\x04\0\x10\0data");
        wav.extend((pcm.len() as u32).to_le_bytes());
        wav.extend(pcm);
        let own = dir.path().join("01 Intro.wav");
        let broken = dir.path().join("02 Broken.wav");
        std::fs::write(&own, &wav).unwrap();
        std::fs::write(&broken, b"RIFF, but no more").unwrap();
        let job = wav_job(dir.path(), &[(&own, "Intro"), (&broken, "Broken")]);
        let (n, failed) = written(job);
        assert_eq!((n, failed.len()), (1, 1), "{failed:?}");
        assert!(std::fs::read(&own).unwrap() == wav);
        assert_eq!(std::fs::read(&broken).unwrap(), b"RIFF, but no more");
        assert!(dir.path().join("01 Intro (2).wav").exists());
        assert!(!dir.path().join("02 Broken (2).wav").exists());
        // Exported again: over the export before, still not over the file.
        let (n, _) = written(wav_job(dir.path(), &[(&own, "Intro")]));
        assert_eq!(n, 1);
        assert!(std::fs::read(&own).unwrap() == wav);
        assert!(!dir.path().join("01 Intro (3).wav").exists());
        // The files a CUE sheet plays are left alone too.
        let cue = dir.path().join("album.cue");
        std::fs::write(
            &cue,
            "FILE \"01 Intro.wav\" WAVE\n TRACK 01 AUDIO\n  INDEX 01 00:00:00\n",
        )
        .unwrap();
        let (n, failed) = written(wav_job(dir.path(), &[(&cue, "Intro")]));
        assert_eq!(n, 1, "{failed:?}");
        assert!(std::fs::read(&own).unwrap() == wav);
    }
}

#[cfg(test)]
mod midi_tests {
    use super::*;

    #[test]
    fn exports_the_notes_of_a_chiptune() {
        let dir = tempfile::tempdir().unwrap();
        let nsf =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../third_party/game-music-emu/test.nsf");
        let track = TrackRef::file(chippy_core::Location::Fs(nsf));
        let meta = TrackMeta {
            title: "Test".into(),
            length_ms: Some(10_000),
            ..Default::default()
        };
        let out = dir.path().join("test.mid");
        write_midi(&track, &meta, &out, None).unwrap();
        let bytes = std::fs::read(&out).unwrap();
        assert!(bytes.starts_with(b"MThd"));
        // The tempo track and the two pulse channels.
        assert_eq!(u16::from_be_bytes([bytes[10], bytes[11]]), 3);

        let wav = dir.path().join("tone.wav");
        std::fs::write(&wav, b"RIFF").unwrap();
        let err = write_midi(
            &TrackRef::file(chippy_core::Location::Fs(wav)),
            &meta,
            &dir.path().join("tone.mid"),
            None,
        )
        .unwrap_err();
        assert!(format!("{err}").contains("notes"), "{err}");
    }

    #[test]
    fn exports_a_chiptune_as_tab() {
        let dir = tempfile::tempdir().unwrap();
        let nsf =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../third_party/game-music-emu/test.nsf");
        let track = TrackRef::file(chippy_core::Location::Fs(nsf));
        let meta = TrackMeta {
            title: "Test".into(),
            length_ms: Some(10_000),
            ..Default::default()
        };
        let gp = dir.path().join("test.gp5");
        write_tab(&track, &meta, &gp, None).unwrap();
        let bytes = std::fs::read(&gp).unwrap();
        assert_eq!(&bytes[1..25], b"FICHIER GUITAR PRO v5.10");
    }
}
