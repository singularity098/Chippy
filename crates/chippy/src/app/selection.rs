//! The rows picked in a list (the file browser's, the playlist's): one, or
//! several with Ctrl+click, Shift+click and Shift+arrows, as in a file
//! manager.

use std::collections::BTreeSet;

#[derive(Debug, Default, Clone)]
pub struct Selection {
    picked: BTreeSet<usize>,
    /// Where Shift+click and Shift+arrows measure from.
    anchor: Option<usize>,
    /// The row the keyboard is on (the one Enter opens).
    cursor: Option<usize>,
}

impl Selection {
    /// Nothing picked.
    pub fn clear(&mut self) {
        *self = Selection::default();
    }

    /// Just row `i` (or nothing, for `None`).
    pub fn one(&mut self, i: Option<usize>) {
        self.clear();
        if let Some(i) = i {
            self.picked.insert(i);
            self.anchor = Some(i);
            self.cursor = Some(i);
        }
    }

    /// A click on row `i`: alone; with Ctrl, in or out of the rest; with
    /// Shift, every row from the anchor to it (added to the rest with Ctrl
    /// too).
    pub fn click(&mut self, i: usize, ctrl: bool, shift: bool) {
        if shift {
            let from = self.anchor.or(self.cursor).unwrap_or(i);
            if !ctrl {
                self.picked.clear();
            }
            self.picked.extend(from.min(i)..=from.max(i));
            self.anchor = Some(from);
        } else if ctrl {
            if !self.picked.remove(&i) {
                self.picked.insert(i);
            }
            self.anchor = Some(i);
        } else {
            self.one(Some(i));
            return;
        }
        self.cursor = Some(i);
    }

    /// The keyboard moved to row `i`: Shift stretches the selection there,
    /// Ctrl moves without picking (Ctrl+Space then picks), plain keys pick
    /// it alone.
    pub fn key_to(&mut self, i: usize, ctrl: bool, shift: bool) {
        if shift {
            self.click(i, ctrl, true);
        } else if ctrl {
            self.cursor = Some(i);
        } else {
            self.one(Some(i));
        }
    }

    /// Ctrl+Space: the row the keyboard is on, in or out.
    pub fn toggle_cursor(&mut self) {
        if let Some(c) = self.cursor {
            self.click(c, true, false);
        }
    }

    /// Every one of `n` rows.
    pub fn all(&mut self, n: usize) {
        if n == 0 {
            return;
        }
        self.picked = (0..n).collect();
        let c = self.cursor.filter(|&c| c < n).unwrap_or(0);
        self.cursor = Some(c);
        self.anchor = Some(c);
    }

    pub fn contains(&self, i: usize) -> bool {
        self.picked.contains(&i)
    }

    pub fn len(&self) -> usize {
        self.picked.len()
    }

    pub fn cursor(&self) -> Option<usize> {
        self.cursor
    }

    /// The rows picked, in order.
    pub fn rows(&self) -> Vec<usize> {
        self.picked.iter().copied().collect()
    }

    /// What a right-click on row `i` acts on: the selection if `i` is in
    /// it, else `i` alone (which it then becomes).
    pub fn menu_on(&mut self, i: usize) {
        if !self.picked.contains(&i) {
            self.one(Some(i));
        } else {
            self.cursor = Some(i);
        }
    }

    /// Only rows below `n` (the list got shorter).
    pub fn limit(&mut self, n: usize) {
        self.picked.retain(|&i| i < n);
        self.anchor = self.anchor.filter(|&i| i < n);
        self.cursor = self.cursor.filter(|&i| i < n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicks_pick_as_in_a_file_manager() {
        let mut s = Selection::default();
        s.click(2, false, false);
        assert_eq!(s.rows(), [2]);
        s.click(5, false, true);
        assert_eq!(s.rows(), [2, 3, 4, 5]);
        // Shift measures from the anchor, not the last click.
        s.click(0, false, true);
        assert_eq!(s.rows(), [0, 1, 2]);
        s.click(7, true, false);
        assert_eq!(s.rows(), [0, 1, 2, 7]);
        s.click(1, true, false);
        assert_eq!(s.rows(), [0, 2, 7]);
        // Ctrl+Shift adds a range from the last Ctrl+click.
        s.click(3, true, true);
        assert_eq!(s.rows(), [0, 1, 2, 3, 7]);
        assert_eq!(s.cursor(), Some(3));
        s.click(4, false, false);
        assert_eq!(s.rows(), [4]);
    }

    #[test]
    fn keys_and_menus() {
        let mut s = Selection::default();
        s.key_to(3, false, false);
        s.key_to(4, false, true);
        s.key_to(5, false, true);
        assert_eq!(s.rows(), [3, 4, 5]);
        s.key_to(4, false, true);
        assert_eq!(s.rows(), [3, 4]);
        s.key_to(8, true, false);
        assert_eq!(s.rows(), [3, 4]);
        s.toggle_cursor();
        assert_eq!(s.rows(), [3, 4, 8]);
        s.menu_on(4);
        assert_eq!(s.rows(), [3, 4, 8]);
        s.menu_on(6);
        assert_eq!(s.rows(), [6]);
        s.all(4);
        assert_eq!(s.rows(), [0, 1, 2, 3]);
        s.key_to(3, true, false);
        s.limit(2);
        assert_eq!(s.rows(), [0, 1]);
        assert_eq!(s.cursor(), None);
    }
}
