//! The rows a folder view shows and the ones chosen in it. The kit's views choose by row number, so both change in one
//! step here: a number names the same file however the rows move, and what acts on the choice never takes another one.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use bk::prelude::*;

use crate::folder::Item;
use crate::views::{self, ColumnChoice, Listing};

/// Items to choose once the listing shows them.
#[derive(Clone, Debug, PartialEq)]
pub struct Reveal {
    pub paths: Vec<PathBuf>,
    /// What was chosen when they were asked for: another choice since then stays. None in a folder that opens, whose
    /// first choice stays.
    pub kept: Option<Vec<PathBuf>>,
}

/// Column view's own choice, past the rows of the window's folder.
#[derive(Clone)]
pub struct Columns {
    pub path: State<Vec<usize>>,
    /// The rows chosen in the path's last column.
    pub rows: State<Vec<usize>>,
    /// The path whose folder's empty space was clicked.
    pub space: State<Option<Vec<usize>>>,
    pub choice: State<ColumnChoice>,
    /// How its columns list, None in the other views; read again when one of them lists anew.
    pub listing: Rc<dyn Fn() -> Option<Listing>>,
}

impl Columns {
    // A path the person chose names its files by the rows drawn, `before`; then the path moves with them to `next`.
    fn follow(
        &self,
        before: &Rc<Vec<Item>>,
        next: &Rc<Vec<Item>>,
        listing: Listing,
        followed: &mut Option<Followed>,
    ) {
        let (mut path, mut rows) = (self.path, self.rows);
        let (mut space, mut choice) = (self.space, self.choice);
        let picked = (path.read().clone(), rows.read().clone());
        let known = followed.take();
        let drawn = known.as_ref().map_or(listing, |known| known.listing);
        if known.is_none_or(|known| known.at != picked) {
            choice.set_if_modified(views::column_choice(before, &picked.0, &picked.1, drawn));
            // A folder of the path is not listed yet: its rows are found once it is.
            if choice.peek().chain.len() < picked.0.len() && Rc::ptr_eq(before, next) {
                return;
            }
        }
        let at = views::column_rows(next, &choice.peek(), listing);
        let left = views::column_choice(next, &at.0, &at.1, listing);
        choice.set_if_modified(left);
        if space.peek().as_ref() == Some(&picked.0) {
            space.set_if_modified(Some(at.0.clone()));
        }
        path.set_if_modified(at.0.clone());
        rows.set_if_modified(at.1.clone());
        *followed = Some(Followed { at, listing });
    }
}

// The path and rows column view was left on, in the order they count.
struct Followed {
    at: (Vec<usize>, Vec<usize>),
    listing: Listing,
}

#[derive(Clone, Copy)]
pub struct Rows {
    pub items: State<Rc<Vec<Item>>>,
    pressed: State<Rc<Vec<Item>>>,
}

impl Rows {
    /// Keeps the rows a press lands on: a drag starts later, when they may have moved.
    pub fn press(mut self) {
        let shown = self.items.peek().clone();
        self.pressed.set(shown);
    }

    /// The rows as they were at the last press.
    pub fn pressed(self) -> Rc<Vec<Item>> {
        self.pressed.peek().clone()
    }
}

/// The path of each of `rows`.
pub fn paths_at(items: &[Item], rows: &[usize]) -> Vec<PathBuf> {
    rows.iter()
        .filter_map(|&row| items.get(row))
        .map(|item| item.path.clone())
        .collect()
}

/// The rows that show `paths`, in their order: the last one leads the choice.
pub fn rows_of(items: &[Item], paths: &[PathBuf]) -> Vec<usize> {
    if paths.is_empty() {
        return Vec::new();
    }
    let mut rows: HashMap<&Path, usize> = HashMap::with_capacity(items.len());
    for (row, item) in items.iter().enumerate() {
        rows.entry(&item.path).or_insert(row);
    }
    paths
        .iter()
        .filter_map(|path| rows.get(path.as_path()).copied())
        .collect()
}

/// Shows the rows of `arranged` and keeps the same files chosen through every change of them; a chosen file that is gone
/// is dropped. `reveal`'s items are chosen once they are listed, not while `pending`.
pub fn use_rows(
    arranged: Memo<Rc<Vec<Item>>>,
    pending: impl Fn() -> bool + 'static,
    selection: State<Vec<usize>>,
    reveal: State<Option<Reveal>>,
    columns: Option<Columns>,
) -> Rows {
    let items = use_state(|| arranged.peek().clone());
    let pressed = use_state(|| arranged.peek().clone());
    use_side_effect({
        // The column view's path, rows and order already followed.
        let mut followed = None;
        move || {
            let next = arranged.read().clone();
            let (asked, listed) = (reveal.read().clone(), !pending());
            let (mut items, mut selection, mut reveal) = (items, selection, reveal);
            let before = items.peek().clone();
            let listing = columns.as_ref().and_then(|columns| (columns.listing)());
            if let (Some(columns), Some(listing)) = (&columns, listing) {
                columns.follow(&before, &next, listing, &mut followed);
            } else {
                followed = None;
            }
            let mut chosen = paths_at(&before, &selection.peek());
            if let Some(Reveal { paths, kept }) = asked.filter(|_| listed) {
                let other = kept
                    .as_ref()
                    .map_or(!chosen.is_empty(), |kept| *kept != chosen);
                let rows = rows_of(&next, &paths);
                if other || paths.is_empty() || !rows.is_empty() {
                    reveal.set(None);
                } else {
                    // Not listed yet: a chosen file that goes meanwhile is no other choice.
                    let left = kept.map(|kept| paths_at(&next, &rows_of(&next, &kept)));
                    reveal.set_if_modified(Some(Reveal {
                        paths: paths.clone(),
                        kept: left,
                    }));
                }
                if !other && (paths.is_empty() || !rows.is_empty()) {
                    if let Some(columns) = columns.as_ref().filter(|_| listing.is_some()) {
                        let (mut path, mut lead_rows) = (columns.path, columns.rows);
                        path.set_if_modified(rows.last().copied().into_iter().collect());
                        lead_rows.set_if_modified(rows);
                        followed = None;
                    }
                    chosen = paths;
                }
            }
            selection.set_if_modified(rows_of(&next, &chosen));
            items.set_if_modified(next);
        }
    });
    Rows { items, pressed }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::fs;
    use std::time::{Duration, Instant};

    use bk::testing::TestWindow;
    use bk::views::table::SortOrder;
    use torin::prelude::Size2D;

    use super::*;
    use crate::folder;

    #[derive(Clone, Copy)]
    struct Rig {
        arranged: State<Rc<Vec<Item>>>,
        pending: State<bool>,
        selection: State<Vec<usize>>,
        reveal: State<Option<Reveal>>,
        listing: State<Option<Listing>>,
        path: State<Vec<usize>>,
        column_rows: State<Vec<usize>>,
        space: State<Option<Vec<usize>>>,
        choice: State<ColumnChoice>,
        rows: Rows,
    }

    thread_local! {
        static RIG: RefCell<Option<Rig>> = const { RefCell::new(None) };
    }

    fn view() -> impl IntoElement {
        let arranged = use_state(Rc::<Vec<Item>>::default);
        let pending = use_state(|| false);
        let (selection, reveal) = (use_state(Vec::new), use_state(|| None));
        let (path, column_rows) = (use_state(Vec::new), use_state(Vec::new));
        let (space, choice) = (use_state(|| None), use_state(ColumnChoice::default));
        let listing = use_state(|| None::<Listing>);
        let rows = use_rows(
            use_memo(move || arranged.read().clone()),
            move || *pending.read(),
            selection,
            reveal,
            Some(Columns {
                path,
                rows: column_rows,
                space,
                choice,
                listing: Rc::new(move || *listing.read()),
            }),
        );
        RIG.set(Some(Rig {
            arranged,
            pending,
            selection,
            reveal,
            listing,
            path,
            column_rows,
            space,
            choice,
            rows,
        }));
        rect()
    }

    struct Shown {
        window: TestWindow,
        rig: Rig,
        folder: PathBuf,
    }

    impl Shown {
        // A window on a temp folder of its own that holds `files`.
        fn new(name: &str, files: &[&str]) -> Self {
            let folder = std::env::temp_dir().join(format!("fushi-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder).unwrap();
            let app = Application::new("com.example.rows").window("Rows", view);
            let window = TestWindow::new(app, Size2D::new(300.0, 200.0));
            let rig = RIG.take().unwrap();
            let mut shown = Self {
                window,
                rig,
                folder,
            };
            shown.write(files);
            shown.show(shown.list(false));
            shown
        }

        fn write(&self, files: &[&str]) {
            for file in files {
                let path = self.folder.join(file);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, file).unwrap();
            }
        }

        fn list(&self, hidden: bool) -> Vec<Item> {
            folder::list(&self.folder, hidden).unwrap()
        }

        fn show(&mut self, items: Vec<Item>) {
            self.rig.arranged.set(Rc::new(items));
            self.update();
        }

        fn update(&mut self) {
            for _ in 0..3 {
                self.window.runner.sync_and_update();
            }
        }

        fn choose(&mut self, files: &[&str]) {
            let paths: Vec<PathBuf> = files.iter().map(|file| self.folder.join(file)).collect();
            let rows = rows_of(&self.rig.rows.items.peek(), &paths);
            assert_eq!(rows.len(), files.len());
            self.rig.selection.set(rows);
            self.update();
        }

        fn names(&self, paths: &[PathBuf]) -> Vec<String> {
            let inside = |path: &PathBuf| path.strip_prefix(&self.folder).unwrap().to_owned();
            paths
                .iter()
                .map(|path| inside(path).to_string_lossy().into_owned())
                .collect()
        }

        fn chosen(&self) -> Vec<String> {
            let items = self.rig.rows.items.peek();
            self.names(&paths_at(&items, &self.rig.selection.peek()))
        }

        // Reads `folder` anew for the columns, as a change in it does, until it lists `count` items.
        fn relist(&mut self, folder: &str, count: usize) {
            let folder = self.folder.join(folder);
            views::forget_listings(|listed| listed == folder);
            let started = Instant::now();
            let row = rows_of(&self.rig.rows.items.peek(), std::slice::from_ref(&folder));
            let inside = [row, vec![0]].concat();
            while views::listed_len(&folder, false) != Some(count) {
                views::column_folders(&self.rig.rows.items.peek(), &inside, (None, false));
                assert!(started.elapsed() < Duration::from_secs(20));
                std::thread::sleep(Duration::from_millis(5));
            }
            let listing = *self.rig.listing.peek();
            self.rig.listing.set(listing);
            self.update();
        }
    }

    impl Drop for Shown {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.folder);
        }
    }

    fn descending() -> SortOrder {
        SortOrder {
            column: views::NAME,
            ascending: false,
        }
    }

    #[test]
    fn a_chosen_file_stays_chosen_however_the_rows_change() {
        let files = [".dot", "a.txt", "b.txt", "c.txt", "d/inside.txt", "e.txt"];
        let mut shown = Shown::new("rows", &files);
        shown.choose(&["e.txt", "b.txt"]);
        let base = shown.list(false);
        let inside = folder::list(&shown.folder.join("d"), false).unwrap();
        let sorted = |order| {
            let mut items = base.clone();
            views::sort(&mut items, Some(order));
            items
        };
        let mut on_top = base.clone();
        on_top.sort_by_key(|item| !item.is_dir);
        let mut grouped = base.clone();
        grouped.sort_by_cached_key(views::kind_group);
        let disclosed: Vec<Item> = base
            .iter()
            .flat_map(|item| std::iter::once(item).chain(inside.iter().filter(|_| item.is_dir)))
            .cloned()
            .collect();
        shown.write(&["0-new.txt"]);
        let changes = [
            ("dot files show", shown.list(true)),
            ("dot files hide", shown.list(false)),
            ("another sort order", sorted(descending())),
            ("folders on top", on_top),
            ("groups", grouped),
            ("a folder opens above", disclosed),
            ("it closes", base.clone()),
            ("sizes land", {
                sorted(SortOrder {
                    column: views::SIZE,
                    ascending: false,
                })
            }),
        ];
        for (change, items) in changes {
            shown.show(items);
            assert_eq!(shown.chosen(), ["e.txt", "b.txt"], "{change}");
        }
    }

    #[test]
    fn a_chosen_file_that_is_gone_leaves_no_other_file_chosen() {
        let mut shown = Shown::new("rows-gone", &["a.txt", "b.txt", "c.txt"]);
        shown.choose(&["b.txt"]);
        fs::remove_file(shown.folder.join("b.txt")).unwrap();
        shown.show(shown.list(false));
        assert!(shown.chosen().is_empty());
    }

    #[test]
    fn what_an_operation_made_is_chosen_once_listed_unless_the_person_chose_again() {
        let mut shown = Shown::new("rows-reveal", &["a.txt", "b.txt"]);
        let made = |shown: &Shown| {
            Some(Reveal {
                paths: vec![shown.folder.join("0-copy.txt")],
                kept: Some(paths_at(
                    &shown.rig.rows.items.peek(),
                    &shown.rig.selection.peek(),
                )),
            })
        };
        shown.choose(&["b.txt"]);
        let asked = made(&shown);
        shown.rig.reveal.set(asked);
        // A listing read before the copy was made lands first.
        shown.show(shown.list(true).into_iter().rev().collect());
        assert_eq!(shown.chosen(), ["b.txt"]);
        shown.write(&["0-copy.txt"]);
        shown.show(shown.list(false));
        assert_eq!(shown.chosen(), ["0-copy.txt"]);
        assert!(shown.rig.reveal.peek().is_none());

        fs::remove_file(shown.folder.join("0-copy.txt")).unwrap();
        shown.show(shown.list(false));
        shown.choose(&["b.txt"]);
        let asked = made(&shown);
        shown.rig.reveal.set(asked);
        shown.choose(&["a.txt"]);
        shown.write(&["0-copy.txt"]);
        shown.show(shown.list(false));
        assert_eq!(shown.chosen(), ["a.txt"]);
    }

    #[test]
    fn a_folder_opens_on_the_items_asked_for_once_it_is_listed() {
        let mut shown = Shown::new("rows-open", &["a.txt", "b.txt"]);
        shown.rig.pending.set(true);
        let paths = vec![shown.folder.join("b.txt")];
        shown.rig.reveal.set(Some(Reveal { paths, kept: None }));
        shown.show(Vec::new());
        assert!(shown.rig.reveal.peek().is_some());
        shown.rig.pending.set(false);
        shown.show(shown.list(false));
        assert_eq!(shown.chosen(), ["b.txt"]);
    }

    #[test]
    fn a_drag_takes_the_files_of_its_press() {
        let mut shown = Shown::new("rows-drag", &["a.txt", "b.txt"]);
        shown.rig.rows.press();
        shown.write(&["0-new.txt"]);
        shown.show(shown.list(false));
        assert_eq!(shown.rig.rows.pressed()[1].name, "b.txt");
    }

    #[test]
    fn column_view_keeps_its_files_when_a_folder_inside_changes() {
        let files = ["a/b.txt", "a/c.txt", "a/d.txt"];
        let mut shown = Shown::new("rows-columns", &files);
        shown.rig.listing.set(Some((None, false)));
        shown.relist("a", 3);
        shown.rig.column_rows.set(vec![0, 1]);
        shown.rig.path.set(vec![0, 1]);
        shown.rig.space.set(Some(vec![0, 1]));
        shown.update();
        let chosen = |shown: &Shown| shown.names(&shown.rig.choice.peek().rows);
        assert_eq!(chosen(&shown), ["a/b.txt", "a/c.txt"]);

        shown.write(&["a/0-new.txt"]);
        shown.relist("a", 4);
        assert_eq!(chosen(&shown), ["a/b.txt", "a/c.txt"]);
        assert_eq!(*shown.rig.path.peek(), [0, 2]);
        assert_eq!(*shown.rig.column_rows.peek(), [1, 2]);
        assert_eq!(*shown.rig.space.peek(), Some(vec![0, 2]));

        // The window's one folder keeps its row while the order inside it turns around.
        shown.rig.listing.set(Some((Some(descending()), false)));
        shown.update();
        assert_eq!(chosen(&shown), ["a/b.txt", "a/c.txt"]);
        assert_eq!(*shown.rig.path.peek(), [0, 1]);
        assert_eq!(*shown.rig.column_rows.peek(), [2, 1]);

        fs::remove_file(shown.folder.join("a/c.txt")).unwrap();
        shown.relist("a", 3);
        assert_eq!(chosen(&shown), ["a/b.txt"]);
        assert_eq!(*shown.rig.path.peek(), [0, 1]);
    }

    #[test]
    fn a_row_chosen_as_the_rows_move_is_the_one_that_was_drawn() {
        let mut shown = Shown::new("rows-switch", &["a.txt", "b.txt", "c.txt"]);
        // Another view opens on the chosen row while its own order moves the rows.
        shown.rig.listing.set(Some((Some(descending()), false)));
        shown.rig.path.set(vec![0]);
        let turned = shown.list(false).into_iter().rev().collect();
        shown.show(turned);
        assert_eq!(shown.names(&shown.rig.choice.peek().rows), ["a.txt"]);
        assert_eq!(*shown.rig.path.peek(), [2]);
    }
}
