//! Nintendo DS sequences (SDAT): their notes come straight from the
//! sequence as the player runs it, keys and all. A part for each of the
//! sequence's tracks; what it plays is guessed from its samples (square
//! waves are leads, drum kits and noise drums).

use anyhow::Result;
use std::collections::HashMap;

use super::chips::{part, velocity};
use super::instrument::{self, Kind};
use super::{Note, Part, SampleInfo, SamplePcm, Transcription};
use crate::decode::sseq::{Event, Player, Swav, Voice};
use crate::decode::{sdat, DecodeOptions};
use crate::vfs::Location;

const TIMER_HZ: f64 = 33_513_982.0 / 2.0;

/// What a sample sounds like: an instrument, or the drum it is.
fn kind_of(swav: &Swav, root: u8, cache: &mut HashMap<usize, Kind>) -> Kind {
    let id = swav as *const Swav as usize;
    *cache.entry(id).or_insert_with(|| {
        let pcm: Vec<f32> = swav.data.iter().map(|&s| s as f32 / 32768.0).collect();
        let rate = TIMER_HZ / swav.timer.max(1) as f64;
        let loop_start = swav.looped.then_some(swav.loop_start);
        let hz = 440.0 * 2f64.powf((root as f64 - 69.0) / 12.0);
        let pitched = instrument::pitch(&pcm, loop_start, rate).is_some();
        let f = instrument::measure(&pcm, loop_start, rate, pitched.then_some(hz));
        instrument::classify("", &f, pitched, Some(root))
    })
}

pub fn transcribe(loc: &Location, sub: Option<u32>, max_ms: Option<u64>) -> Result<Transcription> {
    let opts = DecodeOptions::default();
    let song = sdat::song(loc, sub)?;
    let (len, fade) = crate::decode::sseq::length_ms(&song, &opts);
    let end = max_ms.unwrap_or(len + fade) as f64;
    let mut p = Player::new(song, 32_000);
    p.log = Some(Vec::new());
    while p.now_ms() < end {
        p.timer();
    }
    let log = p.log.take().unwrap_or_default();

    // Each channel's sounding note: (track, note, drum or program).
    let mut open: [Option<(usize, Note, Kind)>; 16] = Default::default();
    let mut tracks: Vec<(usize, Vec<(Note, Kind)>)> = Vec::new();
    let mut kinds = HashMap::new();
    // The samples played, in order of first use: each with its root key,
    // what it was taken for, and how many notes played it.
    let mut used: Vec<(std::sync::Arc<Swav>, u8, Kind, usize)> = Vec::new();
    let close = |o: &mut Option<(usize, Note, Kind)>,
                 ms: f64,
                 tracks: &mut Vec<(usize, Vec<(Note, Kind)>)>| {
        if let Some((t, mut n, k)) = o.take() {
            n.dur_ms = (ms - n.start_ms).max(1.0);
            match tracks.iter_mut().find(|(i, _)| *i == t) {
                Some((_, v)) => v.push((n, k)),
                None => tracks.push((t, vec![(n, k)])),
            }
        }
    };
    for e in log {
        match e {
            Event::On {
                ms,
                track,
                channel,
                key,
                velocity: vel,
                voice,
            } => {
                close(&mut open[channel], ms, &mut tracks);
                let kind = match &voice {
                    Voice::Square => Kind::Melodic(80),
                    Voice::Noise => Kind::Drum(42),
                    Voice::Sample { swav, root, kit } => match kind_of(swav, *root, &mut kinds) {
                        Kind::Melodic(_) if *kit => {
                            let f = instrument::measure(
                                &swav
                                    .data
                                    .iter()
                                    .map(|&s| s as f32 / 32768.0)
                                    .collect::<Vec<_>>(),
                                None,
                                TIMER_HZ / swav.timer.max(1) as f64,
                                None,
                            );
                            Kind::Drum(instrument::drum_for(&f))
                        }
                        k => k,
                    },
                };
                if let Voice::Sample { swav, root, .. } = &voice {
                    match used.iter_mut().find(|u| std::sync::Arc::ptr_eq(&u.0, swav)) {
                        Some(u) => u.3 += 1,
                        None => used.push((swav.clone(), *root, kind, 1)),
                    }
                }
                open[channel] = Some((
                    track,
                    Note {
                        start_ms: ms,
                        dur_ms: 0.0,
                        key,
                        velocity: velocity(vel, 127),
                        legato: false,
                    },
                    kind,
                ));
            }
            Event::Off { ms, channel } => close(&mut open[channel], ms, &mut tracks),
        }
    }
    for o in &mut open {
        close(o, end, &mut tracks);
    }

    let mut parts = Vec::new();
    let mut drums = Vec::new();
    for (t, notes) in tracks {
        let mut melodic = Vec::new();
        let mut programs: Vec<(f64, u8)> = Vec::new();
        for (n, k) in notes {
            match k {
                Kind::Drum(d) => drums.push(Note { key: d, ..n }),
                Kind::Melodic(p) => {
                    if programs.last().map(|x| x.1) != Some(p) {
                        programs.push((n.start_ms, p));
                    }
                    melodic.push(n);
                }
            }
        }
        if melodic.is_empty() {
            continue;
        }
        melodic.sort_by(|a, b| a.start_ms.total_cmp(&b.start_ms));
        let first = programs.first().map_or(0, |p| p.1);
        let mut part = part(format!("Track {}", t + 1), first, melodic);
        if programs.len() > 1 {
            part = part.with_programs(&programs);
        }
        parts.push(part);
    }
    if !drums.is_empty() {
        drums.sort_by(|a, b| a.start_ms.total_cmp(&b.start_ms));
        parts.push(Part::drums("Drums", drums));
    }
    let samples = used
        .into_iter()
        .enumerate()
        .map(|(i, (swav, root, kind, uses))| {
            let pcm: Vec<f32> = swav.data.iter().map(|&s| s as f32 / 32768.0).collect();
            let loop_start =
                (swav.looped && swav.loop_start < pcm.len()).then_some(swav.loop_start);
            SampleInfo {
                srcn: i.min(255) as u8,
                len: pcm.len(),
                looped: loop_start.is_some(),
                hz: matches!(kind, Kind::Melodic(_))
                    .then(|| 440.0 * 2f64.powf((root as f64 - 69.0) / 12.0)),
                clarity: 1.0,
                program: match kind {
                    Kind::Melodic(p) => Some(p),
                    _ => None,
                },
                drum_key: match kind {
                    Kind::Drum(k) => Some(k),
                    _ => None,
                },
                uses,
                pcm: Some(std::sync::Arc::new(SamplePcm {
                    pcm,
                    loop_start,
                    rate: TIMER_HZ / swav.timer.max(1) as f64,
                })),
                ..Default::default()
            }
        })
        .collect();
    Ok(Transcription {
        system: "Nintendo DS".into(),
        parts,
        samples,
        notes: vec![
            "Read from the sequence itself: the keys are exact; instruments are guessed \
             from how each sample sounds."
                .into(),
        ],
        meter: None,
    })
}
