//! Playing a log of chip register writes (S98, VGM) on a [`Board`]: the
//! writes are made at their time, looping back to the log's loop point.

use anyhow::Result;
use std::os::raw::c_int;
use std::sync::Arc;

use super::timed::Engine;
use super::ymchips::Board;
use super::DecodeOptions;

/// One step of a log.
pub enum Op {
    Write {
        chip: usize,
        port: u32,
        reg: u8,
        val: u8,
    },
    /// Copies `len` bytes of the log from `start` into a chip's memory.
    Memory {
        chip: usize,
        access: c_int,
        offset: u32,
        start: usize,
        len: usize,
    },
    Wait(u64),
    End,
}

/// A log format.
pub trait Log: Send {
    /// Seconds per tick, as (numerator, denominator).
    fn tick(&self) -> (u64, u64);
    /// Where the log starts.
    fn start(&self) -> usize;
    /// Where it loops back to, if it does.
    fn loop_start(&self) -> Option<usize>;
    /// Reads the step at `*pos`, moving past it.
    fn next(&mut self, d: &[u8], pos: &mut usize) -> Op;
    /// Forgets any state kept between steps.
    fn restart(&mut self) {}
}

/// How long the song plays and fades: the intro, then the loop `loops`
/// times, then a fade; a song without a loop plays to its end.
pub fn lengths<L: Log>(log: &mut L, d: &[u8], opts: &DecodeOptions) -> (u64, u64) {
    let (mut pos, mut ticks, mut intro) = (log.start(), 0u64, None);
    let looped = log.loop_start();
    loop {
        if intro.is_none() && looped.is_some_and(|l| pos >= l) {
            intro = Some(ticks);
        }
        match log.next(d, &mut pos) {
            Op::Wait(n) => ticks = ticks.saturating_add(n),
            Op::End => break,
            _ => {}
        }
    }
    log.restart();
    let (num, den) = log.tick();
    let ms = |t: f64| (t * 1000.0 * num as f64 / den as f64) as u64;
    match intro {
        Some(intro) if ticks > intro => {
            let loops = opts.loops.max(1.0);
            (
                ms(intro as f64 + (ticks - intro) as f64 * loops),
                opts.fade_ms,
            )
        }
        _ => (ms(ticks as f64), 0),
    }
}

pub struct LogEngine<L: Log> {
    data: Arc<Vec<u8>>,
    pub(crate) log: L,
    board: Board,
    pos: usize,
    /// Output frames until the next step of the log, 32.32 fixed point.
    wait: u64,
    /// Output frames per tick, 32.32 fixed point.
    tick: u64,
    ended: bool,
    /// Whether time has passed since the log last looped.
    waited: bool,
}

impl<L: Log> LogEngine<L> {
    pub fn new(data: Arc<Vec<u8>>, log: L, board: Board) -> LogEngine<L> {
        let (num, den) = log.tick();
        let tick = (((board.rate() as u128) << 32) * num as u128 / den.max(1) as u128) as u64;
        LogEngine {
            pos: log.start(),
            data,
            log,
            board,
            wait: 0,
            tick,
            ended: false,
            waited: false,
        }
    }

    /// Runs the log up to its next wait.
    fn step(&mut self) {
        while self.wait < 1 << 32 && !self.ended {
            match self.log.next(&self.data, &mut self.pos) {
                Op::Write {
                    chip,
                    port,
                    reg,
                    val,
                } => self.board.write(chip, port, reg, val),
                Op::Memory {
                    chip,
                    access,
                    offset,
                    start,
                    len,
                } => {
                    if let Some(bytes) = self.data.get(start..start + len) {
                        self.board.set_memory(chip, access, offset, bytes);
                    }
                }
                Op::Wait(n) => {
                    self.wait = self.wait.saturating_add(self.tick.saturating_mul(n));
                    self.waited |= n > 0;
                }
                Op::End => match self.log.loop_start() {
                    Some(l) if self.waited => {
                        self.pos = l;
                        self.waited = false;
                    }
                    // A loop with no wait in it would spin forever.
                    _ => self.ended = true,
                },
            }
        }
    }
}

impl<L: Log> Engine for LogEngine<L> {
    fn rate(&self) -> u32 {
        self.board.rate()
    }
    fn render(&mut self, out: &mut [i16]) -> Result<()> {
        let mut done = 0;
        while done < out.len() {
            self.step();
            let frames = if self.ended {
                (out.len() - done) / 2
            } else {
                ((self.wait >> 32) as usize).min((out.len() - done) / 2)
            };
            self.board.render(&mut out[done..done + frames * 2]);
            if !self.ended {
                self.wait -= (frames as u64) << 32;
            }
            done += frames * 2;
        }
        Ok(())
    }
    fn restart(&mut self) -> Result<()> {
        self.board.reset();
        self.log.restart();
        self.pos = self.log.start();
        self.wait = 0;
        self.ended = false;
        self.waited = false;
        Ok(())
    }
}
