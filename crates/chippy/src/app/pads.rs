//! The sample pads dialog: the samples of the track being exported, on
//! banks of 4×4 pads to play, rearrange and choose for export (see
//! [`crate::pads`]). The layouts are kept per track for as long as the app
//! runs, and an export of that track's samples follows them.

use anyhow::Result;
use crossbeam_channel::Receiver;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::collections::{HashMap, HashSet};

use chippy_core::vfs::TrackRef;

use super::{ss, App};
use crate::export::Format;
use crate::pads::{self, Board, Kit};
use crate::{Export, PadItem, Pads};

/// The sample pads' state.
#[derive(Default)]
pub struct PadsState {
    /// The track the dialog is for.
    pub track: Option<TrackRef>,
    /// Its samples being ripped.
    loading: Option<(TrackRef, Receiver<Result<Kit>>)>,
    /// The tracks laid out on pads so far.
    pub boards: HashMap<TrackRef, Board>,
    bank: usize,
    /// Pads held down (by the pointer or a key), lit while they are.
    held: HashSet<usize>,
    /// Keys held down, and the pad each plays (a key held repeats).
    keys: HashMap<char, usize>,
}

impl PadsState {
    /// The board of `track`, if its pads were opened.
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

impl App {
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

    /// Opens the sample pads for the track being exported, ripping its
    /// samples the first time.
    pub(super) fn open_pads(&mut self) {
        let Some(track) = self.pads_track() else {
            return;
        };
        let title = self.queue.items[self.export.rows[0]]
            .meta
            .as_ref()
            .map(|m| m.title.clone())
            .unwrap_or_else(|| track.loc.name());
        let p = &mut self.pads;
        if p.track.as_ref() != Some(&track) {
            p.bank = 0;
        }
        p.track = Some(track.clone());
        p.held.clear();
        p.keys.clear();
        let loading = p.loading.as_ref().is_some_and(|(t, _)| *t == track);
        if !p.boards.contains_key(&track) && !loading {
            p.loading = Some((track.clone(), pads::load(track, self.output.rate)));
        }
        let ui = self.ui();
        let g = ui.global::<Pads>();
        g.set_title(ss(title));
        g.set_status(ss("Ripping the samples…"));
        g.set_selecting(false);
        self.sync_pads();
        g.set_shown(true);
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
                    self.ui()
                        .global::<Pads>()
                        .set_status(ss(format!("The samples can't be ripped: {e:#}")));
                }
                return;
            }
        }
        if self.pads.track.as_ref() == Some(&track) {
            self.sync_pads();
            self.sync_export();
        }
    }

    /// Shows the bank in view, and how many samples are chosen.
    fn sync_pads(&self) {
        let ui = self.ui();
        let g = ui.global::<Pads>();
        let Some(b) = self.pads.current() else {
            g.set_ready(false);
            g.set_pads(ModelRc::default());
            g.set_banks(ModelRc::default());
            return;
        };
        let bank = self.pads.bank.min(b.banks() - 1);
        let items: Vec<PadItem> = b
            .shown(bank)
            .into_iter()
            .enumerate()
            .map(|(i, (slot, v))| {
                let (name, kind, chosen, note, looped) = match &v.sample {
                    Some(s) => (
                        ss(&s.name),
                        if s.drum { 1 } else { 2 },
                        s.chosen,
                        ss(&s.note),
                        s.looped,
                    ),
                    None => (SharedString::new(), 0, false, SharedString::new(), false),
                };
                PadItem {
                    slot: slot as i32,
                    label: ss(&v.label),
                    name,
                    kind,
                    chosen,
                    lit: kind != 0 && self.pads.held.contains(&slot),
                    key: ss(pads::KEYS[i].to_ascii_uppercase().to_string()),
                    note,
                    looped,
                }
            })
            .collect();
        g.set_pads(ModelRc::new(VecModel::from(items)));
        let banks: Vec<SharedString> = (0..b.banks()).map(|i| ss(pads::bank_name(i))).collect();
        g.set_banks(ModelRc::new(VecModel::from(banks)));
        g.set_bank(bank as i32);
        let (chosen, total) = b.chosen_count();
        g.set_chosen(chosen as i32);
        g.set_chosen_text(ss(format!(
            "{chosen} of {total} sample{} chosen",
            if total == 1 { "" } else { "s" }
        )));
        g.set_status(SharedString::new());
        g.set_ready(true);
    }

    pub(super) fn pad_hit(&mut self, slot: i32) {
        let slot = slot.max(0) as usize;
        if let Some(b) = self.pads.current() {
            b.hit(slot);
            self.pads.held.insert(slot);
            self.sync_pads();
        }
    }

    pub(super) fn pad_release(&mut self, slot: i32) {
        let slot = slot.max(0) as usize;
        pads::release(slot);
        if self.pads.held.remove(&slot) {
            self.sync_pads();
        }
    }

    pub(super) fn pad_swap(&mut self, from: i32, to: i32) {
        if let Some(b) = self.pads.current_mut() {
            b.swap(from.max(0) as usize, to.max(0) as usize);
            self.sync_pads();
        }
    }

    pub(super) fn pad_bank(&mut self, bank: i32) {
        self.pads.bank = bank.max(0) as usize;
        self.sync_pads();
    }

    /// Chooses the sample on pad `slot` for export, or leaves it out.
    pub(super) fn pad_toggle(&mut self, slot: i32) {
        if let Some(b) = self.pads.current_mut() {
            if let Some(s) = b.sample_at(slot.max(0) as usize) {
                b.toggle(s);
            }
            self.sync_pads();
            self.sync_export();
        }
    }

    pub(super) fn pads_choose_all(&mut self, on: bool) {
        if let Some(b) = self.pads.current_mut() {
            b.choose_all(on);
            self.sync_pads();
            self.sync_export();
        }
    }

    /// A key pressed in the pads dialog: plays its pad, if it has one.
    pub(super) fn pad_key_down(&mut self, text: &str) -> bool {
        let Some(c) = one_char(text) else {
            return false;
        };
        let Some(i) = pads::KEYS.iter().position(|&k| k == c) else {
            return false;
        };
        if self.pads.keys.contains_key(&c) {
            // Held: the key repeating.
            return true;
        }
        let Some(b) = self.pads.current() else {
            return true;
        };
        let bank = self.pads.bank.min(b.banks() - 1);
        let slot = bank * pads::BANK + pads::shown_pad(i);
        self.pads.keys.insert(c, slot);
        self.pad_hit(slot as i32);
        true
    }

    pub(super) fn pad_key_up(&mut self, text: &str) -> bool {
        let Some(c) = one_char(text) else {
            return false;
        };
        match self.pads.keys.remove(&c) {
            Some(slot) => {
                self.pad_release(slot as i32);
                true
            }
            None => pads::KEYS.contains(&c),
        }
    }

    pub(super) fn close_pads(&mut self) {
        pads::stop_all();
        self.pads.held.clear();
        self.pads.keys.clear();
        let ui = self.ui();
        ui.global::<Pads>().set_shown(false);
        if !ui.global::<Export>().get_shown() {
            ui.invoke_focus_main();
        }
    }

    /// Exports the samples chosen on the pads.
    pub(super) fn export_pads(&mut self) {
        self.close_pads();
        if self.pads_track().is_none() {
            return;
        }
        // (To the folder of WAV files, unless an expansion is chosen.)
        if !Format::from_index(self.settings.export_format).is_samples() {
            self.set_export_format(Format::Samples.index() as i32);
        }
        self.start_export();
    }

    /// How the pads have the track being exported: "12 of 20 chosen on the
    /// pads", or "" if they weren't opened for it.
    pub(super) fn pads_note(&self) -> String {
        let Some(b) = self.pads_track().and_then(|t| self.pads.board(&t)) else {
            return String::new();
        };
        let (chosen, total) = b.chosen_count();
        format!("{chosen} of {total} chosen")
    }
}

/// The key `text` names, as a lower-case letter or digit.
fn one_char(text: &str) -> Option<char> {
    let mut chars = text.chars();
    let c = chars.next()?;
    chars.next().is_none().then(|| c.to_ascii_lowercase())
}
