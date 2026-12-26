//! SoundFonts (`.sf2`) of a game's samples: every instrument and drum the
//! tunes exported play, once each, however many tunes play them, for any
//! SoundFont player or sampler (and for Chippy's own MIDI player).
//!
//! A SoundFont keeps three layers: the samples (the sound, with its rate,
//! loop and pitch), the instruments (zones playing samples across keys,
//! with their tuning and envelope), and the presets a MIDI program change
//! picks (bank and program), playing instruments. Many tunes share their
//! samples, so the samples are told apart by their sound (and loop), and a
//! sample heard in thirty tunes is kept once; the same sample played with
//! another envelope or tuning is another instrument over it.
//!
//! Each pitched instrument is a preset at the General MIDI program it was
//! taken for: the most played of each program on bank 0, the next on bank
//! 1 and so on (as Roland's GS "variations" are), so a General MIDI file
//! plays on it as near as it can. The drums are a drum kit (bank 128),
//! each on its General MIDI key, or the nearest free one when another drum
//! has it already: one kit for all the tunes, or one a tune. A MIDI file
//! of each tune made to play on the SoundFont ([`Added::remaps`]) picks
//! its instruments by bank and program, and its drums by their keys.
//!
//! A SoundFont made before can be added to ([`Font::read`], [`Font::add`]):
//! everything in it is kept, and only the samples and instruments it
//! doesn't have yet are added, so one SoundFont grows tune by tune.

use anyhow::{bail, Context, Result};
use chippy_core::notes::midi::Remap;
use chippy_core::notes::rip::Ripped;
use std::collections::{HashMap, HashSet};
use std::path::Path;

// The generators Chippy writes (SoundFont 2.04, section 8.1.2).
const GEN_PAN: u16 = 17;
const GEN_ATTACK_VOL: u16 = 34;
const GEN_DECAY_VOL: u16 = 36;
const GEN_SUSTAIN_VOL: u16 = 37;
const GEN_RELEASE_VOL: u16 = 38;
const GEN_INSTRUMENT: u16 = 41;
const GEN_KEY_RANGE: u16 = 43;
const GEN_FINE_TUNE: u16 = 52;
const GEN_SAMPLE_ID: u16 = 53;
const GEN_SAMPLE_MODES: u16 = 54;
const GEN_EXCLUSIVE_CLASS: u16 = 57;
const GEN_ROOT_KEY: u16 = 58;

/// A zone's generators: (operator, amount).
type Gens = Vec<(u16, [u8; 2])>;

/// The bank of drum kits.
pub const DRUM_BANK: u16 = 128;
/// Zero samples each sample is followed by, as the format asks.
const PAD: usize = 46;
/// The shortest loop kept as it is: shorter ones are played over until
/// they are this long, as some players need.
const MIN_LOOP: usize = 32;
/// The hi-hats choke each other: they are one exclusive class.
const HAT_CLASS: i16 = 1;

/// A sample: 16-bit mono sound at `rate`.
#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    pub name: String,
    pub pcm: Vec<i16>,
    /// The loop points, from its first sample to just past its last, in
    /// `pcm`, and whether it is played looped (by some instrument).
    pub loop_: Option<(u32, u32)>,
    pub looped: bool,
    pub rate: u32,
    /// The key it sounds at, at `rate`, and how many cents off it.
    pub key: u8,
    pub correction: i8,
    /// The other side of a stereo pair, and what this is (1 mono, 2
    /// right, 4 left...), as read.
    pub link: u16,
    pub kind: u16,
}

/// A zone: its generators (operator, amount) and its modulators, as the
/// file has them (10 bytes each).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Zone {
    pub gens: Vec<(u16, [u8; 2])>,
    pub mods: Vec<[u8; 10]>,
}

impl Zone {
    fn get(&self, op: u16) -> Option<[u8; 2]> {
        self.gens.iter().find(|g| g.0 == op).map(|g| g.1)
    }
    /// The keys it plays, as a range.
    fn keys(&self) -> (u8, u8) {
        self.get(GEN_KEY_RANGE)
            .map_or((0, 127), |[lo, hi]| (lo, hi))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Instrument {
    pub name: String,
    pub zones: Vec<Zone>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    pub name: String,
    pub program: u16,
    pub bank: u16,
    pub zones: Vec<Zone>,
    pub library: u32,
    pub genre: u32,
    pub morphology: u32,
}

impl Preset {
    /// The instrument it plays, when it plays one.
    fn instrument(&self) -> Option<usize> {
        self.zones
            .iter()
            .find_map(|z| z.get(GEN_INSTRUMENT).map(u16::from_le_bytes))
            .map(|i| i as usize)
    }
}

/// A whole SoundFont.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Font {
    /// Its name (INAM) and comment (ICMT).
    pub name: String,
    pub comment: String,
    /// The other INFO chunks read, kept as they were.
    pub info: Vec<([u8; 4], Vec<u8>)>,
    pub samples: Vec<Sample>,
    pub instruments: Vec<Instrument>,
    pub presets: Vec<Preset>,
}

/// One tune's samples, to add.
pub struct Song {
    /// What the tune is called ("Mystic Invasion"), for its own drum kit.
    pub name: String,
    pub ripped: Vec<Ripped>,
}

/// How the drums are laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kits {
    /// One kit for every tune (and every tune added later).
    One,
    /// A kit for each tune, named for it.
    PerSong,
}

/// What [`Font::add`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Added {
    /// For each tune, where its instruments are.
    pub remaps: Vec<Remap>,
    /// Samples the tunes play (each once a tune), and how many of them
    /// were new to the SoundFont.
    pub heard: usize,
    pub new_samples: usize,
    /// Instruments (presets) and drums (kit keys) added.
    pub new_instruments: usize,
    pub new_drums: usize,
    /// Drum kits added.
    pub new_kits: usize,
}

impl Added {
    /// "30 tracks · 412 samples heard · 96 new · 58 instruments · 40
    /// drums".
    pub fn summary(&self, tracks: usize) -> String {
        let n =
            |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let mut s = vec![
            n(tracks, "track", "tracks"),
            n(self.heard, "sample heard", "samples heard"),
            format!("{} new", self.new_samples),
            n(self.new_instruments, "instrument", "instruments"),
            n(self.new_drums, "drum", "drums"),
        ];
        if self.new_kits > 0 {
            s.push(n(self.new_kits, "kit", "kits"));
        }
        s.join(" · ")
    }
}

/// A name as the format holds it: ASCII, at most 20 bytes.
fn name20(name: &str) -> [u8; 20] {
    let mut out = [0u8; 20];
    let ascii: String = name
        .chars()
        .map(|c| match c {
            c if c.is_ascii() && !c.is_ascii_control() => c,
            '–' | '—' => '-',
            '’' | '‘' => '\'',
            _ => '?',
        })
        .collect();
    for (o, b) in out.iter_mut().zip(ascii.trim().bytes().take(19)) {
        *o = b;
    }
    out
}

fn read_name(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).trim().to_string()
}

/// Seconds as timecents (1200 a doubling), as envelope times are given.
fn timecents(seconds: f64) -> i16 {
    if seconds <= 0.001 {
        return -12000;
    }
    (1200.0 * seconds.log2()).round().clamp(-12000.0, 8000.0) as i16
}

fn le16(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}
fn le32(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

/// The chunks of a RIFF list's body: (id, body).
fn chunks(mut b: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    while b.len() >= 8 {
        let id = [b[0], b[1], b[2], b[3]];
        let len = le32(b, 4) as usize;
        let body = &b[8..(8 + len).min(b.len())];
        out.push((id, body));
        let next = (8 + len + (len & 1)).min(b.len());
        b = &b[next..];
    }
    out
}

impl Font {
    pub fn new(name: &str) -> Font {
        Font {
            name: name.to_string(),
            ..Default::default()
        }
    }

    /// Reads a SoundFont from disk.
    pub fn read(path: &Path) -> Result<Font> {
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        Font::parse(&bytes).with_context(|| format!("{} is not a SoundFont", path.display()))
    }

    pub fn parse(b: &[u8]) -> Result<Font> {
        if b.len() < 12 || &b[..4] != b"RIFF" || &b[8..12] != b"sfbk" {
            bail!("not a SoundFont 2 file");
        }
        let len = (le32(b, 4) as usize + 8).min(b.len());
        let mut font = Font::default();
        let mut smpl: &[u8] = &[];
        let mut pdta: HashMap<[u8; 4], &[u8]> = HashMap::new();
        for (id, body) in chunks(&b[12..len]) {
            if &id != b"LIST" || body.len() < 4 {
                continue;
            }
            let kind = &body[..4];
            for (sub, data) in chunks(&body[4..]) {
                match kind {
                    b"INFO" => match &sub {
                        b"INAM" => font.name = read_name(data),
                        b"ICMT" => font.comment = read_name(data),
                        b"ifil" | b"ISFT" => {}
                        _ => font.info.push((sub, data.to_vec())),
                    },
                    b"sdta" if &sub == b"smpl" => smpl = data,
                    b"pdta" => {
                        pdta.insert(sub, data);
                    }
                    _ => {}
                }
            }
        }
        let get = |id: &[u8; 4], size: usize| -> Result<Vec<&[u8]>> {
            let data = pdta
                .get(id)
                .with_context(|| format!("no {} chunk", String::from_utf8_lossy(id)))?;
            Ok(data.chunks_exact(size).collect())
        };
        let (phdr, pbag, pmod, pgen) = (
            get(b"phdr", 38)?,
            get(b"pbag", 4)?,
            get(b"pmod", 10)?,
            get(b"pgen", 4)?,
        );
        let (inst, ibag, imod, igen) = (
            get(b"inst", 22)?,
            get(b"ibag", 4)?,
            get(b"imod", 10)?,
            get(b"igen", 4)?,
        );
        let shdr = get(b"shdr", 46)?;
        // The zones of records `from..to` of a bag list.
        let zones = |bags: &[&[u8]], mods: &[&[u8]], gens: &[&[u8]], from: usize, to: usize| {
            (from..to.min(bags.len().saturating_sub(1)))
                .map(|z| {
                    let (g0, m0) = (le16(bags[z], 0) as usize, le16(bags[z], 2) as usize);
                    let (g1, m1) = (le16(bags[z + 1], 0) as usize, le16(bags[z + 1], 2) as usize);
                    Zone {
                        gens: gens
                            .get(g0..g1.min(gens.len()))
                            .unwrap_or(&[])
                            .iter()
                            .map(|g| (le16(g, 0), [g[2], g[3]]))
                            .collect(),
                        mods: mods
                            .get(m0..m1.min(mods.len()))
                            .unwrap_or(&[])
                            .iter()
                            .map(|m| m[..10].try_into().unwrap())
                            .collect(),
                    }
                })
                .collect::<Vec<Zone>>()
        };
        // The last record of each list ends the one before it.
        for w in phdr.windows(2) {
            let (a, next) = (w[0], w[1]);
            font.presets.push(Preset {
                name: read_name(&a[..20]),
                program: le16(a, 20),
                bank: le16(a, 22),
                zones: zones(
                    &pbag,
                    &pmod,
                    &pgen,
                    le16(a, 24) as usize,
                    le16(next, 24) as usize,
                ),
                library: le32(a, 26),
                genre: le32(a, 30),
                morphology: le32(a, 34),
            });
        }
        for w in inst.windows(2) {
            let (a, next) = (w[0], w[1]);
            font.instruments.push(Instrument {
                name: read_name(&a[..20]),
                zones: zones(
                    &ibag,
                    &imod,
                    &igen,
                    le16(a, 20) as usize,
                    le16(next, 20) as usize,
                ),
            });
        }
        let pcm: Vec<i16> = smpl
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| i16::from_le_bytes(*c))
            .collect();
        for h in shdr.iter().take(shdr.len().saturating_sub(1)) {
            let (start, end) = (le32(h, 20) as usize, le32(h, 24) as usize);
            let (ls, le) = (le32(h, 28) as usize, le32(h, 32) as usize);
            let end = end.min(pcm.len());
            let start = start.min(end);
            let kind = le16(h, 44);
            font.samples.push(Sample {
                name: read_name(&h[..20]),
                pcm: pcm[start..end].to_vec(),
                loop_: (ls >= start && le > ls && le <= end)
                    .then(|| ((ls - start) as u32, (le - start) as u32)),
                rate: le32(h, 36),
                key: h[40],
                correction: h[41] as i8,
                link: le16(h, 42),
                kind,
                looped: false,
            });
        }
        // Played looped by some instrument.
        for i in &font.instruments {
            for z in &i.zones {
                let modes = z.get(GEN_SAMPLE_MODES).map_or(0, u16::from_le_bytes);
                if let Some(id) = z.get(GEN_SAMPLE_ID).map(u16::from_le_bytes) {
                    if let Some(s) = font.samples.get_mut(id as usize) {
                        s.looped |= modes & 1 == 1 && s.loop_.is_some();
                    }
                }
            }
        }
        Ok(font)
    }

    /// The SoundFont as a file.
    pub fn to_bytes(&self) -> Vec<u8> {
        fn sub(out: &mut Vec<u8>, id: &[u8], body: &[u8]) {
            out.extend_from_slice(id);
            out.extend_from_slice(&(body.len() as u32).to_le_bytes());
            out.extend_from_slice(body);
            if body.len() % 2 == 1 {
                out.push(0);
            }
        }
        fn list(out: &mut Vec<u8>, kind: &[u8], body: &[u8]) {
            out.extend_from_slice(b"LIST");
            out.extend_from_slice(&(body.len() as u32 + 4).to_le_bytes());
            out.extend_from_slice(kind);
            out.extend_from_slice(body);
        }
        fn zstr(s: &str) -> Vec<u8> {
            let mut v: Vec<u8> = s
                .chars()
                .map(|c| if c.is_ascii() { c as u8 } else { b'?' })
                .collect();
            v.push(0);
            if v.len() % 2 == 1 {
                v.push(0);
            }
            v
        }
        let mut info = Vec::new();
        sub(&mut info, b"ifil", &[2, 0, 4, 0]);
        sub(&mut info, b"isng", &zstr("EMU8000"));
        let name = if self.name.trim().is_empty() {
            "Samples"
        } else {
            self.name.trim()
        };
        sub(
            &mut info,
            b"INAM",
            &zstr(&name.chars().take(250).collect::<String>()),
        );
        for (id, data) in &self.info {
            if id != b"isng" && id != b"INAM" && id != b"ICMT" {
                sub(&mut info, id, data);
            }
        }
        if !self.comment.is_empty() {
            // At most 64 KB, as the format asks.
            let c: String = self.comment.chars().take(65_000).collect();
            sub(&mut info, b"ICMT", &zstr(&c));
        }
        sub(&mut info, b"ISFT", &zstr("Chippy"));

        let mut smpl = Vec::new();
        let mut shdr = Vec::new();
        for s in &self.samples {
            let start = (smpl.len() / 2) as u32;
            for x in &s.pcm {
                smpl.extend_from_slice(&x.to_le_bytes());
            }
            smpl.extend(std::iter::repeat_n(0u8, PAD * 2));
            let end = start + s.pcm.len() as u32;
            let (ls, le) = s
                .loop_
                .map_or((start, end), |(a, b)| (start + a, start + b));
            shdr.extend_from_slice(&name20(&s.name));
            for v in [start, end, ls, le, s.rate] {
                shdr.extend_from_slice(&v.to_le_bytes());
            }
            shdr.push(s.key);
            shdr.push(s.correction as u8);
            shdr.extend_from_slice(&s.link.to_le_bytes());
            shdr.extend_from_slice(&s.kind.to_le_bytes());
        }
        shdr.extend_from_slice(&name20("EOS"));
        shdr.extend_from_slice(&[0u8; 26]);

        // Zones into bag, modulator and generator lists.
        fn zones_out(zones: &[Zone], bag: &mut Vec<u8>, mods: &mut Vec<u8>, gens: &mut Vec<u8>) {
            for z in zones {
                bag.extend_from_slice(&((gens.len() / 4) as u16).to_le_bytes());
                bag.extend_from_slice(&((mods.len() / 10) as u16).to_le_bytes());
                for m in &z.mods {
                    mods.extend_from_slice(m);
                }
                for (op, amount) in &z.gens {
                    gens.extend_from_slice(&op.to_le_bytes());
                    gens.extend_from_slice(amount);
                }
            }
        }
        fn ends(bag: &mut Vec<u8>, mods: &mut Vec<u8>, gens: &mut Vec<u8>) {
            bag.extend_from_slice(&((gens.len() / 4) as u16).to_le_bytes());
            bag.extend_from_slice(&((mods.len() / 10) as u16).to_le_bytes());
            mods.extend_from_slice(&[0u8; 10]);
            gens.extend_from_slice(&[0u8; 4]);
        }
        let (mut phdr, mut pbag, mut pmod, mut pgen) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut presets: Vec<&Preset> = self.presets.iter().collect();
        presets.sort_by_key(|p| (p.bank, p.program));
        for p in presets {
            phdr.extend_from_slice(&name20(&p.name));
            phdr.extend_from_slice(&p.program.to_le_bytes());
            phdr.extend_from_slice(&p.bank.to_le_bytes());
            phdr.extend_from_slice(&((pbag.len() / 4) as u16).to_le_bytes());
            for v in [p.library, p.genre, p.morphology] {
                phdr.extend_from_slice(&v.to_le_bytes());
            }
            zones_out(&p.zones, &mut pbag, &mut pmod, &mut pgen);
        }
        phdr.extend_from_slice(&name20("EOP"));
        phdr.extend_from_slice(&[0u8; 4]);
        phdr.extend_from_slice(&((pbag.len() / 4) as u16).to_le_bytes());
        phdr.extend_from_slice(&[0u8; 12]);
        ends(&mut pbag, &mut pmod, &mut pgen);
        let (mut inst, mut ibag, mut imod, mut igen) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for i in &self.instruments {
            inst.extend_from_slice(&name20(&i.name));
            inst.extend_from_slice(&((ibag.len() / 4) as u16).to_le_bytes());
            zones_out(&i.zones, &mut ibag, &mut imod, &mut igen);
        }
        inst.extend_from_slice(&name20("EOI"));
        inst.extend_from_slice(&((ibag.len() / 4) as u16).to_le_bytes());
        ends(&mut ibag, &mut imod, &mut igen);

        let mut sdta = Vec::new();
        sub(&mut sdta, b"smpl", &smpl);
        let mut pdta = Vec::new();
        for (id, body) in [
            (b"phdr", &phdr),
            (b"pbag", &pbag),
            (b"pmod", &pmod),
            (b"pgen", &pgen),
            (b"inst", &inst),
            (b"ibag", &ibag),
            (b"imod", &imod),
            (b"igen", &igen),
            (b"shdr", &shdr),
        ] {
            sub(&mut pdta, id, body);
        }
        let mut body = Vec::new();
        list(&mut body, b"INFO", &info);
        list(&mut body, b"sdta", &sdta);
        list(&mut body, b"pdta", &pdta);
        let mut out = Vec::with_capacity(body.len() + 12);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(body.len() as u32 + 4).to_le_bytes());
        out.extend_from_slice(b"sfbk");
        out.extend_from_slice(&body);
        out
    }

    /// Saves the SoundFont to `path` (through a file beside it, so a
    /// SoundFont added to is never left half written).
    pub fn write(&self, path: &Path) -> Result<()> {
        if self.instruments.len() > u16::MAX as usize - 1
            || self.presets.len() > u16::MAX as usize - 1
        {
            bail!("too many instruments for one SoundFont");
        }
        // Their zones, and the settings in them, are counted in 16 bits
        // too: past that they would point at one another's.
        let presets: Vec<&Zone> = self.presets.iter().flat_map(|p| &p.zones).collect();
        let instruments: Vec<&Zone> = self.instruments.iter().flat_map(|i| &i.zones).collect();
        for zones in [presets, instruments] {
            let gens: usize = zones.iter().map(|z| z.gens.len()).sum();
            let mods: usize = zones.iter().map(|z| z.mods.len()).sum();
            if zones.len().max(gens).max(mods) > u16::MAX as usize {
                bail!("too many samples and settings for one SoundFont");
            }
        }
        let bytes = self.to_bytes();
        if bytes.len() as u64 > u32::MAX as u64 {
            bail!("too much sound for one SoundFont (4 GB)");
        }
        let tmp = path.with_extension("sf2.part");
        std::fs::write(&tmp, &bytes).with_context(|| format!("writing {}", tmp.display()))?;
        std::fs::rename(&tmp, path).with_context(|| format!("saving {}", path.display()))?;
        Ok(())
    }

    /// The (bank, program) slots taken.
    fn taken(&self) -> HashSet<(u16, u16)> {
        self.presets.iter().map(|p| (p.bank, p.program)).collect()
    }

    /// Adds the samples of `songs`: those it doesn't hold yet, and an
    /// instrument for each way they are played it doesn't have yet.
    pub fn add(&mut self, songs: &[Song], kits: Kits) -> Added {
        let mut added = Added::default();
        // The samples it holds, by their sound.
        let mut by_sound: HashMap<u64, usize> = self
            .samples
            .iter()
            .enumerate()
            .map(|(i, s)| (sound_key(&s.pcm, s.loop_.filter(|_| s.looped)), i))
            .collect();
        // Each tune's samples as they will be kept: (sample, how it is
        // played).
        let mut played: Vec<Vec<(usize, Playing)>> = Vec::new();
        for song in songs {
            let mut list = Vec::new();
            for r in &song.ripped {
                added.heard += 1;
                let (pcm, loop_) = stored_sound(r);
                let key = sound_key(&pcm, loop_);
                let i = match by_sound.get(&key) {
                    Some(&i) => i,
                    None => {
                        self.samples.push(Sample {
                            name: label(r),
                            pcm,
                            loop_,
                            looped: loop_.is_some(),
                            rate: (r.rate.round() as u32).max(1),
                            key: r.root_key.map_or(r.drum_key.unwrap_or(60), |k| {
                                k.round().clamp(0.0, 127.0) as u8
                            }),
                            correction: r.root_key.map_or(0, |k| {
                                ((k.round() - k) * 100.0).round().clamp(-50.0, 50.0) as i8
                            }),
                            link: 0,
                            kind: 1,
                        });
                        added.new_samples += 1;
                        by_sound.insert(key, self.samples.len() - 1);
                        self.samples.len() - 1
                    }
                };
                let playing = Playing::of(r, &self.samples[i]);
                list.push((i, playing));
            }
            played.push(list);
        }

        // The pitched instruments: those it has (single-zone instruments
        // a preset plays), then the new ones, the most played first, each
        // on its program's first free bank.
        let mut have: HashMap<Gens, (u16, u16)> = HashMap::new();
        for p in &self.presets {
            if p.bank == DRUM_BANK {
                continue;
            }
            if let Some(inst) = p.instrument().and_then(|i| self.instruments.get(i)) {
                if let [z] = &inst.zones[..] {
                    have.entry(z.gens.clone()).or_insert((p.bank, p.program));
                }
            }
        }
        // Each new instrument: how often it is played, its program, its name.
        let mut wanted: HashMap<Gens, (usize, u8, String)> = HashMap::new();
        let mut order = Vec::new();
        for (song, list) in songs.iter().zip(&played) {
            for (r, (i, playing)) in song.ripped.iter().zip(list) {
                if r.drum || r.root_key.is_none() {
                    continue;
                }
                let gens = playing.melodic_zone(*i);
                if have.contains_key(&gens) {
                    continue;
                }
                let e = wanted.entry(gens.clone()).or_insert_with(|| {
                    order.push(gens.clone());
                    (0, r.program.unwrap_or(0), preset_label(r))
                });
                e.0 += r.uses.max(1);
            }
        }
        order.sort_by_key(|g| std::cmp::Reverse(wanted[g].0));
        let mut taken = self.taken();
        for gens in order {
            let (_, program, name) = wanted[&gens].clone();
            let Some((bank, program)) = free_slot(&taken, program) else {
                break;
            };
            taken.insert((bank, program));
            let name = if bank == 0 {
                name
            } else {
                format!("{name} {}", bank + 1)
            };
            self.instruments.push(Instrument {
                name: name.clone(),
                zones: vec![Zone {
                    gens: gens.clone(),
                    mods: Vec::new(),
                }],
            });
            self.presets
                .push(preset(&name, bank, program, self.instruments.len() - 1));
            have.insert(gens, (bank, program));
            added.new_instruments += 1;
        }

        // The drums.
        let mut kit_of_song: Vec<u16> = Vec::new();
        let mut drum_key_of: Vec<HashMap<usize, u8>> = vec![HashMap::new(); songs.len()];
        match kits {
            Kits::One => {
                for (s, (song, list)) in songs.iter().zip(&played).enumerate() {
                    let mut drums: Vec<(usize, &Ripped, &(usize, Playing))> = song
                        .ripped
                        .iter()
                        .zip(list)
                        .enumerate()
                        .filter(|(_, (r, _))| r.drum || r.root_key.is_none())
                        .map(|(j, (r, p))| (j, r, p))
                        .collect();
                    drums.sort_by_key(|(_, r, _)| std::cmp::Reverse(r.uses));
                    for (j, r, (i, playing)) in drums {
                        let (_, key) = self.place_drum(0, r, *i, playing, &mut added, true);
                        drum_key_of[s].insert(j, key);
                    }
                    kit_of_song.push(0);
                }
            }
            Kits::PerSong => {
                for (s, (song, list)) in songs.iter().zip(&played).enumerate() {
                    let drums: Vec<usize> = (0..song.ripped.len())
                        .filter(|&j| song.ripped[j].drum || song.ripped[j].root_key.is_none())
                        .collect();
                    if drums.is_empty() {
                        kit_of_song.push(0);
                        continue;
                    }
                    let taken = self.taken();
                    let Some(program) = (0..128u16).find(|p| !taken.contains(&(DRUM_BANK, *p)))
                    else {
                        kit_of_song.push(0);
                        continue;
                    };
                    self.instruments.push(Instrument {
                        name: song.name.clone(),
                        zones: Vec::new(),
                    });
                    self.presets.push(preset(
                        &song.name,
                        DRUM_BANK,
                        program,
                        self.instruments.len() - 1,
                    ));
                    added.new_kits += 1;
                    let mut drums = drums;
                    drums.sort_by_key(|&j| std::cmp::Reverse(song.ripped[j].uses));
                    for j in drums {
                        let (i, playing) = &list[j];
                        let (_, key) = self.place_drum(
                            program,
                            &song.ripped[j],
                            *i,
                            playing,
                            &mut added,
                            false,
                        );
                        drum_key_of[s].insert(j, key);
                    }
                    kit_of_song.push(program);
                }
            }
        }

        // Where each tune's instruments went.
        for (s, (song, list)) in songs.iter().zip(&played).enumerate() {
            let mut remap = Remap {
                kit: kit_of_song.get(s).copied().unwrap_or(0) as u8,
                ..Default::default()
            };
            // The most played sample of each program and drum key decides.
            let mut by_uses: Vec<usize> = (0..song.ripped.len()).collect();
            by_uses.sort_by_key(|&j| std::cmp::Reverse(song.ripped[j].uses));
            for j in by_uses {
                let r = &song.ripped[j];
                let (i, playing) = &list[j];
                if r.drum || r.root_key.is_none() {
                    let k = r.drum_key.unwrap_or(38);
                    if let Some(&key) = drum_key_of[s].get(&j) {
                        remap.drum_keys.entry(k).or_insert(key);
                    }
                } else if let Some(&(bank, program)) = have.get(&playing.melodic_zone(*i)) {
                    remap
                        .programs
                        .entry(r.program.unwrap_or(0))
                        .or_insert((bank as u8, program as u8));
                }
            }
            added.remaps.push(remap);
        }
        added
    }

    /// Where a tune's own samples are in this SoundFont, as the MIDI made
    /// with it when it was exported has them ([`Added::remaps`]), without
    /// adding anything: each General MIDI program its pitched samples
    /// play with is the preset playing that sample (played the same way
    /// if one does), and its drums are in the kit holding most of them.
    /// None when the SoundFont holds none of its samples (it wasn't made
    /// from this tune).
    pub fn lookup(&self, ripped: &[Ripped]) -> Option<Remap> {
        let by_sound: HashMap<u64, usize> = self
            .samples
            .iter()
            .enumerate()
            .map(|(i, s)| (sound_key(&s.pcm, s.loop_.filter(|_| s.looped)), i))
            .collect();
        // Each sample of the tune the SoundFont holds: (ripped, sample,
        // how the tune plays it), the most played first.
        let mut found: Vec<(&Ripped, usize, Playing)> = ripped
            .iter()
            .filter_map(|r| {
                let (pcm, loop_) = stored_sound(r);
                let i = *by_sound.get(&sound_key(&pcm, loop_))?;
                Some((r, i, Playing::of(r, &self.samples[i])))
            })
            .collect();
        if found.is_empty() {
            return None;
        }
        found.sort_by_key(|(r, _, _)| std::cmp::Reverse(r.uses));
        let sample_of = |z: &Zone| z.get(GEN_SAMPLE_ID).map(|v| u16::from_le_bytes(v) as usize);
        let is_drum = |r: &Ripped| r.drum || r.root_key.is_none();

        let mut remap = Remap::default();
        // The pitched: (bank, program) of the presets playing one sample.
        let mut melodic: Vec<((u16, u16), &Zone)> = Vec::new();
        for p in &self.presets {
            if p.bank == DRUM_BANK {
                continue;
            }
            if let Some(inst) = p.instrument().and_then(|i| self.instruments.get(i)) {
                if let [z] = &inst.zones[..] {
                    melodic.push(((p.bank, p.program), z));
                }
            }
        }
        melodic.sort_by_key(|(slot, _)| *slot);
        for (r, i, playing) in found.iter().filter(|(r, _, _)| !is_drum(r)) {
            let program = r.program.unwrap_or(0);
            if remap.programs.contains_key(&program) {
                continue;
            }
            let gens = playing.melodic_zone(*i);
            let same = melodic.iter().find(|(_, z)| z.gens == gens);
            // Played otherwise (another envelope): the preset of its
            // program playing it, or any playing it.
            let near = || {
                let plays = |(_, z): &&((u16, u16), &Zone)| sample_of(z) == Some(*i);
                (melodic.iter().filter(plays))
                    .min_by_key(|((_, p), _)| (*p != program as u16) as u8)
            };
            if let Some(&((bank, prog), _)) = same.or_else(near) {
                remap.programs.insert(program, (bank as u8, prog as u8));
            }
        }

        // The drums: the kit holding most of them (by how much they're
        // played), and each one's key there.
        let drums: Vec<&(&Ripped, usize, Playing)> =
            found.iter().filter(|(r, _, _)| is_drum(r)).collect();
        if drums.is_empty() {
            return Some(remap);
        }
        let mut best: Option<(usize, u16, HashMap<u8, u8>)> = None;
        for p in self.presets.iter().filter(|p| p.bank == DRUM_BANK) {
            let Some(inst) = p.instrument().and_then(|i| self.instruments.get(i)) else {
                continue;
            };
            let mut keys = HashMap::new();
            let mut score = 0;
            for (r, i, playing) in &drums {
                let want = r.drum_key.unwrap_or(38);
                if keys.contains_key(&want) {
                    continue;
                }
                let single = |z: &&Zone| z.keys().0 == z.keys().1;
                let same = inst
                    .zones
                    .iter()
                    .filter(single)
                    .find(|z| z.gens == playing.drum_gens(*i, z.keys().0));
                let near = || {
                    (inst.zones.iter().filter(single))
                        .filter(|z| sample_of(z) == Some(*i))
                        .min_by_key(|z| (z.keys().0 as i16 - want as i16).abs())
                };
                if let Some(z) = same.or_else(near) {
                    keys.insert(want, z.keys().0);
                    score += r.uses.max(1);
                }
            }
            if score > best.as_ref().map_or(0, |b| b.0) {
                best = Some((score, p.program, keys));
            }
        }
        if let Some((_, kit, keys)) = best {
            remap.kit = kit as u8;
            remap.drum_keys = keys;
        }
        Some(remap)
    }

    /// Puts a drum in kit `program` (bank 128; made if it isn't there),
    /// on its General MIDI key or the nearest free one: its kit and key.
    /// When the kit is full and `spill`, it goes in the next kit.
    fn place_drum(
        &mut self,
        program: u16,
        r: &Ripped,
        sample: usize,
        playing: &Playing,
        added: &mut Added,
        spill: bool,
    ) -> (u16, u8) {
        let mut program = program;
        loop {
            let inst = match self
                .presets
                .iter()
                .find(|p| p.bank == DRUM_BANK && p.program == program)
                .and_then(|p| p.instrument())
                .filter(|&i| i < self.instruments.len())
            {
                Some(i) => i,
                None => {
                    let name = if program == 0 {
                        "Drum Kit".to_string()
                    } else {
                        format!("Drum Kit {}", program + 1)
                    };
                    self.instruments.push(Instrument {
                        name: name.clone(),
                        zones: Vec::new(),
                    });
                    self.presets.push(preset(
                        &name,
                        DRUM_BANK,
                        program,
                        self.instruments.len() - 1,
                    ));
                    added.new_kits += 1;
                    self.instruments.len() - 1
                }
            };
            let want = r.drum_key.unwrap_or(38);
            // Already in the kit, played the same way: that key.
            let zones = &self.instruments[inst].zones;
            if let Some(z) = zones.iter().find(|z| {
                let (lo, hi) = z.keys();
                lo == hi && z.gens == playing.drum_gens(sample, lo)
            }) {
                return (program, z.keys().0);
            }
            let used: HashSet<u8> = zones
                .iter()
                .flat_map(|z| {
                    let (lo, hi) = z.keys();
                    lo..=hi
                })
                .collect();
            if let Some(key) = nearest_free(want, &used) {
                self.instruments[inst].zones.push(Zone {
                    gens: playing.drum_gens(sample, key),
                    mods: Vec::new(),
                });
                added.new_drums += 1;
                return (program, key);
            }
            if !spill || program >= 127 {
                return (program, want);
            }
            program += 1;
        }
    }
}

fn preset(name: &str, bank: u16, program: u16, instrument: usize) -> Preset {
    Preset {
        name: name.to_string(),
        program,
        bank,
        zones: vec![Zone {
            gens: vec![(GEN_INSTRUMENT, (instrument as u16).to_le_bytes())],
            mods: Vec::new(),
        }],
        library: 0,
        genre: 0,
        morphology: 0,
    }
}

/// The free (bank, program) nearest `program`: its first free bank, else
/// another program's.
fn free_slot(taken: &HashSet<(u16, u16)>, program: u8) -> Option<(u16, u16)> {
    let program = program.min(127) as u16;
    (0..128u16)
        .map(|b| (b, program))
        .chain((0..128u16).flat_map(|b| (0..128u16).map(move |p| (b, p))))
        .find(|s| !taken.contains(s))
}

/// The free key nearest `want` (above it first), if any is.
fn nearest_free(want: u8, used: &HashSet<u8>) -> Option<u8> {
    let want = want.min(127) as i16;
    (0..128i16)
        .flat_map(|d| [want + d, want - d])
        .filter(|k| (0..128).contains(k))
        .map(|k| k as u8)
        .find(|k| !used.contains(k))
}

/// A ripped sample's sound as kept: 16-bit, a short loop played over
/// until it is long enough for every player.
fn stored_sound(r: &Ripped) -> (Vec<i16>, Option<(u32, u32)>) {
    let mut pcm: Vec<i16> = r
        .sound
        .pcm
        .iter()
        .map(|x| (x.clamp(-1.0, 1.0) * 32767.0).round() as i16)
        .collect();
    let loop_ = r.sound.loop_start.filter(|&l| l < pcm.len()).map(|l| {
        let one: Vec<i16> = pcm[l..].to_vec();
        while pcm.len() - l < MIN_LOOP {
            pcm.extend_from_slice(&one);
        }
        (l as u32, pcm.len() as u32)
    });
    (pcm, loop_)
}

/// A sample's sound, for telling samples apart.
fn sound_key(pcm: &[i16], loop_: Option<(u32, u32)>) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |v: u64| h = (h ^ v).wrapping_mul(0x100_0000_01b3);
    match loop_ {
        Some((a, b)) => {
            eat(a as u64);
            eat(b as u64);
        }
        None => eat(u64::MAX),
    }
    eat(pcm.len() as u64);
    for &x in pcm {
        eat(x as u16 as u64);
    }
    h
}

/// What a ripped sample is called, without its number and kind: "Strings
/// (A4)", "Acoustic Snare".
fn label(r: &Ripped) -> String {
    let n = r.name.trim();
    let n = n
        .trim_start_matches(|c: char| c.is_ascii_digit())
        .trim_start();
    let n = n
        .strip_prefix("Instrument - ")
        .or_else(|| n.strip_prefix("Drum - "))
        .unwrap_or(n);
    if n.is_empty() {
        return "Sample".into();
    }
    // Too long for the format's 20 bytes: without what's in brackets
    // ("Strings (A4)", a module's "sq32clic.wav (Square Lead)").
    match n.find(" (") {
        Some(i) if n.len() > 19 && i > 0 => n[..i].to_string(),
        _ => n.to_string(),
    }
}

/// A pitched instrument's preset name: its label without its note.
fn preset_label(r: &Ripped) -> String {
    let l = label(r);
    match l.rfind(" (") {
        Some(i) if l.ends_with(')') && r.root_key.is_some() => {
            let inner = &l[i + 2..l.len() - 1];
            // "(A4)", "(C#3)": a note.
            if inner.len() <= 4 && inner.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                return l[..i].to_string();
            }
            l
        }
        _ => l,
    }
}

/// How a sample is played: its pitch where it is kept, and its envelope.
#[derive(Clone, Debug)]
struct Playing {
    /// The key it sounds at when played at the rate it is kept at
    /// (fractional), if pitched.
    key_at_kept: f64,
    /// How far the rate it is kept at puts it from the rate the tune plays
    /// it at, in semitones.
    shift: f64,
    looped: bool,
    adsr: Option<chippy_core::notes::instrument::Adsr>,
    /// How long it lasts as the tune plays it, seconds.
    seconds: f64,
    hat: bool,
}

impl Playing {
    fn of(r: &Ripped, kept: &Sample) -> Playing {
        // Kept at another rate than this tune plays it at (the same sound
        // played elsewhere at another): the pitch moves with it.
        let shift = 12.0 * (kept.rate as f64 / r.rate.max(1.0)).log2();
        let key = r.root_key.unwrap_or(r.drum_key.unwrap_or(38) as f64);
        Playing {
            key_at_kept: key + shift,
            shift,
            looped: kept.looped,
            adsr: r.adsr,
            seconds: r.sound.pcm.len() as f64 / r.rate.max(1.0),
            hat: matches!(r.drum_key, Some(42 | 44 | 46)),
        }
    }

    /// The root key and fine tuning that make the sample sound as the
    /// tune plays it: a pitched one across the keys, a drum (`on` its key)
    /// at the rate the tune plays it.
    fn tuning(&self, on: Option<u8>) -> (u8, i16) {
        let k = match on {
            Some(on) => on as f64 + self.shift,
            None => self.key_at_kept,
        };
        let root = k.round().clamp(0.0, 127.0);
        let fine = ((root - k) * 100.0).round().clamp(-99.0, 99.0) as i16;
        (root as u8, fine)
    }

    fn envelope(&self, gens: &mut Vec<(u16, [u8; 2])>) {
        let g = |op: u16, v: i16| (op, v.to_le_bytes());
        match self.adsr {
            Some(a) => {
                gens.push(g(GEN_ATTACK_VOL, timecents(a.attack_ms / 1000.0)));
                let sustain_cb = if a.sustain <= 0.0 {
                    1440.0
                } else {
                    (-200.0 * a.sustain.log10()).clamp(0.0, 1440.0)
                };
                // The format's decay time is for the whole fall (96 dB):
                // the time to the sustain level is a part of it.
                let decay = if a.sustain > 0.0 && sustain_cb >= 10.0 {
                    a.decay_ms * 1440.0 / sustain_cb
                } else {
                    a.decay_ms
                };
                if decay > 0.0 {
                    gens.push(g(GEN_DECAY_VOL, timecents(decay / 1000.0)));
                }
                gens.push(g(GEN_SUSTAIN_VOL, sustain_cb.round() as i16));
                gens.push(g(
                    GEN_RELEASE_VOL,
                    timecents(a.release_ms.max(8.0) / 1000.0),
                ));
            }
            None => gens.push(g(GEN_RELEASE_VOL, timecents(0.1))),
        }
    }

    /// A pitched instrument's one zone, over all keys.
    fn melodic_zone(&self, sample: usize) -> Vec<(u16, [u8; 2])> {
        let (root, fine) = self.tuning(None);
        let mut gens = Vec::new();
        self.envelope(&mut gens);
        if fine != 0 {
            gens.push((GEN_FINE_TUNE, fine.to_le_bytes()));
        }
        gens.push((GEN_SAMPLE_MODES, (self.looped as i16).to_le_bytes()));
        gens.push((GEN_ROOT_KEY, (root as i16).to_le_bytes()));
        gens.push((GEN_SAMPLE_ID, (sample as u16).to_le_bytes()));
        gens
    }

    /// A drum's zone, on `key`: it plays at the pitch the tune plays it
    /// at, through, however short the note (unless it loops).
    fn drum_gens(&self, sample: usize, key: u8) -> Vec<(u16, [u8; 2])> {
        let (root, fine) = self.tuning(Some(key));
        let mut gens = vec![(GEN_KEY_RANGE, [key, key])];
        let g = |op: u16, v: i16| (op, v.to_le_bytes());
        match self.adsr {
            Some(_) => self.envelope(&mut gens),
            None if self.looped => gens.push(g(GEN_RELEASE_VOL, timecents(0.1))),
            None => gens.push(g(
                GEN_RELEASE_VOL,
                timecents(self.seconds.clamp(0.05, 10.0)),
            )),
        }
        if self.hat {
            gens.push(g(GEN_EXCLUSIVE_CLASS, HAT_CLASS));
        }
        if fine != 0 {
            gens.push(g(GEN_FINE_TUNE, fine));
        }
        gens.push(g(GEN_PAN, 0));
        gens.push(g(GEN_SAMPLE_MODES, self.looped as i16));
        gens.push(g(GEN_ROOT_KEY, root as i16));
        gens.push((GEN_SAMPLE_ID, (sample as u16).to_le_bytes()));
        gens
    }
}

/// Whether Chippy made the SoundFont at `path` (its software, in its INFO
/// at the start, says so), read without reading the rest.
pub fn made_by_chippy(path: &Path) -> bool {
    use std::io::Read;
    let mut head = Vec::new();
    let Ok(f) = std::fs::File::open(path) else {
        return false;
    };
    if f.take(16 << 10).read_to_end(&mut head).is_err() {
        return false;
    }
    if head.len() < 12 || &head[..4] != b"RIFF" || &head[8..12] != b"sfbk" {
        return false;
    }
    chunks(&head[12..]).iter().any(|(id, body)| {
        id == b"LIST"
            && body.starts_with(b"INFO")
            && chunks(&body[4..])
                .iter()
                .any(|(sub, data)| sub == b"ISFT" && data.starts_with(b"Chippy"))
    })
}

/// A SoundFont's file without its sound: its INFO and its presets,
/// instruments and sample headers, read past the sound (which can be
/// hundreds of megabytes) without reading it.
fn read_without_sound(path: &Path) -> Result<Font> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path)?;
    let mut head = [0u8; 12];
    f.read_exact(&mut head)?;
    if &head[..4] != b"RIFF" || &head[8..12] != b"sfbk" {
        bail!("not a SoundFont 2 file");
    }
    let end = (le32(&head, 4) as u64 + 8).min(f.metadata()?.len());
    let mut kept = Vec::new();
    let mut pos = 12u64;
    while pos + 12 <= end {
        let mut h = [0u8; 12];
        f.seek(SeekFrom::Start(pos))?;
        f.read_exact(&mut h)?;
        let len = le32(&h, 4) as u64;
        if &h[..4] == b"LIST" && &h[8..12] != b"sdta" && (4..64 << 20).contains(&len) {
            let mut body = vec![0u8; len as usize - 4];
            f.read_exact(&mut body)?;
            kept.extend_from_slice(&h);
            kept.extend_from_slice(&body);
        }
        pos += 8 + len + (len & 1);
    }
    let mut b = Vec::with_capacity(kept.len() + 12);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(kept.len() as u32 + 4).to_le_bytes());
    b.extend_from_slice(b"sfbk");
    b.extend_from_slice(&kept);
    Font::parse(&b)
}

/// How many presets and drums the SoundFont at `path` holds (for saying
/// what adding to it adds to), and its name; `None` if it isn't one
/// Chippy reads.
pub fn describe(path: &Path) -> Option<(String, usize, usize)> {
    let f = read_without_sound(path).ok()?;
    let drums = f
        .presets
        .iter()
        .filter(|p| p.bank == DRUM_BANK)
        .filter_map(|p| p.instrument())
        .filter_map(|i| f.instruments.get(i))
        .map(|i| i.zones.len())
        .sum();
    let presets = f.presets.iter().filter(|p| p.bank != DRUM_BANK).count();
    Some((f.name.clone(), presets, drums))
}

/// Makes or adds to a SoundFont: `songs` added to the one at `into` (kept
/// as it is but for what is added), or to a new one called `name`, saved
/// at `path`.
pub fn save(
    path: &Path,
    into: Option<&Path>,
    name: &str,
    songs: &[Song],
    kits: Kits,
) -> Result<Added> {
    let mut font = match into {
        Some(p) => Font::read(p)?,
        None => Font::new(name),
    };
    let added = font.add(songs, kits);
    let mut lines: Vec<String> = Vec::new();
    for (song, remap) in songs.iter().zip(&added.remaps) {
        let mut progs: Vec<_> = remap.programs.values().collect();
        progs.sort();
        progs.dedup();
        let progs: Vec<String> = progs.iter().map(|(b, p)| format!("{b}:{p}")).collect();
        lines.push(format!(
            "{}: {}{}",
            song.name,
            if progs.is_empty() {
                "no instruments".to_string()
            } else {
                format!("instruments {}", progs.join(" "))
            },
            if remap.drum_keys.is_empty() {
                String::new()
            } else {
                format!(", drums in kit 128:{}", remap.kit)
            }
        ));
    }
    if !lines.is_empty() {
        if font.comment.is_empty() {
            font.comment = "Made by Chippy from the samples of each tune (bank:program).".into();
        }
        font.comment.push('\n');
        font.comment.push_str(&lines.join("\n"));
    }
    font.write(path)?;
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chippy_core::notes::instrument::Adsr;
    use chippy_core::notes::SamplePcm;
    use std::sync::Arc;

    fn tone(seed: f32, len: usize) -> Vec<f32> {
        (0..len).map(|i| ((i as f32) * seed).sin() * 0.5).collect()
    }

    fn pitched(name: &str, seed: f32, program: u8, uses: usize) -> Ripped {
        Ripped {
            name: format!("01 Instrument - {name} (A4)"),
            drum: false,
            sound: Arc::new(SamplePcm {
                pcm: tone(seed, 800),
                loop_start: Some(400),
                rate: 32_000.0,
            }),
            rate: 32_000.0,
            root_key: Some(69.2),
            drum_key: None,
            program: Some(program),
            uses,
            adsr: Some(Adsr {
                attack_ms: 0.0,
                decay_ms: 100.0,
                sustain: 0.5,
                release_ms: 8.0,
            }),
        }
    }

    fn drum(name: &str, seed: f32, key: u8, uses: usize) -> Ripped {
        Ripped {
            name: format!("02 Drum - {name}"),
            drum: true,
            sound: Arc::new(SamplePcm {
                pcm: tone(seed, 3000),
                loop_start: None,
                rate: 16_000.0,
            }),
            rate: 16_000.0,
            root_key: None,
            drum_key: Some(key),
            program: None,
            uses,
            adsr: None,
        }
    }

    fn song(name: &str, ripped: Vec<Ripped>) -> Song {
        Song {
            name: name.into(),
            ripped,
        }
    }

    fn synth_plays(bytes: &[u8]) -> rustysynth::SoundFont {
        let mut cur = std::io::Cursor::new(bytes.to_vec());
        rustysynth::SoundFont::new(&mut cur).expect("RustySynth reads it")
    }

    #[test]
    fn keeps_each_sample_once_across_tunes() {
        let strings = pitched("Strings", 0.05, 48, 10);
        let flute = pitched("Flute", 0.07, 73, 4);
        let snare = drum("Acoustic Snare", 0.3, 38, 20);
        let kick = drum("Bass Drum 1", 0.01, 36, 30);
        let songs = vec![
            song("Title", vec![strings.clone(), snare.clone(), kick.clone()]),
            song(
                "Battle",
                vec![strings.clone(), flute.clone(), snare.clone()],
            ),
        ];
        let mut f = Font::new("Game");
        let a = f.add(&songs, Kits::One);
        assert_eq!(a.heard, 6);
        assert_eq!(a.new_samples, 4);
        assert_eq!(a.new_instruments, 2);
        assert_eq!(a.new_drums, 2);
        assert_eq!(a.new_kits, 1);
        assert_eq!(f.samples.len(), 4);
        // Strings on program 48, the flute on 73, bank 0; the kit at 128.
        let at = |b: u16, p: u16| f.presets.iter().find(|x| x.bank == b && x.program == p);
        assert_eq!(at(0, 48).unwrap().name, "Strings");
        assert_eq!(at(0, 73).unwrap().name, "Flute");
        assert!(at(DRUM_BANK, 0).is_some());
        assert_eq!(a.remaps[1].programs[&48], (0, 48));
        assert_eq!(a.remaps[0].drum_keys[&38], 38);
        assert_eq!(a.remaps[0].drum_keys[&36], 36);
        let bytes = f.to_bytes();
        let sf = synth_plays(&bytes);
        assert_eq!(sf.get_presets().len(), 3);
        assert_eq!(sf.get_sample_headers().len(), 4);
    }

    #[test]
    fn a_second_strings_goes_on_the_next_bank_and_a_second_snare_beside() {
        let songs = vec![
            song(
                "A",
                vec![pitched("Strings", 0.05, 48, 3), drum("Snare", 0.3, 38, 2)],
            ),
            song(
                "B",
                vec![pitched("Strings", 0.09, 48, 9), drum("Snare", 0.2, 38, 5)],
            ),
        ];
        let mut f = Font::new("Game");
        let a = f.add(&songs, Kits::One);
        // B's strings are played more: bank 0; A's on bank 1.
        assert_eq!(a.remaps[1].programs[&48], (0, 48));
        assert_eq!(a.remaps[0].programs[&48], (1, 48));
        let names: Vec<&str> = f.presets.iter().map(|p| p.name.as_str()).collect();
        assert!(names.contains(&"Strings 2"), "{names:?}");
        // Both snares in the one kit, on 38 and the next free key.
        let keys = [a.remaps[0].drum_keys[&38], a.remaps[1].drum_keys[&38]];
        assert!(keys.contains(&38) && keys.contains(&39), "{keys:?}");
        synth_plays(&f.to_bytes());
    }

    #[test]
    fn a_kit_per_tune() {
        let songs = vec![
            song("Title", vec![drum("Snare", 0.3, 38, 2)]),
            song("Battle", vec![drum("Snare", 0.2, 38, 5)]),
        ];
        let mut f = Font::new("Game");
        let a = f.add(&songs, Kits::PerSong);
        assert_eq!(a.new_kits, 2);
        assert_eq!((a.remaps[0].kit, a.remaps[1].kit), (0, 1));
        assert_eq!(a.remaps[1].drum_keys[&38], 38);
        let kit = f
            .presets
            .iter()
            .find(|p| p.bank == DRUM_BANK && p.program == 1)
            .unwrap();
        assert_eq!(kit.name, "Battle");
    }

    #[test]
    fn adding_again_adds_only_whats_new() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Game.sf2");
        let first = vec![song(
            "Title",
            vec![pitched("Strings", 0.05, 48, 3), drum("Snare", 0.3, 38, 2)],
        )];
        let a = save(&path, None, "Game", &first, Kits::One).unwrap();
        assert_eq!((a.new_samples, a.new_instruments, a.new_drums), (2, 1, 1));
        let back = Font::read(&path).unwrap();
        assert_eq!(back.name, "Game");
        assert!(
            back.comment.contains("Title: instruments 0:48"),
            "{}",
            back.comment
        );
        // The same tune again, and one more instrument.
        let second = vec![song(
            "Battle",
            vec![
                pitched("Strings", 0.05, 48, 3),
                drum("Snare", 0.3, 38, 2),
                pitched("Flute", 0.07, 73, 1),
            ],
        )];
        let b = save(&path, Some(&path), "", &second, Kits::One).unwrap();
        assert_eq!(
            (b.new_samples, b.new_instruments, b.new_drums, b.new_kits),
            (1, 1, 0, 0)
        );
        assert_eq!(b.remaps[0].programs[&48], (0, 48));
        assert_eq!(b.remaps[0].drum_keys[&38], 38);
        let f = Font::read(&path).unwrap();
        assert_eq!(f.samples.len(), 3);
        assert_eq!(describe(&path), Some(("Game".to_string(), 2, 1)));
        assert_eq!(describe(&dir.path().join("none.sf2")), None);
        assert_eq!(f.presets.len(), 3);
        assert!(f.comment.contains("Battle"));
        // What was read is written back the same.
        assert_eq!(Font::parse(&f.to_bytes()).unwrap(), f);
        synth_plays(&std::fs::read(&path).unwrap());
    }

    #[test]
    fn plays_a_tune_through_the_soundfont() {
        use chippy_core::notes::{Note, Part, Transcription};
        let songs = vec![song(
            "Title",
            vec![pitched("Strings", 0.05, 48, 3), drum("Snare", 0.3, 38, 2)],
        )];
        let mut f = Font::new("Game");
        let a = f.add(&songs, Kits::One);
        let note = |key: u8| Note {
            start_ms: 0.0,
            dur_ms: 400.0,
            key,
            velocity: 100,
            legato: false,
        };
        let t = Transcription {
            parts: vec![
                Part::new("Strings", 48, vec![note(69)]),
                Part::drums("Drums", vec![note(38)]),
            ],
            ..Default::default()
        };
        let midi = chippy_core::notes::midi::write_mapped(&t, "Title", None, Some(&a.remaps[0]));
        let sf = Arc::new(synth_plays(&f.to_bytes()));
        let settings = rustysynth::SynthesizerSettings::new(44_100);
        let synth = rustysynth::Synthesizer::new(&sf, &settings).unwrap();
        let mut seq = rustysynth::MidiFileSequencer::new(synth);
        let mut cur = std::io::Cursor::new(midi);
        let mf = Arc::new(rustysynth::MidiFile::new(&mut cur).unwrap());
        seq.play(&mf, false);
        let (mut l, mut r) = (vec![0f32; 8820], vec![0f32; 8820]);
        seq.render(&mut l, &mut r);
        let peak = l.iter().chain(&r).fold(0f32, |m, x| m.max(x.abs()));
        assert!(peak > 0.01, "it sounds: {peak}");
    }

    #[test]
    fn short_loops_are_lengthened_and_names_cut() {
        let mut r = pitched("A very long instrument name indeed", 0.05, 0, 1);
        r.sound = Arc::new(SamplePcm {
            pcm: tone(0.1, 40),
            loop_start: Some(24),
            rate: 32_000.0,
        });
        let (pcm, l) = stored_sound(&r);
        let (a, b) = l.unwrap();
        assert_eq!(a, 24);
        assert!(b - a >= MIN_LOOP as u32 && b as usize == pcm.len());
        assert_eq!(pcm[24..40], pcm[40..56]);
        assert_eq!(name20("Ünïcode – name that is far too long")[19], 0);
    }

    #[test]
    fn finds_each_tunes_instruments_again() {
        let songs = vec![
            song(
                "A",
                vec![pitched("Strings", 0.05, 48, 3), drum("Snare", 0.3, 38, 2)],
            ),
            song(
                "B",
                vec![
                    pitched("Strings", 0.09, 48, 9),
                    pitched("Flute", 0.07, 73, 4),
                    drum("Snare", 0.2, 38, 5),
                    drum("Kick", 0.01, 36, 7),
                ],
            ),
        ];
        let other = vec![pitched("Organ", 0.11, 19, 3)];
        for kits in [Kits::One, Kits::PerSong] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("Game.sf2");
            let a = save(&path, None, "Game", &songs, kits).unwrap();
            assert!(made_by_chippy(&path));
            // As saved and read back, each tune's samples are where the
            // MIDI exported with it has them.
            let f = Font::read(&path).unwrap();
            for (song, remap) in songs.iter().zip(&a.remaps) {
                assert_eq!(f.lookup(&song.ripped).as_ref(), Some(remap), "{kits:?}");
            }
            assert_eq!(a.remaps[0].programs[&48], (1, 48));
            // Another tune's: not in it.
            assert_eq!(f.lookup(&other), None);
        }
    }

    #[test]
    fn finds_a_sample_played_another_way() {
        let mut f = Font::new("Game");
        f.add(
            &[song("A", vec![pitched("Strings", 0.05, 48, 3)])],
            Kits::One,
        );
        let mut s = pitched("Strings", 0.05, 48, 3);
        s.adsr = None;
        assert_eq!(f.lookup(&[s]).unwrap().programs[&48], (0, 48));
    }

    #[test]
    fn only_chippys_soundfonts_are_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Other.sf2");
        let mut bytes = Font::new("Other").to_bytes();
        let at = bytes.windows(4).position(|w| w == b"ISFT").unwrap();
        bytes[at + 8..at + 14].copy_from_slice(b"Polyph");
        std::fs::write(&path, &bytes).unwrap();
        assert!(!made_by_chippy(&path));
        assert!(!made_by_chippy(&dir.path().join("missing.sf2")));
    }
}
