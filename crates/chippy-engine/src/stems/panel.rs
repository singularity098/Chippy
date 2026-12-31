//! What the apps show of muting instruments, and what they do about it:
//! the same list under Adjustments & Effects and in the export dialog, with
//! the models below it.

use super::{Download, Model, Status, Stem};
use std::time::{Duration, Instant};

/// An instrument of the list.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub name: &'static str,
    /// Heard, not muted.
    pub playing: bool,
}

/// A model to choose or download.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelRow {
    pub name: &'static str,
    /// What it is good for, or how its download failed.
    pub detail: String,
    /// "136 MB".
    pub size: String,
    pub installed: bool,
    pub chosen: bool,
    /// 0..1 while it downloads.
    pub progress: Option<f32>,
    pub failed: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct View {
    pub rows: Vec<Row>,
    /// "No drums".
    pub text: String,
    /// How it is getting on ("" when there is nothing to say).
    pub status: String,
    pub failed: bool,
    /// The same for exports.
    pub export_rows: Vec<Row>,
    pub export_text: String,
    /// Exports have a file for each instrument that isn't muted.
    pub split: bool,
    pub models: Vec<ModelRow>,
    /// A model is there: the instruments can be muted.
    pub ready: bool,
}

/// What an export does with the instruments.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cut {
    pub model: Model,
    pub muted: u8,
    /// A file for each that isn't muted, rather than one of them together.
    pub split: bool,
}

/// How often the files and downloads are looked at again.
const LOOK: Duration = Duration::from_millis(200);

pub struct Panel {
    model: Model,
    muted: u8,
    export: u8,
    split: bool,
    view: View,
    looked: Option<Instant>,
}

impl Panel {
    /// With the model of the settings; everything plays.
    pub fn new(model: &str) -> Panel {
        Panel {
            model: Model::from_id(model),
            muted: 0,
            export: 0,
            split: false,
            view: View::default(),
            looked: None,
        }
    }

    pub fn view(&self) -> &View {
        &self.view
    }

    /// The model, as the settings keep it.
    pub fn model(&self) -> &'static str {
        self.model.id()
    }

    /// What an export leaves out, or splits into files.
    pub fn for_export(&self) -> Option<Cut> {
        ((self.split || self.model.muted(self.export) != 0) && self.model.installed()).then_some(
            Cut {
                model: self.model,
                muted: self.export,
                split: self.split,
            },
        )
    }

    /// Mutes instrument `i` of the list, or lets it back in.
    pub fn toggle(&mut self, i: usize) {
        self.muted = flip(self.model, self.muted, i);
        self.apply();
    }

    pub fn clear(&mut self) {
        self.muted = 0;
        self.apply();
    }

    pub fn toggle_export(&mut self, i: usize) {
        self.export = flip(self.model, self.export, i);
        self.apply();
    }

    pub fn clear_export(&mut self) {
        self.export = 0;
        self.apply();
    }

    /// A file for each instrument, or one without those muted.
    pub fn set_split(&mut self, on: bool) {
        self.split = on;
        self.apply();
    }

    /// Chooses a model: downloaded first, if it isn't there.
    pub fn pick(&mut self, i: usize) {
        let Some(&m) = Model::ALL.get(i) else { return };
        if m.installed() {
            self.model = m;
        } else {
            super::download(m);
        }
        self.apply();
    }

    pub fn cancel(&mut self, i: usize) {
        if let Some(&m) = Model::ALL.get(i) {
            super::cancel_download(m);
        }
        self.apply();
    }

    pub fn delete(&mut self, i: usize) -> anyhow::Result<()> {
        let done = Model::ALL.get(i).map_or(Ok(()), |&m| super::delete(m));
        self.apply();
        done
    }

    fn apply(&mut self) {
        super::set(self.model, self.muted);
        self.looked = None;
    }

    /// Looks at how things are, now and then; true if what is shown (or the
    /// model chosen) changed.
    pub fn refresh(&mut self) -> bool {
        if self.looked.is_some_and(|t| t.elapsed() < LOOK) {
            return false;
        }
        self.looked = Some(Instant::now());
        // The one chosen isn't there: one that is will do (the first one
        // downloaded, or what is left when it is deleted).
        if !self.model.installed() {
            if let Some(m) = Model::ALL.into_iter().find(|m| m.installed()) {
                self.model = m;
                super::set(self.model, self.muted);
            }
        }
        let ready = self.model.installed();
        let (muted, export) = if ready {
            (self.muted, self.export)
        } else {
            (0, 0)
        };
        let status = super::status();
        let view = View {
            rows: rows(self.model, muted),
            text: super::muted_text(self.model, muted),
            status: status.text(),
            failed: matches!(status, Status::Failed(_)),
            export_rows: rows(self.model, export),
            export_text: super::muted_text(self.model, export),
            split: ready && self.split,
            models: Model::ALL.iter().map(|m| self.model_row(*m)).collect(),
            ready,
        };
        let changed = view != self.view;
        self.view = view;
        changed
    }

    fn model_row(&self, m: Model) -> ModelRow {
        let installed = m.installed();
        let download = m.download();
        ModelRow {
            name: m.name(),
            detail: match &download {
                Some(Download::Failed(e)) => format!("Not downloaded: {e}"),
                _ => m.detail().into(),
            },
            size: m.size_text(),
            installed,
            chosen: installed && m == self.model,
            progress: match download {
                // (In whole percents: it is drawn again for each.)
                Some(Download::Going(f)) => Some((f * 100.0).floor() / 100.0),
                _ => None,
            },
            failed: matches!(download, Some(Download::Failed(_))),
        }
    }
}

fn rows(model: Model, muted: u8) -> Vec<Row> {
    model
        .listed()
        .map(|s: Stem| Row {
            name: s.name(),
            playing: muted & s.bit() == 0,
        })
        .collect()
}

fn flip(model: Model, muted: u8, i: usize) -> u8 {
    model.listed().nth(i).map_or(muted, |s| muted ^ s.bit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flips_what_is_listed() {
        // Spleeter gives vocals first, but lists drums first.
        let m = flip(Model::Spleeter, 0, 0);
        assert_eq!(m, Stem::Drums.bit());
        assert!(!rows(Model::Spleeter, m)[0].playing);
        assert_eq!(flip(Model::Spleeter, m, 0), 0);
        assert_eq!(flip(Model::Spleeter, m, 9), m);
        assert_eq!(rows(Model::Demucs6, 0).len(), 6);
    }
}
