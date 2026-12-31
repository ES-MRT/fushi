use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{Args, Failure, Reply, message};
use crate::platform::{self, Show, ShowRequest};
use crate::views::ViewMode;

/// What a browser window shows, as its side effect publishes it for the tools.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub location: String,
    pub view: ViewMode,
    pub selection: Vec<PathBuf>,
    /// The folder and the items whose request only brings the window forward (`Open::answers`).
    pub answers: Option<(PathBuf, Vec<PathBuf>)>,
    pub activated: bool,
}

/// What a tool asks of a window; the window runs it on its own thread.
#[derive(Debug)]
pub enum Command {
    View(ViewMode),
    Tab(PathBuf),
    Reveal(PathBuf, Vec<PathBuf>),
    Open(Vec<PathBuf>, Option<platform::App>),
    Restyle(Vec<PathBuf>),
    EmptyTrash,
}

struct Entry {
    id: u64,
    shown: Shown,
    front: u64,
}

static SHOWN: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
static FRONT: AtomicU64 = AtomicU64::new(0);
const WAIT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(50);

/// Keeps `shown` for window `id`; a window the user activates becomes the frontmost.
pub fn publish(id: u64, shown: Shown) {
    let mut entries = platform::lock(&SHOWN);
    let raised = || FRONT.fetch_add(1, Ordering::Relaxed) + 1;
    match entries.iter_mut().find(|entry| entry.id == id) {
        Some(entry) => {
            if shown.activated && !entry.shown.activated {
                entry.front = raised();
            }
            entry.shown = shown;
        }
        None => entries.push(Entry {
            id,
            shown,
            front: raised(),
        }),
    }
}

pub fn forget(id: u64) {
    platform::lock(&SHOWN).retain(|entry| entry.id != id);
}

/// The open windows, frontmost first.
fn windows() -> Vec<(u64, Shown)> {
    let mut entries: Vec<(u64, u64, Shown)> = platform::lock(&SHOWN)
        .iter()
        .map(|entry| (entry.front, entry.id, entry.shown.clone()))
        .collect();
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    entries
        .into_iter()
        .map(|(_, id, shown)| (id, shown))
        .collect()
}

fn newest() -> u64 {
    platform::lock(&SHOWN)
        .iter()
        .map(|entry| entry.id)
        .max()
        .unwrap_or(0)
}

fn view_name(view: ViewMode) -> &'static str {
    match view {
        ViewMode::Icons => "icons",
        ViewMode::List => "list",
        ViewMode::Columns => "columns",
        ViewMode::Gallery => "gallery",
    }
}

/// Waits until `found` finds what a window shows, or answers `no-reply`.
fn wait<T>(found: impl Fn(&[(u64, Shown)]) -> Option<T>) -> Result<T, Failure> {
    let until = Instant::now() + WAIT;
    loop {
        if let Some(done) = found(&windows()) {
            return Ok(done);
        }
        if Instant::now() > until {
            return Err(message("no-reply"));
        }
        std::thread::sleep(POLL);
    }
}

fn target(args: &Args) -> Option<(u64, Shown)> {
    let all = windows();
    match args.number("window") {
        Some(id) => all.into_iter().find(|(open, _)| *open == id),
        None => all.into_iter().next(),
    }
}

/// `path` as JSON holds it: `json!` panics on a name that is not UTF-8.
pub fn located(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn all_located(paths: &[PathBuf]) -> Vec<String> {
    paths.iter().map(|path| located(path)).collect()
}

pub fn front_location() -> Reply {
    Ok(match windows().into_iter().next() {
        Some((id, shown)) => {
            json!({ "path": shown.location, "window": id, "view": view_name(shown.view) })
        }
        None => {
            let home = crate::window::home();
            let desktop = crate::sidebar::place_of(
                &platform::places(&home),
                crate::places::PlaceKind::Desktop,
            )
            .unwrap_or_else(|| home.join("Desktop"));
            json!({ "path": located(&desktop), "window": Value::Null, "view": Value::Null })
        }
    })
}

pub fn selection(args: &Args) -> Reply {
    Ok(match target(args) {
        Some((id, shown)) => json!({ "window": id, "paths": all_located(&shown.selection) }),
        None => json!({ "window": Value::Null, "paths": [] }),
    })
}

pub fn list_windows() -> Reply {
    let listed: Vec<Value> = windows()
        .into_iter()
        .enumerate()
        .map(|(index, (id, shown))| {
            json!({
                "id": id,
                "path": shown.location,
                "view": view_name(shown.view),
                "selection": all_located(&shown.selection),
                "frontmost": index == 0,
            })
        })
        .collect();
    Ok(json!({ "windows": listed }))
}

fn instance() -> Result<&'static bk::app::Instance, Failure> {
    crate::INSTANCE.get().ok_or_else(|| message("no-instance"))
}

/// The one of `all` that a request for `folder` with `chosen` brings forward: BK takes the first one opened. Another
/// window that shows the folder is the person's, and a new one opens beside it.
fn answering(all: &[(u64, Shown)], folder: &Path, chosen: &[PathBuf]) -> Option<u64> {
    all.iter()
        .filter(|(_, shown)| {
            (shown.answers.as_ref()).is_some_and(|(at, select)| at == folder && select == chosen)
        })
        .map(|(id, _)| *id)
        .min()
}

/// Asks this instance to show `paths`, as FileManager1's methods do, and answers the window on `folder`: the one the
/// request brings forward, or the new one once it is up.
fn shown(show: Show, paths: &[PathBuf], folder: &Path) -> Result<u64, Failure> {
    let (before, open) = (newest(), windows());
    let chosen = if show == Show::Items { paths } else { &[] };
    let request = ShowRequest {
        show,
        paths: paths.to_vec(),
        startup_id: String::new(),
    };
    instance()?.open(request.uris(), None);
    match answering(&open, folder, chosen) {
        Some(id) => Ok(id),
        None => wait(|all| {
            all.iter()
                .find(|(id, shown)| *id > before && shown.location == located(folder))
                .map(|(id, _)| *id)
        }),
    }
}

/// Opens each folder in a window of its own, as FileManager1's ShowFolders does, and waits for the last one.
pub fn show_folders(folders: &[PathBuf]) -> Result<u64, Failure> {
    let last = folders.last().map_or(Path::new("/"), PathBuf::as_path);
    shown(Show::Folders, folders, last)
}

/// The frontmost window, after opening one at the home folder when none is open.
pub fn some_window() -> Result<u64, Failure> {
    match windows().first() {
        Some((id, _)) => Ok(*id),
        None => show_folders(&[crate::window::home()]),
    }
}

pub fn open_window(args: &Args) -> Reply {
    let path = args.path("path")?;
    if !path.is_dir() {
        return Err(super::about("not-folder", path.display()));
    }
    let front = windows().first().map(|(id, _)| *id);
    let window = match (args.flag("tab"), front) {
        (true, Some(front)) => {
            let before = newest();
            crate::window::command(front, Command::Tab(path.clone()));
            let wanted = located(&path);
            wait(|all| {
                all.iter()
                    .find(|(id, shown)| *id > before && shown.location == wanted)
                    .map(|(id, _)| *id)
            })?
        }
        _ => show_folders(std::slice::from_ref(&path))?,
    };
    Ok(json!({ "window": window, "path": path }))
}

pub fn reveal(args: &Args) -> Reply {
    let paths = args.paths("paths")?;
    for path in &paths {
        std::fs::symlink_metadata(path).map_err(|error| super::about_item(path, error.into()))?;
    }
    let folder = paths[0]
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("/"));
    let chosen: Vec<PathBuf> = paths
        .iter()
        .filter(|path| path.parent() == Some(folder.as_path()))
        .cloned()
        .collect();
    let front = windows()
        .first()
        .map(|(id, _)| *id)
        .filter(|_| !args.flag("new_window"));
    let window = match front {
        Some(front) => {
            crate::window::command(front, Command::Reveal(folder.clone(), chosen.clone()));
            let wanted = located(&folder);
            wait(|all| {
                all.iter()
                    .find(|(id, shown)| *id == front && shown.location == wanted)
                    .map(|(id, _)| *id)
            })?
        }
        None => shown(Show::Items, &chosen, &folder)?,
    };
    let selected = wait(|all| {
        all.iter()
            .find(|(id, shown)| {
                *id == window && chosen.iter().all(|path| shown.selection.contains(path))
            })
            .map(|(_, shown)| shown.selection.clone())
    })
    .unwrap_or_default();
    Ok(json!({ "window": window, "folder": folder, "selected": all_located(&selected) }))
}

pub fn set_view(args: &Args) -> Reply {
    let view = match args.text("view")? {
        "icons" => ViewMode::Icons,
        "list" => ViewMode::List,
        "columns" => ViewMode::Columns,
        "gallery" => ViewMode::Gallery,
        other => return Err(super::about("bad-arguments", other)),
    };
    let window = match args.number("window") {
        Some(_) => target(args)
            .map(|(id, _)| id)
            .ok_or_else(|| message("no-window"))?,
        None => some_window()?,
    };
    crate::window::command(window, Command::View(view));
    wait(|all| {
        all.iter()
            .find(|(id, shown)| *id == window && shown.view == view)
            .map(|_| ())
    })?;
    Ok(json!({ "window": window, "view": view_name(view) }))
}

pub fn empty_trash() -> Reply {
    let items = super::files::trashed_count();
    if items > 0 {
        crate::window::command(some_window()?, Command::EmptyTrash);
    }
    let super::Failure(note) = message("empty-trash-asked");
    Ok(json!({
        "status": if items > 0 { "awaiting_confirmation" } else { "empty" },
        "items": items,
        "note": note,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_answers_the_window_it_brings_forward_not_another_one_on_the_folder() {
        let (folder, file) = (PathBuf::from("/a"), PathBuf::from("/a/x"));
        let on = |answers: Option<Vec<PathBuf>>| Shown {
            location: "/a".to_owned(),
            view: ViewMode::Icons,
            selection: vec![file.clone()],
            answers: answers.map(|select| (folder.clone(), select)),
            activated: false,
        };
        let (moved, opened) = (on(None), on(Some(Vec::new())));
        let all = [(4, moved.clone()), (3, opened.clone()), (2, opened)];
        assert_eq!(answering(&all, &folder, &[]), Some(2));
        assert_eq!(answering(&all, &folder, std::slice::from_ref(&file)), None);
        assert_eq!(answering(&all, Path::new("/b"), &[]), None);
        assert_eq!(answering(&[(4, moved)], &folder, &[]), None);
    }

    #[test]
    fn a_name_that_is_not_utf8_serializes() {
        use std::os::unix::ffi::OsStrExt;
        let odd = PathBuf::from(std::ffi::OsStr::from_bytes(b"/a/\xff"));
        assert_eq!(json!(all_located(&[odd])), json!(["/a/\u{fffd}"]));
    }
}
