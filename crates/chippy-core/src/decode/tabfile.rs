//! Tab files (Guitar Pro 3 to 5 and 7 to 8, MusicXML), read by the
//! `tablature` crate and played through the SoundFont as MIDI files are:
//! every track with its instrument, the repeats taken, the tempo as it
//! changes. The guitar tab view shows them on the strings and frets the
//! file gives.
//!
//! A song Tabby imported from a chiptune or module keeps the original
//! music with it ([`Original`]): such a file plays the original, as the
//! game plays it, under the tab; MIDI mode turns it into the tab through
//! the SoundFont.

use std::io::{Cursor, Read};
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;

use super::midi::MidiDecoder;
use super::{DecodeOptions, Decoder, FileCache};
use crate::meta::TrackMeta;
use crate::vfs::{Location, TrackRef};

/// What a decoder plays after the last note ends, for it to ring out (as
/// the MIDI decoder does).
const TAIL_MS: f64 = 1500.0;

/// Reads the tab file at `loc` (without the original music after a Guitar
/// Pro 5 file's end).
pub fn read(loc: &Location) -> Result<tablature::Song> {
    let data = loc.read()?;
    Ok(tablature::read(&loc.name(), split_gp5(&data).0)?)
}

/// The original music saved in the tab file at `loc`, written out for
/// the emulators to open, if it has some that plays.
pub fn original(loc: &Location) -> Option<TrackRef> {
    static KEPT: FileCache<Option<TrackRef>> = FileCache::new(8);
    KEPT.get(loc, || {
        let data = loc.read()?;
        let found = match crate::formats::extension(&loc.name()).as_str() {
            "mxl" => Original::from_zip(&data),
            _ => split_gp5(&data).1,
        };
        Ok(match found {
            Some(o) if Original::playable(o.name()) => match o.unpack() {
                Ok(p) => Some(TrackRef {
                    loc: Location::Fs(p),
                    sub: o.sub,
                }),
                Err(e) => {
                    log::warn!("can't unpack the original music of {}: {e}", loc.name());
                    None
                }
            },
            _ => None,
        })
    })
    .ok()
    .flatten()
}

/// The original music if the file has some, else the tab through the
/// SoundFont.
pub fn open(loc: &Location, opts: &DecodeOptions) -> Result<Box<dyn Decoder>> {
    if let Some(o) = original(loc) {
        match super::open_decoder(&o, opts) {
            Ok(d) => return Ok(d),
            Err(e) => log::warn!("can't play the original music of {}: {e:#}", loc.name()),
        }
    }
    let t = crate::notes::from_song(read(loc)?);
    Ok(Box::new(MidiDecoder::open_notes(&t, opts.sample_rate)?))
}

pub fn meta(loc: &Location, opts: &DecodeOptions) -> Result<TrackMeta> {
    let song = read(loc)?;
    // What plays is the original, when there is one: its length and sound.
    let orig = original(loc).and_then(|o| super::read_meta(&o, opts).ok());
    let last = song
        .parts
        .iter()
        .flat_map(|p| p.notes.iter())
        .map(|n| n.start_ms + n.dur_ms)
        .fold(0.0, f64::max);
    let mut comment = song.comments.clone();
    if !song.subtitle.is_empty() {
        comment.insert(0, song.subtitle.clone());
    }
    let artist = [&song.artist, &song.music, &song.words]
        .into_iter()
        .find(|a| !a.is_empty())
        .cloned()
        .unwrap_or_default();
    let mut m = TrackMeta {
        title: song.title,
        artist,
        album: song.album,
        length_ms: Some((last + TAIL_MS) as u64),
        comment: comment.join("\n"),
        copyright: song.copyright,
        dumper: song.tab_by,
        format: song.format,
        channels: Some(2),
        ..Default::default()
    };
    if let Some(o) = orig {
        m.length_ms = o.length_ms.or(m.length_ms);
        if !o.format.is_empty() {
            m.format = format!("{}, with the original {}", m.format, o.format);
        }
        for (mine, theirs) in [
            (&mut m.title, o.title),
            (&mut m.artist, o.artist),
            (&mut m.album, o.album),
            (&mut m.copyright, o.copyright),
        ] {
            if mine.trim().is_empty() {
                *mine = theirs;
            }
        }
        m.channels = o.channels.or(m.channels);
        m.sample_rate = o.sample_rate;
    }
    Ok(m)
}

// ------------------------------------------------------ the original music
//
// Tabby's format (`tabby-core`'s `original` module), read the same way: in
// compressed MusicXML, extra entries under `original/` in its zip; in
// Guitar Pro 5, after the end of the file, a zip of the same entries, its
// length (8 bytes, little-endian) and the tag `TABBYOGM`.

/// The tag closing the original after a Guitar Pro 5 file's end.
const MAGIC: &[u8; 8] = b"TABBYOGM";
/// Where the files are in the zip.
const DIR: &str = "original/";
const INFO: &str = "original/tabby-original.json";

/// The game music a song was imported from.
#[derive(Clone, Debug, PartialEq)]
struct Original {
    /// Which tune of the file (an NSF holds several).
    sub: Option<u32>,
    /// Its files by name: the one played, then what it needs (a mini
    /// PSF's libraries).
    files: Vec<(String, Arc<Vec<u8>>)>,
}

impl Original {
    fn name(&self) -> &str {
        self.files.first().map_or("", |f| f.0.as_str())
    }

    /// Whether it plays as the game's music (a MIDI file is the tab's own
    /// sound already).
    fn playable(name: &str) -> bool {
        !crate::formats::MIDI.contains(&crate::formats::extension(name).as_str())
    }

    fn from_zip(bytes: &[u8]) -> Option<Original> {
        let mut z = zip::ZipArchive::new(Cursor::new(bytes)).ok()?;
        let mut info = String::new();
        z.by_name(INFO).ok()?.read_to_string(&mut info).ok()?;
        let info: serde_json::Value = serde_json::from_str(&info).ok()?;
        let main = info.get("main")?.as_str()?.to_string();
        let sub = info.get("sub").and_then(|s| s.as_u64()).map(|s| s as u32);
        let names: Vec<String> = info
            .get("files")
            .and_then(|f| f.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|n| n.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_else(|| vec![main.clone()]);
        let mut files = Vec::new();
        for n in names {
            // Only plain names: nothing that could climb out of a folder.
            if n.is_empty() || n.contains(['/', '\\']) || n.starts_with('.') {
                continue;
            }
            let mut b = Vec::new();
            if z.by_name(&format!("{DIR}{n}"))
                .ok()?
                .read_to_end(&mut b)
                .is_ok()
            {
                files.push((n, Arc::new(b)));
            }
        }
        if files.first().map(|f| &f.0) != Some(&main) {
            return None;
        }
        Some(Original { sub, files })
    }

    /// Writes the files into a folder of their own in the temporary folder
    /// (where the emulators find a PSF's libraries beside it); returns the
    /// one to play.
    fn unpack(&self) -> Result<PathBuf> {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for (n, d) in &self.files {
            n.hash(&mut h);
            d.len().hash(&mut h);
            d[..d.len().min(4096)].hash(&mut h);
        }
        let dir = std::env::temp_dir()
            .join("chippy-original")
            .join(format!("{:016x}", h.finish()));
        std::fs::create_dir_all(&dir)?;
        for (n, d) in &self.files {
            let p = dir.join(n);
            if std::fs::metadata(&p).map(|m| m.len()).ok() != Some(d.len() as u64) {
                std::fs::write(&p, d.as_slice())?;
            }
        }
        Ok(dir.join(self.name()))
    }
}

/// A Guitar Pro 5 file without anything after its end, and the original
/// found there.
fn split_gp5(data: &[u8]) -> (&[u8], Option<Original>) {
    let n = data.len();
    if n < 16 || &data[n - 8..] != MAGIC {
        return (data, None);
    }
    let len = u64::from_le_bytes(data[n - 16..n - 8].try_into().unwrap()) as usize;
    if len > n - 16 {
        return (data, None);
    }
    let start = n - 16 - len;
    (&data[..start], Original::from_zip(&data[start..n - 16]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notes::meter::{Bar, Meter};
    use crate::notes::{score, tab, Note};

    /// A Guitar Pro 5 file: two bars of a riff in drop D.
    fn riff() -> Vec<u8> {
        let notes: Vec<Note> = [38, 45, 50, 52, 38, 45, 50, 57]
            .iter()
            .enumerate()
            .map(|(i, &key)| Note {
                start_ms: i as f64 * 500.0,
                dur_ms: 450.0,
                key,
                velocity: 100,
                legato: false,
            })
            .collect();
        let drop_d = &tab::TUNINGS[tab::tuning_named("Guitar (drop D)").unwrap()];
        let t = tab::arrange(&notes, drop_d);
        let meter = Meter {
            bars: (0..2)
                .map(|b| Bar {
                    start_ms: b as f64 * 2000.0,
                    beats: (0..4)
                        .map(|k| b as f64 * 2000.0 + k as f64 * 500.0)
                        .collect(),
                    sig: (4, 4),
                })
                .collect(),
            end_ms: 4000.0,
            exact: true,
        };
        let s = score::build(
            "Riff",
            &meter,
            &[score::PartTab {
                name: "Rhythm".into(),
                program: 30,
                tuning: drop_d,
                tab: &t,
            }],
        );
        crate::notes::gp5::write(&s)
    }

    /// A VGM of an SN76489 holding a tone for ten seconds.
    fn tone_vgm() -> Vec<u8> {
        let total: u32 = 441_000;
        let mut d = vec![0x50, 0x80 | 0x0E, 0x50, 0x08, 0x50, 0x90];
        let mut left = total;
        while left > 0 {
            let n = left.min(0xFFFF);
            d.push(0x61);
            d.extend_from_slice(&(n as u16).to_le_bytes());
            left -= n;
        }
        d.push(0x66);
        let mut h = vec![0u8; 0x40];
        let le =
            |h: &mut Vec<u8>, at: usize, v: u32| h[at..at + 4].copy_from_slice(&v.to_le_bytes());
        h[..4].copy_from_slice(b"Vgm ");
        le(&mut h, 0x04, (0x40 + d.len() - 4) as u32);
        le(&mut h, 0x08, 0x150);
        le(&mut h, 0x0C, 3_579_545);
        le(&mut h, 0x18, total);
        h[0x28] = 9;
        h[0x2A] = 16;
        le(&mut h, 0x34, 0x40 - 0x34);
        h.extend(d);
        h
    }

    /// The original music as Tabby saves it: a zip of `original/` entries.
    fn original_zip(name: &str, data: &[u8], extra: Option<(&str, &[u8])>) -> Vec<u8> {
        use std::io::Write;
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        if let Some((n, d)) = extra {
            w.start_file(n, opts).unwrap();
            w.write_all(d).unwrap();
        }
        let info = serde_json::json!({ "main": name, "sub": null, "files": [name] });
        w.start_file(INFO, opts).unwrap();
        w.write_all(info.to_string().as_bytes()).unwrap();
        w.start_file(format!("{DIR}{name}"), opts).unwrap();
        w.write_all(data).unwrap();
        w.finish().unwrap().into_inner()
    }

    #[test]
    fn plays_the_original_music_kept_in_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let plain = riff();
        let z = original_zip("Tone.vgm", &tone_vgm(), None);
        let mut gp5 = plain.clone();
        gp5.extend_from_slice(&z);
        gp5.extend_from_slice(&(z.len() as u64).to_le_bytes());
        gp5.extend_from_slice(MAGIC);
        assert_eq!(split_gp5(&gp5).0, plain.as_slice());
        assert_eq!(split_gp5(&plain).1, None);

        let path = dir.path().join("Riff.gp5");
        std::fs::write(&path, &gp5).unwrap();
        let loc = Location::Fs(path);
        assert!(!super::super::plays_through_soundfont(&loc));
        let o = original(&loc).unwrap();
        assert_eq!(o.loc.name(), "Tone.vgm");

        let opts = DecodeOptions::default();
        let m = meta(&loc, &opts).unwrap();
        assert_eq!(m.title, "Riff");
        assert!(
            m.format.starts_with("Guitar Pro 5, with the original "),
            "{}",
            m.format
        );
        // As long as the original plays (with Chippy's fade), not the tab.
        let len = m.length_ms.unwrap();
        assert!(len >= 10_000, "{len}");
        assert_eq!(
            Some(len),
            super::super::read_meta(&o, &opts).unwrap().length_ms
        );
        let mut d = open(&loc, &opts).unwrap();
        let mut buf = vec![0f32; 4096];
        let n = d.read(&mut buf).unwrap();
        assert!(n > 0 && buf[..n * 2].iter().any(|&s| s != 0.0));

        // The tab is still read, without what follows it.
        let t = crate::notes::transcribe(&loc, None, None).unwrap();
        assert_eq!(t.parts[0].written.len(), 8);

        // In a compressed MusicXML file, among its own entries.
        let mxl = original_zip("Tone.vgm", &tone_vgm(), Some(("score.xml", b"<x/>")));
        assert_eq!(Original::from_zip(&mxl).unwrap().name(), "Tone.vgm");

        // Without an original, the tab plays through the SoundFont.
        let path = dir.path().join("Plain.gp5");
        std::fs::write(&path, &plain).unwrap();
        assert!(super::super::plays_through_soundfont(&Location::Fs(path)));
    }

    #[test]
    fn reads_tab_files_as_tracks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Riff.gp5");
        std::fs::write(&path, riff()).unwrap();
        let loc = Location::Fs(path);
        assert!(crate::notes::supported("Riff.gp5"));

        let m = meta(&loc, &DecodeOptions::default()).unwrap();
        assert_eq!(
            (m.title.as_str(), m.format.as_str()),
            ("Riff", "Guitar Pro 5")
        );
        // The last note starts at 3.5 s and ends by the bar's end; then it
        // rings out.
        let len = m.length_ms.unwrap();
        assert!((3500 + 1500..=4000 + 1500).contains(&len), "{len}");

        let t = crate::notes::transcribe(&loc, None, None).unwrap();
        assert_eq!(t.system, "Guitar Pro 5");
        assert_eq!(t.parts.len(), 1);
        let p = &t.parts[0];
        assert_eq!((p.name.as_str(), p.program), ("Rhythm", 30));
        assert_eq!(p.strings, vec![38, 45, 50, 55, 59, 64]);
        assert_eq!(p.written.len(), 8);
        let m = t.meter.as_ref().unwrap();
        assert!(m.exact);
        assert_eq!(m.bars.len(), 2);

        // Cut short, the strings stay with their notes.
        let t = crate::notes::transcribe(&loc, None, Some(1200)).unwrap();
        let p = &t.parts[0];
        assert_eq!(p.notes.len(), 3);
        assert_eq!(p.written.len(), 3);
    }
}
