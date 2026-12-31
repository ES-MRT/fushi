//! The rows a folder view shows and the ones chosen in it. The kit's views choose by row number, so both change in one
//! step here: a number names the same file however the rows move, and what acts on the choice never takes another one.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use bk::prelude::*;

use crate::folder::Item;
use crate::views::{self, ColumnChoice, Drawn, Listing};

/// Items to choose once the listing shows them.
#[derive(Clone, Debug, PartialEq)]
pub struct Reveal {
    pub paths: Vec<PathBuf>,
    /// What was chosen when they were asked for: another choice since then stays. None in a folder that opens, whose
    /// first choice stays, and whose columns open down to the items.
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
    // The files chosen, none where a folder's empty space was clicked.
    fn chosen(&self) -> Vec<PathBuf> {
        match self.space.peek().as_ref() == Some(&*self.path.peek()) {
            true => Vec::new(),
            false => self.choice.peek().rows.clone(),
        }
    }

    // A path the person chose names its files by the rows `drawn`, from `before` on; then the path moves with them to
    // the ones of `next`.
    fn follow(
        &self,
        before: &Rc<Vec<Item>>,
        next: &Rc<Vec<Item>>,
        listing: Listing,
        mut drawn: State<Drawn>,
        followed: &mut Option<(Vec<usize>, Vec<usize>)>,
    ) {
        let (mut space, mut choice) = (self.space, self.choice);
        let picked = (self.path.read().clone(), self.rows.read().clone());
        let known = followed.take();
        if known.as_ref() != Some(&picked) {
            // The kit sets the rows, then the path: rows without the path's file wait for the path they come with.
            let waits = before == next
                && known.as_ref().is_some_and(|(path, _)| *path == picked.0)
                && !picked.1.is_empty()
                && picked.0.last().is_some_and(|lead| !picked.1.contains(lead));
            if waits {
                *followed = known;
                return;
            }
            let shown = Drawn::along(before, &picked.0, listing, &drawn.peek());
            choice.set_if_modified(views::column_choice(&shown, &picked.0, &picked.1));
            // A folder of the path is not listed yet: its rows are found once it is, in the columns drawn then.
            if choice.peek().chain.len() < picked.0.len() && before == next {
                drawn.set_if_modified(Drawn::default());
                return;
            }
        }
        let found = views::column_rows(next, &choice.peek(), listing);
        let at = self.show(found, drawn);
        if space.peek().as_ref() == Some(&picked.0) {
            space.set_if_modified(Some(at.0.clone()));
        }
        *followed = Some(at);
    }

    // Moves the path and its rows to the ones found (`views::column_rows`), with the columns they count in.
    fn show(
        &self,
        (shown, at): (Drawn, (Vec<usize>, Vec<usize>)),
        mut drawn: State<Drawn>,
    ) -> (Vec<usize>, Vec<usize>) {
        let (mut path, mut rows, mut choice) = (self.path, self.rows, self.choice);
        choice.set_if_modified(views::column_choice(&shown, &at.0, &at.1));
        path.set_if_modified(at.0.clone());
        rows.set_if_modified(at.1.clone());
        drawn.set_if_modified(shown);
        at
    }
}

#[derive(Clone, Copy)]
pub struct Rows {
    pub items: State<Rc<Vec<Item>>>,
    /// Column view's columns on its path, which change with it: empty in the other views.
    pub drawn: State<Drawn>,
    pressed: State<Drawn>,
}

impl Rows {
    /// Keeps what was `drawn` when a press lands: a drag starts later, when the rows may have moved.
    pub fn press(mut self, drawn: Drawn) {
        self.pressed.set(drawn);
    }

    /// What was drawn at the last press.
    pub fn pressed(self) -> Drawn {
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
/// is dropped. `reveal`'s items are chosen once they are listed: not while `pending`, nor on the rows of `arranged` made
/// while it was so, which come some steps later.
pub fn use_rows(
    arranged: Memo<(bool, Rc<Vec<Item>>)>,
    pending: impl Fn() -> bool + 'static,
    selection: State<Vec<usize>>,
    reveal: State<Option<Reveal>>,
    columns: Option<Columns>,
) -> Rows {
    let items = use_state(|| arranged.peek().1.clone());
    let (drawn, pressed) = (use_state(Drawn::default), use_state(Drawn::default));
    use_side_effect({
        // The column view's path and rows already followed.
        let mut followed = None;
        move || {
            let (pending, (unlisted, next)) = (pending(), arranged.read().clone());
            let asked = reveal.read().clone().filter(|_| !pending && !unlisted);
            let (mut items, mut selection, mut reveal) = (items, selection, reveal);
            let mut drawn = drawn;
            let before = items.peek().clone();
            let listing = columns.as_ref().and_then(|columns| (columns.listing)());
            if let (Some(columns), Some(listing)) = (&columns, listing) {
                columns.follow(&before, &next, listing, drawn, &mut followed);
            } else {
                followed = None;
                drawn.set_if_modified(Drawn::default());
            }
            let mut chosen = paths_at(&before, &selection.peek());
            if let Some(Reveal { paths, kept }) = asked {
                // A chosen file that went meanwhile is no other choice.
                let still = match columns.as_ref().filter(|_| listing.is_some()) {
                    Some(columns) => columns.chosen(),
                    None => paths_at(&next, &rows_of(&next, &chosen)),
                };
                let other = match &kept {
                    Some(kept) => still.iter().any(|path| !kept.contains(path)),
                    None => !still.is_empty(),
                };
                let rows = rows_of(&next, &paths);
                let shown = columns.as_ref().zip(listing).map(|(columns, listing)| {
                    let wanted = match kept {
                        Some(_) => paths_at(&next, &rows),
                        None => paths.clone(),
                    };
                    let choice = views::choice_of(&next, wanted);
                    (columns, views::column_rows(&next, &choice, listing))
                });
                let listed = shown.as_ref().map_or(&rows, |(_, (_, (_, rows)))| rows);
                let found = paths.is_empty() || !listed.is_empty();
                if other || found {
                    reveal.set(None);
                }
                if found && !other {
                    if let Some((columns, shown)) = shown {
                        followed = Some(columns.show(shown, drawn));
                    }
                    chosen = paths;
                }
            }
            selection.set_if_modified(rows_of(&next, &chosen));
            items.set_if_modified(next);
        }
    });
    Rows {
        items,
        drawn,
        pressed,
    }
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
            use_memo(move || (*pending.read(), arranged.read().clone())),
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
            self.land(folder, count);
            let listing = *self.rig.listing.peek();
            self.rig.listing.set(listing);
            self.update();
        }

        // As `relist`, before the views hear of it.
        fn land(&self, folder: &str, count: usize) {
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
        }

        fn drawn(&self) -> Drawn {
            let listing = self.rig.listing.peek().unwrap_or_default();
            views::drawn(self.rig.rows, &[], &self.rig.path.peek(), listing)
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
    fn what_an_operation_made_leaves_a_file_chosen_meanwhile_in_a_deeper_column() {
        let mut shown = Shown::new("rows-reveal-deep", &["a/b.txt", "a/c.txt"]);
        shown.rig.listing.set(Some((None, false)));
        shown.relist("a", 2);
        let copied = |shown: &mut Shown, meanwhile: usize| {
            shown.rig.path.set(vec![0, 0]);
            shown.update();
            let kept = Some(vec![shown.folder.join("a/b.txt")]);
            let paths = vec![shown.folder.join("a")];
            shown.rig.path.set(vec![0, meanwhile]);
            shown.rig.reveal.set(Some(Reveal { paths, kept }));
            shown.update();
            assert!(shown.rig.reveal.peek().is_none());
            shown.names(&shown.rig.choice.peek().rows)
        };
        assert_eq!(copied(&mut shown, 1), ["a/c.txt"]);
        assert_eq!(copied(&mut shown, 0), ["a"]);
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
    fn a_folder_gone_back_to_shows_its_files_chosen_whatever_was_chosen_meanwhile() {
        let files = ["one/a.txt", "one/d/b.txt", "one/d/c.txt", "two/x.txt"];
        let mut shown = Shown::new("rows-back", &files);
        let list = |shown: &Shown, name: &str| {
            Rc::new(folder::list(&shown.folder.join(name), false).unwrap())
        };
        let (one, two) = (list(&shown, "one"), list(&shown, "two"));
        let chosen = |shown: &Shown| shown.names(&shown.rig.choice.peek().rows);
        for (columns, left, path) in [
            (None, vec!["one/a.txt"], vec![]),
            (Some((None, false)), vec!["one/a.txt"], vec![0]),
            (
                Some((None, false)),
                vec!["one/d/b.txt", "one/d/c.txt"],
                vec![1, 1],
            ),
        ] {
            shown.rig.listing.set(columns);
            shown.show(two.to_vec());
            // The other folder's file is chosen: by the gallery, or by a row number meant for the folder gone back to.
            shown.rig.selection.set(vec![0]);
            shown.rig.path.set(columns.map(|_| 0).into_iter().collect());
            let paths = left.iter().map(|file| shown.folder.join(file)).collect();
            shown.rig.reveal.set(Some(Reveal { paths, kept: None }));
            shown.rig.pending.set(true);
            shown.update();
            assert!(shown.rig.reveal.peek().is_some());
            shown.rig.arranged.set(one.clone());
            shown.rig.pending.set(false);
            // A folder inside lists later, and the window hears of it.
            let started = Instant::now();
            while shown.rig.reveal.peek().is_some() {
                assert!(started.elapsed() < Duration::from_secs(20));
                shown.rig.listing.set(columns);
                shown.update();
            }
            match columns {
                Some(_) => assert_eq!(chosen(&shown), left),
                None => assert_eq!(shown.chosen(), left),
            }
            assert_eq!(*shown.rig.path.peek(), path);
        }
    }

    #[test]
    fn a_drag_takes_the_files_of_its_press() {
        let mut shown = Shown::new("rows-drag", &["a.txt", "b.txt"]);
        shown.rig.rows.press(shown.drawn());
        shown.write(&["0-new.txt"]);
        shown.show(shown.list(false));
        assert_eq!(shown.rig.rows.pressed().item(&[1]).unwrap().name, "b.txt");
    }

    #[test]
    fn a_press_in_a_deeper_column_names_the_file_drawn_there_whatever_lands_after() {
        let mut shown = Shown::new("rows-deep-press", &["a/b.txt", "a/c.txt"]);
        shown.rig.listing.set(Some((None, false)));
        shown.relist("a", 2);
        shown.rig.path.set(vec![0, 0]);
        shown.update();
        // The new listing is there, but the window still draws the old one.
        shown.write(&["a/0-new.txt"]);
        shown.land("a", 3);
        shown.rig.rows.press(shown.drawn());
        shown.rig.path.set(vec![0, 1]);
        shown.update();
        assert_eq!(shown.names(&shown.rig.choice.peek().rows), ["a/c.txt"]);
        assert_eq!(*shown.rig.path.peek(), [0, 2]);
        assert_eq!(shown.drawn().item(&[0, 1]).unwrap().name, "b.txt");
        assert_eq!(
            shown.rig.rows.pressed().item(&[0, 1]).unwrap().name,
            "c.txt"
        );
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
    fn a_command_click_on_the_last_chosen_file_leaves_the_others_chosen() {
        let mut shown = Shown::new("rows-command", &["a.txt", "b.txt", "c.txt"]);
        shown.rig.listing.set(Some((None, false)));
        // The kit sets the rows first, and the path in a later step.
        let mut click = |path: usize, rows: &[usize]| {
            shown.rig.column_rows.set(rows.to_vec());
            shown.update();
            shown.rig.path.set(vec![path]);
            shown.update();
            shown.names(&shown.rig.choice.peek().rows)
        };
        assert_eq!(click(0, &[0]), ["a.txt"]);
        assert_eq!(click(1, &[0, 1]), ["a.txt", "b.txt"]);
        assert_eq!(click(2, &[0, 1, 2]), ["a.txt", "b.txt", "c.txt"]);
        assert_eq!(click(1, &[0, 1]), ["a.txt", "b.txt"]);
        // A click on another file alone, and a right click, which moves the path alone.
        assert_eq!(click(2, &[2]), ["c.txt"]);
        assert_eq!(click(0, &[2]), ["a.txt"]);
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
