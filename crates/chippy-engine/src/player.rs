//! The player thread: opens tracks, decodes ahead of the output, and
//! resamples to the device's rate.

use anyhow::Result;
use crossbeam_channel::{Receiver, Sender};
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::audio::Shared;
use crate::stems::{self, Stage, Step};
use chippy_core::replaygain::{Mode, ReplayGain};
use chippy_core::{open_decoder, DecodeOptions, Decoder, TrackRef};

pub enum Cmd {
    Load {
        track: TrackRef,
        generation: u64,
        start_ms: u64,
    },
    Seek {
        ms: u64,
        /// Its number ([`Shared::seek`]).
        serial: u64,
    },
    Stop,
    Options(DecodeOptions),
    /// Levels the playing track and those after it by their ReplayGain.
    ReplayGain(Mode),
}

pub enum Event {
    Started {
        generation: u64,
        duration_ms: Option<u64>,
    },
    Failed {
        generation: u64,
        error: String,
    },
}

pub struct Player {
    tx: Sender<Cmd>,
    pub events: Receiver<Event>,
}

impl Player {
    pub fn spawn(shared: Arc<Mutex<Shared>>, rate: u32, opts: DecodeOptions) -> Player {
        let (tx, rx) = crossbeam_channel::unbounded();
        let (etx, events) = crossbeam_channel::unbounded();
        std::thread::Builder::new()
            .name("player".into())
            .spawn(move || run(rx, etx, shared, rate, opts))
            .expect("thread");
        Player { tx, events }
    }

    pub fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }
}

/// Decode this far ahead of the output: slack for when the decoder is held
/// up for a moment (the system busy elsewhere, a slow stretch of a track).
const AHEAD_MS: u64 = 1000;
const CHUNK: usize = 1024;
/// How long a seek runs before the thread looks for newer commands.
const SEEK_SLICE: Duration = Duration::from_millis(20);
/// What the decoder gave last is kept this long, to start a stage over.
const RECENT_MS: usize = 1200;
/// Sound made again for the queue is given this many frames to get a
/// resampler going, and fades in over this part of a second.
const WARM: usize = 2048;
const JOIN: u32 = 50;

struct Playing {
    dec: Box<dyn Decoder>,
    track: TrackRef,
    /// The [`crate::mutes`] generation the decoder was last told about,
    /// and the channels it was told to mute.
    mutes: u64,
    muted: u16,
    /// The sound chip's voices it was told to silence.
    voices: u64,
    /// It seeks at once (a MIDI or tab file, not an emulator).
    cheap_seek: bool,
    /// Instruments are left out ([`crate::stems`]): it reads the decoder,
    /// further ahead. The [`crate::stems`] generation it was last told of.
    stage: Option<Stage>,
    stems: u64,
    /// Its ReplayGain tags, read once they are first needed.
    replaygain: Option<ReplayGain>,
    resampler: Option<Resample>,
    /// The last of what the decoder gave, at its own rate: where that isn't
    /// the stems', a stage starts from a little before.
    recent: VecDeque<f32>,
    done: bool,
    /// A recording: its sound is always the same.
    recording: bool,
    /// The options changed since it was opened.
    outdated: bool,
    /// Where a seek is still heading. Emulators seek by playing up to the
    /// place, a few steps at a time between commands: a newer seek takes
    /// over at once instead of waiting behind this one, and so do Stop and
    /// another track.
    seek_to: Option<u64>,
}

fn run(
    rx: Receiver<Cmd>,
    events: Sender<Event>,
    shared: Arc<Mutex<Shared>>,
    rate: u32,
    mut opts: DecodeOptions,
) {
    let mut playing: Option<Playing> = None;
    let mut replaygain = Mode::Off;
    let mut buf = vec![0f32; CHUNK * 2];
    let mut out = Vec::with_capacity(CHUNK * 4);
    let ahead = (rate as u64 * AHEAD_MS / 1000) as usize;
    loop {
        let busy = playing
            .as_ref()
            .is_some_and(|p| !p.done && !p.stage.as_ref().is_some_and(Stage::held))
            && shared.lock().unwrap().buffered_frames() < ahead;
        let cmd = if busy {
            rx.try_recv().ok()
        } else {
            match rx.recv_timeout(Duration::from_millis(10)) {
                Ok(c) => Some(c),
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => None,
                Err(_) => return,
            }
        };
        match cmd {
            Some(Cmd::Load {
                track,
                generation,
                start_ms,
            }) => {
                // Played again: what was made of it is still good.
                if let Some(p) = again(&mut playing, &track, start_ms) {
                    {
                        let mut s = shared.lock().unwrap();
                        s.reset(start_ms);
                        s.generation = generation;
                    }
                    let _ = events.send(Event::Started {
                        generation,
                        duration_ms: p.dec.duration_ms(),
                    });
                    continue;
                }
                playing = None;
                stems::set_status(stems::Status::Off);
                {
                    let mut s = shared.lock().unwrap();
                    s.reset(start_ms);
                    s.generation = generation;
                }
                match open(&track, &opts, rate, start_ms) {
                    Ok(mut p) => {
                        p.level(replaygain, &shared);
                        let _ = events.send(Event::Started {
                            generation,
                            duration_ms: p.dec.duration_ms(),
                        });
                        playing = Some(p);
                    }
                    Err(e) => {
                        log::warn!("cannot play {}: {e:#}", track.loc.vpath().display());
                        crate::midimode::stopped();
                        shared.lock().unwrap().producer_done = true;
                        let _ = events.send(Event::Failed {
                            generation,
                            error: format!("{e:#}"),
                        });
                    }
                }
            }
            Some(Cmd::Seek { ms, serial }) => {
                if let Some(p) = &mut playing {
                    // (What the stage holds needs no seeking.)
                    let held =
                        p.seek_to.is_none() && p.stage.as_mut().is_some_and(|stage| stage.seek(ms));
                    p.recent.clear();
                    if !held {
                        p.seek_to = Some(ms);
                        if let Some(stage) = &mut p.stage {
                            stage.sought(ms);
                        }
                    }
                    if let Some(r) = &mut p.resampler {
                        r.reset();
                    }
                    p.done = false;
                    // (A newer one asked for since shows its own place, and
                    // comes next.)
                    let mut s = shared.lock().unwrap();
                    if s.sought == serial {
                        s.reset(ms);
                    }
                }
            }
            Some(Cmd::Stop) => {
                playing = None;
                stems::set_status(stems::Status::Off);
                crate::midimode::stopped();
                let mut s = shared.lock().unwrap();
                s.reset(0);
                s.producer_done = true;
            }
            Some(Cmd::Options(o)) => {
                opts = o;
                if let Some(p) = &mut playing {
                    p.outdated = true;
                }
            }
            Some(Cmd::ReplayGain(mode)) => {
                replaygain = mode;
                if let Some(p) = &mut playing {
                    p.level(mode, &shared);
                }
            }
            None => {}
        }
        let Some(p) = &mut playing else { continue };
        let mutes = crate::mutes::generation();
        if mutes != p.mutes {
            p.mutes = mutes;
            // (Heard once the sound queued ahead has played.)
            let voices = crate::mutes::voices(&p.track);
            if voices != p.voices {
                p.voices = voices;
                p.dec.set_muted_voices(voices);
            }
            p.dec.set_muted_samples(&crate::mutes::samples(&p.track));
            let channels = crate::mutes::get(&p.track);
            if channels != p.muted {
                p.muted = channels;
                p.dec.set_muted(channels);
                // A MIDI or tab file seeks at once: what is queued is
                // played again from where it is heard, so the change is
                // heard now rather than a second later.
                if p.seek_to.is_none() && !p.done && p.cheap_seek {
                    let (ms, sought) = {
                        let s = shared.lock().unwrap();
                        let ms = s.base_ms + s.frames_played * 1000 / rate.max(1) as u64;
                        (ms, s.sought)
                    };
                    if p.dec.seek(ms).is_ok() {
                        p.recent.clear();
                        if let Some(stage) = &mut p.stage {
                            stage.sought(ms);
                        }
                        if let Some(r) = &mut p.resampler {
                            r.reset();
                        }
                        let mut s = shared.lock().unwrap();
                        if s.sought == sought {
                            s.reset(ms);
                        }
                    }
                }
            }
        }
        let generation = stems::generation();
        if generation != p.stems {
            p.stems = generation;
            p.set_stems(&shared, rate);
        }
        if let Some(ms) = p.seek_to {
            let started = Instant::now();
            loop {
                match p.dec.seek_step(ms) {
                    Ok(false) if started.elapsed() < SEEK_SLICE => {}
                    Ok(false) => break,
                    Ok(true) => {
                        p.seek_to = None;
                        break;
                    }
                    Err(e) => {
                        log::warn!("seek failed: {e:#}");
                        p.seek_to = None;
                        break;
                    }
                }
            }
            continue;
        }
        if p.stage.is_some() {
            let paused = shared.lock().unwrap().paused;
            p.pause_stems(&shared, rate, paused);
        }
        if let Some(stage) = &mut p.stage {
            let plenty = {
                let s = shared.lock().unwrap();
                stems::set_speed(s.speed);
                s.paused || s.buffered_frames() >= ahead / 2
            };
            stage.pump(&mut *p.dec, plenty);
        }
        // Decode one chunk.
        let held = p.stage.as_ref().is_some_and(Stage::held);
        if held || p.done || shared.lock().unwrap().buffered_frames() >= ahead {
            continue;
        }
        out.clear();
        let n = match &mut p.stage {
            Some(stage) => match stage.read(&mut *p.dec, &mut buf) {
                Step::Frames(n) => n,
                Step::End => 0,
            },
            None => match p.dec.read(&mut buf) {
                Ok(n) => {
                    p.keep_recent(&buf[..n * 2]);
                    n
                }
                Err(e) => {
                    log::warn!("decoding stopped: {e:#}");
                    0
                }
            },
        };
        match &mut p.resampler {
            Some(r) if n > 0 => r.push(&buf[..n * 2], &mut out),
            Some(r) => r.flush(&mut out),
            None => out.extend_from_slice(&buf[..n * 2]),
        }
        let mut s = shared.lock().unwrap();
        s.buf.extend(out.iter().copied());
        if n == 0 {
            p.done = true;
            s.producer_done = true;
        }
    }
}

/// What plays, if it is `track` and could go to `ms` as it is.
fn again<'a>(
    playing: &'a mut Option<Playing>,
    track: &TrackRef,
    ms: u64,
) -> Option<&'a mut Playing> {
    let p = playing.as_mut()?;
    p.again(track, ms).then_some(p)
}

impl Playing {
    /// Goes to `ms` if it is this track, and its stage holds that place.
    fn again(&mut self, track: &TrackRef, ms: u64) -> bool {
        let held = self.recording
            && !self.outdated
            && self.track == *track
            && self.seek_to.is_none()
            && self.stage.as_mut().is_some_and(|stage| stage.seek(ms));
        if held {
            self.recent.clear();
            if let Some(r) = &mut self.resampler {
                r.reset();
            }
            self.done = false;
        }
        held
    }

    /// Has the output play it at its ReplayGain (heard at once).
    fn level(&mut self, mode: Mode, shared: &Mutex<Shared>) {
        let factor = match mode {
            Mode::Off => 1.0,
            _ => self
                .replaygain
                .get_or_insert_with(|| ReplayGain::read(&self.track))
                .factor(mode),
        };
        shared.lock().unwrap().replaygain = factor;
    }

    /// Plays the instruments at other levels, or leaves some out.
    fn set_stems(&mut self, shared: &Mutex<Shared>, rate: u32) {
        let (model, levels) = stems::get();
        let (heard, queued, sought) = {
            let s = shared.lock().unwrap();
            let ms = |frames: u64| frames * 1000 / rate.max(1) as u64;
            (
                s.base_ms + ms(s.frames_played),
                ms(s.buffered_frames() as u64),
                s.sought,
            )
        };
        match &mut self.stage {
            Some(stage) if levels.plain() || stage.model() == model => {
                // Heard now, not once what is queued has played.
                if stage.set_levels(levels) && self.seek_to.is_none() {
                    self.requeue(shared, rate, sought);
                }
            }
            Some(stage) => {
                if let Err(e) = stage.set_model(model, levels, self.seek_to.is_none()) {
                    log::warn!("instruments not muted: {e:#}");
                    stems::set_status(stems::Status::Failed(format!("{e:#}")));
                }
            }
            None if !levels.plain() && !self.done => {
                // (On its way to a place, nothing plays yet.)
                let playing = self.seek_to.is_none();
                let at = self.seek_to.unwrap_or(heard + queued);
                if let Some((from_end, new)) = self.add_stage(model, levels, at, playing, rate) {
                    splice(shared, rate, sought, from_end, &new);
                }
            }
            None => {}
        }
    }

    /// Tells the stage whether it is paused. While it is and the stems are
    /// still to come, what is queued (the original) is taken back, to be
    /// made again with them: they are then made from where it is heard,
    /// rather than for ever ahead of a place that is not moving.
    fn pause_stems(&mut self, shared: &Mutex<Shared>, rate: u32, paused: bool) {
        let Some(stage) = &mut self.stage else { return };
        if paused && stage.waiting() && self.seek_to.is_none() {
            let mut s = shared.lock().unwrap();
            let queued = s.buf.len() / 2;
            let held = self.resampler.as_ref().map_or(0, Resample::held);
            let ratio = rate as f64 / stems::RATE as f64;
            let back = (queued as f64 / ratio).ceil() as u64 + held as u64;
            if queued > 0 && back <= stage.reach() {
                stage.back(back);
                s.buf.clear();
                s.producer_done = false;
                self.done = false;
                if let Some(r) = &mut self.resampler {
                    r.reset();
                }
            }
        }
        stage.set_paused(paused);
    }

    /// Keeps the end of what the decoder gives, for a stage to take up.
    fn keep_recent(&mut self, sound: &[f32]) {
        let rate = self.dec.sample_rate();
        self.recent.extend(sound);
        let most = rate as usize * RECENT_MS / 1000 * 2;
        let over = self.recent.len().saturating_sub(most);
        self.recent.drain(..over);
    }

    /// Makes what is queued for the output again, from the stage as it is
    /// now, and has the queue fade into it.
    fn requeue(&mut self, shared: &Mutex<Shared>, rate: u32, sought: u64) {
        let queued = shared.lock().unwrap().buf.len() / 2;
        let Some(stage) = &mut self.stage else { return };
        let ratio = rate as f64 / stems::RATE as f64;
        let (warm, held) = match &self.resampler {
            Some(r) => (WARM, r.held()),
            None => (0, 0),
        };
        let back = (queued as f64 / ratio).ceil() as usize + held + warm;
        let back = stage.back(back as u64) as usize;
        if let Some(r) = &mut self.resampler {
            r.reset();
        }
        self.done = false;
        // How long before the queue's end the new sound starts, less what
        // gets the resampler going.
        let before = (back.saturating_sub(held) as f64 * ratio).round() as usize;
        let skip = before.min((warm as f64 * ratio) as usize);
        let new = self.produce(skip, rate);
        splice(shared, rate, sought, before - skip, &new);
    }

    /// The next quarter of a second from the stage at the output's rate,
    /// without the first `skip` frames.
    fn produce(&mut self, skip: usize, rate: u32) -> Vec<f32> {
        let mut out = Vec::new();
        let mut buf = vec![0f32; CHUNK * 2];
        let Some(stage) = &mut self.stage else {
            return out;
        };
        while out.len() / 2 < skip + rate as usize / 4 {
            // (The end is found again, and the resampler flushed, later.)
            let Step::Frames(n) = stage.read(&mut *self.dec, &mut buf) else {
                break;
            };
            match &mut self.resampler {
                Some(r) => r.push(&buf[..n * 2], &mut out),
                None => out.extend_from_slice(&buf[..n * 2]),
            }
        }
        out.drain(..(skip * 2).min(out.len()));
        out
    }

    /// Has a stage read the decoder, which is at (or going to) `ms`. If
    /// `playing`, the sound goes on without a break: where what is queued
    /// was resampled otherwise, the last of it is made again, to
    /// [`splice`] in that many frames before its end.
    fn add_stage(
        &mut self,
        model: stems::Model,
        levels: stems::Levels,
        ms: u64,
        playing: bool,
        rate: u32,
    ) -> Option<(usize, Vec<f32>)> {
        let from = self.dec.sample_rate();
        let made = Stage::new(&*self.dec, model, levels, ms, playing).and_then(|stage| {
            // What comes is at the stage's rate, not the decoder's.
            let resampler = (from != stems::RATE && stems::RATE != rate)
                .then(|| Resample::new(stems::RATE, rate))
                .transpose()?;
            Ok((stage, resampler))
        });
        let (mut stage, resampler) = match made {
            Ok(m) => m,
            Err(e) => {
                log::warn!("instruments not muted: {e:#}");
                stems::set_status(stems::Status::Failed(format!("{e:#}")));
                return None;
            }
        };
        if self.recording {
            stage.keep_all();
        }
        if from == stems::RATE {
            let recent: Vec<f32> = std::mem::take(&mut self.recent).into();
            if playing && !recent.is_empty() {
                stage.played(&recent, from);
            }
            self.stage = Some(stage);
            return None;
        }
        // (In seconds: how far the queue's end is behind the decoder, and
        // the new sound behind what goes in.)
        let late =
            |r: &Option<Resample>, to: u32| r.as_ref().map_or(0.0, |r| r.delay() / to as f64);
        let held = self.resampler.as_ref().map_or(0, Resample::held) as f64 / from as f64;
        let behind = held + late(&self.resampler, rate);
        let delay = stage.delay() + late(&resampler, rate);
        let recent: Vec<f32> = std::mem::take(&mut self.recent).into();
        let primed = playing && !recent.is_empty();
        if primed {
            stage.prime(&recent, from);
        }
        self.stage = Some(stage);
        self.resampler = resampler;
        if !primed {
            return None;
        }
        // The queue's end is this far into the new sound.
        let end = recent.len() as f64 / 2.0 / from as f64 - behind + delay;
        let end = (end * rate as f64).round().max(0.0) as usize;
        let from_end = end.saturating_sub(WARM).min(rate as usize / 10);
        Some((from_end, self.produce(end - from_end, rate)))
    }
}

/// Puts sound made again in the queue ([`Shared::splice`]), unless it was
/// emptied for a seek meanwhile.
fn splice(shared: &Mutex<Shared>, rate: u32, sought: u64, from_end: usize, new: &[f32]) {
    let mut s = shared.lock().unwrap();
    if s.sought == sought {
        s.splice(from_end, new, (rate / JOIN) as usize);
    }
}

fn open(track: &TrackRef, opts: &DecodeOptions, rate: u32, start_ms: u64) -> Result<Playing> {
    let mut dec = crate::midimode::wrap(open_decoder(track, opts)?, track, opts.fade_ms);
    let mutes = crate::mutes::generation();
    let muted = crate::mutes::get(track);
    dec.set_muted(muted);
    let voices = crate::mutes::voices(track);
    dec.set_muted_voices(voices);
    dec.set_muted_samples(&crate::mutes::samples(track));
    let resampler = (dec.sample_rate() != rate)
        .then(|| Resample::new(dec.sample_rate(), rate))
        .transpose()?;
    let stems = stems::generation();
    let (model, levels) = stems::get();
    let mut playing = Playing {
        dec,
        track: track.clone(),
        mutes,
        muted,
        voices,
        cheap_seek: chippy_core::decode::plays_through_soundfont(&track.loc),
        // (Not what can be played as MIDI, or have its channels muted.)
        recording: !chippy_core::decode::plays_through_soundfont(&track.loc)
            && !crate::midimode::possible(track),
        outdated: false,
        stage: None,
        stems,
        replaygain: None,
        resampler,
        recent: VecDeque::new(),
        done: false,
        seek_to: (start_ms > 0).then_some(start_ms),
    };
    if !levels.plain() {
        playing.add_stage(model, levels, start_ms, false, rate);
    }
    Ok(playing)
}

/// Streaming stereo resampler (windowed sinc).
pub struct Resample {
    r: SincFixedIn<f32>,
    input: [Vec<f32>; 2],
}

impl Resample {
    pub fn new(from: u32, to: u32) -> Result<Self> {
        let params = SincInterpolationParameters {
            sinc_len: 128,
            f_cutoff: 0.95,
            interpolation: SincInterpolationType::Linear,
            oversampling_factor: 128,
            window: WindowFunction::BlackmanHarris2,
        };
        let r = SincFixedIn::new(to as f64 / from as f64, 1.0, params, CHUNK, 2)?;
        Ok(Resample {
            r,
            input: [Vec::with_capacity(CHUNK * 2), Vec::with_capacity(CHUNK * 2)],
        })
    }

    /// How late the sound comes out, in frames of the output.
    pub(crate) fn delay(&self) -> f64 {
        self.r.output_delay() as f64
    }

    /// Frames taken in that nothing has come of yet.
    pub(crate) fn held(&self) -> usize {
        self.input[0].len()
    }

    pub(crate) fn reset(&mut self) {
        self.r.reset();
        self.input[0].clear();
        self.input[1].clear();
    }

    pub fn push(&mut self, interleaved: &[f32], out: &mut Vec<f32>) {
        for f in interleaved.as_chunks::<2>().0 {
            self.input[0].push(f[0]);
            self.input[1].push(f[1]);
        }
        while self.input[0].len() >= self.r.input_frames_next() {
            let need = self.r.input_frames_next();
            let chunk = [&self.input[0][..need], &self.input[1][..need]];
            if let Ok(res) = self.r.process(&chunk, None) {
                for (l, r) in res[0].iter().zip(&res[1]) {
                    out.push(*l);
                    out.push(*r);
                }
            }
            self.input[0].drain(..need);
            self.input[1].drain(..need);
        }
    }

    /// Pushes out what is left (padded with silence).
    pub fn flush(&mut self, out: &mut Vec<f32>) {
        if self.input[0].is_empty() {
            return;
        }
        let real = self.input[0].len();
        let need = self.r.input_frames_next();
        let ratio = self.r.output_frames_next() as f64 / need as f64;
        self.input[0].resize(need, 0.0);
        self.input[1].resize(need, 0.0);
        let before = out.len();
        self.push(&[], out);
        let keep = before + 2 * ((real as f64 * ratio).ceil() as usize);
        out.truncate(keep.min(out.len()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 200 Hz tone, for a minute, whose top half the stand-in network
    /// takes for the first stem.
    struct Tone(u32, u64);

    impl Decoder for Tone {
        fn sample_rate(&self) -> u32 {
            self.0
        }
        fn duration_ms(&self) -> Option<u64> {
            Some(60_000)
        }
        fn read(&mut self, out: &mut [f32]) -> Result<usize> {
            let left = self.0 as u64 * 60 - self.1;
            let n = (out.len() / 2).min(left as usize);
            for f in out[..n * 2].as_chunks_mut::<2>().0 {
                let t = self.1 as f64 / self.0 as f64;
                *f = [(0.5 * (t * 200.0 * std::f64::consts::TAU).sin()) as f32; 2];
                self.1 += 1;
            }
            Ok(n)
        }
        fn seek(&mut self, _: u64) -> Result<()> {
            unreachable!("nothing seeks here")
        }
    }

    #[test]
    fn a_recording_played_again_keeps_its_stems() {
        let _one = stems::stage::tests::alone(5);
        let drumless = stems::Levels::without(stems::Stem::Drums.bit());
        let mut p = playing(stems::RATE, 48_000);
        p.add_stage(stems::Model::Demucs4, drumless, 0, false, 48_000);
        let mut buf = vec![0f32; CHUNK * 2];
        for _ in 0..500 {
            let stage = p.stage.as_mut().unwrap();
            stage.pump(&mut *p.dec, true);
            stage.read(&mut *p.dec, &mut buf);
        }
        p.done = true;
        let track = p.track.clone();
        let other = TrackRef::file(chippy_core::vfs::Location::Fs("another.mp3".into()));
        let mut p = Some(p);
        assert!(again(&mut p, &other, 0).is_none());
        // (Further than it has come: the decoder has to seek.)
        assert!(again(&mut p, &track, 59_000).is_none());
        assert!(again(&mut p, &track, 0).is_some_and(|p| !p.done));
        p.as_mut().unwrap().outdated = true;
        assert!(again(&mut p, &track, 0).is_none());
    }

    fn playing(from: u32, rate: u32) -> Playing {
        Playing {
            dec: Box::new(Tone(from, 0)),
            track: TrackRef::file(chippy_core::vfs::Location::Fs("tone".into())),
            mutes: 0,
            muted: 0,
            voices: 0,
            cheap_seek: false,
            recording: true,
            outdated: false,
            stage: None,
            stems: 0,
            replaygain: None,
            resampler: (from != rate).then(|| Resample::new(from, rate).unwrap()),
            recent: VecDeque::new(),
            done: false,
            seek_to: None,
        }
    }

    /// Plays on as [`run`] does, for this many chunks.
    fn play(p: &mut Playing, shared: &Mutex<Shared>, chunks: usize) {
        let mut buf = vec![0f32; CHUNK * 2];
        for _ in 0..chunks {
            let n = match &mut p.stage {
                Some(s) => {
                    s.pump(&mut *p.dec, false);
                    match s.read(&mut *p.dec, &mut buf) {
                        Step::Frames(n) => n,
                        Step::End => panic!("over already"),
                    }
                }
                None => {
                    let n = p.dec.read(&mut buf).unwrap();
                    p.keep_recent(&buf[..n * 2]);
                    n
                }
            };
            let mut out = Vec::new();
            match &mut p.resampler {
                Some(r) => r.push(&buf[..n * 2], &mut out),
                None => out.extend_from_slice(&buf[..n * 2]),
            }
            shared.lock().unwrap().buf.extend(out);
        }
    }

    #[test]
    fn separating_starts_and_changes_without_a_break() {
        let _one = stems::stage::tests::alone(20);
        let without = stems::Levels::without;
        let (first, second) = (stems::Stem::Drums.bit(), stems::Stem::Bass.bit());
        for (from, rate) in [
            (44_100, 44_100),
            (44_100, 48_000),
            (48_000, 44_100),
            (48_000, 48_000),
            (32_000, 48_000),
        ] {
            let shared = Mutex::new(Shared::new());
            let mut p = playing(from, rate);
            play(&mut p, &shared, 40);
            let model = stems::Model::Demucs4;
            if let Some((from_end, new)) = p.add_stage(model, without(first), 900, true, rate) {
                assert_ne!(from, stems::RATE);
                splice(&shared, rate, 0, from_end, &new);
            }
            play(&mut p, &shared, 20);
            // It is the same tone throughout: the next sample always follows
            // from the two before (a sine's do), but for what the first
            // moments of a resampler and 16 bits make of it.
            let check = |what: &str| {
                let s = shared.lock().unwrap();
                let left: Vec<f64> = s.buf.iter().step_by(2).map(|x| *x as f64).collect();
                let k = 2.0 * (200.0 * std::f64::consts::TAU / rate as f64).cos();
                let (at, worst) = left[200..]
                    .windows(3)
                    .map(|w| (w[2] - (k * w[1] - w[0])).abs())
                    .enumerate()
                    .fold((0, 0.0), |m, (i, e)| if e > m.1 { (i, e) } else { m });
                assert!(worst < 1.5e-3, "{from} {rate} {what}: {worst} at {at}");
            };
            check("started");
            // Once it is heard, all of it back, at once and as smoothly.
            let began = Instant::now();
            while !p.stage.as_mut().unwrap().set_levels(without(first)) {
                assert!(began.elapsed() < Duration::from_secs(20), "never ready");
                shared.lock().unwrap().buf.clear();
                play(&mut p, &shared, 1);
                std::thread::sleep(Duration::from_millis(1));
            }
            play(&mut p, &shared, 4);
            shared.lock().unwrap().buf.clear();
            play(&mut p, &shared, 40);
            {
                let s = shared.lock().unwrap();
                assert!(s.buf.iter().skip(8000).all(|x| *x < 0.01));
            }
            assert!(p
                .stage
                .as_mut()
                .unwrap()
                .set_levels(without(first | second)));
            p.requeue(&shared, rate, 0);
            {
                let s = shared.lock().unwrap();
                // (The stage's own fade is a little longer.)
                let fade = (rate / JOIN) as usize * 2 * 2;
                assert!(s.buf.iter().skip(fade + 8).all(|x| x.abs() < 0.01));
            }
            shared.lock().unwrap().buf.clear();
            play(&mut p, &shared, 40);
            assert!(p.stage.as_mut().unwrap().set_levels(without(0)));
            p.requeue(&shared, rate, 0);
            play(&mut p, &shared, 20);
            shared.lock().unwrap().buf.drain(..rate as usize / 25 * 2);
            check("all back");
        }
    }

    #[test]
    fn paused_it_still_gets_ready() {
        let _one = stems::stage::tests::alone(20);
        let drumless = stems::Levels::without(stems::Stem::Drums.bit());
        for (from, rate) in [(44_100, 44_100), (44_100, 48_000), (48_000, 48_000)] {
            let shared = Mutex::new(Shared::new());
            let mut p = playing(from, rate);
            play(&mut p, &shared, 40);
            // Half a second is queued when it is paused and muted.
            {
                let mut s = shared.lock().unwrap();
                let keep = rate as usize / 2 * 2;
                let over = s.buf.len() - keep;
                s.buf.drain(..over);
                s.paused = true;
            }
            p.add_stage(stems::Model::Demucs4, drumless, 900, true, rate);
            let began = Instant::now();
            loop {
                p.pause_stems(&shared, rate, true);
                let stage = p.stage.as_mut().unwrap();
                stage.pump(&mut *p.dec, true);
                if !stage.held() {
                    break;
                }
                assert!(shared.lock().unwrap().buf.is_empty(), "{from} {rate}");
                assert!(began.elapsed() < Duration::from_secs(20), "never ready");
                std::thread::sleep(Duration::from_millis(1));
            }
            // What comes first is without them: they are heard at once.
            play(&mut p, &shared, 8);
            p.stage.as_mut().unwrap().pump(&mut *p.dec, true);
            // (The rest of the track is still being made.)
            let status = stems::status();
            assert!(
                matches!(status, stems::Status::On | stems::Status::Ahead(_)),
                "{status:?}"
            );
            let s = shared.lock().unwrap();
            let settled = rate as usize / 10 * 2;
            assert!(
                s.buf.iter().skip(settled).all(|x| *x < 0.01),
                "{from} {rate}"
            );
        }
    }

    #[test]
    fn a_splice_keeps_the_place() {
        let mut s = Shared::new();
        s.buf.extend((0..100).flat_map(|i| [i as f32; 2]));
        let new: Vec<f32> = (40..140).flat_map(|i| [i as f32; 2]).collect();
        // Up to 60 has played by the time it is there; the new starts at 40.
        s.buf.drain(..120);
        s.splice(60, &new, 10);
        let left: Vec<f32> = s.buf.iter().step_by(2).copied().collect();
        assert_eq!(left, (60..140).map(|i| i as f32).collect::<Vec<_>>());
    }

    #[test]
    fn resamples_roughly_to_ratio() {
        let mut r = Resample::new(44_100, 48_000).unwrap();
        let mut out = Vec::new();
        let input = vec![0.25f32; 44_100 * 2];
        for c in input.chunks(CHUNK * 2) {
            r.push(c, &mut out);
        }
        r.flush(&mut out);
        let frames = out.len() / 2;
        assert!((frames as i64 - 48_000).abs() < 1200, "{frames} frames");
    }
}
