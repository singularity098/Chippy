//! The MPC export's pads on Android: the samples of the tracks being
//! exported, a program each, on banks of 4×4 pads to play, rearrange,
//! rename, replace and choose (see [`chippy_engine::pads`]), shown as part
//! of the export state. Layouts are kept per track for as long as the app
//! runs.

use anyhow::Result;
use crossbeam_channel::Receiver;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use chippy_core::vfs::TrackRef;
use chippy_core::TrackMeta;
use chippy_engine::export::Format;
use chippy_engine::pads::{self, Board, Kit, Sample, Sound};

use super::Core;
use crate::types::{PadItem, PadsState};

/// A file being read for a pad.
struct PadFile {
    track: TrackRef,
    slot: usize,
    path: PathBuf,
    rx: Receiver<Result<(Sample, Sound)>>,
}

#[derive(Default)]
pub struct PadsJob {
    /// The tracks being exported whose samples can be ripped, a program
    /// each.
    tracks: Vec<(TrackRef, TrackMeta)>,
    /// The one whose pads are shown (None: closed).
    track: Option<TrackRef>,
    /// The pad a file is being picked for.
    picking: Option<(TrackRef, usize)>,
    files: Vec<PadFile>,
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

    /// What a new expansion of the tracks is called, unless a name is
    /// typed.
    pub fn expansion_name(&self) -> String {
        chippy_engine::export::xpn_defaults(&self.tracks).0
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
    /// The pads as shown, while they are open.
    pub(super) fn pads_state(&self) -> Option<PadsState> {
        let p = &self.pads;
        let track = p.track.as_ref()?;
        let program = p.tracks.iter().position(|(t, _)| t == track)?;
        let (_, defaults) = chippy_engine::export::xpn_defaults(&p.tracks[program..=program]);
        let mut state = PadsState {
            programs: p
                .tracks
                .iter()
                .map(|(t, m)| {
                    if m.title.is_empty() {
                        t.loc.name()
                    } else {
                        m.title.clone()
                    }
                })
                .collect(),
            program: program as u32,
            program_name: self
                .export
                .xpn_programs
                .get(track)
                .cloned()
                .unwrap_or_default(),
            program_name_default: defaults.into_iter().next().unwrap_or_default(),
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

    /// Opens the pads for the tracks being exported to the MPC.
    pub fn open_pads(&mut self) {
        let tracks = self.export_tracks(Format::Xpn);
        if tracks.is_empty() || self.export.cancel.is_some() {
            return;
        }
        self.pads.tracks = tracks;
        self.show_program(0);
    }

    /// Shows the pads of another of the tracks.
    pub fn pads_program(&mut self, i: usize) {
        if i < self.pads.tracks.len() && self.pads.track.as_ref() != Some(&self.pads.tracks[i].0) {
            self.show_program(i);
        }
    }

    /// Shows track `i`'s pads, ripping its samples the first time.
    fn show_program(&mut self, i: usize) {
        pads::stop_all();
        let rate = self.output.rate;
        let p = &mut self.pads;
        let track = p.tracks[i].0.clone();
        p.bank = 0;
        p.track = Some(track.clone());
        p.error = None;
        let loading = p.loading.as_ref().is_some_and(|(t, _)| *t == track);
        if !p.boards.contains_key(&track) && !loading {
            p.loading = Some((track.clone(), pads::load(track, rate)));
        }
        self.dirty.export = true;
    }

    /// The name typed for the program shown.
    pub fn set_program_name(&mut self, name: &str) {
        if let Some(t) = self.pads.track.clone() {
            self.export.xpn_programs.insert(t, name.to_string());
            self.dirty.export = true;
        }
    }

    /// Names the sample on pad `slot`, as the MPC will show it.
    pub fn pad_rename(&mut self, slot: usize, name: &str) {
        if let Some(b) = self.pads.current_mut() {
            b.rename(slot, name);
            self.dirty.export = true;
        }
    }

    pub fn pad_delete(&mut self, slot: usize) {
        if let Some(b) = self.pads.current_mut() {
            b.delete(slot);
            self.dirty.export = true;
        }
    }

    /// A file is being picked for pad `slot` of the program shown.
    pub fn pad_pick(&mut self, slot: usize) {
        self.pads.picking = self.pads.track.clone().map(|t| (t, slot));
    }

    /// Reads the file picked (a copy, deleted once read) for its pad.
    pub fn pad_file(&mut self, path: PathBuf) {
        let Some((track, slot)) = self.pads.picking.take() else {
            remove_copy(&path);
            return;
        };
        let rx = pads::load_file(path.clone(), self.decode_options(), self.output.rate);
        self.pads.files.push(PadFile {
            track,
            slot,
            path,
            rx,
        });
    }

    /// Puts the files read on their pads.
    fn pad_files_tick(&mut self) {
        let mut done = Vec::new();
        self.pads.files.retain(|f| {
            let Ok(r) = f.rx.try_recv() else { return true };
            remove_copy(&f.path);
            done.push((f.track.clone(), f.slot, r));
            false
        });
        for (track, slot, r) in done {
            match r {
                Ok((sample, sound)) => {
                    if let Some(b) = self.pads.boards.get_mut(&track) {
                        b.put(slot, sample, sound);
                        self.dirty.export = true;
                    }
                }
                Err(e) => self.toast(format!("The file can't be used: {e:#}"), true),
            }
        }
    }

    pub fn close_pads(&mut self) {
        pads::stop_all();
        self.pads.track = None;
        self.dirty.export = true;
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

    /// Exports the tracks to the expansion, as their pads have them.
    pub fn export_pads(&mut self) {
        self.close_pads();
        self.run_export(Format::Xpn);
    }
}

/// Deletes a picked file's copy, and the folder made for it.
fn remove_copy(path: &Path) {
    let _ = std::fs::remove_file(path);
    if let Some(dir) = path.parent() {
        // (Only an empty one goes.)
        let _ = std::fs::remove_dir(dir);
    }
}
