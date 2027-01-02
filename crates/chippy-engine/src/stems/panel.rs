//! What the apps show of muting instruments, and what they do about it:
//! the same list under Adjustments & Effects and in the export dialog, with
//! the models below it.

use super::{fetch, net, Download, Levels, Model, Status, Stem};
use crate::instrument::Kind;
use chippy_core::TrackRef;
use std::time::{Duration, Instant};

/// An instrument of the list.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub name: &'static str,
    /// Its icon: (stroked path, filled path), on a 24 × 24 grid.
    pub icon: (&'static str, &'static str),
    /// Its M and S buttons, lit or not.
    pub muted: bool,
    pub soloed: bool,
    /// Heard: not muted, and in the solo if there is one.
    pub playing: bool,
    /// Where its fader is (0..1), and what it says ("+3 dB").
    pub fader: f32,
    pub level: String,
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
    /// Something is muted, soloed, or its fader moved.
    pub set: bool,
    /// "No drums", "Drums +3 dB".
    pub text: String,
    /// How it is getting on ("" when there is nothing to say).
    pub status: String,
    pub failed: bool,
    /// "GPU" or "CPU": where what plays is being separated. "" while nothing
    /// is, or it isn't known yet.
    pub device: &'static str,
    /// The same in a sentence, and why it isn't the GPU, if it should be.
    pub device_text: String,
    /// The same for exports.
    pub export_rows: Vec<Row>,
    pub export_text: String,
    /// Something is muted or soloed for them.
    pub export_set: bool,
    /// Exports have a file for each instrument that isn't muted.
    pub split: bool,
    pub models: Vec<ModelRow>,
    /// Separating on the graphics card, as a row like the models': once a
    /// model is there, and where there is a way to.
    pub gpu: Option<ModelRow>,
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
    levels: Levels,
    export: Levels,
    split: bool,
    /// The graphics card is used, once what that takes is downloaded.
    gpu: bool,
    view: View,
    looked: Option<Instant>,
}

impl Panel {
    /// With the model of the settings, and whether to use the graphics card;
    /// everything plays.
    pub fn new(model: &str, gpu: bool) -> Panel {
        net::set_gpu(gpu);
        Panel {
            model: Model::from_id(model),
            levels: Levels::default(),
            export: Levels::default(),
            split: false,
            gpu,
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

    /// Whether the graphics card is to be used, as the settings keep it.
    pub fn gpu(&self) -> bool {
        self.gpu
    }

    /// What an export leaves out, or splits into files.
    pub fn for_export(&self) -> Option<Cut> {
        let muted = self.export.left_out(self.model);
        ((self.split || muted != 0) && self.model.installed()).then_some(Cut {
            model: self.model,
            muted,
            split: self.split,
        })
    }

    /// Mutes instrument `i` of the list, or lets it back in.
    pub fn toggle(&mut self, i: usize) {
        self.levels.muted = flip(self.model, self.levels.muted, i);
        self.apply();
    }

    /// Solos instrument `i` (with any others soloed), or takes it out.
    pub fn toggle_solo(&mut self, i: usize) {
        self.levels.solo = flip(self.model, self.levels.solo, i);
        self.apply();
    }

    /// Moves instrument `i`'s fader (0..1).
    pub fn set_fader(&mut self, i: usize, at: f32) {
        self.set_db(i, super::fader_db(at));
    }

    /// Puts it back to 0 dB.
    pub fn reset_fader(&mut self, i: usize) {
        self.set_db(i, 0);
    }

    fn set_db(&mut self, i: usize, db: i8) {
        if let Some(stem) = self.model.listed().nth(i) {
            self.levels.set(stem, db);
            self.apply();
        }
    }

    /// Everything plays as it is again: asked for, or for a new playlist.
    pub fn reset(&mut self) {
        self.levels = Levels::default();
        self.apply();
    }

    /// `next` is about to take the playlist `now`'s place, for this one of
    /// it to play: what is set stays only if that was in the playlist too.
    pub fn new_playlist<'a>(
        &mut self,
        now: impl IntoIterator<Item = &'a TrackRef>,
        plays: Option<&TrackRef>,
    ) {
        let mut now = now.into_iter().peekable();
        if now.peek().is_some() && plays.is_some_and(|t| !now.any(|n| n == t)) {
            self.reset();
        }
    }

    pub fn toggle_export(&mut self, i: usize) {
        self.export.muted = flip(self.model, self.export.muted, i);
        self.apply();
    }

    pub fn toggle_export_solo(&mut self, i: usize) {
        self.export.solo = flip(self.model, self.export.solo, i);
        self.apply();
    }

    pub fn clear_export(&mut self) {
        self.export = Levels::default();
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

    /// Uses the graphics card, or stops: what that takes is downloaded first,
    /// if it isn't there.
    pub fn pick_gpu(&mut self) {
        if fetch::gpu().is_some() {
            self.gpu = !self.gpu;
        } else {
            self.gpu = true;
            fetch::start(fetch::What::Gpu);
        }
        net::set_gpu(self.gpu);
        self.apply();
    }

    pub fn cancel_gpu(&mut self) {
        fetch::cancel(fetch::What::Gpu);
        self.apply();
    }

    pub fn delete_gpu(&mut self) -> anyhow::Result<()> {
        let done = fetch::delete_gpu();
        self.apply();
        done
    }

    fn apply(&mut self) {
        super::set(self.model, self.levels);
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
                super::set(self.model, self.levels);
            }
        }
        let ready = self.model.installed();
        let (levels, export) = if ready {
            (self.levels, self.export)
        } else {
            (Levels::default(), Levels::default())
        };
        let status = super::status();
        let rows_ = rows(self.model, &levels);
        let export_rows = rows(self.model, &export);
        let lit = |r: &Row| r.muted || r.soloed;
        let (device, device_text) = device(
            &status,
            net::runs_on_gpu(self.model),
            net::gpu_trouble(self.model).filter(|_| self.gpu),
        );
        let view = View {
            device,
            device_text,
            set: rows_.iter().any(|r| lit(r) || r.level != super::db_text(0)),
            export_set: export_rows.iter().any(lit),
            rows: rows_,
            text: super::levels_text(self.model, &levels),
            status: status.text(),
            failed: matches!(status, Status::Failed(_)),
            export_rows,
            export_text: super::muted_text(self.model, export.left_out(self.model)),
            split: ready && self.split,
            models: Model::ALL.iter().map(|m| self.model_row(*m)).collect(),
            gpu: ready.then(|| self.gpu_row()).flatten(),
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

    fn gpu_row(&self) -> Option<ModelRow> {
        let size = fetch::gpu_size()?;
        let installed = fetch::gpu().is_some();
        let download = fetch::state(fetch::What::Gpu);
        let on = installed && self.gpu;
        let trouble = net::gpu_trouble(self.model).filter(|_| on);
        let failed = matches!(download, Some(Download::Failed(_))) || trouble.is_some();
        Some(ModelRow {
            name: "Use the graphics card",
            detail: match (&download, trouble) {
                (Some(Download::Failed(e)), _) => format!("Not downloaded: {e}"),
                (_, Some(e)) => format!("On the processor instead: {e}"),
                _ => "Frees the processor, but may hold up other music software more".into(),
            },
            size: format!("{} MB", size.div_ceil(1_000_000)),
            installed,
            chosen: on && !failed,
            progress: match download {
                Some(Download::Going(f)) => Some((f * 100.0).floor() / 100.0),
                _ => None,
            },
            failed,
        })
    }
}

/// What the pill beside the track says of where it is separated, and at
/// length. `gpu`: whether it runs on the graphics card, if known.
fn device(status: &Status, gpu: Option<bool>, trouble: Option<String>) -> (&'static str, String) {
    if !matches!(status, Status::On | Status::Ahead(_) | Status::Preparing(_)) {
        return ("", String::new());
    }
    match (gpu, trouble) {
        (None, _) => ("", String::new()),
        (Some(true), _) => (
            "GPU",
            "The graphics card separates the instruments".to_string(),
        ),
        (Some(false), None) => ("CPU", "The processor separates the instruments".to_string()),
        (Some(false), Some(e)) => (
            "CPU",
            format!("The processor separates the instruments, not the graphics card: {e}"),
        ),
    }
}

fn icon(s: Stem) -> (&'static str, &'static str) {
    match s {
        Stem::Drums => Kind::Drums,
        Stem::Bass => Kind::Bass,
        Stem::Vocals => Kind::Vocals,
        Stem::Guitar => Kind::ElectricGuitar,
        Stem::Piano => Kind::Piano,
        Stem::Other => Kind::Other,
    }
    .icon()
}

fn rows(model: Model, levels: &Levels) -> Vec<Row> {
    model
        .listed()
        .map(|s: Stem| Row {
            name: s.name(),
            icon: icon(s),
            muted: levels.muted & s.bit() != 0,
            soloed: levels.solo & s.bit() != 0,
            playing: levels.left_out(model) & s.bit() == 0,
            fader: super::fader_at(levels.db(s)),
            level: super::db_text(levels.db(s)),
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
        assert!(!rows(Model::Spleeter, &Levels::without(m))[0].playing);
        assert_eq!(flip(Model::Spleeter, m, 0), 0);
        assert_eq!(flip(Model::Spleeter, m, 9), m);
        assert_eq!(rows(Model::Demucs6, &Levels::default()).len(), 6);
    }

    #[test]
    fn says_where_it_is_separated() {
        let of = |s: &Status, gpu, trouble: Option<&str>| device(s, gpu, trouble.map(Into::into));
        let preparing = Status::Preparing(None);
        for s in [&Status::On, &preparing] {
            assert_eq!(of(s, Some(true), None).0, "GPU");
            assert_eq!(of(s, Some(false), None).0, "CPU");
            assert_eq!(of(s, None, None).0, "");
        }
        let (short, long) = of(&Status::On, Some(false), Some("it is too slow"));
        assert!(short == "CPU" && long.ends_with("it is too slow"));
        // Nothing is separated.
        assert_eq!(of(&Status::Off, Some(true), None).0, "");
        assert_eq!(of(&Status::Failed("no".into()), Some(false), None).0, "");
    }

    #[test]
    fn levels_last_as_long_as_the_playlist() {
        // (Nothing is applied: that is for whatever plays in other tests.)
        let track = |n: &str| TrackRef::file(chippy_core::vfs::Location::Fs(n.into()));
        let (a, b, c) = (track("a"), track("b"), track("c"));
        let mut p = Panel::new("demucs4", false);
        let set = Levels::without(Stem::Drums.bit());
        p.levels = set;
        p.new_playlist([&a, &b], Some(&b));
        assert_eq!(p.levels, set);
        p.new_playlist([], Some(&c));
        assert_eq!(p.levels, set);
        p.new_playlist([&a, &b], Some(&c));
        assert!(p.levels.plain());
    }
}
