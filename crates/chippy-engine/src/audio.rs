//! Sound output: a cpal stream (or, without a sound device, a clock that
//! consumes samples in real time) playing from a buffer the player thread
//! fills. The callback also keeps the last few thousand samples for the
//! spectrum.
//!
//! The callback never waits for the lock: it takes a little more than it
//! needs whenever it gets the lock, so when another thread happens to hold
//! it (say, one paused by the system mid-update while the app is busy
//! starting up) it plays from what it has in hand instead of a click of
//! silence.
//!
//! Playback speed is changed here, at the output, by Signalsmith Stretch
//! (which keeps the pitch): a new speed is heard at once rather than after
//! the second of sound queued ahead, and the queue and the clock stay in
//! the track's own time. The same stretcher shifts the pitch, by whole
//! semitones, keeping the speed (and, if asked, the formants, and moving
//! rather than scaling the highs). At speed 1 and no shift the sound
//! passes untouched.
//!
//! Peaks above full scale (loud tracks at full volume, and the overshoot
//! resampling adds to square waves) are rounded off rather than clipped:
//! clipped, each one is a crackle.

use crate::eq::Equalizer;
use anyhow::{anyhow, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use stretch_sys::Stretch;

pub const SCOPE_LEN: usize = 4096;

/// With [`Shared::keep_highs`], frequencies above about this are moved by
/// a pitch shift rather than scaled (Signalsmith's own suggestion).
pub const TONALITY_LIMIT_HZ: f64 = 8_000.0;

pub struct Shared {
    /// Interleaved stereo samples waiting to play.
    pub buf: VecDeque<f32>,
    /// Frames played since the track started (or was last sought).
    pub frames_played: u64,
    /// Where in the track `frames_played` counts from (ms).
    pub base_ms: u64,
    /// The decoder has delivered its last sample.
    pub producer_done: bool,
    pub paused: bool,
    /// 0..1, as set by the slider.
    pub volume: f32,
    /// What the track's ReplayGain multiplies it by (1 as it is).
    pub replaygain: f32,
    /// How fast the track plays (1 as it is), keeping its pitch.
    pub speed: f32,
    /// Semitones the sound is shifted by (0 as it is), keeping its speed.
    pub semitones: i32,
    /// Through a pitch shift: the formants are kept where they were, and
    /// what is above [`TONALITY_LIMIT_HZ`] is moved rather than scaled.
    pub keep_formants: bool,
    pub keep_highs: bool,
    /// The equalizer's gains in dB, as they are to be heard (all 0: flat).
    pub eq: [f32; 10],
    /// Bumped for every track loaded, so stale ends are ignored.
    pub generation: u64,
    /// Ring of the latest mono samples (before volume) for the spectrum.
    pub scope: Vec<f32>,
    pub scope_pos: usize,
    /// Times the output ran out of samples mid-track (the decoder fell
    /// behind), each one heard as a click.
    pub underruns: u64,
    /// Bumped by every seek asked for ([`Shared::seek`]), so an older one the
    /// player only now gets to doesn't move the place back to it.
    pub sought: u64,
    /// Bumped by every reset, so the output drops what it holds from before.
    epoch: u64,
    /// Frames taken from `buf` that the output holds but has not played.
    held: usize,
}

impl Shared {
    pub(crate) fn new() -> Self {
        Shared {
            buf: VecDeque::with_capacity(48_000),
            frames_played: 0,
            base_ms: 0,
            producer_done: true,
            paused: false,
            volume: 0.8,
            replaygain: 1.0,
            speed: 1.0,
            semitones: 0,
            keep_formants: false,
            keep_highs: false,
            eq: [0.0; 10],
            generation: 0,
            scope: vec![0.0; SCOPE_LEN],
            scope_pos: 0,
            underruns: 0,
            sought: 0,
            epoch: 0,
            held: 0,
        }
    }

    /// Frames still to play, including those the output holds.
    pub fn buffered_frames(&self) -> usize {
        self.buf.len() / 2 + self.held
    }

    /// Forgets queued sound and restarts the clock at `ms`.
    pub fn reset(&mut self, ms: u64) {
        self.buf.clear();
        self.held = 0;
        self.epoch += 1;
        self.frames_played = 0;
        self.base_ms = ms;
        self.producer_done = false;
    }

    /// Shows a seek to `ms` at once, before the player gets to it: its
    /// number, to send with it.
    pub fn seek(&mut self, ms: u64) -> u64 {
        self.reset(ms);
        self.sought += 1;
        self.sought
    }

    /// Puts `new` in place of the queue from `from_end` frames before its
    /// end on, the old fading into it, so nothing is heard of the change
    /// but what is different. (What has played by now is passed over.)
    pub fn splice(&mut self, from_end: usize, new: &[f32], fade: usize) {
        let len = self.buf.len() / 2;
        let at = len.saturating_sub(from_end);
        let new = &new[(from_end.saturating_sub(len) * 2).min(new.len())..];
        let fade = fade.min(len - at).min(new.len() / 2);
        for i in 0..fade {
            let w = (i as f32 + 0.5) / fade as f32;
            for c in 0..2 {
                let old = &mut self.buf[(at + i) * 2 + c];
                *old += (new[i * 2 + c] - *old) * w;
            }
        }
        self.buf.truncate((at + fade) * 2);
        self.buf.extend(&new[fade * 2..]);
        self.producer_done = false;
    }

    /// The latest `n` scope samples, oldest first.
    pub fn scope_tail(&self, n: usize) -> Vec<f32> {
        let n = n.min(SCOPE_LEN);
        (0..n)
            .map(|i| self.scope[(self.scope_pos + SCOPE_LEN - n + i) % SCOPE_LEN])
            .collect()
    }
}

/// The output's side: samples in hand and the state they play with, so a
/// callback that cannot get the lock still has something to play.
struct Feed {
    /// Interleaved stereo samples taken from `Shared::buf`.
    hand: VecDeque<f32>,
    /// Frames kept in hand beyond what a callback needs.
    reserve: usize,
    epoch: u64,
    gain: f32,
    target: f32,
    /// The track's ReplayGain, on its way to `level_target`.
    level: f32,
    level_target: f32,
    paused: bool,
    /// Frames played while the lock was busy, not yet counted.
    unreported: u64,
    /// Sound has come since the last reset (before, an empty buffer is the
    /// decoder starting, not running late).
    flowing: bool,
    speed: f32,
    semitones: i32,
    /// Plays the sound at other speeds and pitches; `stretching` while it
    /// does, with the shift it was last given.
    stretch: Stretch,
    stretching: bool,
    keep_formants: bool,
    keep_highs: bool,
    eq: Equalizer,
    /// What the stretcher was last given of those: (shift, formants, highs).
    given: (i32, bool, bool),
    /// The part of an input frame left over from the last call.
    carry: f64,
    /// Frames the stretcher has taken but not yet played (its latency),
    /// counted as played as their time comes; and the part of one counted.
    owed: u64,
    credit: f64,
    input: Vec<f32>,
    output: Vec<f32>,
}

impl Feed {
    fn new(rate: u32) -> Self {
        Feed {
            hand: VecDeque::new(),
            // 50 ms: longer than any lock is held, even by a thread the
            // system has paused for a moment.
            reserve: rate as usize / 20,
            epoch: 0,
            gain: 0.0,
            target: 0.0,
            level: 1.0,
            level_target: 1.0,
            paused: false,
            unreported: 0,
            flowing: false,
            speed: 1.0,
            semitones: 0,
            stretch: Stretch::new(2, rate),
            stretching: false,
            keep_formants: false,
            keep_highs: false,
            eq: Equalizer::new(rate),
            given: (0, false, false),
            carry: 0.0,
            owed: 0,
            credit: 0.0,
            input: Vec::new(),
            output: Vec::new(),
        }
    }

    /// Fills `out` (stereo), returns frames played.
    fn fill(&mut self, shared: &Mutex<Shared>, out: &mut [f32]) -> usize {
        let frames = out.len() / 2;
        let Ok(mut s) = shared.try_lock() else {
            let (n, counted) = self.play(out, None);
            self.unreported += counted;
            return n;
        };
        if s.epoch != self.epoch {
            // Seek, stop or a new track: what is in hand is stale.
            self.epoch = s.epoch;
            self.hand.clear();
            self.unreported = 0;
            self.flowing = false;
            self.stretching = false;
            self.owed = 0;
        }
        s.frames_played += std::mem::take(&mut self.unreported);
        self.paused = s.paused;
        self.target = s.volume * s.volume;
        self.level_target = s.replaygain;
        if !self.flowing {
            // A track starts at its own level rather than gliding to it.
            self.level = self.level_target;
        }
        self.speed = s.speed.clamp(0.25, 2.0);
        self.semitones = s.semitones.clamp(-24, 24);
        self.keep_formants = s.keep_formants;
        self.keep_highs = s.keep_highs;
        self.eq.aim(s.eq, frames);
        if !self.altered() && self.stretching {
            // Back to speed 1 and no shift: what the stretcher held is
            // skipped.
            self.stretching = false;
            s.frames_played += std::mem::take(&mut self.owed);
        }
        // (In the track's frames: more of them at a higher speed.)
        let speed = self.speed.max(1.0) as f64;
        // Starting to stretch, it is primed with sound beyond what it plays.
        let priming = if self.altered() && !self.stretching {
            self.stretch.input_latency()
        } else {
            0
        };
        let want = ((frames + self.reserve) as f64 * speed).ceil() as usize * 2 + priming * 2 + 2;
        if self.hand.len() < want {
            let n = (want - self.hand.len()).min(s.buf.len() & !1);
            self.hand.extend(s.buf.drain(..n));
        }
        let (n, counted) = self.play(out, Some(&mut s));
        if n > 0 {
            self.flowing = true;
        }
        if self.flowing && n < frames && !self.paused && !s.producer_done {
            s.underruns += 1;
        }
        s.frames_played += counted;
        s.held = self.hand.len() / 2;
        n
    }

    /// Fills `out`; returns the frames it played, and the frames of the
    /// track they count for (as many at speed 1).
    fn play(&mut self, out: &mut [f32], s: Option<&mut Shared>) -> (usize, u64) {
        if self.paused {
            out.fill(0.0);
            return (0, 0);
        }
        if self.altered() {
            return self.play_stretched(out, s);
        }
        let mut taken = 0;
        let mut s = s;
        for f in out.as_chunks_mut::<2>().0 {
            let (Some(l), Some(r)) = (self.hand.pop_front(), self.hand.pop_front()) else {
                f.fill(0.0);
                continue;
            };
            taken += 1;
            self.emit(f, l, r, s.as_deref_mut());
        }
        (taken, taken as u64)
    }

    /// Gives the stretcher the shift and how it is made.
    fn give_pitch(&mut self) {
        self.stretch.set_formant_compensation(self.keep_formants);
        let limit = self.keep_highs.then_some(TONALITY_LIMIT_HZ);
        self.stretch.set_transpose(self.semitones as f64, limit);
        self.given = (self.semitones, self.keep_formants, self.keep_highs);
    }

    /// Played other than as it is: at another speed or pitch.
    fn altered(&self) -> bool {
        self.speed != 1.0 || self.semitones != 0
    }

    fn play_stretched(&mut self, out: &mut [f32], mut s: Option<&mut Shared>) -> (usize, u64) {
        let frames = out.len() / 2;
        let speed = self.speed as f64;
        if !self.stretching {
            // Starting: primed with the sound about to play, which it then
            // holds (and the clock counts as it is heard).
            self.stretching = true;
            self.stretch.reset();
            self.give_pitch();
            self.carry = 0.0;
            self.credit = 0.0;
            let n = self.stretch.input_latency().min(self.hand.len() / 2);
            self.input.clear();
            self.input.extend(self.hand.drain(..n * 2));
            self.stretch.seek(&mut self.input, speed);
            self.owed += n as u64;
        }
        if self.given != (self.semitones, self.keep_formants, self.keep_highs) {
            self.give_pitch();
        }
        let have = self.hand.len() / 2;
        let wanted = frames as f64 * speed + self.carry;
        let (n_in, n_out) = if (wanted.floor() as usize) <= have {
            let n = wanted.floor() as usize;
            self.carry = wanted - n as f64;
            (n, frames)
        } else {
            // Running short: as much as what there is lasts.
            self.carry = 0.0;
            (have, ((have as f64 / speed) as usize).min(frames))
        };
        self.input.clear();
        self.input.extend(self.hand.drain(..n_in * 2));
        self.output.clear();
        self.output.resize(n_out * 2, 0.0);
        if n_in > 0 || n_out > 0 {
            self.stretch.process(&mut self.input, &mut self.output);
        }
        self.owed += n_in as u64;
        self.credit += n_out as f64 * speed;
        let whole = self.credit.floor();
        self.credit -= whole;
        let counted = (whole as u64).min(self.owed);
        self.owed -= counted;
        let output = std::mem::take(&mut self.output);
        let (played, rest) = out.split_at_mut(n_out * 2);
        for (f, x) in played
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(output.as_chunks::<2>().0)
        {
            self.emit(f, x[0], x[1], s.as_deref_mut());
        }
        rest.fill(0.0);
        self.output = output;
        (n_out, counted)
    }

    /// One frame out, at the volume, into the spectrum's ring too.
    #[inline]
    fn emit(&mut self, f: &mut [f32; 2], l: f32, r: f32, s: Option<&mut Shared>) {
        self.gain += (self.target - self.gain) * 0.002;
        self.level += (self.level_target - self.level) * 0.002;
        let gain = self.gain * self.level;
        // (Before the spectrum, which shows what it does.)
        let (l, r) = self.eq.run(l, r);
        if let Some(s) = s {
            s.scope[s.scope_pos] = (l + r) * 0.5;
            s.scope_pos = (s.scope_pos + 1) % SCOPE_LEN;
        }
        f[0] = soft_clip(l * gain);
        f[1] = soft_clip(r * gain);
    }
}

/// Leaves samples up to the knee alone and bends louder ones smoothly
/// towards full scale, which they never reach.
#[inline]
fn soft_clip(x: f32) -> f32 {
    const KNEE: f32 = 0.9;
    let a = x.abs();
    if a <= KNEE {
        return x;
    }
    let bent = KNEE + (1.0 - KNEE) * ((a - KNEE) / (1.0 - KNEE)).tanh();
    bent.copysign(x)
}

pub struct Output {
    pub shared: Arc<Mutex<Shared>>,
    pub rate: u32,
    pub device_name: String,
    /// The stream lives on a thread of its own (cpal's streams cannot move
    /// between threads, and the Android engine is shared by several); it
    /// stops when this is dropped.
    _stream: Option<crossbeam_channel::Sender<()>>,
}

impl Output {
    /// Opens the default sound device, or the silent clock if there is none.
    pub fn open() -> Output {
        let shared = Arc::new(Mutex::new(Shared::new()));
        let (opened_tx, opened) = crossbeam_channel::bounded(1);
        let (keep, stop) = crossbeam_channel::bounded::<()>(0);
        let for_device = shared.clone();
        let spawned = std::thread::Builder::new()
            .name("sound-output".into())
            .spawn(move || {
                let mut device = Device::new(for_device);
                match device.open(None) {
                    Ok((rate, name)) => {
                        let _ = opened_tx.send(Ok((rate, name)));
                        // Until the output is dropped.
                        device.keep_alive(&stop);
                    }
                    Err(e) => {
                        let _ = opened_tx.send(Err(e));
                    }
                }
            });
        let result = match spawned {
            Ok(_) => opened
                .recv()
                .unwrap_or_else(|_| Err(anyhow!("the sound output thread ended"))),
            Err(e) => Err(e.into()),
        };
        match result {
            Ok((rate, name)) => {
                log::info!("sound output: {name} at {rate} Hz");
                Output {
                    shared,
                    rate,
                    device_name: name,
                    _stream: Some(keep),
                }
            }
            Err(e) => {
                log::warn!("no sound output ({e:#}); playing silently");
                null_clock(shared.clone(), 48_000);
                Output {
                    shared,
                    rate: 48_000,
                    device_name: "none (silent)".into(),
                    _stream: None,
                }
            }
        }
    }
}

/// How often the output thread looks at the stream, and how long the
/// stream may go without asking for sound before it is opened again.
const WATCH: Duration = Duration::from_millis(500);
const STALL: Duration = Duration::from_secs(2);
const STALL_MAX: Duration = Duration::from_secs(60);

/// The stream and what it takes to open it again: the system can take a
/// stream away (on Android, when the sound moves to headphones or
/// Bluetooth, or the audio server restarts while the app sits in the
/// background), after which it plays nothing, so a stream that reports an
/// error or stops asking for sound is replaced by a new one, with the same
/// rate, since the decoders were set up for it.
struct Device {
    shared: Arc<Mutex<Shared>>,
    stream: Option<cpal::Stream>,
    /// The config and format the first stream opened with.
    config: Option<(cpal::StreamConfig, cpal::SampleFormat)>,
    /// Bumped by every data callback.
    heartbeat: Arc<AtomicU64>,
    errors_tx: crossbeam_channel::Sender<()>,
    errors: crossbeam_channel::Receiver<()>,
}

impl Device {
    fn new(shared: Arc<Mutex<Shared>>) -> Self {
        let (errors_tx, errors) = crossbeam_channel::bounded(1);
        Device {
            shared,
            stream: None,
            config: None,
            heartbeat: Arc::new(AtomicU64::new(0)),
            errors_tx,
            errors,
        }
    }

    /// Opens a stream (with `config`, or the device's default), returning
    /// its rate and the device's name.
    fn open(
        &mut self,
        config: Option<(cpal::StreamConfig, cpal::SampleFormat)>,
    ) -> Result<(u32, String)> {
        // The old stream first: two at once may not be allowed.
        self.stream = None;
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| anyhow!("no output device"))?;
        let name = device.name().unwrap_or_else(|_| "default".into());
        let (config, format) = match config {
            Some(c) => c,
            None => {
                let supported = device.default_output_config()?;
                (supported.config(), supported.sample_format())
            }
        };
        let rate = config.sample_rate.0;
        let (shared, beat, errs) = (
            self.shared.clone(),
            self.heartbeat.clone(),
            self.errors_tx.clone(),
        );
        let stream = match format {
            cpal::SampleFormat::F32 => build::<f32>(&device, &config, shared, rate, beat, errs)?,
            cpal::SampleFormat::I16 => build::<i16>(&device, &config, shared, rate, beat, errs)?,
            cpal::SampleFormat::U16 => build::<u16>(&device, &config, shared, rate, beat, errs)?,
            cpal::SampleFormat::I32 => build::<i32>(&device, &config, shared, rate, beat, errs)?,
            f => return Err(anyhow!("unsupported sample format {f:?}")),
        };
        stream.play()?;
        self.stream = Some(stream);
        self.config = Some((config, format));
        Ok((rate, name))
    }

    /// Keeps a stream playing until `stop` closes, opening a new one when
    /// the stream fails or stalls.
    fn keep_alive(&mut self, stop: &crossbeam_channel::Receiver<()>) {
        let mut last_beat = self.heartbeat.load(Ordering::Relaxed);
        let mut quiet = Duration::ZERO;
        // Longer after each stall that a new stream did not cure (a system
        // that holds back callbacks on purpose is not asked every 2 s).
        let mut patience = STALL;
        loop {
            let reason = crossbeam_channel::select! {
                recv(stop) -> _ => return,
                recv(self.errors) -> _ => Some("it reported an error"),
                default(WATCH) => {
                    let beat = self.heartbeat.load(Ordering::Relaxed);
                    if beat != last_beat {
                        last_beat = beat;
                        quiet = Duration::ZERO;
                        patience = STALL;
                        None
                    } else {
                        quiet += WATCH;
                        if self.stream.is_none() {
                            // A reopen failed: try again.
                            (quiet >= STALL).then_some("the last attempt failed")
                        } else if quiet >= patience {
                            patience = (patience * 2).min(STALL_MAX);
                            Some("it stopped asking for sound")
                        } else {
                            None
                        }
                    }
                },
            };
            let Some(reason) = reason else { continue };
            log::warn!("sound output: reopening the stream, as {reason}");
            quiet = Duration::ZERO;
            match self.open(self.config.clone()) {
                Ok((rate, name)) => log::info!("sound output: {name} at {rate} Hz (reopened)"),
                Err(e) => log::error!("sound output: could not reopen ({e:#})"),
            }
            // Errors from the stream just replaced are about that one.
            while self.errors.try_recv().is_ok() {}
            last_beat = self.heartbeat.load(Ordering::Relaxed);
        }
    }
}

fn build<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    shared: Arc<Mutex<Shared>>,
    rate: u32,
    heartbeat: Arc<AtomicU64>,
    errors: crossbeam_channel::Sender<()>,
) -> Result<cpal::Stream>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    let channels = config.channels as usize;
    let mut stereo: Vec<f32> = Vec::new();
    let mut feed = Feed::new(rate);
    let stream = device.build_output_stream(
        config,
        move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
            heartbeat.fetch_add(1, Ordering::Relaxed);
            let frames = data.len() / channels.max(1);
            stereo.resize(frames * 2, 0.0);
            // Never waits for the lock (see the top of this file).
            feed.fill(&shared, &mut stereo);
            // The sample pads, over the music (at its volume).
            if crate::pads::mix(&mut stereo, rate, feed.target) {
                for x in &mut stereo {
                    *x = soft_clip(*x);
                }
            }
            for (i, f) in data.chunks_mut(channels.max(1)).enumerate() {
                let (l, r) = (stereo[2 * i], stereo[2 * i + 1]);
                match f.len() {
                    1 => f[0] = T::from_sample((l + r) * 0.5),
                    _ => {
                        f[0] = T::from_sample(l);
                        f[1] = T::from_sample(r);
                        for x in &mut f[2..] {
                            *x = T::from_sample(0.0);
                        }
                    }
                }
            }
        },
        move |e| {
            log::error!("sound output error: {e}");
            let _ = errors.try_send(());
        },
        None,
    )?;
    Ok(stream)
}

/// Consumes samples in real time without a device, so playback (and the
/// spectrum) behave the same on a machine with no sound card.
fn null_clock(shared: Arc<Mutex<Shared>>, rate: u32) {
    std::thread::Builder::new()
        .name("silent-output".into())
        .spawn(move || {
            let block = (rate / 100) as usize;
            let mut buf = vec![0f32; block * 2];
            let mut feed = Feed::new(rate);
            let start = std::time::Instant::now();
            let mut played = 0u64;
            loop {
                let due = start.elapsed().as_secs_f64() * rate as f64;
                while (played as f64) < due {
                    feed.fill(&shared, &mut buf);
                    played += block as u64;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        })
        .expect("thread");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_and_counts() {
        let shared = Mutex::new(Shared::new());
        let mut feed = Feed::new(0);
        feed.gain = 1.0;
        {
            let mut s = shared.lock().unwrap();
            s.reset(0);
            s.volume = 1.0;
            s.buf.extend([0.5f32; 8]);
        }
        let mut out = vec![0f32; 12];
        assert_eq!(feed.fill(&shared, &mut out), 4);
        {
            let s = shared.lock().unwrap();
            assert_eq!(s.frames_played, 4);
            assert_eq!(s.scope_tail(2), vec![0.5, 0.5]);
            assert_eq!(s.buffered_frames(), 0);
        }
        assert_eq!(&out[8..], &[0.0; 4]);
        {
            let mut s = shared.lock().unwrap();
            s.paused = true;
            s.buf.extend([0.5f32; 2]);
        }
        assert_eq!(feed.fill(&shared, &mut out), 0);
        assert_eq!(shared.lock().unwrap().buffered_frames(), 1);
    }

    #[test]
    fn plays_through_a_busy_lock() {
        let shared = Mutex::new(Shared::new());
        let mut feed = Feed::new(48_000);
        {
            let mut s = shared.lock().unwrap();
            s.reset(0);
            s.volume = 1.0;
            s.buf.extend(std::iter::repeat_n(0.5f32, 48_000));
        }
        let mut out = vec![0f32; 512];
        assert_eq!(feed.fill(&shared, &mut out), 256);
        // Another thread holds the lock: the output plays what it has.
        let guard = shared.lock().unwrap();
        assert_eq!(feed.fill(&shared, &mut out), 256);
        assert!(out.iter().all(|&x| x > 0.0));
        drop(guard);
        // Counted once the lock is free again.
        feed.fill(&shared, &mut out);
        let s = shared.lock().unwrap();
        assert_eq!(s.frames_played, 768);
        assert_eq!(s.buffered_frames(), 24_000 - 768);
    }

    #[test]
    fn rounds_off_peaks() {
        assert_eq!(soft_clip(0.5), 0.5);
        assert_eq!(soft_clip(-0.9), -0.9);
        for x in [0.95f32, 1.0, 1.2, 3.0, 100.0] {
            let y = soft_clip(x);
            assert!(y > 0.9 && y <= 1.0, "{x} -> {y}");
            assert_eq!(soft_clip(-x), -y);
        }
        // Smooth at the knee and rising all the way.
        assert!((soft_clip(0.9001) - 0.9001).abs() < 1e-5);
        assert!(soft_clip(1.2) > soft_clip(1.1));
    }

    #[test]
    fn counts_running_dry_mid_track() {
        let shared = Mutex::new(Shared::new());
        let mut feed = Feed::new(0);
        shared.lock().unwrap().reset(0);
        let mut out = vec![0f32; 8];
        // The decoder has not started: not late.
        feed.fill(&shared, &mut out);
        assert_eq!(shared.lock().unwrap().underruns, 0);
        shared.lock().unwrap().buf.extend([0.5f32; 4]);
        feed.fill(&shared, &mut out);
        assert_eq!(shared.lock().unwrap().underruns, 1);
        // The end of the track is not running dry.
        shared.lock().unwrap().producer_done = true;
        feed.fill(&shared, &mut out);
        assert_eq!(shared.lock().unwrap().underruns, 1);
    }

    #[test]
    fn plays_at_other_speeds_on_the_track_clock() {
        const TOTAL: u64 = 240_000;
        let shared = Mutex::new(Shared::new());
        let mut feed = Feed::new(48_000);
        feed.gain = 1.0;
        {
            let mut s = shared.lock().unwrap();
            s.reset(0);
            s.volume = 1.0;
            s.speed = 2.0;
            s.buf
                .extend(std::iter::repeat_n(0.25f32, TOTAL as usize * 2));
        }
        let mut out = vec![0f32; 1024];
        let mut played = 0;
        for _ in 0..100 {
            played += feed.fill(&shared, &mut out);
        }
        assert_eq!(played, 51_200);
        {
            // Twice as much of the track used as was played; what the
            // stretcher holds is counted once it is heard.
            let s = shared.lock().unwrap();
            let used = TOTAL - s.buffered_frames() as u64;
            assert_eq!(s.frames_played + feed.owed, used);
            assert!(
                used.abs_diff(102_400 + feed.stretch.input_latency() as u64) < 4,
                "{used}"
            );
            assert!(feed.owed < 9_600, "{}", feed.owed);
            assert!(out.iter().any(|&x| x > 0.1));
        }
        // Back to speed 1: the clock catches up with the queue.
        shared.lock().unwrap().speed = 1.0;
        feed.fill(&shared, &mut out);
        let s = shared.lock().unwrap();
        assert_eq!(s.frames_played, TOTAL - s.buffered_frames() as u64);
    }

    #[test]
    fn shifts_pitch_at_speed_one_on_the_track_clock() {
        const TOTAL: u64 = 96_000;
        let shared = Mutex::new(Shared::new());
        let mut feed = Feed::new(48_000);
        feed.gain = 1.0;
        {
            let mut s = shared.lock().unwrap();
            s.reset(0);
            s.volume = 1.0;
            s.semitones = 7;
            s.buf.extend((0..TOTAL as usize).flat_map(|i| {
                let x = (std::f32::consts::TAU * 440.0 * i as f32 / 48_000.0).sin() * 0.5;
                [x, x]
            }));
        }
        let mut out = vec![0f32; 1024];
        let mut played = 0;
        for _ in 0..40 {
            played += feed.fill(&shared, &mut out);
        }
        assert_eq!(played, 20_480);
        assert!(feed.stretching);
        {
            // As much of the track used as was played.
            let s = shared.lock().unwrap();
            let used = TOTAL - s.buffered_frames() as u64;
            assert_eq!(s.frames_played + feed.owed, used);
            assert!(out.iter().any(|&x| x.abs() > 0.1));
        }
        assert_eq!(feed.given, (7, false, false));
        // Formants and highs kept: given to the stretcher as it plays.
        {
            let mut s = shared.lock().unwrap();
            s.keep_formants = true;
            s.keep_highs = true;
        }
        assert_eq!(feed.fill(&shared, &mut out), 512);
        assert_eq!(feed.given, (7, true, true));
        assert!(out.iter().any(|&x| x.abs() > 0.1));
        // No shift: back to passing the sound through.
        shared.lock().unwrap().semitones = 0;
        feed.fill(&shared, &mut out);
        assert!(!feed.stretching);
        let s = shared.lock().unwrap();
        assert_eq!(s.frames_played, TOTAL - s.buffered_frames() as u64);
    }

    #[test]
    fn plays_at_the_tracks_replaygain() {
        let shared = Mutex::new(Shared::new());
        let mut feed = Feed::new(48_000);
        let mut out = vec![0f32; 9_600];
        {
            let mut s = shared.lock().unwrap();
            s.volume = 1.0;
            s.replaygain = 0.5;
            s.buf.extend([0.5f32; 96_000]);
        }
        feed.gain = 1.0;
        feed.fill(&shared, &mut out);
        // From its first sample.
        assert_eq!((out[0], out[9_599]), (0.25, 0.25));
        // Changed while it plays, it glides there.
        shared.lock().unwrap().replaygain = 1.0;
        feed.fill(&shared, &mut out);
        assert!(out[0] < 0.26 && out[9_599] > 0.49);
    }

    #[test]
    fn drops_what_it_holds_on_reset() {
        let shared = Mutex::new(Shared::new());
        let mut feed = Feed::new(48_000);
        shared.lock().unwrap().buf.extend([0.5f32; 4_000]);
        let mut out = vec![0f32; 64];
        feed.fill(&shared, &mut out);
        shared.lock().unwrap().reset(1_000);
        assert_eq!(feed.fill(&shared, &mut out), 0);
        assert_eq!(shared.lock().unwrap().buffered_frames(), 0);
    }
}
