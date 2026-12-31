//! The player thread: opens tracks, decodes ahead of the output, and
//! resamples to the device's rate.

use anyhow::Result;
use crossbeam_channel::{Receiver, Sender};
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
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
    done: bool,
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
    // The stems aren't ready: there is nothing to do but look again.
    let mut waiting = false;
    loop {
        let busy = playing.as_ref().is_some_and(|p| !p.done)
            && !waiting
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
        waiting = false;
        match cmd {
            Some(Cmd::Load {
                track,
                generation,
                start_ms,
            }) => {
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
            Some(Cmd::Options(o)) => opts = o,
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
        if let Some(stage) = &mut p.stage {
            stems::set_speed(shared.lock().unwrap().speed);
            stage.pump(&mut *p.dec);
        }
        // Decode one chunk.
        if p.done || shared.lock().unwrap().buffered_frames() >= ahead {
            continue;
        }
        out.clear();
        let n = match &mut p.stage {
            Some(stage) => match stage.read(&mut *p.dec, &mut buf) {
                Step::Frames(n) => n,
                Step::End => 0,
                Step::Wait => {
                    waiting = true;
                    shared.lock().unwrap().waiting = true;
                    continue;
                }
            },
            None => match p.dec.read(&mut buf) {
                Ok(n) => n,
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
        s.waiting = false;
        s.buf.extend(out.iter().copied());
        if n == 0 {
            p.done = true;
            s.producer_done = true;
        }
    }
}

impl Playing {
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

    /// Leaves other instruments out, or none.
    fn set_stems(&mut self, shared: &Mutex<Shared>, rate: u32) {
        let (model, muted) = stems::get();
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
            Some(stage) if muted == 0 || stage.model() == model => {
                // Heard now, not once what is queued has played.
                if stage.set_muted(muted) && self.seek_to.is_none() && stage.seek(heard) {
                    self.done = false;
                    if let Some(r) = &mut self.resampler {
                        r.reset();
                    }
                    let mut s = shared.lock().unwrap();
                    if s.sought == sought {
                        s.reset(heard);
                    }
                }
            }
            // Another model: it starts again from the place heard.
            Some(_) => {
                self.stage = None;
                self.done = false;
                self.seek_to.get_or_insert(heard);
                self.add_stage(model, muted, heard, true, rate);
                let mut s = shared.lock().unwrap();
                if s.sought == sought {
                    s.reset(heard);
                }
            }
            None if muted != 0 && !self.done => {
                // (On its way to a place, nothing plays yet.)
                let hold = self.seek_to.is_some();
                let at = self.seek_to.unwrap_or(heard + queued);
                self.add_stage(model, muted, at, hold, rate);
            }
            None => {}
        }
    }

    /// Has a stage read the decoder, which is at (or going to) `ms`.
    fn add_stage(&mut self, model: stems::Model, muted: u8, ms: u64, hold: bool, rate: u32) {
        let made = Stage::new(&*self.dec, model, muted, ms, hold).and_then(|stage| {
            let from = self.dec.sample_rate();
            // What comes is at the stage's rate, not the decoder's.
            if from != stems::RATE {
                self.resampler = (stems::RATE != rate)
                    .then(|| Resample::new(stems::RATE, rate))
                    .transpose()?;
            }
            Ok(stage)
        });
        match made {
            Ok(stage) => self.stage = Some(stage),
            Err(e) => {
                log::warn!("instruments not muted: {e:#}");
                stems::set_status(stems::Status::Failed(format!("{e:#}")));
            }
        }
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
    let (model, left_out) = stems::get();
    let mut playing = Playing {
        dec,
        track: track.clone(),
        mutes,
        muted,
        voices,
        cheap_seek: chippy_core::decode::plays_through_soundfont(&track.loc),
        stage: None,
        stems,
        replaygain: None,
        resampler,
        done: false,
        seek_to: (start_ms > 0).then_some(start_ms),
    };
    if left_out != 0 {
        playing.add_stage(model, left_out, start_ms, true, rate);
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
