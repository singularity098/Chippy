//! What a part is played on, at a glance: a microphone for vocals, the
//! instrument itself for a guitar or a bass, a kit for the drums, a
//! square, saw, triangle or sine wave for a chip's channels... Worked out
//! from the part's name (chip channels and tab file tracks are named for
//! what they are) and its General MIDI instrument. The icons are line
//! drawings on a 24 × 24 grid, as SVG path data (stroked, and filled),
//! the same as the app's other icons, so both the desktop and Android
//! draw them.

use chippy_core::notes::Part;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Vocals,
    ElectricGuitar,
    AcousticGuitar,
    Bass,
    Drums,
    Piano,
    Organ,
    Strings,
    Brass,
    Reed,
    Flute,
    Mallets,
    SquareWave,
    SawWave,
    TriangleWave,
    SineWave,
    Sample,
    Pad,
    Effects,
    Other,
}

/// Whether `name` has any of `words` in it, as whole words (lower case).
fn has_word(name: &str, words: &[&str]) -> bool {
    name.split(|c: char| !c.is_alphanumeric())
        .any(|w| words.contains(&w))
}

/// "Voice", "Lead voice": a singer; but not "Voice 3", a chip's channel.
fn sung_voice(name: &str) -> bool {
    let words: Vec<&str> = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    words.iter().enumerate().any(|(i, w)| {
        *w == "voice"
            && !words
                .get(i + 1)
                .is_some_and(|n| n.chars().all(|c| c.is_ascii_digit()))
    })
}

fn has(name: &str, parts: &[&str]) -> bool {
    parts.iter().any(|p| name.contains(p))
}

/// What `p` is played on.
pub fn kind_of(p: &Part) -> Kind {
    if p.drums {
        return Kind::Drums;
    }
    // The name first: chip channels say which waveform they are, and tab
    // files' tracks what they are ("Lead Vocals", "Bass", "Acoustic").
    let name = p.name.to_lowercase();
    // A merged part ("Pulse 1 + Pulse 2"), or "Voice 3 · Flute": the part
    // itself, before what it is played with.
    let own = name.split(" · ").next().unwrap_or(&name);
    if has(own, &["vocal", "vox", "singer", "choir", "lyric"])
        || has_word(own, &["voc", "sing"])
        || sung_voice(own)
    {
        return Kind::Vocals;
    }
    if has(own, &["drum", "perc", "kit", "noise"]) {
        return Kind::Drums;
    }
    if has(own, &["pulse", "square"]) || has_word(own, &["psg", "ay", "sn76489", "duty"]) {
        return Kind::SquareWave;
    }
    if has(own, &["triangle"]) {
        return Kind::TriangleWave;
    }
    if has(own, &["saw"]) {
        return Kind::SawWave;
    }
    if has(own, &["sine"]) || has_word(own, &["fm", "opl", "opn", "opm", "vrc7", "ym2612"]) {
        return Kind::SineWave;
    }
    if has(own, &["dmc", "dpcm", "pcm", "sample", "adpcm"]) {
        return Kind::Sample;
    }
    if has(own, &["bass"]) {
        return Kind::Bass;
    }
    if has(
        own,
        &["acoustic", "nylon", "classical", "steel gtr", "folk"],
    ) {
        return Kind::AcousticGuitar;
    }
    if has(
        own,
        &["guitar", "gtr", "dist", "overdrive", "lead gt", "rhythm gt"],
    ) {
        return Kind::ElectricGuitar;
    }
    if has(own, &["piano", "keys", "rhodes"]) {
        return Kind::Piano;
    }
    if has(own, &["organ"]) {
        return Kind::Organ;
    }
    if has(own, &["violin", "viola", "cello", "string"]) {
        return Kind::Strings;
    }
    if has(own, &["trumpet", "trombone", "horn", "brass", "tuba"]) {
        return Kind::Brass;
    }
    if has(own, &["sax", "clarinet", "oboe", "bassoon"]) {
        return Kind::Reed;
    }
    if has(own, &["flute", "piccolo", "recorder", "whistle", "ocarina"]) {
        return Kind::Flute;
    }
    // Then the General MIDI instrument it plays with.
    kind_of_program(p.program)
}

/// What General MIDI program `program` is.
pub fn kind_of_program(program: u8) -> Kind {
    match program & 0x7F {
        0..=7 => Kind::Piano,
        8..=15 => Kind::Mallets,
        16..=23 => Kind::Organ,
        24..=25 => Kind::AcousticGuitar,
        26..=31 => Kind::ElectricGuitar,
        32..=39 => Kind::Bass,
        40..=51 => Kind::Strings,
        52..=54 => Kind::Vocals,
        55 => Kind::Effects,
        56..=63 => Kind::Brass,
        64..=71 => Kind::Reed,
        72..=79 => Kind::Flute,
        80 => Kind::SquareWave,
        81 => Kind::SawWave,
        82 => Kind::Flute,
        83 => Kind::SquareWave,
        84 => Kind::ElectricGuitar,
        85 => Kind::Vocals,
        86..=87 => Kind::SawWave,
        88..=95 => Kind::Pad,
        96..=103 => Kind::Effects,
        104 | 106 | 107 => Kind::AcousticGuitar,
        105 => Kind::AcousticGuitar,
        108 => Kind::Mallets,
        109..=111 => Kind::Reed,
        112..=119 => Kind::Drums,
        _ => Kind::Effects,
    }
}

impl Kind {
    /// What it is, for a tooltip or a screen reader.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Vocals => "Vocals",
            Kind::ElectricGuitar => "Electric guitar",
            Kind::AcousticGuitar => "Acoustic guitar",
            Kind::Bass => "Bass",
            Kind::Drums => "Drums",
            Kind::Piano => "Piano",
            Kind::Organ => "Organ",
            Kind::Strings => "Strings",
            Kind::Brass => "Brass",
            Kind::Reed => "Reed",
            Kind::Flute => "Flute",
            Kind::Mallets => "Mallets",
            Kind::SquareWave => "Square wave",
            Kind::SawWave => "Saw wave",
            Kind::TriangleWave => "Triangle wave",
            Kind::SineWave => "Sine wave (FM)",
            Kind::Sample => "Samples",
            Kind::Pad => "Synth pad",
            Kind::Effects => "Effects",
            Kind::Other => "Instrument",
        }
    }

    /// The icon: (stroked path, filled path), on a 24 × 24 grid.
    pub fn icon(self) -> (&'static str, &'static str) {
        match self {
            // A microphone, tilted, in its cradle.
            Kind::Vocals => (
                "M 8.82 5.99 L 8.11 6.7 M 10.23 5.99 C 4.58 11.65 12.35 19.42 18.01 13.77 M 9.88 14.12 L 4.93 19.07",
                "M 19.42 4.58 L 19.42 4.58 A 3 3 45 0 1 19.42 8.82 L 15.54 12.71 A 3 3 45 0 1 11.29 12.71 L 11.29 12.71 A 3 3 45 0 1 11.29 8.46 L 15.18 4.58 A 3 3 45 0 1 19.42 4.58 Z",
            ),
            // A whole Stratocaster, tilted.
            Kind::ElectricGuitar => (
                "M 10.87 7.69 C 9.96 6.21 8.1 6.51 8.13 8.25 C 8.23 10.32 7.22 10.86 5.14 10.83 C 2.09 10.99 0.67 14.33 3.26 17.32 C 6.21 20.63 10.83 22.82 12.76 19.94 C 13.86 18.29 12.39 16.7 13.78 15.58 C 14.91 14.62 17.24 15.4 17.3 13.87 C 17.22 12.35 14.83 12.96 13.68 12.19 L 11.64 10.35 C 11.05 9.83 11.48 8.63 10.87 7.69 Z M 11.93 10.62 L 17.17 4.79 M 13.38 11.93 L 18.63 6.1 M 17.17 4.79 L 18.47 3.06 C 19.74 3.41 20.93 5.01 20.31 6.29 L 18.5 6.25",
                "M 9.23 12.15 L 12.15 14.77 A 0.49 0.49 42 0 1 12.18 15.46 L 11.92 15.75 A 0.49 0.49 42 0 1 11.23 15.79 L 8.31 13.16 A 0.49 0.49 42 0 1 8.28 12.47 L 8.54 12.18 A 0.49 0.49 42 0 1 9.23 12.15 Z M 6.94 14.69 L 9.85 17.32 A 0.49 0.49 42 0 1 9.89 18.01 L 9.62 18.3 A 0.49 0.49 42 0 1 8.93 18.34 L 6.02 15.71 A 0.49 0.49 42 0 1 5.98 15.02 L 6.24 14.73 A 0.49 0.49 42 0 1 6.94 14.69 Z",
            ),
            // An acoustic guitar's filled body, its soundhole open.
            Kind::AcousticGuitar => (
                "M 13.34 10.51 L 17.69 5.68",
                "M 13.34 10.51 C 11.48 8.84 9.7 8.58 8.51 10.2 C 7.65 11.45 7.6 11.81 6.32 11.73 C 4.33 11.55 3.38 12.31 2.67 13.69 C 1.59 16.09 2.92 18.35 4.77 20.03 C 6.63 21.7 9.02 22.78 11.29 21.45 C 12.59 20.61 13.25 19.58 12.86 17.62 C 12.65 16.36 13 16.27 14.15 15.29 C 15.64 13.93 15.2 12.19 13.34 10.51 Z M 8.36 12.76 A 2.2 2.2 42 1 1 11.63 15.7 A 2.2 2.2 42 1 1 8.36 12.76 Z M 18.68 2.94 L 20.31 4.41 A 0.6 0.6 42 0 1 20.36 5.26 L 19.35 6.37 A 0.6 0.6 42 0 1 18.51 6.42 L 16.87 4.95 A 0.6 0.6 42 0 1 16.83 4.1 L 17.83 2.99 A 0.6 0.6 42 0 1 18.68 2.94 Z",
            ),
            // A whole bass, long in the neck.
            Kind::Bass => (
                "M 10.06 8.1 C 8.57 6.71 7.18 8.2 7.17 10 C 7.3 11.8 5.86 11.85 3.7 11.93 C 0.47 12.4 -0.13 16.03 3 18.67 C 6.86 21.99 10.59 23.24 12.15 20.51 C 13.17 18.67 11.83 17.42 13.1 16.51 C 14.29 15.53 15.41 16.57 15.72 15.19 C 15.68 14.04 13.52 14.11 12.4 13.07 L 10.91 11.68 C 10.16 10.98 11.18 9.14 10.06 8.1 Z M 11.06 11.82 L 17.66 4.73 M 12.25 12.93 L 18.86 5.84",
                "M 17.07 4.17 L 18.81 2.31 C 20.56 2.82 21.93 4.94 20.75 6.21 L 19.45 6.4 Z M 7.73 13.59 L 10.71 16.38 A 0.51 0.51 43 0 1 10.73 17.1 L 10.18 17.69 A 0.51 0.51 43 0 1 9.46 17.72 L 6.47 14.94 A 0.51 0.51 43 0 1 6.45 14.21 L 7 13.62 A 0.51 0.51 43 0 1 7.73 13.59 Z",
            ),
            // A drum kit from the front.
            Kind::Drums => (
                "M 7 16 A 5 5 0 1 1 17 16 A 5 5 0 1 1 7 16 Z M 1.2 7 A 3.8 1.3 0 1 1 8.8 7 A 3.8 1.3 0 1 1 1.2 7 Z M 15.2 7 A 3.8 1.3 0 1 1 22.8 7 A 3.8 1.3 0 1 1 15.2 7 Z M 5 8 L 5 21.5 M 19 8 L 19 21.5 M 8 6 L 10 6 A 1 1 0 0 1 11 7 L 11 8.5 A 1 1 0 0 1 10 9.5 L 8 9.5 A 1 1 0 0 1 7 8.5 L 7 7 A 1 1 0 0 1 8 6 Z M 14 6 L 16 6 A 1 1 0 0 1 17 7 L 17 8.5 A 1 1 0 0 1 16 9.5 L 14 9.5 A 1 1 0 0 1 13 8.5 L 13 7 A 1 1 0 0 1 14 6 Z M 8.5 20 L 7 22.5 M 15.5 20 L 17 22.5",
                "M 10.4 16 A 1.6 1.6 0 1 1 13.6 16 A 1.6 1.6 0 1 1 10.4 16 Z",
            ),
            // A grand piano from above.
            Kind::Piano => (
                "M 4 3 L 9 3 C 15 3 12 10 17 11.5 C 21 12.7 20.5 17 20 18 L 20 21.5 L 4 21.5 Z M 4 17 L 20 17",
                "M 6.3 17 L 7.7 17 L 7.7 19.6 L 6.3 19.6 Z M 9 17 L 10.4 17 L 10.4 19.6 L 9 19.6 Z M 13 17 L 14.4 17 L 14.4 19.6 L 13 19.6 Z M 15.7 17 L 17.1 17 L 17.1 19.6 L 15.7 19.6 Z",
            ),
            // Organ pipes.
            Kind::Organ => (
                "M 3 20.5 L 21 20.5 M 4.5 20.5 L 4.5 11.5 L 7.5 11.5 L 7.5 20.5 M 7.5 20.5 L 7.5 7.5 L 10.5 7.5 L 10.5 20.5 M 10.5 20.5 L 10.5 3.5 L 13.5 3.5 L 13.5 20.5 M 13.5 20.5 L 13.5 7.5 L 16.5 7.5 L 16.5 20.5 M 16.5 20.5 L 16.5 11.5 L 19.5 11.5 L 19.5 20.5 M 5.2 17 L 6.8 17 M 8.2 17 L 9.8 17 M 11.2 17 L 12.8 17 M 14.2 17 L 15.8 17 M 17.2 17 L 18.8 17",
                "",
            ),
            // A violin, filled.
            Kind::Strings => (
                "",
                "M 14.25 9.32 C 12.33 7.71 10.63 7.72 9.56 9.3 C 8.8 10.36 9.8 11.2 9.03 12.12 C 8.26 13.04 6.5 11.56 4.7 13.7 C 2.77 16 3.89 18.25 5.57 19.66 C 7.26 21.07 9.66 21.79 11.59 19.49 C 13.39 17.34 11.63 15.87 12.4 14.95 C 13.17 14.03 14.17 14.86 15.08 13.93 C 16.45 12.6 16.16 10.93 14.25 9.32 Z M 18.84 3.38 L 19.3 3.77 A 0.6 0.6 40 0 1 19.37 4.61 L 15.65 9.05 A 0.6 0.6 40 0 1 14.8 9.13 L 14.34 8.74 A 0.6 0.6 40 0 1 14.27 7.9 L 18 3.45 A 0.6 0.6 40 0 1 18.84 3.38 Z M 17.69 2.42 L 17.84 2.55 A 0.4 0.4 40 0 1 17.89 3.11 L 16.87 4.33 A 0.4 0.4 40 0 1 16.3 4.38 L 16.15 4.26 A 0.4 0.4 40 0 1 16.1 3.69 L 17.13 2.47 A 0.4 0.4 40 0 1 17.69 2.42 Z M 20.3 4.6 L 20.45 4.73 A 0.4 0.4 40 0 1 20.5 5.29 L 19.47 6.52 A 0.4 0.4 40 0 1 18.91 6.57 L 18.75 6.44 A 0.4 0.4 40 0 1 18.7 5.88 L 19.73 4.65 A 0.4 0.4 40 0 1 20.3 4.6 Z",
            ),
            // A trumpet, tilted up.
            Kind::Brass => (
                "M 2.7 15.81 L 15.06 9.24 M 4.11 18.46 L 13.82 13.3 M 13.82 13.3 C 16.03 12.12 14.62 9.47 12.41 10.65 M 7.12 13.46 L 5 9.49 M 9.76 12.06 L 7.65 8.08 M 12.41 10.65 L 10.3 6.67",
                "M 14.06 8.41 C 16.26 7.24 17.19 4.71 18.45 1.77 L 23.38 11.04 C 20 10.01 17.53 9.62 15.33 10.8 Z M 3.71 9.61 A 1.2 1.2 -28 1 1 5.83 8.49 A 1.2 1.2 -28 1 1 3.71 9.61 Z M 6.36 8.2 A 1.2 1.2 -28 1 1 8.48 7.08 A 1.2 1.2 -28 1 1 6.36 8.2 Z M 9.01 6.8 A 1.2 1.2 -28 1 1 11.13 5.67 A 1.2 1.2 -28 1 1 9.01 6.8 Z",
            ),
            // A tenor saxophone, filled.
            Kind::Reed => (
                "",
                "M 3 3.5 L 8 3 C 11 2.5 12.5 4 12.5 7 L 12.5 15 C 12.5 18.5 16.5 18.5 16.5 15 L 16.5 11 L 14.8 9 L 22 9 L 20.5 11 L 20.5 15.5 C 20.5 24 8.5 24 8.5 15.5 L 8.5 7 C 8.5 5.8 8 5.3 7 5.4 L 3 5.8 Z M 9.6 9 A 0.9 0.9 0 1 1 11.4 9 A 0.9 0.9 0 1 1 9.6 9 Z M 9.6 12 A 0.9 0.9 0 1 1 11.4 12 A 0.9 0.9 0 1 1 9.6 12 Z M 9.6 15 A 0.9 0.9 0 1 1 11.4 15 A 0.9 0.9 0 1 1 9.6 15 Z",
            ),
            // A flute held across, filled, its keys open.
            Kind::Flute => (
                "",
                "M 3.6 16.87 L 17.72 4.16 A 2 2 -42 0 1 20.55 4.3 L 20.55 4.3 A 2 2 -42 0 1 20.4 7.13 L 6.28 19.84 A 2 2 -42 0 1 3.45 19.7 L 3.45 19.7 A 2 2 -42 0 1 3.6 16.87 Z M 9.1 14.61 A 0.9 0.9 -42 1 1 10.44 13.41 A 0.9 0.9 -42 1 1 9.1 14.61 Z M 11.33 12.6 A 0.9 0.9 -42 1 1 12.67 11.4 A 0.9 0.9 -42 1 1 11.33 12.6 Z M 13.56 10.59 A 0.9 0.9 -42 1 1 14.9 9.39 A 0.9 0.9 -42 1 1 13.56 10.59 Z M 15.79 8.59 A 0.9 0.9 -42 1 1 17.13 7.38 A 0.9 0.9 -42 1 1 15.79 8.59 Z M 5.53 17.82 A 1.2 1.2 -42 1 1 7.32 16.22 A 1.2 1.2 -42 1 1 5.53 17.82 Z",
            ),
            // A xylophone's bars, and two mallets.
            Kind::Mallets => (
                "M 6 8.5 L 11 2.5 M 18 8.5 L 13 2.5",
                "M 4.1 8.5 A 1.9 1.9 0 1 1 7.9 8.5 A 1.9 1.9 0 1 1 4.1 8.5 Z M 16.1 8.5 A 1.9 1.9 0 1 1 19.9 8.5 A 1.9 1.9 0 1 1 16.1 8.5 Z M 3.3 12 L 5.1 12 A 0.8 0.8 0 0 1 5.9 12.8 L 5.9 21.7 A 0.8 0.8 0 0 1 5.1 22.5 L 3.3 22.5 A 0.8 0.8 0 0 1 2.5 21.7 L 2.5 12.8 A 0.8 0.8 0 0 1 3.3 12 Z M 8.5 13 L 10.3 13 A 0.8 0.8 0 0 1 11.1 13.8 L 11.1 20.7 A 0.8 0.8 0 0 1 10.3 21.5 L 8.5 21.5 A 0.8 0.8 0 0 1 7.7 20.7 L 7.7 13.8 A 0.8 0.8 0 0 1 8.5 13 Z M 13.7 14 L 15.5 14 A 0.8 0.8 0 0 1 16.3 14.8 L 16.3 19.7 A 0.8 0.8 0 0 1 15.5 20.5 L 13.7 20.5 A 0.8 0.8 0 0 1 12.9 19.7 L 12.9 14.8 A 0.8 0.8 0 0 1 13.7 14 Z M 18.9 15 L 20.7 15 A 0.8 0.8 0 0 1 21.5 15.8 L 21.5 18.7 A 0.8 0.8 0 0 1 20.7 19.5 L 18.9 19.5 A 0.8 0.8 0 0 1 18.1 18.7 L 18.1 15.8 A 0.8 0.8 0 0 1 18.9 15 Z",
            ),
            Kind::SquareWave => (
                "M 2.5 12 L 2.5 7 L 7.25 7 L 7.25 17 L 12 17 L 12 7 L 16.75 7 L 16.75 17 L 21.5 17 L 21.5 12",
                "",
            ),
            Kind::SawWave => (
                "M 2.5 17 L 8.8 7 L 8.8 17 L 15.2 7 L 15.2 17 L 21.5 7 L 21.5 12",
                "",
            ),
            Kind::TriangleWave => (
                "M 2.5 12 L 4.9 7 L 9.6 17 L 14.4 7 L 19.1 17 L 21.5 12",
                "",
            ),
            Kind::SineWave => (
                "M 2.5 12 C 4.1 5 5.7 5 7.25 12 C 8.8 19 10.4 19 12 12 C 13.6 5 15.2 5 16.75 12 C 18.3 19 19.9 19 21.5 12",
                "",
            ),
            // A recorded waveform.
            Kind::Sample => (
                "M 3 11.5 L 3 12.5 M 5.5 9 L 5.5 15 M 8 6 L 8 18 M 10.5 9.5 L 10.5 14.5 M 13 4 L 13 20 M 15.5 8 L 15.5 16 M 18 10 L 18 14 M 20.5 11.5 L 20.5 12.5",
                "",
            ),
            // Soft waves, one over another.
            Kind::Pad => (
                "M 3 8 C 6 5 9 11 12 8 C 15 5 18 11 21 8 M 3 12.5 C 6 9.5 9 15.5 12 12.5 C 15 9.5 18 15.5 21 12.5 M 3 17 C 6 14 9 20 12 17 C 15 14 18 20 21 17",
                "",
            ),
            // Sparkles.
            Kind::Effects => (
                "M 10 3.5 L 11.6 9.4 L 17.5 11 L 11.6 12.6 L 10 18.5 L 8.4 12.6 L 2.5 11 L 8.4 9.4 Z M 18 14.5 L 18.7 16.8 L 21 17.5 L 18.7 18.2 L 18 20.5 L 17.3 18.2 L 15 17.5 L 17.3 16.8 Z",
                "",
            ),
            // A note.
            Kind::Other => (
                "M 9 18 L 9 5.6 L 19 3.6 L 19 16",
                "M 9 18 A 2.6 2.2 0 1 1 3.8 18 A 2.6 2.2 0 1 1 9 18 Z M 19 16 A 2.6 2.2 0 1 1 13.8 16 A 2.6 2.2 0 1 1 19 16 Z",
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(name: &str, program: u8) -> Kind {
        kind_of(&Part::new(name, program, Vec::new()))
    }

    #[test]
    fn kinds() {
        assert_eq!(named("Lead Vocals", 52), Kind::Vocals);
        assert_eq!(named("Pulse 1", 38), Kind::SquareWave);
        assert_eq!(named("Triangle", 33), Kind::TriangleWave);
        assert_eq!(named("VRC6 Saw", 81), Kind::SawWave);
        assert_eq!(named("FM 3", 81), Kind::SineWave);
        assert_eq!(named("Bass", 33), Kind::Bass);
        assert_eq!(named("Acoustic", 25), Kind::AcousticGuitar);
        assert_eq!(named("Rhythm Gtr", 30), Kind::ElectricGuitar);
        assert_eq!(named("Channel 3", 25), Kind::AcousticGuitar);
        assert_eq!(named("Channel 2", 29), Kind::ElectricGuitar);
        assert_eq!(named("Channel 1", 0), Kind::Piano);
        // A SNES voice is no singer.
        assert_eq!(named("Voice 3 · Flute", 73), Kind::Flute);
        assert_eq!(named("Voice 2", 0), Kind::Piano);
        assert_eq!(
            kind_of(&Part::drums("Drums (noise)", Vec::new())),
            Kind::Drums
        );
    }
}
