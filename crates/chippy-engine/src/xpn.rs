//! MPC expansions (`.xpn`): the samples ripped from tracks, as drum
//! programs an Akai MPC (MPC software 2.x and later, the standalone MPCs)
//! or Kaia loads and plays.
//!
//! An expansion is a zip: `Expansion.xml` (its title and cover), the
//! programs (`.xpm`, MPC 2.x XML) and their samples (16-bit WAV at 44.1 kHz,
//! with their loops), all at its top level, as the MPC's own expansions
//! keep them. Each track becomes a drum program: its samples on pads A01 to
//! H16, laid out as on the sample pads ([`crate::pads`]), each pad playing
//! its sample at the pitch the tune plays it at.
//!
//! An export can also add its programs to an expansion made before
//! ([`write`] with `merge`): everything in it is kept, and each new track is
//! one more program, so one expansion can grow to hold many games' kits.
//! Sample and program names are kept apart (the MPC finds samples by name):
//! each sample's name starts with its program's.

use anyhow::{bail, Context, Result};
use chippy_core::notes::rip::{self, Ripped};
use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::Path;

/// The rate samples are saved at: the MPC's own.
pub const RATE: u32 = 44_100;

/// Pads in a drum program: banks A to H.
pub const PADS: usize = 128;

/// A drum program to add to an expansion.
pub struct Program {
    /// Its name ("Mystic Invasion"), also its file's.
    pub name: String,
    /// Its samples, each with the pad it goes on (0 for A01, 16 for B01...)
    /// and its name ("A01 Kick").
    pub pads: Vec<(Ripped, usize, String)>,
}

impl Program {
    /// A track's samples, laid out as the sample pads lay them out at
    /// first ([`crate::pads::arrange`]), named by pad.
    pub fn from_ripped(name: &str, ripped: Vec<Ripped>) -> Program {
        let slots = crate::pads::arrange(&ripped);
        let mut pads = Vec::new();
        for (slot, s) in slots.iter().enumerate() {
            if let Some(i) = *s {
                let r = ripped[i].clone();
                let label = crate::pads::pad_file_name(slot, &r.name);
                pads.push((r, slot, label));
            }
        }
        Program {
            name: name.to_string(),
            pads,
        }
    }
}

/// What a finished write did.
#[derive(Debug, PartialEq)]
pub struct Written {
    /// The programs' names, as saved (made unique in the expansion).
    pub programs: Vec<String>,
    /// Samples left out: pads past H16.
    pub left_out: usize,
}

/// Saves `programs` as the expansion `path`, titled `title`; or, with
/// `merge` and `path` an expansion already, adds them to it, keeping all it
/// holds. The file is written whole beside it, then put in its place.
pub fn write(path: &Path, title: &str, programs: &[Program], merge: bool) -> Result<Written> {
    if programs.is_empty() {
        bail!("no samples to save");
    }
    let tmp = path.with_extension("xpn.part");
    let result = (|| {
        let file =
            std::fs::File::create(&tmp).with_context(|| format!("creating {}", tmp.display()))?;
        let mut zip = zip::ZipWriter::new(std::io::BufWriter::new(file));
        let deflate = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        // Names in use, lower-cased: files, programs, samples.
        let mut used: HashSet<String> = HashSet::new();
        let mut has_manifest = false;
        if merge && path.exists() {
            let old =
                std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
            let mut old = zip::ZipArchive::new(old)
                .with_context(|| format!("{} is not an MPC expansion", path.display()))?;
            for i in 0..old.len() {
                let e = old.by_index_raw(i)?;
                let name = e.name().to_string();
                if e.encrypted() {
                    bail!("{} is copy-protected: it can't be added to", path.display());
                }
                if name.eq_ignore_ascii_case("Expansion.xml") {
                    has_manifest = true;
                }
                used.insert(name.to_lowercase());
                if let Some(stem) = stem_of(&name) {
                    used.insert(stem.to_lowercase());
                }
                zip.raw_copy_file(e)?;
            }
        }
        if !has_manifest {
            zip.start_file("Expansion.xml", deflate)?;
            zip.write_all(manifest(title).as_bytes())?;
            zip.start_file("cover.png", zip::write::SimpleFileOptions::default())?;
            zip.write_all(&cover())?;
            used.insert("expansion.xml".into());
            used.insert("cover.png".into());
        }
        let mut written = Written {
            programs: Vec::new(),
            left_out: 0,
        };
        for p in programs {
            let name = unique(&safe(&p.name), &mut used, |n| format!("{n}.xpm"));
            let mut pads: Vec<Pad> = Vec::new();
            for (r, slot, label) in &p.pads {
                if *slot >= PADS {
                    written.left_out += 1;
                    continue;
                }
                let sample = unique(&safe(&format!("{name} {label}")), &mut used, |n| {
                    format!("{n}.wav")
                });
                let wav = rip::wav_bytes(r, Some(RATE));
                zip.start_file(format!("{sample}.wav"), deflate)?;
                zip.write_all(&wav)?;
                let (pcm, _, loop_start) = rip::render(r, Some(RATE));
                pads.push(Pad {
                    slot: *slot,
                    sample,
                    frames: pcm.len(),
                    loop_start,
                    root: r.root_key.map(|k| k.round().clamp(0.0, 127.0) as u8),
                    hat: r.drum_key.is_some_and(|k| matches!(k, 42 | 44 | 46)),
                });
            }
            zip.start_file(format!("{name}.xpm"), deflate)?;
            zip.write_all(program_xml(&name, &pads).as_bytes())?;
            written.programs.push(name);
        }
        zip.finish()?.flush()?;
        Ok(written)
    })();
    match result {
        Ok(w) => {
            std::fs::rename(&tmp, path).with_context(|| format!("saving {}", path.display()))?;
            Ok(w)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// The programs an expansion holds (their names), for showing it.
pub fn programs_in(path: &Path) -> Result<Vec<String>> {
    let f = std::fs::File::open(path)?;
    let mut z = zip::ZipArchive::new(f)?;
    let mut out: Vec<String> = (0..z.len())
        .filter_map(|i| {
            let name = z.by_index_raw(i).ok()?.name().to_string();
            name.to_lowercase()
                .ends_with(".xpm")
                .then(|| stem_of(&name).unwrap_or_default().to_string())
        })
        .collect();
    out.sort();
    Ok(out)
}

/// An expansion's title, from its `Expansion.xml`.
pub fn title_of(path: &Path) -> Option<String> {
    let f = std::fs::File::open(path).ok()?;
    let mut z = zip::ZipArchive::new(f).ok()?;
    let mut e = z.by_name("Expansion.xml").ok()?;
    let mut text = String::new();
    e.by_ref().take(64 * 1024).read_to_string(&mut text).ok()?;
    let start = text.find("<title>")? + 7;
    let end = start + text[start..].find("</title>")?;
    Some(unescape(&text[start..end]))
}

/// A file's name in the zip without its folder or extension.
fn stem_of(name: &str) -> Option<&str> {
    let base = name.rsplit('/').next()?;
    Some(base.rsplit_once('.').map_or(base, |(s, _)| s))
}

/// `base`, or `base (2)`..., whichever `file` of is not yet in `used`;
/// taken.
fn unique(base: &str, used: &mut HashSet<String>, file: impl Fn(&str) -> String) -> String {
    let base = if base.is_empty() { "Sample" } else { base };
    let mut name = base.to_string();
    let mut n = 2;
    while used.contains(&name.to_lowercase()) || used.contains(&file(&name).to_lowercase()) {
        name = format!("{base} ({n})");
        n += 1;
    }
    used.insert(name.to_lowercase());
    used.insert(file(&name).to_lowercase());
    name
}

/// A name safe for a file in the zip, and short enough for the MPC.
fn safe(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_end_matches('.')
        .chars()
        .take(80)
        .collect()
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn manifest(title: &str) -> String {
    let id: String = title
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let id = id.trim_matches('-');
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<expansion version="2.0.0.0" buildVersion="2.10.0.0">
  <local>en-US</local>
  <identifier>io.github.singularity098.chippy.{id}</identifier>
  <title>{title}</title>
  <manufacturer>Chippy</manufacturer>
  <version>1.0.0.0</version>
  <type>drum</type>
  <priority>50</priority>
  <description>Samples ripped from game music by Chippy.</description>
  <img>cover.png</img>
</expansion>
"#,
        title = escape(title)
    )
}

/// The expansion's cover: a 4×4 grid of pads lit in a violet-to-blue
/// sweep, on near black (256×256 PNG).
fn cover() -> Vec<u8> {
    const SIZE: u32 = 256;
    let mut img = image::RgbImage::from_pixel(SIZE, SIZE, image::Rgb([16, 16, 22]));
    let (margin, gap) = (26u32, 8u32);
    let cell = (SIZE - 2 * margin - 3 * gap) / 4;
    let a = [114.0, 120.0, 254.0];
    let b = [198.0, 136.0, 214.0];
    for row in 0..4u32 {
        for col in 0..4u32 {
            let t = (col + (3 - row)) as f32 / 6.0;
            let c = image::Rgb([0, 1, 2].map(|i| (a[i] + (b[i] - a[i]) * t) as u8));
            let (x0, y0) = (margin + col * (cell + gap), margin + row * (cell + gap));
            for y in y0..y0 + cell {
                for x in x0..x0 + cell {
                    // Rounded corners.
                    let dx = (x - x0).min(x0 + cell - 1 - x);
                    let dy = (y - y0).min(y0 + cell - 1 - y);
                    if dx + dy >= 3 || dx.min(dy) >= 2 {
                        img.put_pixel(x, y, c);
                    }
                }
            }
        }
    }
    let mut out = std::io::Cursor::new(Vec::new());
    let _ = img.write_to(&mut out, image::ImageFormat::Png);
    out.into_inner()
}

/// A pad of a program, as saved.
struct Pad {
    slot: usize,
    /// Its sample's name (its file's, without `.wav`).
    sample: String,
    /// Its length at [`RATE`], and where its loop starts.
    frames: usize,
    loop_start: Option<usize>,
    /// An instrument's root key.
    root: Option<u8>,
    /// A hi-hat: the hi-hats choke each other (mute group 1).
    hat: bool,
}

/// The MPC's default note for each pad of banks A to D; banks E to H get
/// the notes left over (0 to 34, then 99 to 127), as the MPC has them.
const PAD_NOTES: [u8; 64] = [
    37, 36, 42, 82, 40, 38, 46, 44, 48, 47, 45, 43, 49, 55, 51, 53, // A
    54, 69, 81, 80, 65, 66, 76, 77, 56, 62, 63, 64, 73, 74, 71, 39, // B
    52, 57, 58, 59, 60, 61, 67, 68, 70, 72, 75, 78, 79, 35, 41, 50, // C
    83, 84, 85, 86, 87, 88, 89, 90, 91, 92, 93, 94, 95, 96, 97, 98, // D
];

pub fn pad_note(slot: usize) -> u8 {
    match slot {
        0..64 => PAD_NOTES[slot],
        64..99 => (slot - 64) as u8,
        _ => slot.min(127) as u8,
    }
}

/// A drum program in the MPC 2.x XML format: 128 instruments (a pad
/// each), four layers each (the first holding the pad's sample).
fn program_xml(name: &str, pads: &[Pad]) -> String {
    let mut out = String::with_capacity(400 * 1024);
    out += &format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>

<MPCVObject>
  <Version>
    <File_Version>2.1</File_Version>
    <Application>MPC-V</Application>
    <Application_Version>2.10.1.0</Application_Version>
    <Platform>Linux</Platform>
  </Version>
  <Program type="Drum">
    <ProgramName>{}</ProgramName>
    <Volume>0.707946</Volume>
    <Pan>0.500000</Pan>
    <Instruments>
"#,
        escape(name)
    );
    for number in 1..=PADS {
        let pad = pads.iter().find(|p| p.slot + 1 == number);
        // A looped sample sounds while its pad is held; the others play
        // through.
        let looped = pad.is_some_and(|p| p.loop_start.is_some());
        out += &format!(
            r#"      <Instrument number="{number}">
        <Volume>0.707946</Volume>
        <Mute>False</Mute>
        <Pan>0.500000</Pan>
        <TuneCoarse>0</TuneCoarse>
        <TuneFine>0</TuneFine>
        <Mono>False</Mono>
        <Polyphony>1</Polyphony>
        <ZonePlay>1</ZonePlay>
        <MuteGroup>{mute}</MuteGroup>
        <MuteTarget1>0</MuteTarget1>
        <TriggerMode>{trigger}</TriggerMode>
        <FilterType>0</FilterType>
        <Cutoff>1.000000</Cutoff>
        <Resonance>0.000000</Resonance>
        <VolumeHold>0.000000</VolumeHold>
        <VolumeDecayType>True</VolumeDecayType>
        <VolumeADEnvelope>{ad}</VolumeADEnvelope>
        <VolumeAttack>0.000000</VolumeAttack>
        <VolumeDecay>0.047244</VolumeDecay>
        <VolumeSustain>1.000000</VolumeSustain>
        <VolumeRelease>{release}</VolumeRelease>
        <VelocitySensitivity>1.000000</VelocitySensitivity>
        <Layers>
"#,
            mute = if pad.is_some_and(|p| p.hat) { 1 } else { 0 },
            trigger = if looped { 2 } else { 0 },
            ad = if looped { "False" } else { "True" },
            release = if looped { "0.150000" } else { "0.000000" },
        );
        for layer in 1..=4 {
            let p = pad.filter(|_| layer == 1);
            out += &layer_xml(layer, p);
        }
        out += "        </Layers>\n      </Instrument>\n";
    }
    out += "    </Instruments>\n    <PadNoteMap>\n";
    for number in 1..=PADS {
        out += &format!(
            "      <PadNote number=\"{number}\">\n        <Note>{}</Note>\n      </PadNote>\n",
            pad_note(number - 1)
        );
    }
    out += "    </PadNoteMap>\n  </Program>\n</MPCVObject>\n";
    out
}

fn layer_xml(number: usize, pad: Option<&Pad>) -> String {
    let (name, end, loop_start, looped, root) = match pad {
        Some(p) => (
            escape(&p.sample),
            p.frames,
            p.loop_start.unwrap_or(0),
            p.loop_start.is_some(),
            // Stored as the MIDI note + 1; 0 for none.
            p.root.map_or(0, |k| k as u32 + 1),
        ),
        None => (String::new(), 0, 0, false, 0),
    };
    format!(
        r#"          <Layer number="{number}">
            <Active>True</Active>
            <Volume>1.000000</Volume>
            <Pan>0.500000</Pan>
            <Pitch>0.000000</Pitch>
            <TuneCoarse>0</TuneCoarse>
            <TuneFine>0</TuneFine>
            <VelStart>0</VelStart>
            <VelEnd>127</VelEnd>
            <SampleStart>0</SampleStart>
            <SampleEnd>{end}</SampleEnd>
            <Loop>False</Loop>
            <RootNote>{root}</RootNote>
            <KeyTrack>False</KeyTrack>
            <SampleName>{name}</SampleName>
            <SampleFile></SampleFile>
            <SliceIndex>128</SliceIndex>
            <Direction>0</Direction>
            <Offset>0</Offset>
            <SliceStart>0</SliceStart>
            <SliceEnd>{end}</SliceEnd>
            <SliceLoopStart>{loop_start}</SliceLoopStart>
            <SliceLoop>{looped}</SliceLoop>
          </Layer>
"#,
        looped = if looped { 1 } else { 0 },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chippy_core::notes::SamplePcm;
    use std::sync::Arc;

    fn ripped(name: &str, drum_key: Option<u8>, looped: bool) -> Ripped {
        Ripped {
            name: name.into(),
            drum: drum_key.is_some(),
            sound: Arc::new(SamplePcm {
                pcm: (0..2205).map(|i| ((i as f32) * 0.05).sin() * 0.5).collect(),
                loop_start: looped.then_some(100),
                rate: 22_050.0,
            }),
            rate: 22_050.0,
            root_key: drum_key.is_none().then_some(45.0),
            drum_key,
            uses: 3,
        }
    }

    fn entries(path: &Path) -> Vec<String> {
        let mut z = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
        (0..z.len())
            .map(|i| z.by_index(i).unwrap().name().to_string())
            .collect()
    }

    fn read(path: &Path, name: &str) -> Vec<u8> {
        let mut z = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
        let mut v = Vec::new();
        z.by_name(name).unwrap().read_to_end(&mut v).unwrap();
        v
    }

    #[test]
    fn writes_an_expansion_and_adds_programs_to_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Games.xpn");
        let kit = Program::from_ripped(
            "Mystic Invasion",
            vec![
                ripped("01 Instrument - Flute (D4)", None, true),
                ripped("02 Drum - Kick", Some(36), false),
                ripped("03 Drum - Hi-hat", Some(42), false),
            ],
        );
        let w = write(&path, "Game kits", &[kit], false).unwrap();
        assert_eq!(w.programs, ["Mystic Invasion"]);
        let names = entries(&path);
        assert!(names.contains(&"Expansion.xml".to_string()));
        assert!(names.contains(&"cover.png".to_string()));
        // The kick on pad 1, as on the sample pads.
        assert!(
            names.contains(&"Mystic Invasion A01 Drum - Kick.wav".to_string()),
            "{names:?}"
        );
        let xpm = String::from_utf8(read(&path, "Mystic Invasion.xpm")).unwrap();
        assert!(xpm.contains("<SampleName>Mystic Invasion A01 Drum - Kick</SampleName>"));
        assert_eq!(xpm.matches("<Instrument number=").count(), 128);
        // The looped flute plays while held, and loops.
        assert!(xpm.contains("<TriggerMode>2</TriggerMode>"));
        assert!(xpm.contains("<SliceLoop>1</SliceLoop>"));
        let wav = read(&path, "Mystic Invasion A01 Drum - Kick.wav");
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), RATE);
        let manifest = String::from_utf8(read(&path, "Expansion.xml")).unwrap();
        assert!(manifest.contains("<title>Game kits</title>"));
        assert_eq!(title_of(&path).as_deref(), Some("Game kits"));

        // Merged: a second program, the first kept as it was; the same
        // name again gets a number.
        let again = Program::from_ripped(
            "Mystic Invasion",
            vec![ripped("01 Drum - Snare", Some(38), false)],
        );
        let other = Program::from_ripped(
            "Hyper Zone",
            vec![ripped("01 Drum - Snare", Some(38), false)],
        );
        let w = write(&path, "ignored", &[again, other], true).unwrap();
        assert_eq!(w.programs, ["Mystic Invasion (2)", "Hyper Zone"]);
        assert_eq!(
            programs_in(&path).unwrap(),
            ["Hyper Zone", "Mystic Invasion", "Mystic Invasion (2)"]
        );
        assert_eq!(title_of(&path).as_deref(), Some("Game kits"));
        let names = entries(&path);
        assert_eq!(
            names
                .iter()
                .filter(|n| n.as_str() == "Expansion.xml")
                .count(),
            1
        );
        assert!(names.contains(&"Mystic Invasion A01 Drum - Kick.wav".to_string()));
        assert!(
            names.contains(&"Mystic Invasion (2) A02 Drum - Snare.wav".to_string()),
            "{names:?}"
        );
        assert!(!dir.path().join("Games.xpn.part").exists());
    }

    #[test]
    fn numbers_pads_as_the_mpc_does() {
        assert_eq!(pad_note(0), 37);
        assert_eq!(pad_note(1), 36);
        assert_eq!(pad_note(64), 0);
        assert_eq!(pad_note(98), 34);
        assert_eq!(pad_note(99), 99);
        assert_eq!(pad_note(127), 127);
    }
}
