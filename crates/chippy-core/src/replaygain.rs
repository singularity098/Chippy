//! ReplayGain: how much louder or quieter a track should play to be as loud
//! as the others, as a tagger measured it and wrote it in the file's tags
//! (`REPLAYGAIN_*`, or Opus's `R128_*`) or its CUE sheet. Nothing is
//! measured here: a track without them plays as it is.

use serde::{Deserialize, Serialize};

use crate::decode::{disc, speex, sym, vgm};
use crate::formats::{Codec, FileKind};
use crate::vfs::{Location, TrackRef};

/// Which of a file's gains is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Mode {
    #[default]
    Off,
    /// Every track as loud as the others.
    Track,
    /// Every album as loud as the others, its quiet tracks still quieter.
    Album,
}

impl Mode {
    /// In the order the settings list them.
    pub const ALL: [Mode; 3] = [Mode::Off, Mode::Track, Mode::Album];

    pub fn index(self) -> i32 {
        self as i32
    }

    pub fn from_index(i: i32) -> Mode {
        usize::try_from(i)
            .ok()
            .and_then(|i| Self::ALL.get(i).copied())
            .unwrap_or_default()
    }

    pub fn label(self) -> &'static str {
        match self {
            Mode::Off => "Off",
            Mode::Track => "By track",
            Mode::Album => "By album",
        }
    }
}

/// A gain in dB and the highest sample it was measured with (1 is full
/// scale), if known.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Gain {
    db: f32,
    peak: Option<f32>,
}

/// What a track's tags say.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ReplayGain {
    track: Option<Gain>,
    album: Option<Gain>,
}

/// Opus's gains aim at -23 LUFS, ReplayGain's at -18.
const R128_TO_REPLAYGAIN_DB: f32 = 5.0;
/// Gains beyond this are mistakes, not measurements.
const MAX_DB: f32 = 60.0;

impl ReplayGain {
    /// The gains among a file's tags (names in any letter case).
    fn from_tags(tags: &[(String, String)]) -> ReplayGain {
        let get = |name: &str| {
            tags.iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.as_str())
        };
        let gain = |which: &str| {
            let db = get(&format!("R128_{which}_GAIN"))
                .and_then(|v| v.trim().parse::<i16>().ok())
                .map(|q| q as f32 / 256.0 + R128_TO_REPLAYGAIN_DB)
                .or_else(|| get(&format!("REPLAYGAIN_{which}_GAIN")).and_then(parse_db))?;
            let peak = get(&format!("REPLAYGAIN_{which}_PEAK"))
                .and_then(parse_number)
                .filter(|p| *p > 0.0);
            Some(Gain { db, peak })
        };
        ReplayGain {
            track: gain("TRACK"),
            album: gain("ALBUM"),
        }
    }

    /// Reads the tags of the file a track plays from (or its CUE sheet's).
    pub fn read(t: &TrackRef) -> ReplayGain {
        let loc = t.loc.remounted();
        match loc.kind() {
            FileKind::Audio(Codec::Disc) => {
                let (sheet, file) = disc::replaygain_tags(&loc, t.sub);
                let gain = ReplayGain::from_tags(&sheet);
                match file {
                    // An album in one file, whose own tags are the album's.
                    Some(f) if gain == ReplayGain::default() => read_file(&f),
                    _ => gain,
                }
            }
            _ => read_file(&loc),
        }
    }

    /// What to multiply the samples by. A file with only one of the gains
    /// uses it for both modes; where the peak is known, the gain stops
    /// short of clipping it.
    pub fn factor(&self, mode: Mode) -> f32 {
        let gain = match mode {
            Mode::Off => None,
            Mode::Track => self.track.or(self.album),
            Mode::Album => self.album.or(self.track),
        };
        let Some(g) = gain else { return 1.0 };
        let factor = 10f32.powf(g.db / 20.0);
        g.peak.map_or(factor, |p| factor.min(1.0 / p))
    }
}

fn read_file(loc: &Location) -> ReplayGain {
    match loc.kind() {
        FileKind::Audio(Codec::Common) => {
            let gain = ReplayGain::from_tags(&sym::raw_tags(loc));
            if gain != ReplayGain::default() {
                return with_opus_gain(loc, gain);
            }
            // Formats only FFmpeg reads the tags of (WMA, TTA, TAK).
            ReplayGain::from_tags(&vgm::ff_tags(
                loc,
                &[
                    "REPLAYGAIN_TRACK_GAIN",
                    "REPLAYGAIN_TRACK_PEAK",
                    "REPLAYGAIN_ALBUM_GAIN",
                    "REPLAYGAIN_ALBUM_PEAK",
                ],
            ))
        }
        FileKind::Audio(Codec::Speex) => ReplayGain::from_tags(&speex::raw_tags(loc)),
        // PSF, USF, GSF, 2SF...: (none for anything else.)
        _ => ReplayGain::from_tags(&crate::psf::tags_of(loc)),
    }
}

/// Opus's tags count from the gain in the stream's header, which the
/// decoder leaves out.
fn with_opus_gain(loc: &Location, mut gain: ReplayGain) -> ReplayGain {
    let db = sym::opus_header_gain(loc);
    for g in [&mut gain.track, &mut gain.album].into_iter().flatten() {
        g.db += db;
    }
    gain
}

/// "-6.54 dB", "+3,2 dB", "-7".
fn parse_db(s: &str) -> Option<f32> {
    let s = s.trim();
    let end = s.len().saturating_sub(2);
    let number = match s.get(end..) {
        Some(unit) if unit.eq_ignore_ascii_case("db") => &s[..end],
        _ => s,
    };
    parse_number(number).filter(|db| db.abs() <= MAX_DB)
}

fn parse_number(s: &str) -> Option<f32> {
    let v: f32 = s.trim().replace(',', ".").parse().ok()?;
    v.is_finite().then_some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(t: &[(&str, &str)]) -> ReplayGain {
        let t: Vec<_> = t
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        ReplayGain::from_tags(&t)
    }

    fn close(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-3, "{a} is not {b}");
    }

    #[test]
    fn parses_gains() {
        assert_eq!(parse_db("-6.54 dB"), Some(-6.54));
        assert_eq!(parse_db("+3,5 DB"), Some(3.5));
        assert_eq!(parse_db(" -7 "), Some(-7.0));
        for bad in ["", "dB", "loud", "NaN", "inf dB", "900 dB", "é"] {
            assert_eq!(parse_db(bad), None, "{bad}");
        }
    }

    #[test]
    fn picks_the_modes_gain() {
        let g = tags(&[
            ("replaygain_track_gain", "-6.0206 dB"),
            ("REPLAYGAIN_ALBUM_GAIN", "-12.0412 dB"),
        ]);
        assert_eq!(g.factor(Mode::Off), 1.0);
        close(g.factor(Mode::Track), 0.5);
        close(g.factor(Mode::Album), 0.25);
        // Only one of them: it does for both.
        let g = tags(&[("REPLAYGAIN_TRACK_GAIN", "-6.0206 dB")]);
        close(g.factor(Mode::Album), 0.5);
        // None: as it is.
        assert_eq!(tags(&[]).factor(Mode::Track), 1.0);
    }

    #[test]
    fn stops_short_of_clipping() {
        let g = tags(&[
            ("REPLAYGAIN_TRACK_GAIN", "+12 dB"),
            ("REPLAYGAIN_TRACK_PEAK", "0.8"),
        ]);
        close(g.factor(Mode::Track), 1.25);
        let g = tags(&[
            ("REPLAYGAIN_TRACK_GAIN", "+6.0206 dB"),
            ("REPLAYGAIN_TRACK_PEAK", "0"),
        ]);
        close(g.factor(Mode::Track), 2.0);
    }

    #[test]
    fn reads_opus_gains() {
        // -11 dB towards -23 LUFS is -6 towards -18.
        let g = tags(&[("R128_TRACK_GAIN", "-2816")]);
        close(g.factor(Mode::Track), 10f32.powf(-6.0 / 20.0));
    }

    #[test]
    fn modes_by_index() {
        for m in Mode::ALL {
            assert_eq!(Mode::from_index(m.index()), m);
        }
        assert_eq!(Mode::from_index(-1), Mode::Off);
        assert_eq!(Mode::from_index(9), Mode::Off);
    }

    fn seed(name: &str) -> Vec<u8> {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fuzz/seeds/");
        let d = std::fs::read(format!("{dir}{name}")).unwrap();
        // (A seed starts with its extension and a zero.)
        let start = d.iter().position(|&b| b == 0).unwrap() + 1;
        d[start..].to_vec()
    }

    /// Tags written to real files are found in them again.
    #[test]
    fn reads_files() {
        use lofty::config::WriteOptions;
        use lofty::prelude::*;
        use lofty::tag::{ItemKey, Tag};
        let dir = tempfile::tempdir().unwrap();
        for name in ["tone.mp3", "tone.flac", "tone.ogg", "tone.m4a", "tone.wv"] {
            let path = dir.path().join(name);
            std::fs::write(&path, seed(name)).unwrap();
            let t = TrackRef::file(Location::Fs(path.clone()));
            assert_eq!(ReplayGain::read(&t), ReplayGain::default(), "{name}");
            let kind = lofty::read_from_path(&path).unwrap().primary_tag_type();
            let mut tag = Tag::new(kind);
            tag.insert_text(ItemKey::ReplayGainTrackGain, "-6.0206 dB".into());
            tag.insert_text(ItemKey::ReplayGainAlbumGain, "+6.0206 dB".into());
            tag.insert_text(ItemKey::ReplayGainAlbumPeak, "0.625".into());
            tag.save_to_path(&path, WriteOptions::default()).unwrap();
            let g = ReplayGain::read(&t);
            close(g.factor(Mode::Track), 0.5);
            close(g.factor(Mode::Album), 1.6);
        }
    }

    #[test]
    fn reads_cue_sheets() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.bin"), vec![0u8; 2352 * 300]).unwrap();
        let cue = dir.path().join("a.cue");
        std::fs::write(
            &cue,
            "REM REPLAYGAIN_ALBUM_GAIN -12.0412 dB\nFILE \"a.bin\" BINARY\n\
             TRACK 01 MODE1/2352\n INDEX 01 00:00:00\n\
             TRACK 02 AUDIO\n REM REPLAYGAIN_TRACK_GAIN -6.0206 dB\n INDEX 01 00:01:00\n\
             TRACK 03 AUDIO\n INDEX 01 00:02:00\n",
        )
        .unwrap();
        let loc = Location::Fs(cue);
        let subs = crate::decode::track_list(&loc, &Default::default()).unwrap();
        let read = |i: usize| {
            ReplayGain::read(&TrackRef {
                loc: loc.clone(),
                sub: Some(subs[i].index),
            })
        };
        close(read(0).factor(Mode::Track), 0.5);
        close(read(0).factor(Mode::Album), 0.25);
        close(read(1).factor(Mode::Track), 0.25);
    }
}
