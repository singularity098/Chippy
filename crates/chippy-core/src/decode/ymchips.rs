//! The sound chips of register logs (S98, and VGMs Game Music Emu can't
//! play): Yamaha's FM chips through ymfm, and the SN76489, each running at
//! its own rate, resampled and mixed to stereo.

use anyhow::{bail, Result};
use std::os::raw::c_int;
use ymfm_sys as ffi;

use super::sgc::Psg;

/// A chip a log can name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// One of ymfm's (`ymfm_sys::YM2608`...).
    Ym(c_int),
    Sn76489,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Ym(ffi::YM2149) => "YM2149 (SSG)",
            Kind::Ym(ffi::YM2203) => "YM2203 (OPN)",
            Kind::Ym(ffi::YM2612) => "YM2612 (OPN2)",
            Kind::Ym(ffi::YM2608) => "YM2608 (OPNA)",
            Kind::Ym(ffi::YM2151) => "YM2151 (OPM)",
            Kind::Ym(ffi::YM2413) => "YM2413 (OPLL)",
            Kind::Ym(ffi::YM3526) => "YM3526 (OPL)",
            Kind::Ym(ffi::YM3812) => "YM3812 (OPL2)",
            Kind::Ym(ffi::YMF262) => "YMF262 (OPL3)",
            Kind::Ym(ffi::YM2610) => "YM2610 (OPNB)",
            Kind::Ym(ffi::YM2610B) => "YM2610B (OPNB)",
            Kind::Ym(ffi::Y8950) => "Y8950 (MSX-AUDIO)",
            Kind::Ym(_) => "Yamaha FM",
            Kind::Sn76489 => "SN76489",
        }
    }
}

enum Dev {
    Ym(*mut ffi::chippy_ymfm),
    Sn(Box<Psg>),
}

// The chip is only ever used by the board that owns it.
unsafe impl Send for Dev {}

impl Drop for Dev {
    fn drop(&mut self) {
        if let Dev::Ym(p) = self {
            unsafe { ffi::chippy_ymfm_free(*p) };
        }
    }
}

struct Slot {
    kind: Kind,
    dev: Dev,
    /// Native samples per output frame, 32.32 fixed point.
    step: u64,
    /// How far between `prev` and `cur` the next output frame falls.
    phase: u64,
    prev: [i32; 2],
    cur: [i32; 2],
    native: Vec<i32>,
    /// ROM the chip keeps across restarts (the YM2608's rhythm).
    rom: Option<std::sync::Arc<Vec<u8>>>,
}

impl Slot {
    /// Makes `n` native samples into `self.native` (stereo).
    fn generate(&mut self, n: usize) {
        self.native.resize(n * 2, 0);
        match &mut self.dev {
            Dev::Ym(p) => unsafe {
                ffi::chippy_ymfm_generate(*p, self.native.as_mut_ptr(), n as u32)
            },
            Dev::Sn(psg) => {
                for f in self.native.as_chunks_mut::<2>().0 {
                    let (l, r) = psg.step();
                    f[0] = (l * 16384.0) as i32;
                    f[1] = (r * 16384.0) as i32;
                }
            }
        }
    }
}

/// The chips of one song.
pub struct Board {
    rate: u32,
    slots: Vec<Slot>,
    mix: Vec<i32>,
}

impl Board {
    /// A board rendering at `rate` Hz.
    pub fn new(rate: u32) -> Board {
        Board {
            rate,
            slots: Vec::new(),
            mix: Vec::new(),
        }
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Adds a chip clocked at `clock` Hz; returns its index.
    pub fn add(&mut self, kind: Kind, clock: u32) -> Result<usize> {
        if clock == 0 {
            bail!("{} without a clock", kind.name());
        }
        let (dev, native) = match kind {
            Kind::Ym(t) => {
                let p = unsafe { ffi::chippy_ymfm_new(t, clock) };
                if p.is_null() {
                    bail!("unknown chip type {t}");
                }
                (Dev::Ym(p), unsafe { ffi::chippy_ymfm_rate(p) })
            }
            Kind::Sn76489 => (Dev::Sn(Box::new(Psg::new())), clock / 16),
        };
        if native == 0 {
            bail!("{} clocked too slowly", kind.name());
        }
        self.slots.push(Slot {
            kind,
            dev,
            step: ((native as u64) << 32) / self.rate as u64,
            phase: 0,
            prev: [0; 2],
            cur: [0; 2],
            native: Vec::new(),
            rom: None,
        });
        Ok(self.slots.len() - 1)
    }

    pub fn kinds(&self) -> impl Iterator<Item = Kind> + '_ {
        self.slots.iter().map(|s| s.kind)
    }

    /// Writes `data` to register `reg` of port `port` (bank) of chip `chip`.
    pub fn write(&mut self, chip: usize, port: u32, reg: u8, data: u8) {
        let Some(s) = self.slots.get_mut(chip) else {
            return;
        };
        match &mut s.dev {
            Dev::Ym(p) => unsafe { ffi::chippy_ymfm_write(*p, port, reg, data) },
            Dev::Sn(psg) => psg.write(data),
        }
    }

    /// Fills chip memory of class `access` (`ymfm_sys::ADPCM_A`...) from
    /// `offset`.
    pub fn set_memory(&mut self, chip: usize, access: c_int, offset: u32, data: &[u8]) {
        if let Some(Slot {
            dev: Dev::Ym(p), ..
        }) = self.slots.get_mut(chip)
        {
            unsafe { ffi::chippy_ymfm_set_memory(*p, access, offset, data.as_ptr(), data.len()) };
        }
    }

    /// Gives a chip a ROM that stays across [`Board::reset`].
    pub fn set_rom(&mut self, chip: usize, access: c_int, rom: std::sync::Arc<Vec<u8>>) {
        self.set_memory(chip, access, 0, &rom);
        if let Some(s) = self.slots.get_mut(chip) {
            s.rom = Some(rom);
        }
    }

    /// Every chip back to how it powers on.
    pub fn reset(&mut self) {
        for s in &mut self.slots {
            match &mut s.dev {
                Dev::Ym(p) => unsafe {
                    ffi::chippy_ymfm_reset(*p);
                    ffi::chippy_ymfm_clear_memory(*p, ffi::ADPCM_B);
                },
                Dev::Sn(psg) => **psg = Psg::new(),
            }
            s.phase = 0;
            s.prev = [0; 2];
            s.cur = [0; 2];
        }
    }

    /// Renders `out.len() / 2` stereo frames.
    pub fn render(&mut self, out: &mut [i16]) {
        let frames = out.len() / 2;
        self.mix.clear();
        self.mix.resize(frames * 2, 0);
        for s in &mut self.slots {
            // Exactly the native samples these frames step over.
            let end = s.phase + s.step * frames as u64;
            let n = (end >> 32) as usize;
            s.generate(n);
            let mut next = 0;
            for f in self.mix.as_chunks_mut::<2>().0 {
                s.phase += s.step;
                while s.phase >= 1 << 32 {
                    s.phase -= 1 << 32;
                    s.prev = s.cur;
                    s.cur = [s.native[next], s.native[next + 1]];
                    next += 2;
                }
                let t = (s.phase >> 16) as i64; // 0..65536
                for (c, o) in f.iter_mut().enumerate() {
                    let (a, b) = (s.prev[c] as i64, s.cur[c] as i64);
                    *o += (a + (((b - a) * t) >> 16)) as i32;
                }
            }
        }
        for (o, &m) in out.iter_mut().zip(&self.mix) {
            *o = m.clamp(-32768, 32767) as i16;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_opn_plays_a_tone() {
        let mut b = Board::new(44_100);
        let c = b.add(Kind::Ym(ffi::YM2203), 3_993_600).unwrap();
        // SSG channel A: tone period 284 (about 440 Hz at 3.9936 MHz),
        // only tone A on, full volume.
        for (r, v) in [(0x00, 0x1c), (0x01, 0x01), (0x07, 0x3e), (0x08, 0x0f)] {
            b.write(c, 0, r, v);
        }
        let mut out = vec![0i16; 44_100 * 2];
        b.render(&mut out);
        let f: Vec<f32> = out.iter().map(|&s| s as f32).collect();
        let hz = crate::decode::testing::pitch(&f, 44_100);
        assert!((hz - 440.0).abs() < 10.0, "{hz} Hz");
    }
}
