use std::cell::RefCell;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, mpsc};

use bk::styles::{Rgba, SYSTEM_COLORS, SYSTEM_COLORS_DARK, TAG_COLORS, TAG_COLORS_DARK};
use serde::{Deserialize, Serialize};

use crate::localize::tr;
use crate::platform::{self, lock};
// An item's tags live where the system keeps them: Finder's record on macOS, `TAGS` on Linux.
pub use crate::platform::tags;

// KDE's attributes, so Dolphin shows the same tags and comment (linux-integration.md §8).
pub const TAGS: &str = "user.xdg.tags";
const COMMENT: &str = "user.xdg.comment";

/// Where «Todas las etiquetas» puts its tags' items: a folder at the root, which only an administrator could make, so
/// an operation on one fails instead of reaching a file, while icon lookups still take its path.
pub const TAG_ROWS: &str = "/.fushi-tags";

/// Finder's seven color tags, in the order of its File menu's dots (and of ctdesign's `TAG_COLORS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum TagColor {
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Purple,
    Gray,
}

/// The tags the dots stand for, in Settings ▸ Tags' favorites order, each with its color; empty until a window sets
/// them, when the dots are the seven colors.
static FAVORITES: Mutex<Vec<(String, Option<TagColor>)>> = Mutex::new(Vec::new());

pub fn set_favorites(favorites: Vec<(String, Option<TagColor>)>) {
    *lock(&FAVORITES) = favorites;
}

// shortcut: fewer than seven favorites leave the color dots in the empty places, where Finder shows fewer dots; drop
// them once BK menus take a palette that changes its length.
/// The tag dot `index` stands for: Settings' favorite there, else the color in that place.
pub fn favorite(index: usize) -> (String, Option<TagColor>) {
    lock(&FAVORITES).get(index).cloned().unwrap_or_else(|| {
        let color = COLORS[index % COLORS.len()];
        (color.name(), Some(color))
    })
}

pub const COLORS: [TagColor; 7] = [
    TagColor::Red,
    TagColor::Orange,
    TagColor::Yellow,
    TagColor::Green,
    TagColor::Blue,
    TagColor::Purple,
    TagColor::Gray,
];

impl TagColor {
    /// The color tag's name in the app's language (TG_COLOR_*), as Finder names it after its color.
    pub fn name(self) -> String {
        match self {
            TagColor::Red => tr!("tag-red"),
            TagColor::Orange => tr!("tag-orange"),
            TagColor::Yellow => tr!("tag-yellow"),
            TagColor::Green => tr!("tag-green"),
            TagColor::Blue => tr!("tag-blue"),
            TagColor::Purple => tr!("tag-purple"),
            TagColor::Gray => tr!("tag-gray"),
        }
        .to_owned()
    }

    /// The fill of Finder's tag dot in the current appearance.
    pub fn rgba(self) -> Rgba {
        let dark = bk::theme::resolved().scheme.is_dark();
        [TAG_COLORS, TAG_COLORS_DARK][usize::from(dark)][self as usize]
    }

    /// The dot's 1-point rim: the system color of the same name, gray for gray.
    pub fn rim(self) -> Rgba {
        let dark = bk::theme::resolved().scheme.is_dark();
        [SYSTEM_COLORS, SYSTEM_COLORS_DARK][usize::from(dark)][self.system()]
    }

    /// A folder's tint: Finder's, the light system color in both schemes, as the folder starts from the light file.
    pub fn folder_tint(self) -> Rgba {
        SYSTEM_COLORS[self.system()]
    }

    /// The color in icon themes' `folder-<color>` (Malaysia, Breeze, Papirus).
    pub fn theme_name(self) -> &'static str {
        ["red", "orange", "yellow", "green", "blue", "purple", "grey"][self as usize]
    }

    // ctdesign's system colors: red, orange, yellow, green, mint, teal, cyan, blue, indigo, purple, pink, brown, gray.
    fn system(self) -> usize {
        [0, 1, 2, 3, 7, 9, 12][self as usize]
    }
}

/// The tags of an attribute value: comma-separated names, trimmed, empty ones and repeats dropped.
pub fn parse(value: &[u8]) -> Vec<String> {
    unique(
        String::from_utf8_lossy(value)
            .split(',')
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
            .map(str::to_owned),
    )
}

// Each name once, where it first came.
fn unique(names: impl IntoIterator<Item = String>) -> Vec<String> {
    names.into_iter().fold(Vec::new(), |mut kept, name| {
        if !kept.contains(&name) {
            kept.push(name);
        }
        kept
    })
}

/// Finder's tag dot over several items: adds `tag` to each, or removes it when every item has it (TG5, N160.1).
pub fn toggled(lists: Vec<Vec<String>>, tag: &str) -> Vec<Vec<String>> {
    let every = !lists.is_empty() && lists.iter().all(|tags| tags.iter().any(|kept| kept == tag));
    lists
        .into_iter()
        .map(|mut tags| {
            match every {
                true => tags.retain(|kept| kept != tag),
                false if !tags.iter().any(|kept| kept == tag) => tags.push(tag.to_owned()),
                false => {}
            }
            tags
        })
        .collect()
}

pub fn set_tags(path: &Path, tags: &[String]) -> io::Result<()> {
    platform::set_tags(path, tags)
}

/// Applies a tag dot to `paths`, stopping at the first item that cannot hold tags.
pub fn toggle(paths: &[PathBuf], tag: &str) -> io::Result<()> {
    let lists = toggled(paths.iter().map(|path| tags(path)).collect(), tag);
    paths
        .iter()
        .zip(lists)
        .try_for_each(|(path, tags)| set_tags(path, &tags))
}

/// The tags every one of `paths` carries, in the first one's order; no item is read past the first that shares none.
pub fn common(paths: &[PathBuf]) -> Vec<String> {
    let mut paths = paths.iter();
    let mut common = paths.next().map(|path| tags(path)).unwrap_or_default();
    while !common.is_empty()
        && let Some(path) = paths.next()
    {
        let own = tags(path);
        common.retain(|tag| own.contains(tag));
    }
    common
}

/// An item's `own` tags after a field shared by several items went from `before` to `chosen`.
pub fn merged(own: &[String], before: &[String], chosen: &[String]) -> Vec<String> {
    let kept = own
        .iter()
        .filter(|tag| chosen.contains(tag) || !before.contains(tag));
    let added = chosen.iter().filter(|tag| !own.contains(tag));
    kept.chain(added).cloned().collect()
}

/// Whether every one of `paths` has `tag`: its dot then removes it.
pub fn all_have(paths: &[PathBuf], tag: &str) -> bool {
    !paths.is_empty()
        && paths
            .iter()
            .all(|path| tags(path).iter().any(|kept| kept == tag))
}

/// The items under `root` that have `tag`, from the search service (`bk::search`); a walk that skips hidden items
/// and packages and follows no links answers, shallow ones first, where the service does not cover `root`.
pub fn tagged(root: &Path, tag: &str) -> Vec<PathBuf> {
    let query = bk::search::Query {
        tag: Some(tag.to_owned()),
        scope: Some(root.to_path_buf()),
        ..bk::search::Query::default()
    };
    if let Some(items) = platform::gather(&query) {
        return items.into_iter().map(|item| item.path).collect();
    }
    let mut found = Vec::new();
    walk(root, |path, tags| {
        if tags.iter().any(|kept| kept == tag) {
            found.push(path.to_path_buf());
        }
    });
    found
}

/// Every tag the items under `root` carry: from the search service, else a walk, shallow ones first.
pub fn known(root: &Path) -> Vec<String> {
    if let Some(names) = bk::search::tags(Some(root)) {
        return names;
    }
    let mut names: Vec<String> = Vec::new();
    walk(root, |_, tags| {
        for tag in tags {
            if !names.contains(&tag) {
                names.push(tag);
            }
        }
    });
    names
}

/// `retag` on one thread, in the order asked: a rename and then a delete of the new name never run the other way round,
/// and two walks never leave the items split between names.
pub fn retag_in_order(root: PathBuf, tag: String, to: Option<String>) {
    type Retag = (PathBuf, String, Option<String>);
    static QUEUE: LazyLock<mpsc::Sender<Retag>> = LazyLock::new(|| {
        let (queue, queued) = mpsc::channel::<Retag>();
        std::thread::spawn(move || {
            for (root, tag, to) in queued {
                retag(&root, &tag, to.as_deref());
            }
        });
        queue
    });
    let _ = QUEUE.send((root, tag, to));
}

/// Renames `tag` to `to` (removes it for `None`) on every item under `root` that has it; returns the items left as they were.
pub fn retag(root: &Path, tag: &str, to: Option<&str>) -> usize {
    tagged(root, tag)
        .iter()
        .filter(|path| {
            let renamed = unique(tags(path).into_iter().filter_map(|kept| match kept == tag {
                true => to.map(str::to_owned),
                false => Some(kept),
            }));
            set_tags(path, &renamed).is_err()
        })
        .count()
}

/// Calls `visit` with each item under `root` and its tags, shallow ones first, on `search::walk`'s path; inside a
/// `use_task`, it stops once the task is stale (the view left or asked again), on another thread it runs to the end.
fn walk(root: &Path, mut visit: impl FnMut(&Path, Vec<String>)) {
    let visited = |path: &Path| {
        // The attribute calls follow links: a link's target lies elsewhere, perhaps on a dead mount.
        if fs::symlink_metadata(path)
            .is_ok_and(|metadata| !metadata.is_symlink() && !platform::hidden_flag(&metadata))
        {
            visit(path, tags(path));
        }
        false
    };
    crate::search::walk(root, &bk::app::task_cancelled(), visited, |_| {});
}

pub fn comment(path: &Path) -> String {
    platform::attribute(path, COMMENT)
        .map(|value| String::from_utf8_lossy(&value).into_owned())
        .unwrap_or_default()
}

/// Writes the Get Info comment; an empty one removes the attribute.
pub fn set_comment(path: &Path, comment: &str) -> io::Result<()> {
    platform::set_attribute(path, COMMENT, comment.as_bytes())
}

thread_local! {
    // The tags that have a color, by name, as Settings ▸ Tags lists them; the window sets them each render.
    static COLORED: RefCell<Vec<(String, TagColor)>> = const { RefCell::new(Vec::new()) };
}

// Finder draws at most three dots (measured 2026-11-30).
const MOST_DOTS: usize = 3;

/// Settings ▸ Tags' tags with a color, by name, which the views draw as dots.
pub fn set_colored(colored: Vec<(String, TagColor)>) {
    COLORED.set(colored);
}

pub fn with_colored<T>(read: impl FnOnce(&[(String, TagColor)]) -> T) -> T {
    COLORED.with_borrow(|colored| read(colored))
}

/// Finder's tag dots of an item with `tags`: its last three colored tags, the newest first and on top, each fill and rim.
pub fn dots(tags: &[String]) -> Vec<(Rgba, Rgba)> {
    with_colored(|colored| dot_colors(tags, colored))
        .into_iter()
        .map(|color| (color.rgba(), color.rim()))
        .collect()
}

fn dot_colors(tags: &[String], colored: &[(String, TagColor)]) -> Vec<TagColor> {
    tags.iter()
        .rev()
        .filter_map(|tag| {
            colored
                .iter()
                .find(|(name, _)| name == tag)
                .map(|(_, color)| *color)
        })
        .take(MOST_DOTS)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dot_stands_for_the_favorite_in_its_place_else_its_color() {
        assert_eq!(favorite(0), (TagColor::Red.name(), Some(TagColor::Red)));
        set_favorites(vec![
            ("Trabajo".into(), None),
            ("Rojo".into(), Some(TagColor::Red)),
        ]);
        assert_eq!(favorite(0), ("Trabajo".into(), None));
        assert_eq!(favorite(1), ("Rojo".into(), Some(TagColor::Red)));
        assert_eq!(favorite(6), (TagColor::Gray.name(), Some(TagColor::Gray)));
        set_favorites(Vec::new());
    }

    #[test]
    fn dots_are_the_last_three_colored_tags_newest_first() {
        let colored = [
            ("Rojo", TagColor::Red),
            ("Azul", TagColor::Blue),
            ("Verde", TagColor::Green),
            ("Naranja", TagColor::Orange),
        ]
        .map(|(name, color)| (name.to_owned(), color));
        let tags = ["Rojo", "Trabajo", "Azul", "Verde", "Naranja"].map(str::to_owned);
        assert_eq!(
            dot_colors(&tags, &colored),
            [TagColor::Orange, TagColor::Green, TagColor::Blue]
        );
        assert_eq!(dot_colors(&tags[..2], &colored), [TagColor::Red]);
        assert!(dot_colors(&tags[1..2], &colored).is_empty());
    }

    #[test]
    fn merged_keeps_an_items_own_tags_and_follows_the_shared_field() {
        let names = |list: &[&str]| list.iter().map(|tag| tag.to_string()).collect::<Vec<_>>();
        let own = names(&["Rojo", "Trabajo", "Azul"]);
        let merged = merged(&own, &names(&["Rojo"]), &names(&["Verde"]));
        assert_eq!(merged, names(&["Trabajo", "Azul", "Verde"]));
    }

    #[test]
    fn parse_trims_and_drops_empty_and_repeated_tags() {
        assert_eq!(parse(b" Red, Trabajo,,Red ,"), vec!["Red", "Trabajo"]);
        assert!(parse(b"").is_empty());
    }

    #[test]
    fn a_dot_adds_to_every_item_unless_all_have_it() {
        let owned = |tags: &[&str]| tags.iter().map(|tag| tag.to_string()).collect::<Vec<_>>();
        let mixed = vec![owned(&["Red"]), owned(&[])];
        assert_eq!(
            toggled(mixed, "Red"),
            vec![owned(&["Red"]), owned(&["Red"])]
        );
        let all = vec![owned(&["Red", "Work"]), owned(&["Red"])];
        assert_eq!(toggled(all, "Red"), vec![owned(&["Work"]), owned(&[])]);
    }

    #[test]
    fn only_the_tags_every_item_has_are_common() {
        let root = std::env::temp_dir().join(format!("fushi-common-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let paths = [&["Red", "Work"][..], &["Blue", "Work"], &["Work"], &[]].map(|kept| {
            let path = root.join(format!("{}.txt", kept.len() + kept.concat().len()));
            fs::write(&path, "").unwrap();
            let kept: Vec<String> = kept.iter().map(|tag| tag.to_string()).collect();
            platform::set_tags(&path, &kept).unwrap();
            path
        });
        assert_eq!(common(&paths[..3]), ["Work"]);
        assert_eq!(common(&paths[..1]), ["Red", "Work"]);
        assert!(common(&paths).is_empty() && common(&[]).is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn tagged_finds_tagged_items_and_skips_hidden_ones() {
        let root = std::env::temp_dir().join(format!("fushi-tagged-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for folder in ["Work/deep", ".hidden"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        for (path, tag) in [
            ("Work", "Red"),
            ("Work/deep/a.txt", "Red"),
            ("Work/b.txt", "Blue"),
            (".hidden/c.txt", "Red"),
        ] {
            let path = root.join(path);
            if !path.exists() {
                fs::write(&path, "").unwrap();
            }
            // tmpfs before Linux 6.6 keeps no user attributes: nothing to walk for there.
            if set_tags(&path, &[tag.to_owned()]).is_err() {
                return fs::remove_dir_all(root).unwrap();
            }
        }
        assert_eq!(
            tagged(&root, "Red"),
            [root.join("Work"), root.join("Work/deep/a.txt")]
        );
        assert_eq!(known(&root), ["Red", "Blue"]);
        assert_eq!(retag(&root, "Red", Some("Blue")), 0);
        assert_eq!(tags(&root.join("Work")), ["Blue"]);
        assert_eq!(retag(&root, "Blue", None), 0);
        assert_eq!(known(&root), Vec::<String>::new());
        fs::remove_dir_all(root).unwrap();
    }
}
