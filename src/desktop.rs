//! The desktop's grid rules (docs/desktop.md §2): Finder fills it from the top-right corner, down each column, then
//! the next column to the left. A stored cell counts its column from the right edge, so icons stay anchored there
//! when the screen's width changes; `on_screen` turns it into the view's cell, counted from the left.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use bk::app::Action;
use bk::menu::{CheckState, MenuItem};
use bk::views::collection::COLLECTION;
use serde::{Deserialize, Serialize};

use crate::folder::{Item, ItemData};
use crate::localize::tr;
use crate::menus::{
    GROUP_BY_CREATED, GROUP_BY_KIND, GROUP_BY_LAST_OPENED, GROUP_BY_MODIFIED, GROUP_BY_TAGS,
};
use crate::settings::Preferences;
use crate::split::PaneId;
use crate::views::{self, FolderView, Positions, ViewMode};
use crate::{search, toolbar};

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

/// Clean Up over the cells the desktop shows, an icon that came after the others were moved included; with none moved
/// they stand in the grid already.
pub fn clean_up(
    stored: &Positions,
    items: &[Item],
    cleaned: &[usize],
    (rows, columns): (usize, usize),
    pitch: (f32, f32),
) -> Option<Positions> {
    if stored.is_empty() {
        return None;
    }
    let names: Vec<String> = items.iter().map(views::position_key).collect();
    views::clean_up(items, &fill(stored, &names, rows, columns), cleaned, pitch)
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

/// View ▸ Group Stacks By: what the files of one stack share (docs/desktop.md §2.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StackBy {
    Kind,
    LastOpened,
    Modified,
    Created,
    Tags,
}

/// The keys in Finder's order; `None` is Date Added, which no Linux file system keeps.
pub const STACK_KEYS: [Option<(Action, StackBy)>; 6] = [
    Some((GROUP_BY_KIND, StackBy::Kind)),
    Some((GROUP_BY_LAST_OPENED, StackBy::LastOpened)),
    None,
    Some((GROUP_BY_MODIFIED, StackBy::Modified)),
    Some((GROUP_BY_CREATED, StackBy::Created)),
    Some((GROUP_BY_TAGS, StackBy::Tags)),
];

/// Group Stacks By's items.
pub fn stack_items(by: Option<StackBy>) -> Vec<MenuItem> {
    let keys = STACK_KEYS.iter().map(|key| match key {
        Some((action, key)) => action.item_with(true, CheckState::Checkbox(by == Some(*key))),
        None => MenuItem::action("group-added", tr!("date-added")).with_enabled(false),
    });
    [
        MenuItem::action(toolbar::GROUP_NONE, tr!("none"))
            .with_check(CheckState::Checkbox(by.is_none())),
        MenuItem::Separator,
    ]
    .into_iter()
    .chain(keys)
    .collect()
}

/// What `id`, Use Stacks or an item of Group Stacks By, turns `by` into; Use Stacks starts by Kind, as Finder's.
pub fn stacks_after(id: &str, by: Option<StackBy>) -> Option<StackBy> {
    match STACK_KEYS
        .iter()
        .flatten()
        .find(|(action, _)| action.id == id)
    {
        Some((_, key)) => Some(*key),
        None if id == toolbar::GROUP_NONE => None,
        None => match by {
            Some(_) => None,
            None => Some(StackBy::Kind),
        },
    }
}

/// The start of a stack's path, which names no file, and of the action its click runs.
pub const STACK: &str = "stack:";

/// The desktop's `items` with Use Stacks on: the volumes, a tile for each group of the files in `folder` followed by
/// its files while `open` holds the tile, and the folders, which Finder never stacks. A file alone in its group stays
/// a plain icon.
// shortcut: a file with several tags goes in its first tag's stack only, as icon view groups; Finder's Screenshots stack
// waits for a file that says it is one.
pub fn stacked(
    items: Vec<Item>,
    folder: &Path,
    by: StackBy,
    open: &HashSet<PathBuf>,
    today: i64,
) -> Vec<Item> {
    let (here, mut shown): (Vec<Item>, Vec<Item>) = items
        .into_iter()
        .partition(|item| item.path.parent() == Some(folder));
    let (folders, files): (Vec<Item>, Vec<Item>) = here.into_iter().partition(views::is_folder);
    let mut groups = BTreeMap::<(i64, String), Vec<Item>>::new();
    for file in files {
        groups
            .entry(group(&file, by, today))
            .or_default()
            .push(file);
    }
    for ((_, title), files) in groups {
        if files.len() == 1 {
            shown.extend(files);
            continue;
        }
        let path = PathBuf::from(format!("{STACK}{}", title.replace('/', ":")));
        let members = open.contains(&path).then(|| files.clone());
        shown.push(Item::from(ItemData {
            name: title.clone(),
            display: title,
            path,
            is_dir: false,
            size: 0,
            modified: None,
            created: None,
            tags: Vec::new(),
            kind: tr!("stack").to_owned(),
            stack: files,
        }));
        shown.extend(members.into_iter().flatten());
    }
    shown.extend(folders);
    shown
}

// The stack `item` goes in: its place among the stacks and its name.
fn group(item: &Item, by: StackBy, today: i64) -> (i64, String) {
    let column = match by {
        StackBy::Kind => {
            let kind = views::kind_group(item);
            return (kind as i64, views::kind_group_title(kind));
        }
        StackBy::Tags => {
            return match item.tags.first() {
                Some(tag) => (0, tag.clone()),
                None => (1, tr!("group-no-tags").to_owned()),
            };
        }
        StackBy::LastOpened => views::DATE_LAST_OPENED,
        StackBy::Modified => views::DATE_MODIFIED,
        StackBy::Created => views::DATE_CREATED,
    };
    date_group(views::column_date(item, column).map(search::day_of), today)
}

// Finder's date groups, the newest first: the days near today, then a stack for each year.
fn date_group(day: Option<i64>, today: i64) -> (i64, String) {
    let Some(day) = day else {
        return (i64::MAX, tr!("group-no-date").to_owned());
    };
    match today - day {
        ..=0 => (0, tr!("group-today").to_owned()),
        1 => (1, tr!("group-yesterday").to_owned()),
        2..=7 => (2, tr!("group-previous-days", days = 7).to_string()),
        8..=30 => (3, tr!("group-previous-days", days = 30).to_string()),
        _ => {
            let (year, ..) = ctappearance::civil::date(day);
            (100_000 - year, year.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| name.to_string()).collect()
    }

    fn item(path: &str, is_dir: bool) -> Item {
        let path = PathBuf::from(path);
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        Item::from(ItemData {
            display: name.clone(),
            name,
            path,
            is_dir,
            size: 0,
            modified: None,
            created: None,
            tags: Vec::new(),
            kind: String::new(),
            stack: Vec::new(),
        })
    }

    #[test]
    fn stacks_gather_files_by_kind_between_the_volumes_and_the_folders() {
        let listed = [
            item("/media/Disk", true),
            item("/d/a.png", false),
            item("/d/Folder", true),
            item("/d/b.png", false),
            item("/d/only.pdf", false),
        ];
        let shown = |open: &HashSet<PathBuf>| -> Vec<String> {
            stacked(listed.to_vec(), Path::new("/d"), StackBy::Kind, open, 0)
                .iter()
                .map(|item| item.path.to_string_lossy().into_owned())
                .collect()
        };
        let closed = shown(&HashSet::new());
        let [disk, stack, only, folder] = &closed[..] else {
            panic!("{closed:?}");
        };
        assert_eq!(
            [disk, only, folder],
            ["/media/Disk", "/d/only.pdf", "/d/Folder"]
        );
        assert!(stack.starts_with(STACK));
        let open = shown(&HashSet::from([PathBuf::from(stack)]));
        assert_eq!(open[1..4], [stack, "/d/a.png", "/d/b.png"]);
    }

    #[test]
    fn a_chosen_stack_gives_each_of_its_files_once() {
        let files = vec![item("/d/a.png", false), item("/d/b.png", false)];
        let open: HashSet<PathBuf> = stacked(
            files.clone(),
            Path::new("/d"),
            StackBy::Kind,
            &HashSet::new(),
            0,
        )
        .iter()
        .map(|tile| tile.path.clone())
        .collect();
        let shown = stacked(files.clone(), Path::new("/d"), StackBy::Kind, &open, 0);
        assert_eq!(shown.len(), 3);
        assert_eq!(crate::folder::chosen(&shown, &[0, 1, 2]), files);
    }

    #[test]
    fn date_stacks_run_from_today_to_the_years() {
        let today = 20_000;
        let places: Vec<i64> = [
            Some(today),
            Some(today - 1),
            Some(today - 7),
            Some(today - 30),
        ]
        .into_iter()
        .chain([Some(today - 400), Some(today - 800), None])
        .map(|day| date_group(day, today).0)
        .collect();
        assert!(places.is_sorted_by(|a, b| a < b), "{places:?}");
        assert_eq!(date_group(Some(0), today).1, "1970");
    }

    #[test]
    fn use_stacks_starts_by_kind_and_turns_off() {
        let use_stacks = crate::menus::USE_GROUPS.id;
        assert_eq!(stacks_after(use_stacks, None), Some(StackBy::Kind));
        assert_eq!(stacks_after(use_stacks, Some(StackBy::Tags)), None);
        assert_eq!(stacks_after("group-created", None), Some(StackBy::Created));
        assert_eq!(stacks_after(toolbar::GROUP_NONE, Some(StackBy::Kind)), None);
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
    fn clean_up_counts_an_icon_that_came_after_the_others_were_moved() {
        let pitch = (112.0, 112.0);
        let items = [item("/d/moved", false), item("/d/new", false)];
        let stored = Positions::from([("moved".into(), (2.3, 1.2))]);
        let cleaned = clean_up(&stored, &items, &[0, 1], (3, 4), pitch).unwrap();
        assert_eq!(cleaned["moved"], (2.0, 1.0));
        assert_eq!(cleaned["new"], (0.0, 0.0));
        assert_eq!(
            clean_up(&Positions::new(), &items, &[0, 1], (3, 4), pitch),
            None
        );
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
