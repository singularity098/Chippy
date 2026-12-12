//! Parts muted (or soloed) in the guitar tab's list of parts: which MIDI
//! channels each track plays without, and which of its sound chip's
//! voices, for as long as the app runs (never saved). The tab view sets
//! them; the player hands them to the playing track's decoder: the MIDI
//! channels ([`chippy_core::Decoder::set_muted`]) to those playing through
//! the SoundFont (MIDI files, tab files, and chiptunes in MIDI mode), the
//! voices ([`chippy_core::Decoder::set_muted_voices`]) to the emulators
//! that can silence them.

use chippy_core::TrackRef;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

static MUTES: Mutex<Option<HashMap<TrackRef, u16>>> = Mutex::new(None);
static VOICES: Mutex<Option<HashMap<TrackRef, u64>>> = Mutex::new(None);
static SAMPLES: Mutex<Option<HashMap<TrackRef, Vec<u8>>>> = Mutex::new(None);
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Plays `track` without the MIDI channels set in `channels` (a bit each,
/// bit 0 being channel 1).
pub fn set(track: &TrackRef, channels: u16) {
    let mut m = MUTES.lock().unwrap();
    let m = m.get_or_insert_with(HashMap::new);
    let before = m.get(track).copied().unwrap_or(0);
    if channels == 0 {
        m.remove(track);
    } else {
        m.insert(track.clone(), channels);
    }
    if before != channels {
        GENERATION.fetch_add(1, Ordering::AcqRel);
    }
}

/// The MIDI channels `track` plays without.
pub fn get(track: &TrackRef) -> u16 {
    MUTES
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|m| m.get(track).copied())
        .unwrap_or(0)
}

/// Plays `track` without its sound chip's voices set in `voices`.
pub fn set_voices(track: &TrackRef, voices: u64) {
    let mut m = VOICES.lock().unwrap();
    let m = m.get_or_insert_with(HashMap::new);
    let before = m.get(track).copied().unwrap_or(0);
    if voices == 0 {
        m.remove(track);
    } else {
        m.insert(track.clone(), voices);
    }
    if before != voices {
        GENERATION.fetch_add(1, Ordering::AcqRel);
    }
}

/// The sound chip's voices `track` plays without.
pub fn voices(track: &TrackRef) -> u64 {
    VOICES
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|m| m.get(track).copied())
        .unwrap_or(0)
}

/// Plays `track` without the samples set in `table`, voice by voice (see
/// [`chippy_core::Decoder::set_muted_samples`]); empty for none.
pub fn set_samples(track: &TrackRef, table: Vec<u8>) {
    let mut m = SAMPLES.lock().unwrap();
    let m = m.get_or_insert_with(HashMap::new);
    let before = m.get(track).cloned().unwrap_or_default();
    let table = if table.iter().all(|&b| b == 0) {
        Vec::new()
    } else {
        table
    };
    if table.is_empty() {
        m.remove(track);
    } else {
        m.insert(track.clone(), table.clone());
    }
    if before != table {
        GENERATION.fetch_add(1, Ordering::AcqRel);
    }
}

/// The samples `track` plays without, voice by voice (empty for none).
pub fn samples(track: &TrackRef) -> Vec<u8> {
    SAMPLES
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|m| m.get(track).cloned())
        .unwrap_or_default()
}

/// Bumped each time something is muted or let back in.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}
