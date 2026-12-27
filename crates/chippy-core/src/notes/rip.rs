//! Ripping samples: the instrument and drum samples a tune plays, taken out
//! of the file as the sound chip holds them, to be saved as WAV files.
//!
//! The samples come from the same run of the tune that finds its notes
//! ([`super::transcribe`]): the chip's sample memory, read through what the
//! sound driver plays, so only samples the tune really uses come out (not
//! the leftovers a sample table often holds), each once.
//!
//! What is ripped is the sample itself, dry: not the chip's envelope,
//! filtering or echo. Each is saved at the rate the tune plays it at most
//! (its "native" rate, so it sounds as it does in the tune), or resampled
//! to a standard rate, with its loop and root note in a `smpl` chunk.

use anyhow::{bail, Context, Result};
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use super::{gm, key_name, SamplePcm};
use crate::vfs::Location;

/// A sample ripped from a tune.
#[derive(Clone, Debug)]
pub struct Ripped {
    /// What to call its file (no extension): "07 Drum - Acoustic Snare".
    pub name: String,
    /// It is unpitched: a drum, or a sound effect.
    pub drum: bool,
    /// Its sound, as the chip holds it.
    pub sound: Arc<SamplePcm>,
    /// The rate the tune plays it at most, Hz: its native rate.
    pub rate: f64,
    /// The key it sounds at when played at `rate` (fractional), if pitched.
    pub root_key: Option<f64>,
    /// The General MIDI drum it was taken for, if a drum.
    pub drum_key: Option<u8>,
    /// The General MIDI program it was taken for, if pitched.
    pub program: Option<u8>,
    /// How many notes play it.
    pub uses: usize,
    /// The envelope the tune plays it with, where the chip has one Chippy
    /// reads (the SNES's).
    pub adsr: Option<super::instrument::Adsr>,
}

/// The standard rates samples can be saved at, besides their native rate.
pub const RATES: [u32; 5] = [22_050, 32_000, 44_100, 48_000, 96_000];

/// Whether samples can be ripped from a file with this name: the formats
/// whose sound chips (or modules) play samples, and whose samples Chippy
/// reads. For VGM and GYM: the samples of the YM2612's DAC (Genesis), the
/// YM2610's ADPCM-A and ADPCM-B (Neo Geo), the YM2608's ADPCM (PC-98),
/// SegaPCM, the OKIM6295, the RF5C68 and RF5C164 (FM Towns, Sega CD) and
/// the NES APU's drums (DPCM, the noise channel, and PCM the program plays:
/// see [`super::nes`]).
pub fn supported(name: &str) -> bool {
    let ext = crate::formats::extension(name);
    let e = ext.as_str();
    matches!(
        e,
        "spc"
            | "nsf"
            | "nsfe"
            | "2sf"
            | "mini2sf"
            | "gsf"
            | "minigsf"
            | "gba"
            | "sdat"
            | "nds"
            | "vgm"
            | "vgz"
            | "gym"
    ) || super::PLAYSTATION.contains(&e)
        || crate::formats::MODULES.contains(&e)
}

/// The samples track `sub` of `loc` plays, each once, in the order the tune
/// (or its sample table) has them.
pub fn rip(loc: &Location, sub: Option<u32>) -> Result<Vec<Ripped>> {
    if !supported(&loc.name()) {
        bail!("samples can't be ripped from .{} files", loc.extension());
    }
    let t = super::transcribe(loc, sub, None)?;
    Ok(rip_transcribed(&t)?.0)
}

/// The samples of a tune already transcribed, as [`rip`] takes them; and
/// for each of `t.samples`, the one of them it is (`None` for those left
/// out: no sound, or too short).
pub fn rip_transcribed(t: &super::Transcription) -> Result<(Vec<Ripped>, Vec<Option<usize>>)> {
    let mut seen = std::collections::HashMap::new();
    let mut out = Vec::new();
    let mut which = Vec::with_capacity(t.samples.len());
    for s in &t.samples {
        let Some(sound) = &s.pcm else {
            which.push(None);
            continue;
        };
        let sound = trimmed(sound);
        if sound.pcm.len() < 16 || sound.rate <= 0.0 {
            which.push(None);
            continue;
        }
        // (A drum played at two rates is two drums: a snare, and a tom.)
        let id = (
            fingerprint(&sound),
            s.drum_key.map(|_| sound.rate.to_bits()),
        );
        if let Some(&i) = seen.get(&id) {
            which.push(Some(i));
            continue;
        }
        seen.insert(id, out.len());
        which.push(Some(out.len()));
        let rate = s.play_rate.filter(|&r| r > 0.0).unwrap_or(sound.rate);
        let root_key =
            s.hz.filter(|_| s.drum_key.is_none())
                .map(|hz| super::hz_to_key(hz * rate / sound.rate));
        let drum = root_key.is_none();
        let mut what = match (s.drum_key, s.program) {
            (Some(k), _) => gm::drum_name(k).to_string(),
            (None, Some(p)) => gm::program_name(p).to_string(),
            _ if drum => "Sound".to_string(),
            _ => "Instrument".to_string(),
        };
        if s.layered {
            what += " + noise";
        }
        let own = s.name.trim();
        let label = if own.is_empty() {
            what
        } else {
            format!("{own} ({what})")
        };
        let mut name = format!(
            "{:02} {} - {label}",
            out.len() + 1,
            if drum { "Drum" } else { "Instrument" }
        );
        if let Some(k) = root_key {
            name += &format!(" ({})", key_name(k.round().clamp(0.0, 127.0) as u8));
        }
        out.push(Ripped {
            name: safe_name(&name),
            drum,
            sound: Arc::new(sound),
            rate,
            root_key,
            drum_key: s.drum_key,
            program: s.program.filter(|_| !drum),
            uses: s.uses,
            adsr: s.adsr,
        });
    }
    if out.is_empty() {
        bail!("no samples found");
    }
    Ok((out, which))
}

/// A one-shot sample without the silence some end with (padding).
fn trimmed(s: &SamplePcm) -> SamplePcm {
    let mut s = s.clone();
    if s.loop_start.is_none() {
        let end = s
            .pcm
            .iter()
            .rposition(|x| x.abs() > 1.5 / 32768.0)
            .map_or(0, |i| i + 1);
        s.pcm.truncate(end);
    }
    s
}

/// A sample's sound, for telling samples apart.
fn fingerprint(s: &SamplePcm) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ s.loop_start.map_or(u64::MAX, |l| l as u64);
    for x in &s.pcm {
        h = (h ^ x.to_bits() as u64).wrapping_mul(0x100_0000_01b3);
    }
    h
}

/// A name made safe for a file.
fn safe_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    s.trim().trim_end_matches('.').chars().take(120).collect()
}

/// The sample as it would be saved at `rate` (None: its native rate): its
/// sound, its rate, and where its loop starts.
pub fn render(r: &Ripped, rate: Option<u32>) -> (Vec<f32>, u32, Option<usize>) {
    let native = (r.rate.round() as u32).max(1);
    let s = &r.sound;
    match rate {
        Some(to) if to != native => {
            let ratio = to as f64 / r.rate;
            let pcm = resample(&s.pcm, s.loop_start, r.rate, to as f64);
            let loop_start = s
                .loop_start
                .map(|l| ((l as f64 * ratio).round() as usize).min(pcm.len().saturating_sub(1)));
            (pcm, to, loop_start)
        }
        _ => (s.pcm.clone(), native, s.loop_start),
    }
}

/// Saves a ripped sample as a 16-bit mono WAV file at `rate` (None: its
/// native rate), with a `smpl` chunk: its root key (a drum's General MIDI
/// key) and its loop.
pub fn write_wav(path: &Path, r: &Ripped, rate: Option<u32>) -> Result<()> {
    let f = wav_bytes(r, rate);
    let mut file =
        std::fs::File::create(path).with_context(|| format!("creating {}", path.display()))?;
    file.write_all(&f)?;
    Ok(())
}

/// A ripped sample as [`write_wav`] saves it, in memory.
pub fn wav_bytes(r: &Ripped, rate: Option<u32>) -> Vec<u8> {
    let (pcm, rate, loop_start) = render(r, rate);
    sample_wav(r, &pcm, None, rate, loop_start)
}

/// A 16-bit WAV of `pcm` (with `right`, stereo) at `rate`, looping from
/// `loop_start` to its end, with `r`'s root key or drum key.
pub fn sample_wav(
    r: &Ripped,
    pcm: &[f32],
    right: Option<&[f32]>,
    rate: u32,
    loop_start: Option<usize>,
) -> Vec<u8> {
    let channels = 1 + right.is_some() as u16;
    let mut data = Vec::with_capacity(pcm.len() * 2 * channels as usize);
    let mut put = |x: f32| {
        data.extend_from_slice(&((x.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes())
    };
    for (i, &x) in pcm.iter().enumerate() {
        put(x);
        if let Some(right) = right {
            put(right.get(i).copied().unwrap_or(0.0));
        }
    }
    let mut smpl = Vec::new();
    let (unity, fraction) = match (r.root_key, r.drum_key) {
        (Some(k), _) => {
            let k = k.clamp(0.0, 127.0);
            let whole = k.floor();
            (whole as u32, ((k - whole) * 4_294_967_296.0) as u32)
        }
        (None, Some(d)) => (d as u32, 0),
        _ => (60, 0),
    };
    let period_ns = (1e9 / rate as f64).round() as u32;
    // Manufacturer, product, sample period, unity note and fraction, SMPTE
    // format and offset, loops, sampler data.
    for v in [0, 0, period_ns, unity, fraction, 0, 0] {
        smpl.extend_from_slice(&u32::to_le_bytes(v));
    }
    let loops: Vec<(u32, u32)> = loop_start
        .filter(|&l| l + 1 < pcm.len())
        .map(|l| (l as u32, pcm.len() as u32 - 1))
        .into_iter()
        .collect();
    smpl.extend_from_slice(&(loops.len() as u32).to_le_bytes());
    smpl.extend_from_slice(&0u32.to_le_bytes());
    for (i, (start, end)) in loops.iter().enumerate() {
        // Id, type (forward), start, end (its last sample), fraction, count
        // (forever).
        for v in [i as u32, 0, *start, *end, 0, 0] {
            smpl.extend_from_slice(&v.to_le_bytes());
        }
    }
    let mut f = Vec::with_capacity(data.len() + smpl.len() + 64);
    let riff_len = 4 + (8 + 16) + (8 + data.len() + data.len() % 2) + (8 + smpl.len());
    f.extend_from_slice(b"RIFF");
    f.extend_from_slice(&(riff_len as u32).to_le_bytes());
    f.extend_from_slice(b"WAVEfmt ");
    f.extend_from_slice(&16u32.to_le_bytes());
    f.extend_from_slice(&1u16.to_le_bytes()); // PCM
    f.extend_from_slice(&channels.to_le_bytes());
    f.extend_from_slice(&rate.to_le_bytes());
    f.extend_from_slice(&(rate * 2 * channels as u32).to_le_bytes());
    f.extend_from_slice(&(2 * channels).to_le_bytes());
    f.extend_from_slice(&16u16.to_le_bytes());
    f.extend_from_slice(b"data");
    f.extend_from_slice(&(data.len() as u32).to_le_bytes());
    f.extend_from_slice(&data);
    if data.len() % 2 == 1 {
        f.push(0);
    }
    f.extend_from_slice(b"smpl");
    f.extend_from_slice(&(smpl.len() as u32).to_le_bytes());
    f.extend_from_slice(&smpl);
    f
}

/// Resamples a sample from `from` Hz to `to` Hz, through a windowed sinc
/// (low-passed below the lower rate's Nyquist). A looped sample's end runs
/// on into its loop, so the loop joins up.
pub fn resample(pcm: &[f32], loop_start: Option<usize>, from: f64, to: f64) -> Vec<f32> {
    if pcm.is_empty() || from <= 0.0 || to <= 0.0 {
        return Vec::new();
    }
    let ratio = to / from;
    // Of the input's Nyquist: a little under the output's when going down.
    let cutoff = ratio.min(1.0) * 0.96;
    // Zero crossings each side, in input samples.
    let half = (16.0 / cutoff).ceil() as i64;
    let len = pcm.len() as i64;
    let at = |i: i64| -> f32 {
        if i < 0 {
            0.0
        } else if i < len {
            pcm[i as usize]
        } else if let Some(l) = loop_start.map(|l| l as i64).filter(|&l| l < len) {
            pcm[(l + (i - len) % (len - l)) as usize]
        } else {
            0.0
        }
    };
    let n_out = ((pcm.len() as f64) * ratio).round().max(1.0) as usize;
    let mut out = Vec::with_capacity(n_out);
    for j in 0..n_out {
        let x = j as f64 / ratio;
        let c = x.floor() as i64;
        let mut acc = 0.0f64;
        for k in (c - half + 1)..=(c + half) {
            let d = x - k as f64;
            let t = d / half as f64;
            if t.abs() >= 1.0 {
                continue;
            }
            let pt = std::f64::consts::PI * t;
            // Blackman window.
            let w = 0.42 + 0.5 * pt.cos() + 0.08 * (2.0 * pt).cos();
            let a = std::f64::consts::PI * cutoff * d;
            let sinc = if a.abs() < 1e-9 { 1.0 } else { a.sin() / a };
            acc += at(k) as f64 * cutoff * sinc * w;
        }
        out.push(acc as f32);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f64, rate: f64, len: usize) -> Vec<f32> {
        (0..len)
            .map(|i| (i as f64 * hz / rate * std::f64::consts::TAU).sin() as f32 * 0.5)
            .collect()
    }

    #[test]
    fn resampling_keeps_the_pitch_and_level() {
        let pcm = tone(440.0, 32_000.0, 32_000);
        let out = resample(&pcm, None, 32_000.0, 44_100.0);
        assert_eq!(out.len(), 44_100);
        // Away from the ends, it is the same tone at the new rate.
        let want = tone(440.0, 44_100.0, 44_100);
        let err = out[1000..43_000]
            .iter()
            .zip(&want[1000..43_000])
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(err < 0.01, "{err}");
    }

    #[test]
    fn going_down_filters_what_would_alias() {
        // 15 kHz can't be held at 22.05 kHz: it is filtered out.
        let pcm = tone(15_000.0, 44_100.0, 44_100);
        let out = resample(&pcm, None, 44_100.0, 22_050.0);
        let peak = out[500..21_000].iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(peak < 0.02, "{peak}");
    }

    #[test]
    fn writes_a_wav_with_its_loop_and_root() {
        let sound = SamplePcm {
            pcm: tone(500.0, 32_000.0, 640),
            loop_start: Some(0),
            rate: 32_000.0,
        };
        let r = Ripped {
            name: "01 Instrument - Synth".into(),
            drum: false,
            sound: Arc::new(sound),
            rate: 32_000.0,
            root_key: Some(super::super::hz_to_key(500.0)),
            drum_key: None,
            program: None,
            uses: 1,
            adsr: None,
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        write_wav(&path, &r, Some(44_100)).unwrap();
        let f = std::fs::read(&path).unwrap();
        assert_eq!(&f[..4], b"RIFF");
        assert_eq!(
            u32::from_le_bytes(f[4..8].try_into().unwrap()) as usize + 8,
            f.len()
        );
        assert_eq!(u32::from_le_bytes(f[24..28].try_into().unwrap()), 44_100);
        let data_len = u32::from_le_bytes(f[40..44].try_into().unwrap()) as usize;
        assert_eq!(data_len, 882 * 2);
        let smpl = 44 + data_len;
        assert_eq!(&f[smpl..smpl + 4], b"smpl");
        let word = |i: usize| u32::from_le_bytes(f[smpl + 8 + i * 4..][..4].try_into().unwrap());
        // B4 (71), 21 cents up.
        assert_eq!(word(3), 71);
        assert!((word(4) as f64 / 4_294_967_296.0 - 0.21).abs() < 0.01);
        assert_eq!(word(7), 1, "one loop");
        assert_eq!((word(11), word(12)), (0, 881));
    }
}
