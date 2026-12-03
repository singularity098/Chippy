//! Folders slow to answer. A network share may take seconds to answer (its
//! disks spinning up), and listing one on the UI thread would freeze the
//! window; so a folder on a share is listed in the background, with a
//! spinner on what was clicked (its pill, its row) and in the path bar.
//!
//! What the person did is kept as a closure. When the listing arrives it
//! runs again, finds the listing ready and carries on from there as if it
//! had been quick (going back to the folder before if it failed, playing
//! the first track of a playlist...). Doing something else meanwhile drops
//! the wait.

use slint::ComponentHandle;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use chippy_core::vfs::{self, Entry, Node};
use chippy_core::{decode, smb, DecodeOptions, Location};

use super::App;
use crate::Browser;

/// How long before a spinner shows: anything quicker needs none.
pub const SPIN_AFTER: Duration = Duration::from_millis(300);

/// What a spinner shows on while waiting (always in the path bar too).
#[derive(Debug, Clone, PartialEq)]
pub enum WaitOn {
    Bar,
    /// A music folder's pill.
    Pill(usize),
    /// A row of the listing (by its virtual path).
    Row(PathBuf),
}

/// What was asked of the share: a folder's listing, or how many tracks a
/// file holds.
#[derive(Debug, Clone, PartialEq)]
pub enum Key {
    List(PathBuf),
    Tracks(PathBuf),
}

#[derive(Clone)]
pub enum Fetched {
    List(Result<(Node, Vec<Entry>), String>),
    Tracks(Result<usize, String>),
}

pub type Retry = Rc<dyn Fn(&mut App)>;

pub struct Waiting {
    gen: u64,
    since: Instant,
    on: WaitOn,
    retry: Retry,
    shown: bool,
}

impl Waiting {
    /// The pill a spinner shows on, if one does.
    pub fn pill(&self) -> Option<usize> {
        match self.on {
            WaitOn::Pill(i) if self.shown => Some(i),
            _ => None,
        }
    }
}

/// Lists a folder (the browser's way).
pub fn list(
    vpath: &Path,
    show_all: bool,
    opts: &DecodeOptions,
) -> Result<(Node, Vec<Entry>), String> {
    let node = vfs::resolve(vpath).map_err(|e| format!("{e:#}"))?;
    let entries = vfs::list(&node, show_all, opts)
        .map_err(|e| format!("Cannot open {}: {e:#}", vpath.display()))?;
    Ok((node, entries))
}

impl App {
    /// Does something the person asked of the browser: what it lists from a
    /// network share comes in the background, and then it is done again.
    pub(super) fn user_nav(&mut self, on: WaitOn, f: impl Fn(&mut App) + 'static) {
        self.end_wait();
        self.fetched.clear();
        let retry: Retry = Rc::new(f);
        self.nav_retry = Some((on, retry.clone()));
        retry(self);
        self.nav_retry = None;
        if self.waiting.is_none() {
            self.fetched.clear();
        }
    }

    /// A folder's listing: ready now, or (on a share, asked by the person)
    /// None, and asked for in the background.
    pub(super) fn listing(&mut self, vpath: &Path) -> Option<Result<(Node, Vec<Entry>), String>> {
        let key = Key::List(vpath.to_path_buf());
        if let Some(Fetched::List(r)) = self.fetched_for(&key) {
            return Some(r);
        }
        let (show_all, opts) = (self.settings.show_all_files, self.decode_options());
        if smb::is_remote(vpath) && self.nav_retry.is_some() {
            let p = vpath.to_path_buf();
            self.fetch(key, move || Fetched::List(list(&p, show_all, &opts)));
            return None;
        }
        Some(list(vpath, show_all, &opts))
    }

    /// How many tracks a file holds: as `listing`.
    pub(super) fn track_count(
        &mut self,
        vpath: &Path,
        loc: &Location,
    ) -> Option<Result<usize, String>> {
        let key = Key::Tracks(vpath.to_path_buf());
        if let Some(Fetched::Tracks(r)) = self.fetched_for(&key) {
            return Some(r);
        }
        let opts = self.decode_options();
        let count = move |loc: &Location| {
            decode::track_list(loc, &opts)
                .map(|t| t.len())
                .map_err(|e| format!("{e:#}"))
        };
        if smb::is_remote(vpath) && self.nav_retry.is_some() {
            let loc = loc.clone();
            self.fetch(key, move || Fetched::Tracks(count(&loc)));
            return None;
        }
        Some(count(loc))
    }

    fn fetched_for(&self, key: &Key) -> Option<Fetched> {
        self.fetched
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, f)| f.clone())
    }

    fn fetch(&mut self, key: Key, job: impl FnOnce() -> Fetched + Send + 'static) {
        let Some((on, retry)) = self.nav_retry.clone() else {
            return;
        };
        self.nav_gen += 1;
        let gen = self.nav_gen;
        self.waiting = Some(Waiting {
            gen,
            since: Instant::now(),
            on,
            retry,
            shown: false,
        });
        let tx = self.nav_tx.clone();
        std::thread::Builder::new()
            .name("share".into())
            .spawn(move || {
                crate::background_thread();
                let _ = tx.send((gen, key, job()));
            })
            .ok();
    }

    /// Stops waiting (what comes in later is dropped).
    pub(super) fn end_wait(&mut self) {
        if let Some(w) = self.waiting.take() {
            if w.shown {
                self.show_wait(None);
            }
        }
    }

    fn show_wait(&mut self, on: Option<&WaitOn>) {
        self.ui().global::<Browser>().set_waiting(on.is_some());
        self.pills.borrow_mut().set_waiting(match on {
            Some(WaitOn::Pill(i)) => Some(*i),
            _ => None,
        });
        self.rebuild_files();
    }

    /// The row waited on, if a spinner shows on one.
    pub(super) fn waiting_row(&self) -> Option<&Path> {
        match self.waiting.as_ref() {
            Some(Waiting {
                on: WaitOn::Row(p),
                shown: true,
                ..
            }) => Some(p),
            _ => None,
        }
    }

    /// On each tick: shows the spinner once waiting takes a while, and
    /// carries on with what arrived. Returns whether it is waiting.
    pub(super) fn wait_tick(&mut self, now: Instant) -> bool {
        while let Ok((gen, key, fetched)) = self.nav_rx.try_recv() {
            if self.waiting.as_ref().map(|w| w.gen) != Some(gen) {
                continue;
            }
            let w = self.waiting.take().unwrap();
            if w.shown {
                self.show_wait(None);
            }
            self.fetched.push((key, fetched));
            self.nav_retry = Some((w.on, w.retry.clone()));
            (w.retry)(self);
            self.nav_retry = None;
            if self.waiting.is_none() {
                self.fetched.clear();
            }
        }
        let due = self
            .waiting
            .as_ref()
            .filter(|w| !w.shown && now.duration_since(w.since) >= SPIN_AFTER)
            .map(|w| w.on.clone());
        if let Some(on) = due {
            if let Some(w) = self.waiting.as_mut() {
                w.shown = true;
            }
            self.show_wait(Some(&on));
        }
        self.waiting.is_some()
    }
}
