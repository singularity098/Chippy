//! The sample pads on Android: the samples of the track being exported on
//! banks of 4×4 pads to play, rearrange and choose for export (see
//! [`chippy_engine::pads`]), shown as part of the export state. Layouts are
//! kept per track for as long as the app runs, and an export of that
//! track's samples follows them.

use anyhow::Result;
use crossbeam_channel::Receiver;
use std::collections::HashMap;

use chippy_core::vfs::TrackRef;
use chippy_engine::export::Format;
use chippy_engine::pads::{self, Board, Kit};

use super::Core;
use crate::types::{PadItem, PadsState};

#[derive(Default)]
pub struct PadsJob {
    /// The track the pads are open for (None: closed).
    track: Option<TrackRef>,
    title: String,
    /// What went wrong ripping its samples.
    error: Option<String>,
    loading: Option<(TrackRef, Receiver<Result<Kit>>)>,
    boards: HashMap<TrackRef, Board>,
    bank: usize,
}

impl PadsJob {
    pub fn board(&self, track: &TrackRef) -> Option<&Board> {
        self.boards.get(track)
    }

    fn current(&self) -> Option<&Board> {
        self.track.as_ref().and_then(|t| self.boards.get(t))
    }

    fn current_mut(&mut self) -> Option<&mut Board> {
        let t = self.track.as_ref()?;
        self.boards.get_mut(t)
    }
}

impl Core {
    /// The one track the export dialog is for, if its samples can be
    /// ripped.
    pub(super) fn pads_track(&self) -> Option<TrackRef> {
        let [row] = self.export.rows[..] else {
            return None;
        };
        let item = self.queue.items.get(row)?;
        Format::Samples
            .possible(&item.track)
            .then(|| item.track.clone())
    }

    /// "12 of 20 chosen", if the pads were opened for the track being
    /// exported.
    pub(super) fn pads_note(&self) -> String {
        let Some(b) = self.pads_track().and_then(|t| self.pads.board(&t)) else {
            return String::new();
        };
        let (chosen, total) = b.chosen_count();
        format!("{chosen} of {total} chosen")
    }

    /// The pads as shown, while they are open.
    pub(super) fn pads_state(&self) -> Option<PadsState> {
        let p = &self.pads;
        p.track.as_ref()?;
        let mut state = PadsState {
            title: p.title.clone(),
            status: p
                .error
                .clone()
                .unwrap_or_else(|| "Ripping the samples…".into()),
            ready: false,
            banks: Vec::new(),
            bank: 0,
            pads: Vec::new(),
            chosen: 0,
            chosen_text: String::new(),
        };
        let Some(b) = p.current() else {
            return Some(state);
        };
        let bank = p.bank.min(b.banks() - 1);
        state.pads = b
            .shown(bank)
            .into_iter()
            .map(|(slot, v)| {
                let (name, kind, chosen, note, looped) = match v.sample {
                    Some(s) => (
                        s.name,
                        if s.drum { 1 } else { 2 },
                        s.chosen,
                        s.note,
                        s.looped,
                    ),
                    None => (String::new(), 0, false, String::new(), false),
                };
                PadItem {
                    slot: slot as u32,
                    label: v.label,
                    name,
                    kind,
                    chosen,
                    note,
                    looped,
                }
            })
            .collect();
        state.banks = (0..b.banks()).map(pads::bank_name).collect();
        state.bank = bank as u32;
        let (chosen, total) = b.chosen_count();
        state.chosen = chosen as u32;
        state.chosen_text = format!(
            "{chosen} of {total} sample{} chosen",
            if total == 1 { "" } else { "s" }
        );
        state.status.clear();
        state.ready = true;
        Some(state)
    }

    /// Opens the sample pads for the track being exported, ripping its
    /// samples the first time.
    pub fn open_pads(&mut self) {
        let Some(track) = self.pads_track() else {
            return;
        };
        let title = self.queue.items[self.export.rows[0]]
            .meta
            .as_ref()
            .map(|m| m.title.clone())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| track.loc.name());
        let rate = self.output.rate;
        let p = &mut self.pads;
        if p.track.as_ref() != Some(&track) {
            p.bank = 0;
        }
        p.track = Some(track.clone());
        p.title = title;
        p.error = None;
        let loading = p.loading.as_ref().is_some_and(|(t, _)| *t == track);
        if !p.boards.contains_key(&track) && !loading {
            p.loading = Some((track.clone(), pads::load(track, rate)));
        }
        self.dirty.export = true;
    }

    pub fn close_pads(&mut self) {
        pads::stop_all();
        self.pads.track = None;
        self.dirty.export = true;
    }

    /// Takes in samples ripped for the pads.
    pub(super) fn pads_tick(&mut self) {
        let Some((track, rx)) = &self.pads.loading else {
            return;
        };
        let Ok(kit) = rx.try_recv() else {
            return;
        };
        let track = track.clone();
        self.pads.loading = None;
        match kit {
            Ok(kit) => {
                self.pads
                    .boards
                    .insert(track.clone(), Board::new(track.clone(), kit));
            }
            Err(e) => {
                if self.pads.track.as_ref() == Some(&track) {
                    self.pads.error = Some(format!("The samples can't be ripped: {e:#}"));
                }
            }
        }
        self.dirty.export = true;
    }

    /// Plays the sample on pad `slot` (the sound starts at once; nothing
    /// on screen changes).
    pub fn pad_hit(&mut self, slot: usize) {
        if let Some(b) = self.pads.current() {
            b.hit(slot);
        }
    }

    pub fn pad_release(&mut self, slot: usize) {
        pads::release(slot);
    }

    pub fn pad_swap(&mut self, from: usize, to: usize) {
        if let Some(b) = self.pads.current_mut() {
            b.swap(from, to);
            self.dirty.export = true;
        }
    }

    pub fn pad_bank(&mut self, bank: usize) {
        self.pads.bank = bank;
        self.dirty.export = true;
    }

    /// Chooses the sample on pad `slot` for export, or leaves it out.
    pub fn pad_toggle(&mut self, slot: usize) {
        if let Some(b) = self.pads.current_mut() {
            if let Some(s) = b.sample_at(slot) {
                b.toggle(s);
            }
            self.dirty.export = true;
        }
    }

    pub fn pads_choose_all(&mut self, on: bool) {
        if let Some(b) = self.pads.current_mut() {
            b.choose_all(on);
            self.dirty.export = true;
        }
    }

    /// Exports the samples chosen on the pads.
    pub fn export_pads(&mut self) {
        self.close_pads();
        if self.pads_track().is_none() {
            return;
        }
        // (To the folder of WAV files, unless an expansion is chosen.)
        if !Format::from_index(self.settings.export_format).is_samples() {
            self.set_export_format(crate::types::ExportFormat::Samples);
        }
        self.start_export();
    }
}
