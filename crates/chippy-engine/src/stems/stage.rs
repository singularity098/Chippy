//! Leaving stems out of a track as it plays, or as it is exported.
//!
//! The networks take several seconds of sound at a time, so a [`Stage`]
//! decodes further ahead than the player does, has a thread of its own
//! split what comes, and keeps the stems from a little before the place
//! playing to a little after it: muting another, or letting one back in, is
//! then only a matter of what is mixed.
//!
//! Playback never waits: until there is enough of it the original plays,
//! which then fades into it. So what is separated first is a little further
//! on than the place playing, as far as that takes; where the separation is
//! slower than the track plays, far enough for the rest to be ready in time.
//!
//! A recording's stems are kept once made ([`Stage::keep_all`]), and while
//! it is paused all of them are: played after that, over and over or a part
//! at a time, nothing is left to work out beside other music software.

use super::{net, set_status, speed, Levels, Model, Status, RATE};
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
/// The most held of a recording whose stems are all kept, behind and ahead
/// together (some 1.4 MB a second with six stems).
const KEEP: u64 = if cfg!(target_os = "android") {
    3 * 60
} else {
    10 * 60
} * RATE as u64;
/// How long a run of stems takes to fade into one made before.
const SEAM: u64 = RATE as u64 / 10;
/// Made ahead of it where the separation is quick, and at the very most.
const AHEAD: f64 = 25.0 * SECOND;
const AHEAD_MOST: f64 = 180.0 * SECOND;
/// The most of the original that plays first (it is all held in memory).
const LEAD_MOST: f64 = 270.0 * SECOND;
/// Read at once at a new place, to fill the output's queue.
const QUEUE: f64 = SECOND;
/// The longest one call spends decoding ahead.
const SLICE: Duration = Duration::from_millis(5);
/// The same with plenty queued for the output.
const SLICE_LONG: Duration = Duration::from_millis(40);
/// How long a stem takes to fade in or out (seconds).
const FADE: f32 = 0.03;

/// How much faster than it plays each model was found to separate, as f64
/// bits (0 not known yet), for where to start in the next track.
static RATES: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

/// It separates elsewhere from now on: how fast is to be found again.
pub(super) fn forget_rates() {
    for r in &RATES {
        r.store(0, Ordering::Relaxed);
    }
}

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

/// How loud the original and each stem are mixed: the original with the
/// stems that differ from it added or taken away, or only stems, whichever
/// takes fewer of them (each brings a little of the others along).
fn gains(model: Model, levels: &Levels, out: &mut Vec<f32>) -> f32 {
    out.clear();
    out.extend(model.stems().iter().map(|s| levels.gain(*s)));
    let differ = |base: f32| out.iter().filter(|g| **g != base).count();
    let mut mix = 0.0;
    for &base in out.iter() {
        if differ(base) < differ(mix) {
            mix = base;
        }
    }
    out.iter_mut().for_each(|g| *g -= mix);
    mix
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
    /// The track is over.
    End,
}

/// Stems made before, from frame `start`: not (yet) joined to those that
/// are being made.
struct Kept {
    start: u64,
    stems: Vec<VecDeque<i16>>,
}

impl Kept {
    fn end(&self) -> u64 {
        self.start + self.stems[0].len() as u64 / 2
    }
}

/// The stems of another model than the one now chosen, fading out.
struct Leaving {
    stems: Vec<VecDeque<i16>>,
    start: u64,
    gains: Vec<f32>,
}

/// A playing track with stems left out. Its frames are counted from where
/// it began (or was last sought to outside what it holds).
pub struct Stage {
    model: Model,
    levels: Levels,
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
    /// Other stretches of them.
    kept: Vec<Kept>,
    /// It is a recording, whose stems are all kept.
    keeps: bool,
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
    /// The stems are what is heard.
    on: bool,
    /// They ran out, and are fading into the original.
    caught_up: bool,
    failed: bool,
    /// Nothing plays: the stems are made from where it is, as nothing
    /// passes by while they are, and nothing is read till they are ready.
    paused: bool,
    mix_gain: f32,
    gains: Vec<f32>,
    target: Vec<f32>,
    leaving: Option<Leaving>,
    buf: Vec<f32>,
    out: Vec<f32>,
    _user: net::User,
}

/// The thread that separates what it is sent, unless its run is no longer
/// the `wanted` one.
fn worker(model: Model, wanted: Arc<AtomicU64>) -> Result<(Sender<Work>, Receiver<Done>)> {
    // (Room for one: a segment waits for the one before.)
    let (tx, work) = crossbeam_channel::bounded::<Work>(1);
    let (done, rx) = crossbeam_channel::bounded(2);
    let mut joiner = Joiner::new(model, 0.1);
    std::thread::Builder::new()
        .name("separate".into())
        .spawn(move || {
            // (So are the network's own threads, started from this one.)
            crate::idle_thread();
            let _user = net::User::playing();
            for w in work {
                if w.run != wanted.load(Ordering::Relaxed) {
                    continue;
                }
                // (Loading the network says nothing of how fast it is.)
                let loaded = net::load(model);
                let began = Instant::now();
                let stems = loaded
                    .and_then(|()| joiner.next(&w.sound, w.first, w.last))
                    .map(|stems| {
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
    Ok((tx, rx))
}

impl Stage {
    /// For a track whose decoder is at `ms`. `queued`: sound from before is
    /// still queued for the output (it was turned on mid-track).
    pub fn new(
        dec: &dyn Decoder,
        model: Model,
        levels: Levels,
        ms: u64,
        queued: bool,
    ) -> Result<Stage> {
        let resample = (dec.sample_rate() != RATE)
            .then(|| Resample::new(dec.sample_rate(), RATE))
            .transpose()?;
        let current = Arc::new(AtomicU64::new(0));
        let (tx, rx) = worker(model, current.clone())?;
        let joiner = Joiner::new(model, 0.1);
        let (segment, hop) = (joiner.segment, joiner.hop);
        let n = model.stems().len();
        let mut stage = Stage {
            model,
            levels,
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
            kept: Vec::new(),
            keeps: false,
            at: 0,
            next: 0,
            first: true,
            run: 0,
            current,
            busy: false,
            segment,
            hop,
            rate: f64::from_bits(RATES[model as usize].load(Ordering::Relaxed)),
            on: false,
            caught_up: false,
            failed: false,
            paused: false,
            mix_gain: 1.0,
            gains: vec![0.0; n],
            target: vec![0.0; n],
            leaving: None,
            buf: vec![0.0; 1024 * 2],
            out: Vec::new(),
            _user: net::User::playing(),
        };
        stage.start_run(!queued);
        stage.say();
        Ok(stage)
    }

    /// Keeps all it makes (as far as there is room), and makes all of it
    /// while paused: for a recording, whose sound never changes.
    pub fn keep_all(&mut self) {
        self.keeps = true;
    }

    /// Takes up sound the decoder gave before it was made: the track then
    /// starts that much earlier. Only before anything is read. Returns the
    /// frames that came of it.
    pub fn prime(&mut self, before: &[f32], from: u32) -> u64 {
        let ms = before.len() as u64 / 2 * 1000 / from as u64;
        self.origin_ms = self.origin_ms.saturating_sub(ms);
        match &mut self.resample {
            None => self.mix.extend(before),
            Some(r) => {
                self.out.clear();
                r.push(before, &mut self.out);
                self.mix.extend(&self.out);
            }
        }
        // What is separated is counted from the place playing.
        let frames = self.mix_end();
        self.next += frames;
        self.ready_start = self.next;
        frames
    }

    /// Takes up `before` as [`Stage::prime`] does, as sound already given
    /// out: reading goes on after it, and [`Stage::back`] reaches into it.
    pub fn played(&mut self, before: &[f32], from: u32) {
        self.at = self.prime(before, from);
    }

    /// Whether playback is paused. Paused, stems still to be made are made
    /// from where it is.
    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        if self.held() && self.ready_start > self.at {
            self.start_run(false);
        }
    }

    /// The stems are still to come.
    pub fn waiting(&self) -> bool {
        let over = self.ended && self.at >= self.mix_end();
        !self.levels.plain() && !self.failed && !self.on && !over && !self.enough()
    }

    /// Paused and waiting: nothing is to be read yet, as what is read now
    /// would be the original, and stay queued.
    pub fn held(&self) -> bool {
        self.paused && self.waiting()
    }

    /// How far [`Stage::back`] goes.
    pub fn reach(&self) -> u64 {
        let first = if !self.levels.plain() && self.on {
            self.mix_start.max(self.ready_start)
        } else {
            self.mix_start
        };
        self.at.saturating_sub(first)
    }

    /// How late its sound comes out (seconds), from resampling it.
    pub fn delay(&self) -> f64 {
        self.resample.as_ref().map_or(0.0, |r| r.delay() / SECOND)
    }

    /// Another model from here on: what the last one made fades out, and
    /// the original plays until this one's is ready.
    /// (`queued` as for [`Stage::new`].)
    pub fn set_model(&mut self, model: Model, levels: Levels, queued: bool) -> Result<()> {
        let current = Arc::new(AtomicU64::new(0));
        let (tx, rx) = worker(model, current.clone())?;
        // (Its thread ends with the channel, passing over what it was sent.)
        self.current.store(u64::MAX, Ordering::Relaxed);
        (self.tx, self.rx, self.current) = (tx, rx, current);
        let joiner = Joiner::new(model, 0.1);
        (self.segment, self.hop) = (joiner.segment, joiner.hop);
        let n = model.stems().len();
        self.leaving = Some(Leaving {
            stems: std::mem::replace(&mut self.ready, vec![VecDeque::new(); n]),
            start: self.ready_start,
            gains: std::mem::replace(&mut self.gains, vec![0.0; n]),
        });
        self.kept.clear();
        self.target = vec![0.0; n];
        self.model = model;
        self.levels = levels;
        self.failed = false;
        self.rate = f64::from_bits(RATES[model as usize].load(Ordering::Relaxed));
        self.start_run(!queued);
        self.say();
        Ok(())
    }

    pub fn model(&self) -> Model {
        self.model
    }

    /// Mixes the stems like this from here on; true if it is heard at once
    /// (what is needed is there already).
    pub fn set_levels(&mut self, levels: Levels) -> bool {
        let was = std::mem::replace(&mut self.levels, levels);
        // Changed again: the stems may have been left behind.
        if !levels.plain()
            && was.plain()
            && !(self.ready_start..=self.ready_end()).contains(&self.at)
        {
            self.start_run(false);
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

    /// Separates afresh, from as far on as the original will have played by
    /// the time enough is ready. `anew`: the output has nothing queued, and
    /// takes a second at once. What was made before is kept, and gone on from
    /// where that place is in it.
    fn start_run(&mut self, anew: bool) {
        let lead = if self.paused {
            0.0
        } else {
            self.lead() + if anew { QUEUE } else { 0.0 }
        };
        let mut from = self.at + lead as u64;
        self.on = false;
        self.caught_up = false;
        // Made from further on already: what comes before that is made now,
        // and there for the next time.
        let soon = from.max(self.at + self.hop as u64);
        let there = |start: u64, end: u64| start > self.at && start <= soon && end > from;
        if self.keeps
            && (there(self.ready_start, self.ready_end())
                || self.kept.iter().any(|k| there(k.start, k.end())))
        {
            from = self.at;
        }
        if (self.ready_start..self.ready_end()).contains(&from) {
            return;
        }
        self.run += 1;
        self.current.store(self.run, Ordering::Relaxed);
        self.busy = false;
        let none = vec![VecDeque::new(); self.ready.len()];
        let made = Kept {
            start: self.ready_start,
            stems: std::mem::replace(&mut self.ready, none),
        };
        if self.keeps && made.end() > made.start + SEAM {
            self.kept.push(made);
        }
        self.ready_start = from;
        let there = |k: &Kept| (k.start..k.end()).contains(&from);
        if let Some(i) = self.kept.iter().position(there) {
            let k = self.kept.swap_remove(i);
            (self.ready_start, self.ready) = (k.start, k.stems);
        }
        self.go_on();
    }

    /// Has the next segment follow the stems there are: made on its own, it
    /// starts a little before their end, to fade into.
    fn go_on(&mut self) {
        self.first = true;
        self.next = self.ready_end();
        if self.next > self.ready_start && !self.all_ready() {
            self.next = (self.next - SEAM).max(self.ready_start).max(self.mix_start);
        }
    }

    /// Adds stems from frame `start` on, which fade in over what there is
    /// from there.
    fn add(&mut self, start: u64, stems: Vec<VecDeque<i16>>) {
        let over = self.ready_end().saturating_sub(start) as usize * 2;
        for (all, new) in self.ready.iter_mut().zip(stems) {
            let over = over.min(new.len());
            let at = all.len() - over;
            for (i, x) in new.range(..over).enumerate() {
                let w = (i as f32 + 0.5) / over as f32;
                let old = all[at + i] as f32;
                all[at + i] = (old + (*x as f32 - old) * w) as i16;
            }
            all.extend(new.range(over..));
        }
    }

    /// Joins what was made before to what now reaches it.
    fn join_kept(&mut self) {
        let end = self.ready_end();
        let start = self.ready_start;
        self.kept.retain(|k| k.start < start || k.end() > end);
        let reached = |k: &Kept| k.start >= start && k.start + SEAM <= end;
        if let Some(i) = self.kept.iter().position(reached) {
            let k = self.kept.swap_remove(i);
            let cut = (k.start + SEAM - start) as usize * 2;
            self.ready.iter_mut().for_each(|r| r.truncate(cut));
            self.add(k.start, k.stems);
            self.go_on();
        }
    }

    /// The frames that play while enough of what follows them is separated;
    /// 0 when the speed isn't known yet.
    fn lead(&self) -> f64 {
        if self.rate <= 0.0 {
            return 0.0;
        }
        let gain = self.rate / speed();
        let hop = self.hop as f64;
        // What has to be ready then: enough for the next stretch to come in
        // time, and (slower than it plays) all those after it.
        let behind = (1.1 / gain - 1.0).max(0.0);
        let rest = self.left_after(self.at) * behind / (gain + behind * (1.0 + gain)) * gain;
        let need = (hop * 1.2 / gain).max(rest).min(self.need_most());
        // (It comes a stretch at a time.)
        (need / hop).ceil() * hop / gain * 1.1
    }

    /// The most stems it waits for: what comes of the longest lead.
    fn need_most(&self) -> f64 {
        AHEAD_MOST.min(LEAD_MOST * self.rate / speed())
    }

    /// Goes back this many frames, as far as what it plays there is held;
    /// returns how many.
    pub fn back(&mut self, frames: u64) -> u64 {
        let n = frames.min(self.reach());
        self.at -= n;
        n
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
        if !self.levels.plain() {
            // (Where the stems held go on for the queue to be filled at
            // once, or to the end.)
            let end = self.ready_end();
            let enough = end >= at + QUEUE as u64 || self.all_ready();
            if at < self.ready_start || !enough {
                self.start_run(true);
            }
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
        self.leaving = None;
        self.kept.clear();
        self.ready.iter_mut().for_each(|r| r.clear());
        self.start_run(true);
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
        next.max(rest).min(whole).min(self.need_most())
    }

    /// The seconds until what is muted goes, once the speed is known and if
    /// the track is long enough for it.
    fn wait(&self) -> Option<f64> {
        let from = self.ready_start.saturating_sub(self.at) as f64;
        (self.rate > 0.0 && self.left_after(self.at) > from).then(|| from / SECOND / speed())
    }

    /// Nothing is left to separate.
    fn all_ready(&self) -> bool {
        self.ended && self.ready_end() >= self.mix_end()
    }

    /// There are stems for the frame playing, and enough after it.
    fn enough(&self) -> bool {
        self.ready_start <= self.at && self.at < self.ready_end() && self.lasts(0.0)
    }

    /// Whether there will be enough once the next stretches come, `after`
    /// of them, the original playing meanwhile.
    fn lasts(&self, after: f64) -> bool {
        let made = after * self.hop as f64;
        let played = made * speed() / self.rate.max(1e-3);
        self.all_ready()
            || self.ready_end() as f64 + made - (self.at as f64 + played) >= self.need()
    }

    /// Keeps the work going; called often, and never takes long, least of
    /// all without `plenty` queued for the output.
    pub fn pump(&mut self, dec: &mut dyn Decoder, plenty: bool) {
        while let Ok(d) = self.rx.try_recv() {
            if d.run != self.run {
                continue;
            }
            self.busy = false;
            match d.stems {
                Ok(stems) => {
                    // (The track's last stretch takes as long as a whole one.)
                    let rate = self.hop as f64 / SECOND / d.took.as_secs_f64().max(1e-3);
                    self.rate = if self.rate > 0.0 {
                        self.rate * 0.6 + rate * 0.4
                    } else {
                        rate
                    };
                    RATES[self.model as usize].store(self.rate.to_bits(), Ordering::Relaxed);
                    net::pace(self.model, self.rate / speed());
                    self.add(self.next, stems.into_iter().map(Into::into).collect());
                    self.first = false;
                    self.next = self.ready_end();
                    self.join_kept();
                    // Slower than was thought (or its speed wasn't known),
                    // and not about to get far enough ahead: from further on.
                    if !self.levels.plain()
                        && !self.paused
                        && !self.on
                        && !self.caught_up
                        && self.at >= self.ready_start
                        && !self.lasts(0.0)
                        && !self.lasts(1.0)
                    {
                        self.start_run(false);
                    }
                }
                Err(e) => {
                    log::warn!("separation failed: {e:#}");
                    self.failed = true;
                    self.on = false;
                    set_status(Status::Failed(format!("{e:#}")));
                }
            }
        }
        if !self.levels.plain() && !self.failed {
            // Overtaken: what is being made has been heard.
            let behind = self.next + self.hop as u64 <= self.at || self.ready_end() < self.at;
            if behind && !self.busy && !self.on && !self.first {
                self.start_run(false);
            }
            let far = if self.paused && self.keeps {
                KEEP
            } else {
                (self.need() + 2.0 * self.hop as f64).max(AHEAD) as u64
            };
            // (Counted from where the stems start, not there yet.)
            let wanted = self.next < self.at.max(self.ready_start) + far;
            let end = self.next + self.segment as u64;
            if wanted && !self.busy && !self.all_ready() {
                let began = Instant::now();
                let slice = if plenty { SLICE_LONG } else { SLICE };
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

    /// How long what is mixed now takes to fade into the original.
    fn fade_frames(&self) -> u64 {
        let far = self.gains.iter().fold(1.0f32, |m, g| m.max(g.abs()));
        (FADE * RATE as f32 * far) as u64 + 2
    }

    /// Lets go of what is well behind.
    fn trim(&mut self) {
        let behind = if self.keeps {
            let ahead = self.mix_end().saturating_sub(self.at);
            KEEP.saturating_sub(ahead).max(BEHIND)
        } else {
            BEHIND
        };
        let keep = self.at.saturating_sub(behind);
        self.kept.retain(|k| k.end() > keep);
        // (A second at a time.)
        if keep >= self.mix_start + RATE as u64 {
            // Not what is still to be separated.
            let keep = if !self.levels.plain() && !self.failed {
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
        let muting = !self.levels.plain() && !self.failed;
        if muting {
            // (Off again a little before the stems run out, to fade.)
            let last = if self.all_ready() {
                self.ready_end()
            } else {
                self.ready_end().saturating_sub(self.fade_frames())
            };
            if self.on && self.at >= last {
                // Caught up with it: the original, until it is well ahead.
                self.on = false;
                self.caught_up = true;
            } else if !self.on && self.at < last && self.enough() {
                self.on = true;
                self.caught_up = false;
            }
            if self.on {
                most = most.min(last - self.at);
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
        if self.caught_up && self.gains.iter().all(|g| *g == 0.0) {
            self.caught_up = false;
            self.start_run(false);
        }
        Step::Frames(n)
    }

    fn mix_into(&mut self, out: &mut [f32]) {
        let mix_target = if self.on {
            gains(self.model, &self.levels, &mut self.target)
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
            if let Some(old) = &mut self.leaving {
                let k = (self.at + i as u64).checked_sub(old.start);
                let k = k.map_or(usize::MAX - 1, |k| k as usize * 2);
                for (g, s) in old.gains.iter_mut().zip(&old.stems) {
                    near(g, 0.0);
                    let at = |k: usize| s.get(k).map_or(0.0, |x| *x as f32 / SCALE);
                    l += at(k) * *g;
                    r += at(k + 1) * *g;
                }
            }
            *f = [l, r];
        }
        if let Some(old) = &self.leaving {
            if old.gains.iter().all(|g| *g == 0.0) {
                self.leaving = None;
            }
        }
    }

    /// How much of what is to play is ready, in percent, while paused and
    /// making the rest.
    fn preparing(&self) -> Option<u8> {
        let ready = self.ready_end().saturating_sub(self.at) as f64;
        let all = self.left_after(self.at).min(KEEP as f64);
        (self.paused && self.keeps && !self.all_ready() && ready < all)
            .then(|| (ready / all * 100.0) as u8)
    }

    /// Tells the app how it is going.
    fn say(&self) {
        if self.failed {
            return;
        }
        set_status(if self.levels.plain() {
            Status::Off
        } else if self.on {
            self.preparing().map_or(Status::On, Status::Ahead)
        } else {
            Status::Preparing(self.wait().map(|s| s.ceil() as u32))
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
    let mix_gain = gains(model, &Levels::without(model.muted(muted)), &mut gains_);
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
    const DRUMLESS: Levels = Levels::without(1 << Stem::Drums as u8);

    /// The next frames, at `times` the speed they play at (0: at once).
    fn next(s: &mut Stage, dec: &mut Tone, out: &mut [f32], times: f64) -> usize {
        s.pump(dec, false);
        let Step::Frames(n) = s.read(dec, out) else {
            return 0;
        };
        if times > 0.0 {
            std::thread::sleep(Duration::from_secs_f64(n as f64 / SECOND / times));
        }
        n
    }

    fn all(s: &mut Stage, dec: &mut Tone, times: f64) -> Vec<f32> {
        let mut buf = vec![0f32; 2048];
        let mut out = Vec::new();
        loop {
            let n = next(s, dec, &mut buf, times);
            if n == 0 {
                return out;
            }
            out.extend_from_slice(&buf[..n * 2]);
        }
    }

    /// The right side is as it was throughout, and the left goes from the
    /// original to nothing (or back) only by fading. Returns where it was
    /// first gone, and how often it came back.
    fn smooth(out: &[f32], from: u64) -> (Option<u64>, usize) {
        let (mut gone, mut back, mut level) = (None, 0, 1.0f32);
        for (i, f) in out.as_chunks::<2>().0.iter().enumerate() {
            let at = from + i as u64;
            assert!((f[1] + left(at)).abs() < 3e-4, "{at}: {f:?}");
            let now = f[0] / left(at);
            assert!((now - level).abs() < 4e-3, "{at}: {level} to {now}");
            if now < 2e-3 && gone.is_none() {
                gone = Some(at);
            }
            back += (gone.is_some() && level < 0.5 && now >= 0.5) as usize;
            level = now;
        }
        (gone, back)
    }

    #[test]
    fn the_original_plays_until_it_is_ready_and_fades_into_it() {
        let _one = alone(30);
        let mut dec = tone(60.0);
        let mut s = Stage::new(&dec, M, DRUMLESS, 0, true).unwrap();
        // (A stretch takes some 1.5 s of the track.)
        let out = all(&mut s, &mut dec, 50.0);
        assert_eq!(out.len() as u64 / 2, dec.end);
        let (gone, back) = smooth(&out, 0);
        assert!(gone.unwrap() < 20 * RATE as u64, "{gone:?}");
        assert_eq!(back, 0);
        // The next track, its speed known: the same, and sooner.
        let mut dec = tone(30.0);
        let mut s = Stage::new(&dec, M, DRUMLESS, 0, false).unwrap();
        let out = all(&mut s, &mut dec, 50.0);
        assert_eq!(out.len() as u64 / 2, dec.end);
        let (gone, back) = smooth(&out, 0);
        assert!(gone.unwrap() < 8 * RATE as u64, "{gone:?}");
        assert_eq!(back, 0);
    }

    #[test]
    fn slower_than_it_plays_the_original_plays_for_longer() {
        let _one = alone(220);
        crate::stems::set_speed(50.0);
        // 7 s of sound in 0.22 s, played 50 times as fast: 0.64 of what it
        // needs.
        let mut dec = tone(100.0);
        let mut s = Stage::new(&dec, M, DRUMLESS, 0, true).unwrap();
        let out = all(&mut s, &mut dec, 50.0);
        assert_eq!(out.len() as u64 / 2, dec.end);
        let (gone, back) = smooth(&out, 0);
        let gone = gone.expect("never ready") / RATE as u64;
        assert!((25..85).contains(&gone), "{gone}");
        assert_eq!(back, 0);
    }

    #[test]
    fn running_out_goes_back_to_the_original() {
        let _one = alone(10);
        crate::stems::set_speed(50.0);
        let mut dec = tone(100.0);
        let mut s = Stage::new(&dec, M, DRUMLESS, 0, true).unwrap();
        let mut buf = vec![0f32; 2048];
        let mut out = Vec::new();
        while !s.on {
            let n = next(&mut s, &mut dec, &mut buf, 50.0);
            out.extend_from_slice(&buf[..n * 2]);
        }
        // Far slower all at once.
        net::fake::TAKES.store(300, Ordering::Relaxed);
        for _ in 0..1500 {
            let n = next(&mut s, &mut dec, &mut buf, 100.0);
            out.extend_from_slice(&buf[..n * 2]);
        }
        let (gone, back) = smooth(&out, 0);
        assert!(gone.is_some() && back >= 1);
    }

    #[test]
    fn what_is_muted_changes_at_once() {
        let _one = alone(5);
        let mut dec = tone(60.0);
        let mut s = Stage::new(&dec, M, DRUMLESS, 0, true).unwrap();
        let mut buf = vec![0f32; 2048];
        let mut at = 0;
        while !s.on {
            at += next(&mut s, &mut dec, &mut buf, 50.0) as u64;
        }
        let mut on = |s: &mut Stage, buf: &mut [f32]| {
            for _ in 0..3 {
                at += next(s, &mut dec, buf, 0.0) as u64;
            }
            at
        };
        assert!(s.set_levels(Levels::without(Stem::Drums.bit() | Stem::Bass.bit())));
        on(&mut s, &mut buf);
        assert!(buf[2000].abs() < 2e-4 && buf[2001].abs() < 2e-4);
        assert!(s.set_levels(Levels::default()));
        let at = on(&mut s, &mut buf);
        assert!((buf[2046] - left(at - 1)).abs() < 1e-6);
        // Back to play some of it again: no further than it holds.
        assert_eq!(s.back(1000), 1000);
        assert_eq!(s.back(u64::MAX), at - 1000);
    }

    #[test]
    fn another_model_takes_over_without_a_break() {
        let _one = alone(5);
        let mut dec = tone(60.0);
        let mut s = Stage::new(&dec, M, DRUMLESS, 0, true).unwrap();
        let mut buf = vec![0f32; 2048];
        let mut out = Vec::new();
        let mut until_on = |s: &mut Stage, more: usize| {
            let mut more = more;
            while !s.on || more > 0 {
                let n = next(s, &mut dec, &mut buf, 50.0);
                assert!(n > 0, "over already");
                out.extend_from_slice(&buf[..n * 2]);
                more = more.saturating_sub(s.on as usize);
            }
        };
        until_on(&mut s, 5);
        // (The stand-in's first stem is Spleeter's vocals.)
        s.set_model(Model::Spleeter, Levels::without(Stem::Vocals.bit()), true)
            .unwrap();
        assert!(!s.on);
        until_on(&mut s, 5);
        let (gone, back) = smooth(&out, 0);
        assert!(gone.is_some());
        assert_eq!(back, 1);
        assert!(out[out.len() - 2].abs() < 3e-4);
    }

    #[test]
    fn faders_change_how_loud_each_is() {
        let _one = alone(5);
        let mut dec = tone(60.0);
        let mut levels = Levels::default();
        levels.set(Stem::Drums, 12);
        let mut s = Stage::new(&dec, M, levels, 0, true).unwrap();
        let mut buf = vec![0f32; 2048];
        let mut at = 0;
        while !s.on {
            at += next(&mut s, &mut dec, &mut buf, 50.0) as u64;
        }
        let mut check = |s: &mut Stage, l: f32, r: f32| {
            for _ in 0..8 {
                at += next(s, &mut dec, &mut buf, 0.0) as u64;
            }
            let x = left(at - 1);
            assert!(
                (buf[2046] / x - l).abs() < 5e-3,
                "{} not {l}",
                buf[2046] / x
            );
            assert!(
                (buf[2047] / -x - r).abs() < 5e-3,
                "{} not {r}",
                buf[2047] / -x
            );
        };
        check(&mut s, 3.981, 1.0);
        levels.set(Stem::Drums, -6);
        levels.set(Stem::Bass, 3);
        assert!(s.set_levels(levels));
        check(&mut s, 0.501, 1.413);
        levels.set(Stem::Drums, crate::stems::SILENT);
        levels.muted = Stem::Bass.bit();
        assert!(s.set_levels(levels));
        check(&mut s, 0.0, 0.0);
    }

    #[test]
    fn mixes_as_few_stems_as_it_can() {
        let mut out = Vec::new();
        let mut l = Levels::default();
        assert_eq!((gains(M, &l, &mut out), &out[..]), (1.0, &[0.0; 4][..]));
        l.set(Stem::Bass, -60);
        assert_eq!(gains(M, &l, &mut out), 1.0);
        assert_eq!(out, [0.0, -1.0, 0.0, 0.0]);
        // Only one of them left.
        let l = Levels::without(!Stem::Vocals.bit());
        assert_eq!(gains(M, &l, &mut out), 0.0);
        assert_eq!(out, [0.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn seeks_within_what_it_holds_and_outside() {
        let _one = alone(2);
        let mut dec = tone(100.0);
        let mut s = Stage::new(&dec, M, DRUMLESS, 0, false).unwrap();
        let mut buf = vec![0f32; 2048];
        for _ in 0..400 {
            next(&mut s, &mut dec, &mut buf, 50.0);
        }
        assert!(s.on);
        // The place asked for, without what is muted at once if `held`, or
        // else before long.
        let check = |s: &mut Stage, dec: &mut Tone, ms: u64, held: bool| {
            let mut buf = vec![0f32; 2048];
            let mut at = ms * RATE as u64 / 1000;
            for _ in 0..2 {
                at += next(s, dec, &mut buf, 0.0) as u64;
            }
            assert_eq!(s.on, held);
            assert_eq!(next(s, dec, &mut buf, 0.0), 1024);
            assert!((buf[1] + left(at)).abs() < 3e-4);
            at += 1024;
            while !s.on || buf[0].abs() > 3e-4 {
                assert_eq!(next(s, dec, &mut buf, 50.0), 1024, "never ready");
                assert!((buf[1] + left(at)).abs() < 3e-4);
                at += 1024;
            }
        };
        let near = s.ready_start * 1000 / RATE as u64 + 500;
        assert!(s.seek(near));
        check(&mut s, &mut dec, near, true);
        assert!(!s.seek(80_000));
        dec.seek(80_000).unwrap();
        s.sought(80_000);
        check(&mut s, &mut dec, 80_000, false);
        assert!(!s.seek(1000));
        // To the very end: over.
        dec.seek(100_000).unwrap();
        s.sought(100_000);
        assert_eq!(next(&mut s, &mut dec, &mut buf, 0.0), 0);
    }

    /// Pumps it, without reading, until there is nothing left to do.
    fn settle(s: &mut Stage, dec: &mut Tone) {
        let mut quiet = 0;
        while quiet < 20 {
            s.pump(dec, true);
            quiet = if s.busy { 0 } else { quiet + 1 };
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn made() -> u32 {
        net::fake::MADE.load(Ordering::Relaxed)
    }

    #[test]
    fn paused_a_recording_is_all_made_and_then_kept() {
        let _one = alone(1);
        let mut dec = tone(100.0);
        let mut s = Stage::new(&dec, M, DRUMLESS, 0, false).unwrap();
        s.keep_all();
        s.set_paused(true);
        while s.held() {
            s.pump(&mut dec, true);
        }
        let mut buf = vec![0f32; 2048];
        assert_eq!(s.read(&mut dec, &mut buf), Step::Frames(1024));
        s.pump(&mut dec, true);
        assert!(matches!(crate::stems::status(), Status::Ahead(1..=99)));
        settle(&mut s, &mut dec);
        assert_eq!(crate::stems::status(), Status::On);
        assert!(s.all_ready());
        // Played through, again from the start, and from the middle: nothing
        // more is separated, and nothing of the original is heard.
        s.set_paused(false);
        let before = made();
        for ms in [0, 0, 50_000] {
            assert!(s.seek(ms));
            let out = all(&mut s, &mut dec, 0.0);
            let from = ms * RATE as u64 / 1000;
            assert_eq!(out.len() as u64 / 2, dec.end - from);
            let late = &out[out.len().min(2 * 2048)..];
            for (i, f) in late.as_chunks::<2>().0.iter().enumerate() {
                let at = from + 2048 + i as u64;
                assert!(f[0].abs() < 3e-4 && (f[1] + left(at)).abs() < 3e-4);
            }
        }
        assert_eq!(made(), before);
    }

    #[test]
    fn what_was_passed_over_is_made_the_next_time_and_joined() {
        let _one = alone(20);
        let mut dec = tone(60.0);
        let mut s = Stage::new(&dec, M, DRUMLESS, 0, true).unwrap();
        s.keep_all();
        let mut buf = vec![0f32; 2048];
        // Its speed known, the stems start further on.
        s.rate = 2.0;
        s.start_run(false);
        let start = s.ready_start;
        assert!(start > RATE as u64);
        while !s.on {
            assert!(next(&mut s, &mut dec, &mut buf, 50.0) > 0);
        }
        s.set_paused(true);
        settle(&mut s, &mut dec);
        s.set_paused(false);
        assert!(s.seek(0));
        assert_eq!((s.ready_start, s.kept.len()), (0, 1));
        let before = made();
        settle(&mut s, &mut dec);
        assert!(s.kept.is_empty() && s.all_ready());
        assert!(made() - before <= (start / s.hop as u64) as u32 + 1);
        let out = all(&mut s, &mut dec, 0.0);
        assert_eq!(out.len() as u64 / 2, dec.end);
        // (Over the join too. It was faded out before the seek.)
        for (i, f) in out.as_chunks::<2>().0.iter().enumerate().skip(2048) {
            assert!(f[0].abs() < 3e-4 && (f[1] + left(i as u64)).abs() < 3e-4);
        }
    }

    /// With the models downloaded: `CHIPPY_REAL_STEMS=1 cargo test --release
    /// -p chippy-engine unobtrusive -- --ignored --nocapture`.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs the models"]
    fn real_ones_are_unobtrusive() {
        let _one = alone(0);
        let sound = super::super::probe::sound(30 * RATE as usize);
        let mut dec = tone(30.0);
        let mut s = Stage::new(&dec, M, DRUMLESS, 0, false).unwrap();
        s.keep_all();
        s.set_paused(true);
        s.mix.extend(&sound);
        s.ended = true;
        let began = Instant::now();
        let mut policies = std::collections::BTreeMap::new();
        while !s.all_ready() && !s.failed {
            s.pump(&mut dec, true);
            for t in std::fs::read_dir("/proc/self/task").unwrap().flatten() {
                let read = |f: &str| std::fs::read_to_string(t.path().join(f));
                let (Ok(name), Ok(stat)) = (read("comm"), read("stat")) else {
                    continue;
                };
                // (Field 41 is the policy: 5 for SCHED_IDLE.)
                let after = stat.rsplit(')').next().unwrap();
                let policy = after.split_whitespace().nth(38).unwrap().to_string();
                if name.starts_with("separate") {
                    policies.insert(t.file_name(), (name.trim().to_string(), policy));
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        println!(
            "{:.1?}, {:.2} times as fast: {policies:?}",
            began.elapsed(),
            s.rate
        );
        assert!(!s.failed);
        assert!(policies.values().all(|(_, p)| p == "5"));
        assert!(policies.values().any(|(n, _)| n == "separate-net"));
    }

    #[test]
    fn a_slow_one_starts_far_enough_on() {
        let _one = alone(0);
        let dec = tone(200.0);
        let mut s = Stage::new(&dec, M, DRUMLESS, 0, true).unwrap();
        // Half as fast as it plays: a little past the middle, where half of
        // what is left will be ready.
        s.rate = 0.5;
        let lead = s.lead() / SECOND;
        assert!((100.0..140.0).contains(&lead), "{lead}");
        s.start_run(false);
        assert_eq!(s.wait().unwrap() as u32, lead as u32);
        // Quick: only while the next stretch comes.
        s.rate = 5.0;
        assert!(s.need() < 3.0 * SECOND);
        assert!(s.lead() < 2.0 * SECOND);
        // Played twice as fast, it needs twice that.
        let (need, lead) = (s.need(), s.lead());
        crate::stems::set_speed(2.0);
        assert!((s.need() / need - 2.0).abs() < 0.01);
        assert!((s.lead() / lead - 2.0).abs() < 0.01);
        crate::stems::set_speed(1.0);
        // Hours at a crawl: no more is held than there is room for.
        s.rate = 0.3;
        s.duration_ms = Some(10_000_000);
        assert!(s.lead() < LEAD_MOST * 1.3);
    }

    #[test]
    fn a_failure_plays_the_original() {
        let _one = alone(0);
        net::fake::FAILS.store(true, Ordering::Relaxed);
        let mut dec = tone(12.0);
        let mut s = Stage::new(&dec, M, DRUMLESS, 0, false).unwrap();
        let out = all(&mut s, &mut dec, 50.0);
        assert_eq!(out.len() as u64 / 2, dec.end);
        assert_eq!(out[1000 * 2], left(1000));
        assert!(matches!(crate::stems::status(), Status::Failed(_)));
    }

    #[test]
    fn another_rate_is_resampled() {
        let _one = alone(0);
        let mut dec = tone(15.0);
        dec.rate = 48_000;
        let mut s = Stage::new(&dec, M, DRUMLESS, 0, false).unwrap();
        let out = all(&mut s, &mut dec, 0.0);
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
