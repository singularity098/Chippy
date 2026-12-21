//! The playlist's automatic column widths: each column as wide as its
//! widest text, and when that doesn't fit, the widest ones cut to the same
//! width so that the short ones stay whole.

use ttf_parser::{Face, GlyphId};

/// Room either side of a cell's text (see `Row` in `playlist.slint`), with
/// a little over for rounding.
const PADDING: f32 = 22.0;
/// The size of the rows' text and of the header's, and the space added
/// between the header's letters.
const CELL_SIZE: f32 = 15.0;
const HEADER_SIZE: f32 = 14.0;
const HEADER_SPACING: f32 = 0.5;
/// The narrowest column (as when dragging one).
const NARROWEST: f32 = 36.0;
/// What the widest columns are never cut below: the table scrolls sideways
/// instead.
const LEAST: f32 = 80.0;

/// Measures text in the interface's font.
pub struct Measure {
    face: Face<'static>,
    /// Advances of the ASCII characters, in ems.
    ascii: [f32; 128],
}

impl Default for Measure {
    fn default() -> Self {
        // The playing row is drawn in this weight, a little wider than the
        // others' light.
        let font = include_bytes!("../../../../assets/fonts/Jost-Regular.ttf");
        let face = Face::parse(font, 0).expect("the built-in font loads");
        let mut m = Measure {
            face,
            ascii: [0.0; 128],
        };
        for i in 0..128u8 {
            m.ascii[i as usize] = m.look_up(i as char);
        }
        m
    }
}

impl Measure {
    fn look_up(&self, c: char) -> f32 {
        let advance = self
            .face
            .glyph_index(c)
            .and_then(|g: GlyphId| self.face.glyph_hor_advance(g));
        match advance {
            Some(a) => a as f32 / self.face.units_per_em() as f32,
            // Drawn in another font: Japanese and the like are an em wide.
            None => 1.0,
        }
    }

    fn ems(&self, text: &str) -> f32 {
        text.chars()
            .map(|c| match self.ascii.get(c as usize) {
                Some(&w) => w,
                None => self.look_up(c),
            })
            .sum()
    }

    /// How wide a column must be to show `text` whole.
    pub fn cell(&self, text: &str) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        self.ems(text) * CELL_SIZE + PADDING
    }

    /// The same for a column's heading.
    pub fn header(&self, text: &str) -> f32 {
        self.ems(text) * HEADER_SIZE + text.chars().count() as f32 * HEADER_SPACING + PADDING
    }
}

/// Fits columns that would like to be `wanted` wide into `room`. What is
/// left over goes to the column `grows`.
pub fn fit(wanted: &[f32], room: f32, grows: Option<usize>) -> Vec<f32> {
    let mut widths: Vec<f32> = wanted.iter().map(|w| w.max(NARROWEST).ceil()).collect();
    let total: f32 = widths.iter().sum();
    if total <= room {
        if let Some(i) = grows {
            widths[i] += room - total;
        }
        return widths;
    }
    // The width to cut the widest to: from the narrowest column up, each
    // that is below an even share of what is left stays whole.
    let mut sorted = widths.clone();
    sorted.sort_by(f32::total_cmp);
    let mut left = room;
    let mut cap = LEAST;
    for (i, w) in sorted.iter().enumerate() {
        let share = left / (sorted.len() - i) as f32;
        if *w > share {
            cap = share.max(LEAST).floor();
            break;
        }
        left -= w;
    }
    widths.iter().map(|w| w.min(cap)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spare_room_goes_to_the_title() {
        assert_eq!(
            fit(&[50.0, 200.0, 100.0], 500.0, Some(1)),
            [50.0, 350.0, 100.0]
        );
        assert_eq!(fit(&[50.0, 200.0], 500.0, None), [50.0, 200.0]);
    }

    #[test]
    fn only_the_widest_are_cut() {
        assert_eq!(
            fit(&[40.0, 900.0, 120.0, 400.0, 60.0], 820.0, Some(1)),
            [40.0, 300.0, 120.0, 300.0, 60.0]
        );
        // One long column takes what the short ones leave.
        assert_eq!(
            fit(&[40.0, 900.0, 60.0], 500.0, Some(1)),
            [40.0, 400.0, 60.0]
        );
    }

    #[test]
    fn a_narrow_table_scrolls_instead() {
        assert_eq!(
            fit(&[40.0, 900.0, 400.0], 100.0, Some(1)),
            [40.0, 80.0, 80.0]
        );
        assert_eq!(fit(&[], 100.0, None), Vec::<f32>::new());
    }

    #[test]
    fn measures_text() {
        let m = Measure::default();
        assert_eq!(m.cell(""), 0.0);
        assert!(m.cell("iiii") < m.cell("MMMM"));
        assert!(m.cell("日本") > m.cell("ab"));
        assert!(m.header("Title") > PADDING);
    }
}
