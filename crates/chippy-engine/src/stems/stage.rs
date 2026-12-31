//! Leaving stems out of a track as it plays, or as it is exported.
//!
//! The networks take several seconds of sound at a time, so a [`Stage`]
//! decodes further ahead than the player does, has a thread of its own
//! split what comes, and keeps the stems from a little before the place
//! playing to a little after it: muting another, or letting one back in, is
//! then only a matter of what is mixed.
//!
//! Until there is enough of it, playback goes on with the original when
//! muting was turned on mid-track, and waits when it was on already (a new
//! track, a seek). Where the separation is slower than the track plays, it
//! waits until the rest will be ready in time.

use super::{net, set_status, speed, Model, Status, RATE};
use crate::player::Resample;
use anyhow::{bail, Result};
use chippy_core::Decoder;
use crossbeam_channel::{Receiver, Sender};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const SECOND: f64 = RATE as f64;
/// Stems are kept as 16-bit samples, up to twice full scale: they peak
/// above the mix they come from.
const SCALE: f32 = 16_384.0;
/// Kept behind the place playing, for a seek back.
const BEHIND: u64 = 30 * RATE as u64;
/// Made ahead of it where the separation is quick, and at the very most.
const AHEAD: f64 = 25.0 * SECOND;
const AHEAD_MOST: f64 = 180.0 * SECOND;
/// The longest one call spends decoding ahead.
const SLICE: Duration = Duration::from_millis(5);
/// The same while playback waits for it.
const SLICE_WAITING: Duration = Duration::from_millis(40);
/// How long a stem takes to fade in or out (seconds).
const FADE: f32 = 0.03;

/// How much faster than it plays each model was found to separate, as f64
/// bits (0 not known yet), for where to start in the next track.
static RATES: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

/// Joins the segments a model takes into one run: each overlaps the next,
/// and fades into it.
struct Joiner {
    model: Model,
    segment: usize,
    hop: usize,
    /// The last segment's end, stem by stem, to fade out of.
    tail: Vec<Vec<f32>>,
}

impl Joiner {
    /// `overlap`: how much of a segment the next one goes over again.
    fn new(model: Model, overlap: f64) -> Joiner {
        let segment = net::segment(model);
        Joiner {
            model,
            segment,
            hop: segment - (segment as f64 * overlap) as usize,
            tail: Vec::new(),
        }
    }

    /// The stems of `sound` (what is left of the track, if `last`; else a
    /// whole segment), as far as they are final: a hop, or all of it.
    fn next(&mut self, sound: &[f32], first: bool, last: bool) -> Result<Vec<Vec<f32>>> {
        let frames = sound.len() / 2;
        let mut stems = if frames < self.segment {
            let mut whole = sound.to_vec();
            whole.resize(self.segment * 2, 0.0);
            net::separate(self.model, &whole)?
        } else {
            net::separate(self.model, sound)?
        };
        if first {
            self.tail.clear();
        }
        for (s, tail) in stems.iter_mut().zip(&self.tail) {
            let fade = tail.len() / 2;
            for (i, (new, old)) in s
                .as_chunks_mut::<2>()
                .0
                .iter_mut()
                .zip(tail.as_chunks::<2>().0)
                .enumerate()
            {
                let w = (i as f32 + 0.5) / fade as f32;
                new[0] = old[0] + (new[0] - old[0]) * w;
                new[1] = old[1] + (new[1] - old[1]) * w;
            }
        }
        if last {
            self.tail.clear();
            for s in &mut stems {
                s.truncate(frames * 2);
            }
        } else {
            self.tail = stems
                .iter_mut()
                .map(|s| s.split_off(self.hop * 2))
                .collect();
        }
        Ok(stems)
    }
}

/// How loud the original and each stem are mixed. What is muted is taken
/// away from the original, or what is left is put together, whichever is
/// fewer stems: each brings a little of the others along.
fn gains(model: Model, muted: u8, out: &mut Vec<f32>) -> f32 {
    let is = |s: &super::Stem| muted & s.bit() != 0;
    let count = model.stems().iter().filter(|s| is(s)).count();
    let kept = model.stems().len() - count;
    let subtract = count < kept;
    out.clear();
    out.extend(model.stems().iter().map(|s| match (subtract, is(s)) {
        (true, true) => -1.0,
        (false, false) => 1.0,
        _ => 0.0,
    }));
    if subtract {
        1.0
    } else {
        0.0
    }
}

struct Work {
    run: u64,
    sound: Vec<f32>,
    first: bool,
    last: bool,
}

struct Done {
    run: u64,
    stems: Result<Vec<Vec<i16>>>,
    took: Duration,
}

/// What [`Stage::read`] came to.
#[derive(Debug, PartialEq)]
pub enum Step {
    /// This many frames.
    Frames(usize),
    /// Nothing yet: the stems aren't ready.
    Wait,
    /// The track is over.
    End,
}

/// A playing track with stems left out. Its frames are counted from where
/// it began (or was last sought to outside what it holds).
pub struct Stage {
    model: Model,
    muted: u8,
    tx: Sender<Work>,
    rx: Receiver<Done>,
    /// To [`RATE`], from the decoder's.
    resample: Option<Resample>,
    /// Where frame 0 is in the track, and how long the track is.
    origin_ms: u64,
    duration_ms: Option<u64>,
    /// The original, from frame `mix_start`.
    mix: VecDeque<f32>,
    mix_start: u64,
    /// The decoder has no more.
    ended: bool,
    /// The stems, from frame `ready_start`.
    ready: Vec<VecDeque<i16>>,
    ready_start: u64,
    /// The next frame to play.
    at: u64,
    /// Where the next segment starts, and whether it is the first of a run;
    /// each run's number, so that what came of an older one is dropped.
    next: u64,
    first: bool,
    run: u64,
    /// The same, for its thread to pass over work no longer wanted.
    current: Arc<AtomicU64>,
    /// A segment is being separated.
    busy: bool,
    segment: usize,
    hop: usize,
    /// Seconds of sound separated a second; 0 until known.
    rate: f64,
    /// Playback waits for the stems, rather than go on with the original.
    hold: bool,
    /// The stems are what is heard.
    on: bool,
    failed: bool,
    mix_gain: f32,
    gains: Vec<f32>,
    target: Vec<f32>,
    buf: Vec<f32>,
    out: Vec<f32>,
    _user: net::User,
}

impl Stage {
    /// For a track whose decoder is at `ms`. `hold`: nothing plays until
    /// the stems are ready.
    pub fn new(dec: &dyn Decoder, model: Model, muted: u8, ms: u64, hold: bool) -> Result<Stage> {
        let resample = (dec.sample_rate() != RATE)
            .then(|| Resample::new(dec.sample_rate(), RATE))
            .transpose()?;
        // (Room for one: a segment waits for the one before.)
        let (tx, work) = crossbeam_channel::bounded::<Work>(1);
        let (done, rx) = crossbeam_channel::bounded(2);
        let mut joiner = Joiner::new(model, 0.1);
        let (segment, hop) = (joiner.segment, joiner.hop);
        let current = Arc::new(AtomicU64::new(0));
        let wanted = current.clone();
        std::thread::Builder::new()
            .name("separate".into())
            .spawn(move || {
                // (So are the network's own threads, started from this one.)
                crate::background_thread();
                let _user = net::User::new();
                for w in work {
                    if w.run != wanted.load(Ordering::Relaxed) {
                        continue;
                    }
                    let began = Instant::now();
                    let stems = joiner.next(&w.sound, w.first, w.last).map(|stems| {
                        let short = |x: f32| (x * SCALE) as i16;
                        stems
                            .into_iter()
                            .map(|s| s.into_iter().map(short).collect())
                            .collect()
                    });
                    let d = Done {
                        run: w.run,
                        stems,
                        took: began.elapsed(),
                    };
                    if done.send(d).is_err() {
                        return;
                    }
                }
            })?;
        let n = model.stems().len();
        let mut stage = Stage {
            model,
            muted,
            tx,
            rx,
            resample,
            origin_ms: ms,
            duration_ms: dec.duration_ms(),
            mix: VecDeque::new(),
            mix_start: 0,
            ended: false,
            ready: vec![VecDeque::new(); n],
            ready_start: 0,
            at: 0,
            next: 0,
            first: true,
            run: 0,
            current,
            busy: false,
            segment,
            hop,
            rate: f64::from_bits(RATES[model as usize].load(Ordering::Relaxed)),
            hold,
            on: false,
            failed: false,
            mix_gain: 1.0,
            gains: vec![0.0; n],
            target: vec![0.0; n],
            buf: vec![0.0; 1024 * 2],
            out: Vec::new(),
            _user: net::User::new(),
        };
        stage.start_run();
        stage.say();
        Ok(stage)
    }

    pub fn model(&self) -> Model {
        self.model
    }

    /// Leaves these out from here on; true if it is heard at once (what is
    /// needed is there already).
    pub fn set_muted(&mut self, muted: u8) -> bool {
        let was = std::mem::replace(&mut self.muted, muted);
        if muted == 0 {
            self.hold = false;
        } else if was == 0 {
            // Back on: the stems may have been left behind.
            if !(self.ready_start..=self.ready_end()).contains(&self.at) {
                self.start_run();
            }
        }
        self.say();
        self.on
    }

    fn mix_end(&self) -> u64 {
        self.mix_start + self.mix.len() as u64 / 2
    }

    fn ready_end(&self) -> u64 {
        self.ready_start + self.ready[0].len() as u64 / 2
    }

    /// Separates afresh from where it plays: a little further on, if the
    /// original goes on meanwhile, so that it isn't past before it is done.
    fn start_run(&mut self) {
        let lead = if self.hold || self.rate <= 0.0 {
            0.0
        } else {
            speed() * self.hop as f64 / self.rate * 1.2
        };
        self.run += 1;
        self.current.store(self.run, Ordering::Relaxed);
        self.first = true;
        self.busy = false;
        self.next = self.at + lead as u64;
        self.ready_start = self.next;
        self.ready.iter_mut().for_each(|r| r.clear());
        self.on = false;
    }

    /// Goes to `ms`, if it holds that place; else the decoder has to seek,
    /// and [`Stage::sought`] be told.
    pub fn seek(&mut self, ms: u64) -> bool {
        let Some(after) = ms.checked_sub(self.origin_ms) else {
            return false;
        };
        let at = after * RATE as u64 / 1000;
        if at < self.mix_start || at >= self.mix_end() {
            return false;
        }
        self.at = at;
        let near = self.ready_start..=self.ready_end() + self.hop as u64;
        if self.muted != 0 && !near.contains(&at) {
            self.hold = true;
            self.start_run();
        } else if self.muted != 0 && at > self.ready_end() {
            self.hold = true;
            self.on = false;
        }
        self.say();
        true
    }

    /// The decoder is going to `ms`: everything held is from before.
    pub fn sought(&mut self, ms: u64) {
        self.origin_ms = ms;
        self.mix.clear();
        self.mix_start = 0;
        self.at = 0;
        self.ended = false;
        if let Some(r) = &mut self.resample {
            r.reset();
        }
        self.hold = self.muted != 0;
        self.start_run();
        self.say();
    }

    /// Decodes a little more ahead.
    fn decode(&mut self, dec: &mut dyn Decoder) {
        if self.ended {
            return;
        }
        let n = match dec.read(&mut self.buf) {
            Ok(n) => n,
            Err(e) => {
                log::warn!("decoding stopped: {e:#}");
                0
            }
        };
        match &mut self.resample {
            None => self.mix.extend(&self.buf[..n * 2]),
            Some(r) => {
                self.out.clear();
                if n > 0 {
                    r.push(&self.buf[..n * 2], &mut self.out);
                } else {
                    r.flush(&mut self.out);
                }
                self.mix.extend(&self.out);
            }
        }
        self.ended = n == 0;
    }

    /// Frames of the track after `from`, as far as known.
    fn left_after(&self, from: u64) -> f64 {
        if self.ended {
            return self.mix_end().saturating_sub(from) as f64;
        }
        match self.duration_ms {
            Some(d) => {
                let all = d.saturating_sub(self.origin_ms) as f64 * SECOND / 1000.0;
                (all - from as f64).max(0.0)
            }
            None => 300.0 * SECOND,
        }
    }

    /// The frames of stems that must be ready ahead for playback never to
    /// catch up with the separation.
    fn need(&self) -> f64 {
        let left = self.left_after(self.ready_end());
        if self.rate <= 0.0 {
            return self.hop as f64;
        }
        let slower = speed() / self.rate;
        // The next stretch comes in time, and so does everything after it.
        let next = self.hop as f64 * slower * 1.2;
        let rest = left * (slower * 1.1 - 1.0);
        let whole = left * slower * 1.1;
        next.max(rest).min(whole).min(AHEAD_MOST)
    }

    /// The seconds until there is enough, once the speed is known. (What is
    /// needed shrinks as the separation gets on: less of the track is left
    /// to do while it plays.)
    fn wait(&self) -> Option<f64> {
        if self.rate <= 0.0 {
            return None;
        }
        let ready = self.ready_end().saturating_sub(self.at) as f64;
        let left = self.left_after(self.ready_end());
        let slower = speed() / self.rate * 1.1;
        let next = self.hop as f64 * slower * 1.2 / 1.1 - ready;
        let rest = (left * (slower - 1.0) - ready) / slower;
        let more = next.max(rest).min(AHEAD_MOST - ready).clamp(0.0, left);
        Some(more / SECOND / self.rate)
    }

    /// There are stems for the frame playing, and enough after it.
    fn enough(&self) -> bool {
        let end = self.ready_end();
        self.ready_start <= self.at
            && self.at < end
            && ((end - self.at) as f64 >= self.need() || (self.ended && end >= self.mix_end()))
    }

    /// Too slow to get ahead of playback while the original plays on.
    fn slow(&self) -> bool {
        self.rate > 0.0 && self.rate < speed() * 1.2
    }

    /// Keeps the work going; called often, and never takes long.
    pub fn pump(&mut self, dec: &mut dyn Decoder) {
        while let Ok(d) = self.rx.try_recv() {
            if d.run != self.run {
                continue;
            }
            self.busy = false;
            match d.stems {
                Ok(stems) => {
                    let n = stems[0].len() / 2;
                    let rate = n as f64 / SECOND / d.took.as_secs_f64().max(1e-3);
                    // (The first loads the network too: not how fast it is.)
                    if !self.first || self.rate <= 0.0 {
                        self.rate = if self.rate > 0.0 {
                            self.rate * 0.6 + rate * 0.4
                        } else {
                            rate
                        };
                    }
                    RATES[self.model as usize].store(self.rate.to_bits(), Ordering::Relaxed);
                    for (all, s) in self.ready.iter_mut().zip(stems) {
                        all.extend(s);
                    }
                    self.first = false;
                    self.next = self.ready_end();
                }
                Err(e) => {
                    log::warn!("separation failed: {e:#}");
                    self.failed = true;
                    self.hold = false;
                    self.on = false;
                    set_status(Status::Failed(format!("{e:#}")));
                }
            }
        }
        if self.muted != 0 && !self.failed {
            // Overtaken: what is being made has been heard.
            let behind = self.next + self.hop as u64 <= self.at || self.ready_end() < self.at;
            if behind && !self.busy && !self.on && !self.first {
                self.start_run();
            }
            let far = (self.need() + 2.0 * self.hop as f64).max(AHEAD);
            let wanted = (self.next.saturating_sub(self.at) as f64) < far;
            let end = self.next + self.segment as u64;
            if wanted && !self.busy {
                let began = Instant::now();
                let slice = if self.hold { SLICE_WAITING } else { SLICE };
                while !self.ended && self.mix_end() < end && began.elapsed() < slice {
                    self.decode(dec);
                }
                let have = self.mix_end().min(end);
                if (self.ended || have == end) && have > self.next {
                    let from = (self.next - self.mix_start) as usize * 2;
                    let to = (have - self.mix_start) as usize * 2;
                    // (Full while it is still at one from before a seek.)
                    if self.tx.is_empty() {
                        let work = Work {
                            run: self.run,
                            sound: self.mix.range(from..to).copied().collect(),
                            first: self.first,
                            last: self.ended && self.mix_end() <= end,
                        };
                        self.busy = self.tx.try_send(work).is_ok();
                    }
                }
            }
        }
        self.trim();
        self.say();
    }

    /// Lets go of what is well behind.
    fn trim(&mut self) {
        let keep = self.at.saturating_sub(BEHIND);
        // (A second at a time.)
        if keep >= self.mix_start + RATE as u64 {
            // Not what is still to be separated.
            let keep = if self.muted != 0 && !self.failed {
                keep.min(self.next.max(self.mix_start))
            } else {
                keep
            };
            self.mix.drain(..(keep - self.mix_start) as usize * 2);
            self.mix_start = keep;
        }
        if keep >= self.ready_start + RATE as u64 {
            let n = (keep - self.ready_start).min(self.ready[0].len() as u64 / 2);
            for r in &mut self.ready {
                r.drain(..n as usize * 2);
            }
            self.ready_start += n;
        }
    }

    /// The next frames, with what is muted left out.
    pub fn read(&mut self, dec: &mut dyn Decoder, out: &mut [f32]) -> Step {
        if self.ended && self.at >= self.mix_end() {
            return Step::End;
        }
        let mut most = (out.len() / 2) as u64;
        let muting = self.muted != 0 && !self.failed;
        if muting {
            if self.on && self.at >= self.ready_end() {
                // Caught up with it.
                self.on = false;
                self.hold = true;
            }
            if !self.on {
                if self.enough() {
                    self.on = true;
                    self.hold = false;
                } else if self.hold || (self.slow() && self.at >= self.ready_start) {
                    self.hold = true;
                    return Step::Wait;
                }
            }
            if self.on {
                most = most.min(self.ready_end() - self.at);
            }
        } else {
            self.on = false;
        }
        while !self.ended && self.mix_end() < self.at + most.max(1) {
            self.decode(dec);
        }
        let n = most.min(self.mix_end().saturating_sub(self.at)) as usize;
        if n == 0 {
            return Step::End;
        }
        self.mix_into(&mut out[..n * 2]);
        self.at += n as u64;
        Step::Frames(n)
    }

    fn mix_into(&mut self, out: &mut [f32]) {
        let mix_target = if self.on {
            gains(self.model, self.muted, &mut self.target)
        } else {
            self.target.iter_mut().for_each(|g| *g = 0.0);
            1.0
        };
        let step = 1.0 / (FADE * RATE as f32);
        let near = |g: &mut f32, to: f32| *g += (to - *g).clamp(-step, step);
        let mix = (self.at - self.mix_start) as usize * 2;
        // (None for the frames before the first of them, or after the last.)
        let ready = self.at as i64 - self.ready_start as i64;
        for (i, f) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            near(&mut self.mix_gain, mix_target);
            let mut l = self.mix[mix + i * 2] * self.mix_gain;
            let mut r = self.mix[mix + i * 2 + 1] * self.mix_gain;
            let k = usize::try_from((ready + i as i64) * 2).unwrap_or(usize::MAX - 1);
            for ((g, to), s) in self.gains.iter_mut().zip(&self.target).zip(&self.ready) {
                near(g, *to);
                if *g != 0.0 {
                    let at = |k: usize| s.get(k).map_or(0.0, |x| *x as f32 / SCALE);
                    l += at(k) * *g;
                    r += at(k + 1) * *g;
                }
            }
            *f = [l, r];
        }
    }

    /// Tells the app how it is going.
    fn say(&self) {
        if self.failed {
            return;
        }
        set_status(if self.muted == 0 {
            Status::Off
        } else if self.on {
            Status::On
        } else if self.hold {
            Status::Waiting(self.wait().map(|s| s.ceil() as u32))
        } else {
            Status::Preparing
        });
    }
}

/// A decoder's sound with stems left out, as an export takes it: each read
/// waits for as much separating as it needs. At [`RATE`].
pub fn filter(
    dec: Box<dyn Decoder>,
    model: Model,
    muted: u8,
    cancel: Arc<AtomicBool>,
) -> Result<Box<dyn Decoder>> {
    if model.muted(muted) == 0 {
        return Ok(dec);
    }
    Ok(Box::new(separated(dec, model, muted, cancel)?))
}

/// A decoder's sound as a decoder for each of `wanted`, for exports: it is
/// separated once, on a thread of its own, as fast as the slowest of them is
/// read. So each must be read on its own thread (or dropped). At [`RATE`].
pub fn split(
    dec: Box<dyn Decoder>,
    model: Model,
    wanted: &[super::Stem],
    cancel: Arc<AtomicBool>,
) -> Result<Vec<Box<dyn Decoder>>> {
    let duration_ms = dec.duration_ms();
    let mut from = separated(dec, model, 0, cancel)?;
    let mut to = Vec::new();
    let mut parts: Vec<Box<dyn Decoder>> = Vec::new();
    for stem in wanted {
        let Some(i) = model.stems().iter().position(|s| s == stem) else {
            bail!("{} doesn't tell {} apart", model.name(), stem.name());
        };
        let (tx, rx) = crossbeam_channel::bounded(1);
        to.push((i, tx));
        parts.push(Box::new(Part {
            rx,
            duration_ms,
            sound: Vec::new(),
            at: 0,
        }));
    }
    std::thread::Builder::new()
        .name("split".into())
        .spawn(move || {
            crate::background_thread();
            // (A crash drops `to`, which each part takes for a failure.)
            while !to.is_empty() {
                match from.stretch() {
                    Ok(Some((_, stems))) => {
                        to.retain(|(i, tx)| tx.send(Ok(stems[*i].clone())).is_ok());
                    }
                    Ok(None) => {
                        for (_, tx) in &to {
                            let _ = tx.send(Ok(Vec::new()));
                        }
                        return;
                    }
                    Err(e) => {
                        for (_, tx) in &to {
                            let _ = tx.send(Err(format!("{e:#}")));
                        }
                        return;
                    }
                }
            }
        })?;
    Ok(parts)
}

/// One stem of [`split`].
struct Part {
    /// Stretches of it; an empty one is its end.
    rx: Receiver<Result<Vec<f32>, String>>,
    duration_ms: Option<u64>,
    sound: Vec<f32>,
    at: usize,
}

impl Decoder for Part {
    fn sample_rate(&self) -> u32 {
        RATE
    }

    fn duration_ms(&self) -> Option<u64> {
        self.duration_ms
    }

    fn read(&mut self, out: &mut [f32]) -> Result<usize> {
        if self.at >= self.sound.len() {
            self.at = 0;
            self.sound = match self.rx.recv() {
                Ok(Ok(sound)) => sound,
                Ok(Err(e)) => bail!("{e}"),
                Err(_) => bail!("the separation stopped"),
            };
        }
        let n = (self.sound.len() - self.at).min(out.len() & !1);
        out[..n].copy_from_slice(&self.sound[self.at..][..n]);
        self.at += n;
        Ok(n / 2)
    }

    fn seek(&mut self, _ms: u64) -> Result<()> {
        bail!("only read from start to end")
    }
}

fn separated(
    dec: Box<dyn Decoder>,
    model: Model,
    muted: u8,
    cancel: Arc<AtomicBool>,
) -> Result<Filter> {
    // (Tests have a stand-in for the network.)
    if !cfg!(test) && !model.installed() {
        bail!("{} isn't downloaded", model.name());
    }
    let resample = (dec.sample_rate() != RATE)
        .then(|| Resample::new(dec.sample_rate(), RATE))
        .transpose()?;
    let mut gains_ = Vec::new();
    let mix_gain = gains(model, model.muted(muted), &mut gains_);
    Ok(Filter {
        dec,
        resample,
        // (More care over the joins than there is time for in playback.)
        joiner: Joiner::new(model, 0.25),
        mix_gain,
        gains: gains_,
        sound: Vec::new(),
        ended: false,
        first: true,
        done: false,
        out: Vec::new(),
        out_at: 0,
        cancel,
        _user: net::User::new(),
    })
}

struct Filter {
    dec: Box<dyn Decoder>,
    resample: Option<Resample>,
    joiner: Joiner,
    mix_gain: f32,
    gains: Vec<f32>,
    /// The original from the next segment's start.
    sound: Vec<f32>,
    ended: bool,
    first: bool,
    done: bool,
    out: Vec<f32>,
    out_at: usize,
    cancel: Arc<AtomicBool>,
    _user: net::User,
}

impl Filter {
    /// The next stretch of the original, and its stems; `None` at the end.
    #[allow(clippy::type_complexity)]
    fn stretch(&mut self) -> Result<Option<(Vec<f32>, Vec<Vec<f32>>)>> {
        if self.done {
            return Ok(None);
        }
        let segment = self.joiner.segment * 2;
        let mut buf = vec![0f32; 4096 * 2];
        while !self.ended && self.sound.len() < segment {
            if self.cancel.load(Ordering::Relaxed) {
                bail!("cancelled");
            }
            let n = self.dec.read(&mut buf)?;
            match &mut self.resample {
                None => self.sound.extend_from_slice(&buf[..n * 2]),
                Some(r) if n > 0 => r.push(&buf[..n * 2], &mut self.sound),
                Some(r) => r.flush(&mut self.sound),
            }
            self.ended = n == 0;
        }
        if self.sound.is_empty() {
            self.done = true;
            return Ok(None);
        }
        let last = self.ended && self.sound.len() <= segment;
        let take = segment.min(self.sound.len());
        let stems = self.joiner.next(&self.sound[..take], self.first, last)?;
        self.first = false;
        self.done = last;
        let rest = self.sound.split_off(stems[0].len());
        let original = std::mem::replace(&mut self.sound, rest);
        Ok(Some((original, stems)))
    }

    fn more(&mut self) -> Result<()> {
        self.out.clear();
        self.out_at = 0;
        let Some((original, stems)) = self.stretch()? else {
            return Ok(());
        };
        self.out.extend(original.iter().map(|x| x * self.mix_gain));
        for (s, g) in stems.iter().zip(&self.gains) {
            if *g != 0.0 {
                for (o, x) in self.out.iter_mut().zip(s) {
                    *o += x * g;
                }
            }
        }
        Ok(())
    }
}

impl Decoder for Filter {
    fn sample_rate(&self) -> u32 {
        RATE
    }

    fn duration_ms(&self) -> Option<u64> {
        self.dec.duration_ms()
    }

    fn read(&mut self, out: &mut [f32]) -> Result<usize> {
        while self.out_at >= self.out.len() && !self.done {
            self.more()?;
        }
        let n = (self.out.len() - self.out_at).min(out.len() & !1);
        out[..n].copy_from_slice(&self.out[self.out_at..][..n]);
        self.out_at += n;
        Ok(n / 2)
    }

    fn seek(&mut self, ms: u64) -> Result<()> {
        self.dec.seek(ms)?;
        if let Some(r) = &mut self.resample {
            r.reset();
        }
        self.sound.clear();
        self.out.clear();
        self.out_at = 0;
        self.ended = false;
        self.done = false;
        self.first = true;
        Ok(())
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::stems::Stem;

    /// A made-up track: each frame says where it is, above 0 on the left
    /// and below on the right.
    struct Tone {
        rate: u32,
        at: u64,
        end: u64,
    }

    fn left(at: u64) -> f32 {
        0.1 + (at % 997) as f32 / 2000.0
    }

    impl Decoder for Tone {
        fn sample_rate(&self) -> u32 {
            self.rate
        }
        fn duration_ms(&self) -> Option<u64> {
            Some(self.end * 1000 / self.rate as u64)
        }
        fn read(&mut self, out: &mut [f32]) -> Result<usize> {
            let n = (out.len() as u64 / 2).min(self.end - self.at) as usize;
            for f in out[..n * 2].as_chunks_mut::<2>().0 {
                *f = [left(self.at), -left(self.at)];
                self.at += 1;
            }
            Ok(n)
        }
        fn seek(&mut self, ms: u64) -> Result<()> {
            self.at = (ms * self.rate as u64 / 1000).min(self.end);
            Ok(())
        }
    }

    fn tone(seconds: f64) -> Tone {
        Tone {
            rate: RATE,
            at: 0,
            end: (seconds * SECOND) as u64,
        }
    }

    /// The tests share the stand-in network and what is known of its speed.
    pub fn alone(takes_ms: u32) -> std::sync::MutexGuard<'static, ()> {
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        net::fake::TAKES.store(takes_ms, Ordering::Relaxed);
        net::fake::FAILS.store(false, Ordering::Relaxed);
        crate::stems::set_speed(1.0);
        RATES.iter().for_each(|r| r.store(0, Ordering::Relaxed));
        one
    }

    const M: Model = Model::Demucs4;

    /// The next frames, waiting for them; how often it waited.
    fn next(s: &mut Stage, dec: &mut Tone, out: &mut [f32]) -> (usize, usize) {
        let mut waits = 0;
        loop {
            s.pump(dec);
            match s.read(dec, out) {
                Step::Frames(n) => return (n, waits),
                Step::End => return (0, waits),
                Step::Wait => {
                    waits += 1;
                    assert!(waits < 10_000, "never ready");
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
    }

    fn all(s: &mut Stage, dec: &mut Tone) -> Vec<f32> {
        let mut buf = vec![0f32; 2048];
        let mut out = Vec::new();
        loop {
            let (n, _) = next(s, dec, &mut buf);
            if n == 0 {
                return out;
            }
            out.extend_from_slice(&buf[..n * 2]);
        }
    }

    #[test]
    fn a_new_track_waits_and_plays_without_what_is_muted() {
        let _one = alone(5);
        let mut dec = tone(20.0);
        let mut s = Stage::new(&dec, M, Stem::Drums.bit(), 0, true).unwrap();
        let out = all(&mut s, &mut dec);
        assert_eq!(out.len() as u64 / 2, dec.end);
        // (Past the fade in; to 16 bits.)
        for (i, f) in out.as_chunks::<2>().0.iter().enumerate().skip(2000) {
            assert!(f[0].abs() < 2e-4, "{i}: {f:?}");
            assert!((f[1] + left(i as u64)).abs() < 2e-4, "{i}: {f:?}");
        }
    }

    #[test]
    fn turned_on_mid_track_the_original_plays_until_it_is_ready() {
        let _one = alone(30);
        let mut dec = tone(60.0);
        let mut s = Stage::new(&dec, M, Stem::Drums.bit(), 0, false).unwrap();
        let mut buf = vec![0f32; 2048];
        let (n, waits) = next(&mut s, &mut dec, &mut buf);
        assert_eq!((n, waits), (1024, 0));
        assert_eq!(buf[0], left(0));
        let (mut at, mut muted) = (n as u64, None);
        while muted.is_none() {
            // (Some 5 times as fast as it plays.)
            std::thread::sleep(Duration::from_millis(4));
            let (n, waits) = next(&mut s, &mut dec, &mut buf);
            assert_eq!(waits, 0);
            at += n as u64;
            if buf[(n - 1) * 2].abs() < 2e-4 {
                muted = Some(at);
            }
            assert!(at < 30 * RATE as u64);
        }
        // Another muted is heard at once, and so is all of it back.
        assert!(s.set_muted(Stem::Drums.bit() | Stem::Bass.bit()));
        for _ in 0..3 {
            at += next(&mut s, &mut dec, &mut buf).0 as u64;
        }
        assert!(buf[2000].abs() < 2e-4 && buf[2001].abs() < 2e-4);
        assert!(s.set_muted(0));
        for _ in 0..3 {
            at += next(&mut s, &mut dec, &mut buf).0 as u64;
        }
        assert!((buf[2046] - left(at - 1)).abs() < 1e-6);
    }

    #[test]
    fn seeks_within_what_it_holds_and_outside() {
        let _one = alone(2);
        let mut dec = tone(100.0);
        let mut s = Stage::new(&dec, M, Stem::Bass.bit(), 0, true).unwrap();
        let mut buf = vec![0f32; 2048];
        for _ in 0..400 {
            next(&mut s, &mut dec, &mut buf);
        }
        let check = |s: &mut Stage, dec: &mut Tone, ms: u64| {
            let mut buf = vec![0f32; 2048];
            for _ in 0..2 {
                next(s, dec, &mut buf);
            }
            let from = next(s, dec, &mut buf).0;
            assert_eq!(from, 1024);
            let at = ms * RATE as u64 / 1000 + 2048;
            assert!((buf[0] - left(at)).abs() < 2e-4, "{} {}", buf[0], left(at));
            assert!(buf[1].abs() < 2e-4);
        };
        assert!(s.seek(3000));
        check(&mut s, &mut dec, 3000);
        assert!(!s.seek(90_000));
        dec.seek(90_000).unwrap();
        s.sought(90_000);
        check(&mut s, &mut dec, 90_000);
        assert!(!s.seek(1000));
        // To the very end: over, not waiting for ever.
        dec.seek(100_000).unwrap();
        s.sought(100_000);
        assert_eq!(next(&mut s, &mut dec, &mut buf).0, 0);
    }

    #[test]
    fn a_slow_one_gets_far_enough_ahead_first() {
        let _one = alone(0);
        let dec = tone(200.0);
        let mut s = Stage::new(&dec, M, 1, 0, true).unwrap();
        // Half as fast as it plays: half the track (and a bit) first, which
        // takes as long as the track.
        s.rate = 0.5;
        let wait = s.wait().unwrap();
        assert!((205.0..225.0).contains(&wait), "{wait}");
        assert!(s.slow());
        // Quick: only the next stretch's worth.
        s.rate = 5.0;
        assert!(s.need() < 3.0 * SECOND);
        // Played twice as fast, it needs twice that.
        let one = s.need();
        crate::stems::set_speed(2.0);
        assert!((s.need() / one - 2.0).abs() < 0.01);
        crate::stems::set_speed(1.0);
    }

    #[test]
    fn a_failure_plays_the_original() {
        let _one = alone(0);
        net::fake::FAILS.store(true, Ordering::Relaxed);
        let mut dec = tone(12.0);
        let mut s = Stage::new(&dec, M, Stem::Drums.bit(), 0, true).unwrap();
        let out = all(&mut s, &mut dec);
        assert_eq!(out.len() as u64 / 2, dec.end);
        assert_eq!(out[1000 * 2], left(1000));
        assert!(matches!(crate::stems::status(), Status::Failed(_)));
    }

    #[test]
    fn another_rate_is_resampled() {
        let _one = alone(0);
        let mut dec = tone(15.0);
        dec.rate = 48_000;
        let mut s = Stage::new(&dec, M, Stem::Drums.bit(), 0, true).unwrap();
        let out = all(&mut s, &mut dec);
        let want = dec.end as i64 * RATE as i64 / 48_000;
        assert!((out.len() as i64 / 2 - want).abs() < 1500);
    }

    #[test]
    fn a_filter_gives_every_frame() {
        let _one = alone(0);
        let mut f = Filter {
            dec: Box::new(tone(21.3)),
            resample: None,
            joiner: Joiner::new(M, 0.25),
            mix_gain: 0.0,
            gains: vec![0.0, 1.0, 0.0, 0.0],
            sound: Vec::new(),
            ended: false,
            first: true,
            done: false,
            out: Vec::new(),
            out_at: 0,
            cancel: Arc::default(),
            _user: net::User::new(),
        };
        let mut buf = vec![0f32; 5000];
        let mut at = 0;
        loop {
            let n = f.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            for f in buf[..n * 2].as_chunks::<2>().0 {
                assert!(f[0].abs() < 1e-6 && (f[1] + left(at)).abs() < 1e-6);
                at += 1;
            }
        }
        assert_eq!(at, (21.3 * SECOND) as u64);
        f.cancel.store(true, Ordering::Relaxed);
        f.seek(0).unwrap();
        assert!(f.read(&mut buf).is_err());
    }
}
