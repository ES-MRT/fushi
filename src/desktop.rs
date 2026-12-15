//! The desktop's grid rules (docs/desktop.md §2): Finder fills it from the top-right corner, down each column, then
//! the next column to the left. A stored cell counts its column from the right edge, so icons stay anchored there
//! when the screen's width changes; `on_screen` turns it into the view's cell, counted from the left.

use std::collections::HashSet;

use bk::views::collection::COLLECTION;

use crate::settings::Preferences;
use crate::split::PaneId;
use crate::views::{FolderView, Positions, ViewMode};

/// The view the desktop starts with: icons at 64 pt in a free arrangement, the window defaults' options
/// (Finder's DesktopViewSettings on a new account: 64, grid 54, text 12, item info off, docs/desktop.md §2).
pub fn default_view(preferences: &Preferences, pane: Option<PaneId>, desktop: bool) -> FolderView {
    match desktop {
        true => FolderView::new(ViewMode::Icons, (None, None), COLLECTION.icon, false, false),
        false => preferences.default_view(pane),
    }
}

/// The rows of `pitch` that fit the desktop's height, inside the grid's margin.
pub fn rows((_, height): (f32, f32), pitch: (f32, f32)) -> usize {
    (((height - 2.0 * COLLECTION.inset) / pitch.1).floor() as usize).max(1)
}

/// The width the grid's `columns` leave over, which Finder puts left of the first column, not right of the last.
// Floored so the grid, laid out in what is left, still fits `columns`.
pub fn leading(width: f32, pitch: (f32, f32), columns: usize) -> f32 {
    (width - 2.0 * COLLECTION.inset - columns as f32 * pitch.0)
        .floor()
        .max(0.0)
}

/// A stored cell in the view's columns, or a view's cell back in stored ones: the same mirror both ways.
pub fn on_screen((column, row): (f32, f32), columns: usize) -> (f32, f32) {
    ((columns.max(1) - 1) as f32 - column, row)
}

/// Every one of `names` in `positions`: a name without a cell, or with one past the `columns` × `rows` grid of a
/// smaller screen, takes the next free one in Finder's order, `rows` to a column.
pub fn fill(positions: &Positions, names: &[String], rows: usize, columns: usize) -> Positions {
    let rows = rows.max(1);
    let grid_cell = |(column, row): (f32, f32)| (column.round() as i64, row.round() as i64);
    let fits = |cell: (f32, f32)| {
        let (column, row) = grid_cell(cell);
        column < columns.max(1) as i64 && row < rows as i64
    };
    let mut filled: Positions = names
        .iter()
        .filter_map(|name| Some((name.clone(), *positions.get(name)?)))
        .filter(|(_, cell)| fits(*cell))
        .collect();
    let mut taken: HashSet<_> = filled.values().copied().map(grid_cell).collect();
    let mut next = 0;
    for name in names {
        if filled.contains_key(name) {
            continue;
        }
        while !taken.insert(grid_cell(cell(next, rows))) {
            next += 1;
        }
        filled.insert(name.clone(), cell(next, rows));
    }
    filled
}

/// View ▸ Clean Up By on the desktop: `sorted` laid out once in Finder's order, `rows` to a column.
pub fn clean_up_by(sorted: &[String], rows: usize) -> Positions {
    sorted
        .iter()
        .enumerate()
        .map(|(index, name)| (name.clone(), cell(index, rows.max(1))))
        .collect()
}

fn cell(index: usize, rows: usize) -> (f32, f32) {
    ((index / rows) as f32, (index % rows) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn new_items_fill_down_the_rightmost_column_then_leftward() {
        let filled = fill(&Positions::new(), &names(&["a", "b", "c"]), 2, 4);
        assert_eq!(filled["a"], (0.0, 0.0));
        assert_eq!(filled["b"], (0.0, 1.0));
        assert_eq!(filled["c"], (1.0, 0.0));
    }

    #[test]
    fn a_new_item_skips_the_cells_others_keep_and_drops_names_gone() {
        let stored = Positions::from([("kept".into(), (0.0, 0.0)), ("gone".into(), (0.0, 1.0))]);
        let filled = fill(&stored, &names(&["kept", "new"]), 3, 4);
        assert_eq!(filled.len(), 2);
        assert_eq!(filled["kept"], (0.0, 0.0));
        assert_eq!(filled["new"], (0.0, 1.0));
    }

    #[test]
    fn a_cell_past_a_smaller_screen_takes_a_free_one() {
        let stored = Positions::from([("far".into(), (14.0, 0.0)), ("low".into(), (0.0, 9.0))]);
        let filled = fill(&stored, &names(&["far", "low"]), 3, 10);
        assert_eq!(filled["far"], (0.0, 0.0));
        assert_eq!(filled["low"], (0.0, 1.0));
    }

    #[test]
    fn the_grid_hangs_from_the_right_edge_as_finders() {
        let (pitch, columns) = ((112.0, 112.0), 16);
        let leading = leading(1920.0, pitch, columns);
        let last_centre = leading + COLLECTION.inset + (columns as f32 - 0.5) * pitch.0;
        assert_eq!(1920.0 - last_centre, 66.0);
    }

    #[test]
    fn the_mirror_counts_columns_from_the_right_both_ways() {
        assert_eq!(on_screen((0.0, 2.0), 10), (9.0, 2.0));
        assert_eq!(on_screen(on_screen((3.5, 1.0), 10), 10), (3.5, 1.0));
    }
}
