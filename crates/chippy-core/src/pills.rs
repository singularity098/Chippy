//! Laying out a row of pill buttons that wraps: the music folders above
//! Chippy's file browser (and Tabby's). The UI measures each pill and says
//! how wide the room is; this says where each one goes.
//!
//! The pills fall into groups (local folders, then network shares), each
//! starting on a line of its own. A pill that would cross the right edge
//! goes on the next line, up to `max_lines`; past that, the lines are made
//! longer than the room (just long enough to fit) and scroll sideways.

/// Where one pill goes: its left edge, and the line it is on (from 0).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Place {
    pub x: f32,
    pub line: usize,
}

/// The pills laid out.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Layout {
    /// One for each pill, in the order given.
    pub places: Vec<Place>,
    /// How many lines there are.
    pub lines: usize,
    /// How wide the longest line is (more than the room when they scroll).
    pub width: f32,
}

/// Lays out pills `widths` wide, of groups `groups` (the same length), in
/// a room `room` wide, `gap` apart. Each group starts a new line, and
/// keeps its pills in the order given, the groups in the order they first
/// appear.
pub fn layout(widths: &[f32], groups: &[u8], room: f32, gap: f32, max_lines: usize) -> Layout {
    let n = widths.len().min(groups.len());
    if n == 0 {
        return Layout::default();
    }
    // The groups in order of first appearance, and the pills in that order.
    let mut order_of_groups: Vec<u8> = Vec::new();
    for &g in &groups[..n] {
        if !order_of_groups.contains(&g) {
            order_of_groups.push(g);
        }
    }
    let order: Vec<usize> = order_of_groups
        .iter()
        .flat_map(|&g| (0..n).filter(move |&i| groups[i] == g))
        .collect();
    let max_lines = max_lines.max(order_of_groups.len());
    let fit = |limit: f32| -> Layout {
        let mut places = vec![Place::default(); n];
        let (mut line, mut end, mut width) = (0usize, 0f32, 0f32);
        let mut prev: Option<usize> = None;
        for &i in &order {
            let w = widths[i].max(0.0);
            let x = match prev {
                None => 0.0,
                Some(p) if groups[p] != groups[i] || end + gap + w > limit => {
                    line += 1;
                    0.0
                }
                Some(_) => end + gap,
            };
            places[i] = Place { x, line };
            end = x + w;
            width = width.max(end);
            prev = Some(i);
        }
        Layout {
            places,
            lines: line + 1,
            width,
        }
    };
    let first = fit(room);
    if first.lines <= max_lines {
        return first;
    }
    // Too many lines: find the narrowest lines that make few enough. With
    // every group on one line each, the count is the number of groups.
    let mut lo = room.max(0.0);
    let mut hi = widths[..n].iter().map(|w| w.max(0.0) + gap).sum::<f32>();
    for _ in 0..40 {
        if hi - lo < 0.5 {
            break;
        }
        let mid = (lo + hi) / 2.0;
        if fit(mid).lines <= max_lines {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    fit(hi)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(l: &Layout) -> Vec<usize> {
        l.places.iter().map(|p| p.line).collect()
    }

    #[test]
    fn fits_on_one_line() {
        let l = layout(&[50.0, 60.0, 40.0], &[0, 0, 0], 300.0, 6.0, 3);
        assert_eq!(l.lines, 1);
        assert_eq!(
            l.places.iter().map(|p| p.x).collect::<Vec<_>>(),
            [0.0, 56.0, 122.0]
        );
        assert_eq!(l.width, 162.0);
    }

    #[test]
    fn wraps_at_the_edge() {
        let l = layout(&[100.0, 100.0, 100.0], &[0, 0, 0], 210.0, 6.0, 3);
        assert_eq!(lines(&l), [0, 0, 1]);
        assert_eq!(l.places[2].x, 0.0);
        assert_eq!(l.lines, 2);
    }

    #[test]
    fn each_group_starts_a_line() {
        // Shares (1) listed between local folders (0): locals come first.
        let l = layout(&[40.0, 40.0, 40.0, 40.0], &[0, 1, 0, 1], 500.0, 6.0, 3);
        assert_eq!(lines(&l), [0, 1, 0, 1]);
        assert_eq!(l.places[0].x, 0.0);
        assert_eq!(l.places[2].x, 46.0);
        assert_eq!(l.places[1].x, 0.0);
        assert_eq!(l.places[3].x, 46.0);
    }

    #[test]
    fn too_many_lines_scroll_sideways() {
        let l = layout(&[100.0; 10], &[0; 10], 210.0, 6.0, 3);
        assert_eq!(l.lines, 3);
        assert!(l.width > 210.0);
        // As narrow as three lines allow: four pills on the longest.
        assert!((l.width - 418.0).abs() < 1.0, "{}", l.width);
    }

    #[test]
    fn every_group_gets_a_line() {
        let l = layout(&[50.0, 50.0, 50.0], &[0, 1, 2], 1000.0, 6.0, 2);
        assert_eq!(l.lines, 3);
    }

    #[test]
    fn nothing_to_lay_out() {
        assert_eq!(layout(&[], &[], 100.0, 6.0, 3), Layout::default());
    }
}
