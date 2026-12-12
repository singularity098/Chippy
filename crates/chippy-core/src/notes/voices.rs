//! Which of the sound chip's voices each part of a transcription comes
//! from, for muting parts as the chip plays them (not only in MIDI mode):
//! the player silences a voice when every part it plays is muted (see
//! [`crate::Decoder::set_muted_voices`]).
//!
//! The voices are numbered as the emulator playing the file numbers them:
//! Game Music Emu's for NSF, SPC, GBS, VGM and GYM (the SN76489 and
//! YM2612), HES, AY, KSS (the AY and SCC) and SAP; libxmp's channels for
//! tracker modules; libsidplayfp's voices for SID tunes. A part found
//! across voices (the drums a module or SPC plays on any channel, the AY's
//! noise) is on none: it goes quiet with the voices it plays on.

use super::Transcription;
use crate::vfs::Location;

/// Which voices a part with a name is on.
type NameMap = Box<dyn Fn(&str) -> u64>;

/// For each part of a transcription, the voices it is played on (a bit
/// each); and every voice the file can play.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Voices {
    pub parts: Vec<u64>,
    pub all: u64,
    /// SPC: the drums go quiet by their samples instead, voice by voice
    /// (see [`muted_samples`]).
    pub samples: Option<DrumSamples>,
}

/// The drum part of an SPC, and the samples that are drums: the S-DSP
/// plays them on any voice, between the other parts' notes, so they are
/// muted by sample number wherever they play.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DrumSamples {
    /// The drum part's index among the parts.
    pub part: usize,
    /// A bit per sample number (SRCN), bit 256 for the noise.
    pub bits: [u64; 5],
}

impl DrumSamples {
    fn has(&self, n: usize) -> bool {
        self.bits[n / 64] >> (n % 64) & 1 != 0
    }
}

/// Whether the parts of a file with this name can be muted as the chip
/// plays them.
pub fn supported(name: &str) -> bool {
    let ext = crate::formats::extension(name);
    matches!(
        ext.as_str(),
        "nsf" | "nsfe" | "spc" | "gbs" | "vgm" | "vgz" | "gym" | "hes" | "ay" | "kss" | "sap"
    ) || crate::formats::MODULES.contains(&ext.as_str())
        || crate::formats::SID.contains(&ext.as_str())
}

/// The voices of `t`'s parts, as the file `loc` plays them; None if they
/// can't be told apart for it.
pub fn of(loc: &Location, t: &Transcription) -> Option<Voices> {
    let name = loc.name();
    if !supported(&name) {
        return None;
    }
    let ext = crate::formats::extension(&name);
    // Only as the emulators named above play them (a VGM of other chips
    // goes to Chippy's own, an AdLib S3M to AdPlug).
    use crate::formats::Codec;
    let want = if crate::formats::MODULES.contains(&ext.as_str()) {
        Codec::Module
    } else if crate::formats::SID.contains(&ext.as_str()) {
        Codec::Sid
    } else {
        Codec::Gme
    };
    if crate::decode::codec_for(loc) != Some(want) {
        return None;
    }
    let names: Vec<&str> = t.parts.iter().map(|p| p.name.as_str()).collect();
    let (count, map): (u32, NameMap) = match ext.as_str() {
        "nsf" | "nsfe" => {
            let flags = super::nesx::flags(&loc.read().ok()?);
            let (count, f) = nes(flags);
            (count, Box::new(f))
        }
        "spc" => (8, Box::new(|n| numbered(n, "Voice ", 8))),
        "gbs" => (
            4,
            Box::new(|n| match n {
                "Pulse 1" => 1,
                "Pulse 2" => 1 << 1,
                "Wave" => 1 << 2,
                "Drums (noise)" => 1 << 3,
                _ => 0,
            }),
        ),
        "vgm" | "vgz" | "gym" => {
            let fm = ext == "gym" || vgm_fm(loc)?;
            if fm {
                // FM 1-6, the DAC, and the PSG as one voice.
                (
                    8,
                    Box::new(|n| match n {
                        "Drums (DAC)" => 1 << 6,
                        "Drums (PSG noise)" => 1 << 7,
                        n if n.starts_with("PSG ") => 1 << 7,
                        n => numbered(n, "FM ", 6),
                    }),
                )
            } else {
                (
                    4,
                    Box::new(|n| match n {
                        "Drums (PSG noise)" => 1 << 3,
                        n => numbered(n, "PSG ", 3),
                    }),
                )
            }
        }
        // The noise is on channels 5 and 6.
        "hes" => (
            6,
            Box::new(|n| match n {
                "Drums (noise)" => 0b11_0000,
                n => numbered(n, "Wave ", 6),
            }),
        ),
        "ay" => (4, Box::new(ay)),
        "kss" => (
            8,
            Box::new(|n| match n {
                n if n.starts_with("SCC ") => numbered(n, "SCC ", 5) << 3,
                n => ay(n),
            }),
        ),
        "sap" => (
            8,
            Box::new(|n| match n.strip_prefix("POKEY 2 ") {
                Some(_) => numbered(n, "POKEY 2 ", 4) << 4,
                None => numbered(n, "POKEY ", 4),
            }),
        ),
        e if crate::formats::SID.contains(&e) => {
            let chips = names
                .iter()
                .filter_map(|n| n.strip_prefix("SID "))
                .filter_map(|n| n.split(' ').next()?.parse::<u32>().ok())
                .max()
                .unwrap_or(1);
            (chips * 3, Box::new(sid))
        }
        // A module: libxmp's channels, up to 64.
        _ => (64, Box::new(|n| numbered(n, "Channel ", 64))),
    };
    let all = if count >= 64 {
        u64::MAX
    } else {
        (1u64 << count) - 1
    };
    let samples = (ext == "spc").then(|| spc_drums(t)).flatten();
    Some(Voices {
        parts: names.iter().map(|n| map(n) & all).collect(),
        all,
        samples,
    })
}

/// An SPC's drum part and its samples: the unpitched ones, and the noise.
fn spc_drums(t: &Transcription) -> Option<DrumSamples> {
    let part = t.parts.iter().position(|p| p.drums)?;
    let mut bits = [0u64; 5];
    bits[4] |= 1; // The noise (256).
    for s in t.samples.iter().filter(|s| s.drum_key.is_some()) {
        let n = s.srcn as usize;
        bits[n / 64] |= 1 << (n % 64);
    }
    Some(DrumSamples { part, bits })
}

/// The SPC's muted samples, voice by voice, for
/// [`crate::Decoder::set_muted_samples`] (empty when nothing is muted, or
/// the file isn't an SPC): the drum samples on every voice when the drums
/// are muted (or left out of a solo); every other sample on the voices
/// [`muted`] silences.
pub fn muted_samples(v: &Voices, heard: impl Fn(usize) -> bool, soloing: bool) -> Vec<u8> {
    let Some(d) = &v.samples else {
        return Vec::new();
    };
    let voices = muted(v, &heard, soloing);
    let drums_off = !heard(d.part);
    if voices == 0 && !drums_off {
        return Vec::new();
    }
    let mut table = vec![0u8; 8 * 33];
    for voice in 0..8 {
        let voice_off = voices >> voice & 1 != 0;
        for n in 0..=256 {
            let off = if d.has(n) { drums_off } else { voice_off };
            if off {
                table[voice * 33 + n / 8] |= 1 << (n % 8);
            }
        }
    }
    table
}

/// "Voice 3 · Strings" with `prefix` "Voice ": voice 3's bit (bit 2), if
/// it is one of the first `max`.
fn numbered(name: &str, prefix: &str, max: u32) -> u64 {
    let Some(rest) = name.strip_prefix(prefix) else {
        return 0;
    };
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    let after = &rest[digits.len()..];
    if !(after.is_empty() || after.starts_with(' ')) {
        return 0;
    }
    match digits.parse::<u32>() {
        Ok(n) if (1..=max).contains(&n) => 1 << (n - 1),
        _ => 0,
    }
}

/// The AY's tone channels, "AY A" to "AY C" (its noise is mixed into them).
fn ay(name: &str) -> u64 {
    match name {
        "AY A" => 1,
        "AY B" => 1 << 1,
        "AY C" => 1 << 2,
        _ => 0,
    }
}

/// "Voice 2" (one SID), or "SID 2 voice 3".
fn sid(name: &str) -> u64 {
    if let Some(rest) = name.strip_prefix("SID ") {
        let mut words = rest.split(' ');
        let chip = words.next().and_then(|w| w.parse::<u32>().ok());
        let voice = words.nth(1).and_then(|w| w.parse::<u32>().ok());
        return match (chip, voice) {
            (Some(c @ 1..=3), Some(v @ 1..=3)) => 1 << ((c - 1) * 3 + v - 1),
            _ => 0,
        };
    }
    numbered(name, "Voice ", 3)
}

/// The NES's voices as Game Music Emu orders them: the APU's five, then
/// each expansion the tune uses, in its order (VRC6 with its saw first,
/// Namco 163, Sunsoft 5B, FDS, MMC5, VRC7).
fn nes(chips: u8) -> (u32, impl Fn(&str) -> u64) {
    use super::nesx::{FDS, MMC5, N163, S5B, VRC6, VRC7};
    let mut at = 5u32;
    let mut take = |flag: u8, n: u32| {
        (chips & flag != 0).then(|| {
            at += n;
            at - n
        })
    };
    let vrc6 = take(VRC6, 3);
    let n163 = take(N163, 8);
    let s5b = take(S5B, 3);
    let fds = take(FDS, 1);
    let mmc5 = take(MMC5, 3);
    let vrc7 = take(VRC7, 6);
    let bit = |base: Option<u32>, i: u32| base.map_or(0, |b| 1u64 << (b + i));
    let map = move |n: &str| match n {
        "Pulse 1" => 1,
        "Pulse 2" => 1 << 1,
        "Triangle" => 1 << 2,
        "Drums (noise, samples)" => 0b11 << 3,
        "VRC6 Saw" => bit(vrc6, 0),
        "VRC6 Pulse 1" => bit(vrc6, 1),
        "VRC6 Pulse 2" => bit(vrc6, 2),
        "5B A" => bit(s5b, 0),
        "5B B" => bit(s5b, 1),
        "5B C" => bit(s5b, 2),
        "FDS Wave" => bit(fds, 0),
        "MMC5 Pulse 1" => bit(mmc5, 0),
        "MMC5 Pulse 2" => bit(mmc5, 1),
        n => {
            let b = numbered(n, "N163 ", 8);
            if b != 0 {
                return n163.map_or(0, |base| b << base);
            }
            let b = numbered(n, "VRC7 ", 6);
            vrc7.map_or(0, |base| b << base)
        }
    };
    (at, map)
}

/// Whether a VGM (to be played by Game Music Emu) has its YM2612: its
/// voices are then the FM's, the DAC and the PSG as one. None if it has
/// a YM2413 instead, whose voices Game Music Emu numbers differently.
fn vgm_fm(loc: &Location) -> Option<bool> {
    let d = crate::decode::gme::load(loc).ok()?;
    let u32_at = |o: usize| {
        d.get(o..o + 4)
            .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    if !d.starts_with(b"Vgm ") {
        return None;
    }
    if u32_at(0x10) != 0 {
        return None;
    }
    let version = u32_at(0x08);
    Some(version >= 0x110 && u32_at(0x2C) != 0)
}

/// The voices to silence: each voice whose parts are all muted (`heard`
/// false for each); with nothing heard on a voice no part claims, those
/// too when something is soloed (`soloing`).
pub fn muted(v: &Voices, heard: impl Fn(usize) -> bool, soloing: bool) -> u64 {
    let mut used = 0u64;
    let mut on = 0u64;
    for (i, &bits) in v.parts.iter().enumerate() {
        used |= bits;
        if heard(i) {
            on |= bits;
        }
    }
    let mut off = used & !on;
    if soloing {
        off |= v.all & !used;
    }
    off
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_numbered_names() {
        assert_eq!(numbered("Voice 3 · Strings", "Voice ", 8), 1 << 2);
        assert_eq!(numbered("Voice 9", "Voice ", 8), 0);
        assert_eq!(numbered("Channel 12", "Channel ", 64), 1 << 11);
        assert_eq!(numbered("Channel 1x", "Channel ", 64), 0);
        assert_eq!(numbered("PSG 2", "FM ", 6), 0);
        assert_eq!(sid("SID 2 voice 3"), 1 << 5);
        assert_eq!(sid("Voice 1"), 1);
        assert_eq!(ay("AY B"), 2);
    }

    #[test]
    fn orders_the_nes_expansions_as_gme_does() {
        use super::super::nesx::*;
        let (count, f) = nes(VRC6 | FDS);
        assert_eq!(count, 9);
        assert_eq!(f("VRC6 Saw"), 1 << 5);
        assert_eq!(f("VRC6 Pulse 2"), 1 << 7);
        assert_eq!(f("FDS Wave"), 1 << 8);
        assert_eq!(f("MMC5 Pulse 1"), 0);
        assert_eq!(f("Drums (noise, samples)"), 0b11000);
        let (count, f) = nes(N163 | VRC7);
        assert_eq!(count, 19);
        assert_eq!(f("N163 2"), 1 << 6);
        assert_eq!(f("VRC7 1"), 1 << 13);
    }

    #[test]
    fn silences_voices_whose_parts_are_all_muted() {
        // Two parts on voice 0, one on voice 1, one on none; three voices.
        let v = Voices {
            parts: vec![1, 1, 2, 0],
            all: 0b111,
            samples: None,
        };
        assert_eq!(muted(&v, |i| i != 0, false), 0);
        assert_eq!(muted(&v, |i| i > 1, false), 1);
        assert_eq!(muted(&v, |i| i == 2, true), 0b101);
        assert_eq!(muted(&v, |_| true, false), 0);
    }

    #[test]
    fn mutes_an_spcs_drums_by_their_samples() {
        // Voice parts on voices 1 and 2, drums (sample 5, and the noise).
        let mut bits = [0u64; 5];
        bits[0] = 1 << 5;
        bits[4] = 1;
        let v = Voices {
            parts: vec![1, 2, 0],
            all: 0xFF,
            samples: Some(DrumSamples { part: 2, bits }),
        };
        let off = |t: &[u8], voice: usize, n: usize| t[voice * 33 + n / 8] >> (n % 8) & 1 != 0;
        assert!(muted_samples(&v, |_| true, false).is_empty());
        // Drums muted: their samples on every voice, nothing else.
        let t = muted_samples(&v, |i| i != 2, false);
        for voice in 0..8 {
            assert!(off(&t, voice, 5) && off(&t, voice, 256));
            assert!(!off(&t, voice, 4));
        }
        // Drums soloed: every other sample, on every voice.
        let t = muted_samples(&v, |i| i == 2, true);
        for voice in 0..8 {
            assert!(!off(&t, voice, 5) && !off(&t, voice, 256));
            assert!(off(&t, voice, 4) && off(&t, voice, 200));
        }
        // Voice 2's part muted: voice 2's pitched samples only.
        let t = muted_samples(&v, |i| i != 1, false);
        assert!(off(&t, 1, 4) && !off(&t, 1, 5) && !off(&t, 0, 4));
    }

    #[test]
    fn maps_every_part_of_an_nsf_and_a_vgm() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        for (path, all) in [
            ("third_party/game-music-emu/test.nsf", 0b11111),
            ("third_party/game-music-emu/test.vgz", 0xFF),
        ] {
            let loc = Location::Fs(root.join(path));
            let t = super::super::transcribe(&loc, None, Some(20_000)).unwrap();
            assert!(!t.parts.is_empty());
            let v = of(&loc, &t).unwrap();
            assert_eq!(v.all, all, "{path}");
            for (p, bits) in t.parts.iter().zip(&v.parts) {
                assert_ne!(*bits, 0, "{path}: {}", p.name);
            }
        }
    }

    #[test]
    fn maps_a_modules_channels() {
        let src = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../third_party/libxmp/test-dev/data/Gaffeltruck.mod");
        let loc = Location::Fs(src);
        let t = super::super::transcribe(&loc, None, Some(20_000)).unwrap();
        let v = of(&loc, &t).unwrap();
        for (p, bits) in t.parts.iter().zip(&v.parts) {
            if p.name.starts_with("Channel ") {
                assert_eq!(bits.count_ones(), 1, "{}", p.name);
            } else {
                assert_eq!(*bits, 0, "{}", p.name);
            }
        }
        assert_ne!(v.all, 0);
    }
}

#[cfg(test)]
mod playing {
    use super::*;
    use crate::{open_decoder, DecodeOptions, TrackRef};

    /// The loudness of `track` from 0.6 to 2.1 seconds, with `voices`
    /// muted from 0.5 s.
    fn energy(src: &std::path::Path, voices: u64) -> f64 {
        let track = TrackRef::file(Location::Fs(src.to_path_buf()));
        let mut d = open_decoder(&track, &DecodeOptions::default())
            .unwrap_or_else(|e| panic!("{}: {e:#}", src.display()));
        let mut buf = vec![0f32; 4800];
        for _ in 0..5 {
            d.read(&mut buf).unwrap();
        }
        d.set_muted_voices(voices);
        // (Game Music Emu's FM holds a tenth of a second.)
        d.read(&mut buf).unwrap();
        let mut sum = 0.0;
        for _ in 0..15 {
            let n = d.read(&mut buf).unwrap();
            // (Without any offset, which isn't heard: a SID's, say.)
            let b = &buf[..n * 2];
            let mean = b.iter().map(|&x| x as f64).sum::<f64>() / b.len().max(1) as f64;
            sum += b.iter().map(|&x| (x as f64 - mean).powi(2)).sum::<f64>();
        }
        sum
    }

    /// A SID tune holding a sawtooth on voice 1 and a pulse on voice 2.
    /// (reSIDfp mutes a voice at its next waveform write, so the play
    /// routine writes them every frame.)
    fn psid() -> Vec<u8> {
        let mut h = vec![0u8; 0x7C];
        h[..4].copy_from_slice(b"PSID");
        h[5] = 2; // version
        h[7] = 0x7C; // data offset
        h[0x0A..0x0C].copy_from_slice(&[0x10, 0x00]); // init $1000
        h[0x0C..0x0E].copy_from_slice(&[0x10, 0x40]); // play $1040
        h[0x0F] = 1; // songs
        h[0x11] = 1; // start song
        let mut code = vec![0x00, 0x10]; // loaded at $1000
        let mut poke = |addr: u16, v: u8| {
            code.extend([0xA9, v, 0x8D, addr as u8, (addr >> 8) as u8]);
        };
        poke(0xD418, 0x0F);
        for (base, wave) in [(0xD400u16, 0x21u8), (0xD407, 0x41)] {
            poke(base + 1, 0x10);
            poke(base + 3, 0x08);
            poke(base + 6, 0xF0);
            poke(base + 4, wave);
        }
        code.push(0x60);
        code.resize(2 + 0x40, 0xEA);
        // play: the waveforms written again, as a tune does on its notes.
        code.extend([
            0xA9, 0x21, 0x8D, 0x04, 0xD4, 0xA9, 0x41, 0x8D, 0x0B, 0xD4, 0x60,
        ]);
        h.extend(code);
        h
    }

    #[test]
    fn silences_the_voices_as_the_chip_plays() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let dir = tempfile::tempdir().unwrap();
        let sid = dir.path().join("tune.sid");
        std::fs::write(&sid, psid()).unwrap();
        for src in [
            root.join("third_party/game-music-emu/test.nsf"),
            root.join("third_party/game-music-emu/test.vgz"),
            root.join("third_party/libxmp/test-dev/data/Gaffeltruck.mod"),
            sid,
        ] {
            let all = energy(&src, 0);
            assert!(all > 0.0, "{} is silent", src.display());
            let none = energy(&src, u64::MAX);
            assert!(
                none < all * 0.01,
                "{}: {none} of {all} left with every voice muted",
                src.display()
            );
            // One voice off (one of the first that plays): quieter, not
            // silent.
            let one = (0..4)
                .map(|v| energy(&src, 1 << v))
                .find(|&e| e < all * 0.999)
                .unwrap_or(all);
            assert!(one < all && one > none, "{}: {one} of {all}", src.display());
        }
    }
}
