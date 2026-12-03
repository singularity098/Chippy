//! The music folders' pills above the file browser, which wrap onto a few
//! lines (local folders first, network shares on lines of their own). The
//! UI measures each pill and the room; chippy_core::pills lays them out.
//!
//! This keeps apart from the App: the UI reports sizes while it builds the
//! pills, when the App may be busy, so it only notes them here and lays
//! them out once the UI is done.

use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use crate::{Browser, MainWindow, MusicDir};

const GAP: f32 = 6.0;
const MAX_LINES: usize = 3;

pub struct Pills {
    ui: slint::Weak<MainWindow>,
    pub model: Rc<VecModel<MusicDir>>,
    widths: Vec<f32>,
    room: f32,
    queued: bool,
}

impl Pills {
    pub fn new(ui: &MainWindow) -> Rc<RefCell<Pills>> {
        let pills = Rc::new(RefCell::new(Pills {
            ui: ui.as_weak(),
            model: Rc::new(VecModel::default()),
            widths: Vec::new(),
            room: 0.0,
            queued: false,
        }));
        let b = ui.global::<Browser>();
        b.set_music_dirs(ModelRc::from(pills.borrow().model.clone()));
        let weak = Rc::downgrade(&pills);
        b.on_pill_width(move |i, w| {
            if let Some(p) = weak.upgrade() {
                let mut p = p.borrow_mut();
                let i = i.max(0) as usize;
                if p.widths.len() <= i {
                    p.widths.resize(i + 1, 0.0);
                }
                p.widths[i] = w;
                Pills::queue(&weak, &mut p);
            }
        });
        let weak = Rc::downgrade(&pills);
        b.on_pill_room(move |w| {
            if let Some(p) = weak.upgrade() {
                let mut p = p.borrow_mut();
                p.room = w;
                Pills::queue(&weak, &mut p);
            }
        });
        pills
    }

    fn queue(weak: &std::rc::Weak<RefCell<Pills>>, p: &mut Pills) {
        if p.queued {
            return;
        }
        p.queued = true;
        let weak = weak.clone();
        slint::Timer::single_shot(Duration::ZERO, move || {
            if let Some(p) = weak.upgrade() {
                let mut p = p.borrow_mut();
                p.queued = false;
                p.relayout();
            }
        });
    }

    /// Shows these folders (their places are filled in here).
    pub fn set(&mut self, mut dirs: Vec<MusicDir>) {
        if dirs.len() != self.model.row_count() {
            self.widths.clear();
            self.place(&mut dirs);
            self.model.set_vec(dirs);
            return;
        }
        self.place(&mut dirs);
        for (i, d) in dirs.into_iter().enumerate() {
            if self.model.row_data(i).as_ref() != Some(&d) {
                self.model.set_row_data(i, d);
            }
        }
    }

    /// Marks the folder waited on (None: none).
    pub fn set_waiting(&mut self, i: Option<usize>) {
        for r in 0..self.model.row_count() {
            if let Some(mut d) = self.model.row_data(r) {
                if d.waiting != (Some(r) == i) {
                    d.waiting = Some(r) == i;
                    self.model.set_row_data(r, d);
                }
            }
        }
    }

    fn place(&self, dirs: &mut [MusicDir]) {
        let widths: Vec<f32> = (0..dirs.len())
            .map(|i| self.widths.get(i).copied().unwrap_or(0.0))
            .collect();
        let groups: Vec<u8> = dirs.iter().map(|d| d.remote as u8).collect();
        let l = chippy_core::pills::layout(&widths, &groups, self.room, GAP, MAX_LINES);
        for (d, p) in dirs.iter_mut().zip(&l.places) {
            d.x = p.x;
            d.line = p.line as i32;
        }
        if let Some(ui) = self.ui.upgrade() {
            let b = ui.global::<Browser>();
            b.set_pill_lines(l.lines.max(1) as i32);
            b.set_pills_width(l.width);
        }
    }

    fn relayout(&mut self) {
        let dirs: Vec<MusicDir> = self.model.iter().collect();
        self.set(dirs);
    }
}
