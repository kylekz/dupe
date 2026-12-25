//! How the strips lie on the page: several to a row, as many as its width
//! takes. The list recycles whole rows, so the rows are worked out here.

use std::rc::Rc;

use dupe_core::GroupId;

/// The picture of a frame at the usual text size.
const FRAME: (f32, f32) = (188.0, 125.0);
/// The narrowest a picture gets to fit one more beside it.
const NARROW_FRAME: f32 = 172.0;
/// Between the frames of a strip.
pub const FRAME_GAP: f32 = 12.0;
/// Inside a strip, left and right.
pub const STRIP_PADDING: f32 = 14.0;
/// Between strips.
pub const STRIP_GAP: f32 = 16.0;

/// The measures of the strips on a page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sheet {
    /// The width strips may take together.
    pub room: f32,
    /// The width and height of a picture.
    pub frame: (f32, f32),
    /// The most frames side by side in one strip.
    pub columns: usize,
}

/// One row's share of a strip: all of it, or one line of frames of a strip
/// that wraps. A group of hundreds of copies is as many rows as it has lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Piece {
    pub group: GroupId,
    /// Its frames: the group's files from this one on.
    pub from: usize,
    pub frames: usize,
    /// It has the strip's header.
    pub first: bool,
    /// The strip ends with it.
    pub last: bool,
    /// The frames of the strip's widest line.
    pub columns: usize,
}

/// The strips side by side in one row of the list.
pub type Row = Rc<[Piece]>;

impl Sheet {
    /// The strips for a page `room` wide, with text `scale` times its size.
    pub fn new(room: f32, scale: f32) -> Self {
        let usual = FRAME.0 * scale.clamp(1.0, 1.3);
        let fit = |frame: f32| {
            ((room - 2.0 * STRIP_PADDING + FRAME_GAP) / (frame + FRAME_GAP)).max(1.0) as usize
        };
        let mut columns = fit(usual);
        let mut frame = usual;
        // Three copies are common: a small window still shows them in a line.
        if columns == 2 && fit(NARROW_FRAME) >= 3 && scale <= 1.0 {
            columns = 3;
            frame = (room - 2.0 * STRIP_PADDING - 2.0 * FRAME_GAP) / 3.0;
        }
        frame = frame.min(room - 2.0 * STRIP_PADDING).floor().max(1.0);
        Self {
            room,
            frame: (frame, (frame * FRAME.1 / FRAME.0).round()),
            columns,
        }
    }

    /// The width of a strip with `columns` frames side by side.
    pub fn width(&self, columns: usize) -> f32 {
        let columns = columns.max(1) as f32;
        2.0 * STRIP_PADDING + columns * self.frame.0 + (columns - 1.0) * FRAME_GAP
    }

    /// Lays out `groups`, each with how many files it has, in order.
    pub fn rows(&self, groups: impl IntoIterator<Item = (GroupId, usize)>) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut row = Vec::new();
        let mut used = 0.0;
        for (group, files) in groups {
            let columns = files.clamp(1, self.columns);
            let width = self.width(columns);
            if !row.is_empty() && used + STRIP_GAP + width > self.room {
                rows.push(Rc::from(std::mem::take(&mut row)));
            }
            used = if row.is_empty() {
                width
            } else {
                used + STRIP_GAP + width
            };
            let mut from = 0;
            loop {
                let frames = (files - from).min(columns);
                let last = from + frames >= files;
                row.push(Piece {
                    group,
                    from,
                    frames,
                    first: from == 0,
                    last,
                    columns,
                });
                from += frames;
                if last {
                    break;
                }
                rows.push(Rc::from(std::mem::take(&mut row)));
            }
            // Nothing goes beside the end of a strip that wrapped.
            if files > columns {
                rows.push(Rc::from(std::mem::take(&mut row)));
            }
        }
        if !row.is_empty() {
            rows.push(Rc::from(row));
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn groups(sheet: Sheet, files: &[usize]) -> Vec<Vec<GroupId>> {
        let rows = sheet.rows(files.iter().copied().enumerate());
        rows.iter()
            .map(|row| row.iter().map(|piece| piece.group).collect())
            .collect()
    }

    #[test]
    fn strips_fill_a_row_as_the_design_has_them() {
        // 1440 wide, less the rules and the page's edges.
        let sheet = Sheet::new(1068.0, 1.0);
        assert_eq!(sheet.frame, (188.0, 125.0));
        assert_eq!((sheet.width(2), sheet.width(3)), (416.0, 616.0));
        assert_eq!(
            groups(sheet, &[3, 2, 3, 2, 3, 2, 2, 2]),
            [vec![0, 1], vec![2, 3], vec![4, 5], vec![6, 7]]
        );
    }

    #[test]
    fn the_smallest_window_shows_three_copies_in_a_line() {
        let sheet = Sheet::new(588.0, 1.0);
        assert_eq!(sheet.columns, 3);
        assert!(sheet.frame.0 >= NARROW_FRAME);
        assert!(sheet.width(3) <= 588.0);
        assert_eq!(groups(sheet, &[3, 2]), [vec![0], vec![1]]);
    }

    #[test]
    fn a_wide_strip_wraps_over_rows_of_its_own() {
        let sheet = Sheet::new(700.0, 1.0);
        let rows = sheet.rows([(0, 2), (1, 7), (2, 2)]);
        let pieces: Vec<_> = rows
            .iter()
            .map(|row| {
                assert_eq!(row.len(), 1);
                (row[0].group, row[0].from, row[0].frames)
            })
            .collect();
        assert_eq!(
            pieces,
            [(0, 0, 2), (1, 0, 3), (1, 3, 3), (1, 6, 1), (2, 0, 2)]
        );
        assert!(rows[1][0].first && !rows[1][0].last);
        assert!(!rows[2][0].first && !rows[2][0].last);
        assert!(!rows[3][0].first && rows[3][0].last);
        assert_eq!(rows[3][0].columns, 3);
    }

    #[test]
    fn a_page_too_narrow_for_one_frame_still_has_rows() {
        let sheet = Sheet::new(90.0, 2.0);
        assert_eq!(sheet.columns, 1);
        assert!(sheet.width(1) <= 90.0);
        assert_eq!(sheet.rows([(0, 3)]).len(), 3);
        assert_eq!(sheet.rows([]).len(), 0);
    }
}
