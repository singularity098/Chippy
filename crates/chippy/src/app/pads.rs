//! The MPC export's dialog: the samples of the tracks being exported, a
//! program each, on banks of 4×4 pads to play, rearrange, rename, replace
//! and choose (see [`crate::pads`]). The layouts are kept per track for as
//! long as the app runs.

use anyhow::Result;
use crossbeam_channel::Receiver;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use chippy_core::vfs::TrackRef;
use chippy_core::TrackMeta;

use super::{ss, App};
use crate::export::Format;
use crate::pads::{self, Board, Kit, Sample, Sound};
use crate::{Export, PadItem, Pads};

type FileSample = Receiver<Result<(Sample, Sound)>>;

/// The sample pads' state.
#[derive(Default)]
pub struct PadsState {
    /// The tracks being exported whose samples can be ripped, a program
    /// each.
    tracks: Vec<(TrackRef, TrackMeta)>,
    /// The one whose pads are shown.
    track: Option<TrackRef>,
    /// Its samples being ripped.
    loading: Option<(TrackRef, Receiver<Result<Kit>>)>,
    /// The tracks laid out on pads so far.
    boards: HashMap<TrackRef, Board>,
    /// Files being read, and the pads they go on.
    files: Vec<(TrackRef, usize, FileSample)>,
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

    /// What a new expansion of the tracks is called, unless a name is
    /// typed.
    pub fn expansion_name(&self) -> String {
        crate::export::xpn_defaults(&self.tracks).0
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
    /// Opens the pads for the tracks being exported to the MPC.
    pub(super) fn open_pads(&mut self) {
        let tracks = self.export_tracks(Format::Xpn);
        if tracks.is_empty() || self.export.cancel.is_some() {
            return;
        }
        // The program last shown, if it is one of them.
        let last = self.pads.track.take();
        let i = tracks
            .iter()
            .position(|(t, _)| Some(t) == last.as_ref())
            .unwrap_or(0);
        if last.as_ref() != Some(&tracks[i].0) {
            self.pads.bank = 0;
        }
        let names: Vec<SharedString> = tracks
            .iter()
            .map(|(t, m)| {
                ss(if m.title.is_empty() {
                    t.loc.name()
                } else {
                    m.title.clone()
                })
            })
            .collect();
        self.pads.tracks = tracks;
        let ui = self.ui();
        let g = ui.global::<Pads>();
        g.set_programs(ModelRc::new(VecModel::from(names)));
        self.show_program(i);
        self.sync_export();
        g.set_shown(true);
    }

    /// Shows another of the tracks' pads.
    pub(super) fn pads_program(&mut self, i: i32) {
        let i = i.max(0) as usize;
        if i < self.pads.tracks.len() && self.pads.track.as_ref() != Some(&self.pads.tracks[i].0) {
            self.pads.bank = 0;
            self.show_program(i);
        }
    }

    /// Shows track `i`'s pads, ripping its samples the first time.
    fn show_program(&mut self, i: usize) {
        pads::stop_all();
        let rate = self.output.rate;
        let p = &mut self.pads;
        let track = p.tracks[i].0.clone();
        p.track = Some(track.clone());
        p.held.clear();
        p.keys.clear();
        let loading = p.loading.as_ref().is_some_and(|(t, _)| *t == track);
        if !p.boards.contains_key(&track) && !loading {
            p.loading = Some((track.clone(), pads::load(track.clone(), rate)));
        }
        let (_, defaults) = crate::export::xpn_defaults(&p.tracks[i..=i]);
        let ui = self.ui();
        let g = ui.global::<Pads>();
        g.set_program(i as i32);
        g.set_program_name(ss(self
            .export
            .xpn_programs
            .get(&track)
            .unwrap_or(&String::new())));
        g.set_program_name_default(ss(defaults.into_iter().next().unwrap_or_default()));
        g.set_status(ss("Ripping the samples…"));
        g.set_selecting(false);
        self.sync_pads();
    }

    /// The name typed for the program shown.
    pub(super) fn set_program_name(&mut self, name: &str) {
        if let Some(t) = self.pads.track.clone() {
            self.export.xpn_programs.insert(t, name.to_string());
        }
    }

    /// Names the sample on pad `slot`, as the MPC will show it.
    pub(super) fn pad_rename(&mut self, slot: i32, name: &str) {
        if let Some(b) = self.pads.current_mut() {
            b.rename(slot.max(0) as usize, name);
            self.sync_pads();
        }
    }

    pub(super) fn pad_delete(&mut self, slot: i32) {
        if let Some(b) = self.pads.current_mut() {
            b.delete(slot.max(0) as usize);
            self.sync_pads();
        }
    }

    /// Asks for a file to put on pad `slot`.
    pub(super) fn pad_open(&mut self, slot: i32) {
        if let Some(t) = self.pads.track.clone() {
            self.choose_pad_file(t, slot.max(0) as usize);
        }
    }

    /// Reads the file picked for a pad.
    pub(super) fn pad_file(&mut self, track: TrackRef, slot: usize, path: PathBuf) {
        let rx = pads::load_file(path, self.decode_options(), self.output.rate);
        self.pads.files.push((track, slot, rx));
    }

    /// Puts the files read on their pads.
    fn pad_files_tick(&mut self) {
        let mut done = Vec::new();
        self.pads.files.retain(|(track, slot, rx)| {
            let Ok(r) = rx.try_recv() else { return true };
            done.push((track.clone(), *slot, r));
            false
        });
        for (track, slot, r) in done {
            match r {
                Ok((sample, sound)) => {
                    if let Some(b) = self.pads.boards.get_mut(&track) {
                        b.put(slot, sample, sound);
                    }
                    if self.pads.track.as_ref() == Some(&track) {
                        self.sync_pads();
                    }
                }
                Err(e) => self.toast(&format!("The file can't be used: {e:#}"), true),
            }
        }
    }

    /// Takes in samples ripped for the pads.
    pub(super) fn pads_tick(&mut self) {
        self.pad_files_tick();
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
        }
    }

    pub(super) fn pads_choose_all(&mut self, on: bool) {
        if let Some(b) = self.pads.current_mut() {
            b.choose_all(on);
            self.sync_pads();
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

    /// Exports the tracks to the expansion, as their pads have them.
    pub(super) fn export_pads(&mut self) {
        self.close_pads();
        self.start_export(Format::Xpn);
    }
}

/// The key `text` names, as a lower-case letter or digit.
fn one_char(text: &str) -> Option<char> {
    let mut chars = text.chars();
    let c = chars.next()?;
    chars.next().is_none().then(|| c.to_ascii_lowercase())
}
