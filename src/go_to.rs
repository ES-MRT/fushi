use std::fs;
use std::path::{self, Path, PathBuf};

use bk::app::use_dismiss_window;
use bk::prelude::*;
use bk::styles::{SearchFieldStyle, StateValue};
use torin::prelude::Gaps;

use crate::folder::natural_order;
use crate::localize::tr;
use crate::window::home;
use crate::{panels, platform};

pub const ID: &str = "go-to-folder";
// Finder's panel in macOS 27 is 360 × 145 pt with five recent paths listed (fushi-lab research/goto-folder).
pub const PANEL_SIZE: (u32, u32) = (360, 145);
const ROWS_SHOWN: usize = 5;
// A row per folder of /nix/store froze the panel for minutes; Tab still completes over all of them.
const ROWS_LISTED: usize = 100;
const ROW_ROOM: usize = 62;
const SEPARATOR: &str = "›";
// The separator and the gap on each side of it, in characters.
const SEPARATOR_ROOM: usize = 3;
const LEADING_KEPT: usize = 2;

/// The path Go to Folder means by `typed`: `~` is the home folder, and a relative path starts in `current`, or at
/// home where the window shows no folder (Recents, a search); `.` and `..` are taken by name, as Finder's.
pub fn resolve(typed: &str, home: &Path, current: &Path) -> PathBuf {
    let typed = typed.trim();
    let base = match current.is_absolute() {
        true => current,
        false => home,
    };
    let joined = match typed.strip_prefix('~') {
        Some("") => home.to_path_buf(),
        Some(rest) if rest.starts_with('/') => home.join(rest.trim_start_matches('/')),
        // `~ana/Docs`: another user's home, as Finder's tilde expansion; an unknown user is a plain name.
        Some(rest) => {
            let (user, after) = rest.split_once('/').unwrap_or((rest, ""));
            match home_of(user) {
                Some(their_home) => their_home.join(after),
                None => base.join(typed),
            }
        }
        _ => base.join(typed),
    };
    joined.components().fold(PathBuf::new(), |mut path, part| {
        match part {
            path::Component::ParentDir => {
                path.pop();
            }
            path::Component::CurDir => {}
            part => path.push(part),
        }
        path
    })
}

/// The home folder of the account `user` (POSIX `getpwnam_r`).
fn home_of(user: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::CString::new(user).ok()?;
    let mut entry = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut buffer = vec![0 as libc::c_char; 4096];
    let mut found = std::ptr::null_mut();
    // SAFETY: the buffers outlive the call; `found` is null or points at `entry`, whose strings live in `buffer`.
    unsafe {
        let code = libc::getpwnam_r(
            name.as_ptr(),
            entry.as_mut_ptr(),
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut found,
        );
        (code == 0 && !found.is_null()).then(|| {
            let dir = std::ffi::CStr::from_ptr((*found).pw_dir);
            PathBuf::from(std::ffi::OsStr::from_bytes(dir.to_bytes()))
        })
    }
}

/// The folders that complete `typed`: inside the folder before its last "/", those whose name starts with what follows,
/// ignoring case, hidden ones only when that starts with "."; in Finder's name order.
fn completions(typed: &str, home: &Path, current: &Path) -> Vec<PathBuf> {
    let cut = typed.rfind('/').map_or(0, |slash| slash + 1);
    let (folder, prefix) = typed.split_at(cut);
    let base = resolve(folder, home, current);
    if crate::live::on_silent_volume(&base) {
        return Vec::new();
    }
    let wanted = prefix.to_lowercase();
    let mut found: Vec<PathBuf> = fs::read_dir(base)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            // The listing tells the kind: only a link is stat'ed, in a folder of 100k entries too.
            name.to_lowercase().starts_with(&wanted)
                && (!name.starts_with('.') || prefix.starts_with('.'))
                && entry
                    .file_type()
                    .is_ok_and(|kind| kind.is_dir() || kind.is_symlink() && entry.path().is_dir())
        })
        .map(|entry| entry.path())
        .collect();
    found.sort_by(|a, b| natural_order(&a.to_string_lossy(), &b.to_string_lossy()));
    found
}

/// What Tab makes of `typed`: its folder part and the longest name start the completions share, ending in "/" when
/// one folder is left.
pub fn complete(typed: &str, completions: &[PathBuf]) -> Option<String> {
    let folder = &typed[..typed.rfind('/').map_or(0, |slash| slash + 1)];
    let names: Vec<String> = completions
        .iter()
        .filter_map(|path| path.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .collect();
    let first = names.first()?;
    if let [only] = names.as_slice() {
        return Some(format!("{folder}{only}/"));
    }
    let shared = first
        .char_indices()
        .map(|(at, letter)| at + letter.len_utf8())
        .take_while(|&end| names.iter().all(|name| name.get(..end) == first.get(..end)))
        .last()
        .map_or("", |end| &first[..end]);
    // Names that differ only in case share less than was typed («Documents», «docs» for «do»): keep the typing.
    match shared.chars().count() < typed[folder.len()..].chars().count() {
        true => Some(typed.to_owned()),
        false => Some(format!("{folder}{shared}")),
    }
}

/// A path as a row of Finder's panel: its names, the leading ones cut to one length until the row holds `room`
/// characters, then the folder before the last name, which ends in "…"; the last name stays whole.
// shortcut: counts characters, not drawn widths; upgrade when BK measures text for an app.
fn breadcrumb(path: &Path, room: usize) -> Vec<String> {
    let mut names: Vec<String> = path
        .components()
        .filter_map(|part| match part {
            path::Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if names.is_empty() {
        return vec![path.to_string_lossy().into_owned()];
    }
    let length = |names: &[String]| {
        names.iter().map(|name| name.chars().count()).sum::<usize>()
            + (names.len() - 1) * SEPARATOR_ROOM
    };
    let leading = names.len().saturating_sub(2);
    let longest = names[..leading]
        .iter()
        .map(|name| name.chars().count())
        .max()
        .unwrap_or(0);
    for kept in (LEADING_KEPT..longest).rev() {
        if length(&names) <= room {
            break;
        }
        names[..leading]
            .iter_mut()
            .for_each(|name| *name = name.chars().take(kept).collect());
    }
    let over = length(&names).saturating_sub(room);
    if let [.., parent, _] = names.as_mut_slice() {
        let whole = parent.chars().count();
        let kept = whole.saturating_sub(over + 1).max(LEADING_KEPT);
        if over > 0 && kept + 1 < whole {
            let start: String = parent.chars().take(kept).collect();
            *parent = format!("{}…", start.trim_end());
        }
    }
    names
}

/// What opens Finder's Go to Folder panel: the opening window's folder, and `go`, which shows a path there and gets
/// the text as typed for the alert of a missing one.
#[derive(Clone, PartialEq)]
pub struct GoToFolder {
    pub current: PathBuf,
    pub go: Callback<(PathBuf, String), ()>,
}

/// Finder's Go to Folder panel: the path field, then the folders that complete it, or the recent paths while it is empty.
#[derive(PartialEq)]
pub struct GoToPanel(pub GoToFolder);

impl Component for GoToPanel {
    fn render(&self) -> impl IntoElement {
        panels::use_panel(ID);
        let mut text = use_state(String::new);
        let mut chosen = use_state(|| None::<usize>);
        // Typing makes new completions, so the arrow-key row no longer points at what was chosen.
        use_side_effect(move || {
            text.read();
            if chosen.peek().is_some() {
                chosen.set(None);
            }
        });
        let recents = use_app_storage("go_to_folder", Vec::<PathBuf>::new());
        let dismiss = use_dismiss_window();
        let scroll = use_scroll_controller();
        let GoToFolder { current, go } = self.0.clone();
        let home = use_hook(home);
        let typed = text.read().clone();
        // Listed once per typed text, not on every render: an arrow key over /nix/store would read it again.
        let completed = use_memo({
            let (home, current) = (home.clone(), current.clone());
            move || {
                let typed = text.read().clone();
                (!typed.is_empty()).then(|| completions(&typed, &home, &current))
            }
        });
        let rows = match completed.read().clone() {
            Some(found) => found,
            None => recents.read().clone(),
        };
        let row_height = SUBHEADLINE.line_height as f32 + SPACE_1;
        let leave = Callback::new({
            let dismiss = dismiss.clone();
            move |target: PathBuf| {
                go.call((target, text.peek().clone()));
                dismiss.dismiss();
            }
        });
        let on_key = Callback::new({
            let (rows, leave) = (rows.clone(), leave.clone());
            move |key: NamedKey| match key {
                NamedKey::ArrowDown | NamedKey::ArrowUp if !rows.is_empty() => {
                    let next = match (key, *chosen.peek()) {
                        (NamedKey::ArrowDown, at) => {
                            Some(at.map_or(0, |at| (at + 1).min(rows.len().min(ROWS_LISTED) - 1)))
                        }
                        (_, at) => at.and_then(|at| at.checked_sub(1)),
                    };
                    chosen.set(next);
                    if let Some(at) = next {
                        scroll.reveal_y(at as f32 * row_height, (at + 1) as f32 * row_height);
                    }
                }
                NamedKey::Tab => {
                    let typed = text.peek().clone();
                    if let Some(completed) = complete(&typed, &rows) {
                        text.set(completed);
                    }
                }
                NamedKey::Enter => {
                    let row = chosen.peek().and_then(|at| rows.get(at).cloned());
                    leave.call(row.unwrap_or_else(|| resolve(&text.peek(), &home, &current)));
                }
                _ => {}
            }
        });
        let shown = *chosen.read();
        let drawn = rows.iter().take(ROWS_LISTED);
        let list = drawn.enumerate().map(|(index, path)| {
            let (leave, path) = (leave.clone(), path.clone());
            let names = breadcrumb(&path, ROW_ROOM);
            let last = names.len() - 1;
            rect()
                .width(Size::fill())
                .height(Size::px(row_height))
                .direction(Direction::Horizontal)
                .cross_align(Alignment::Center)
                .spacing(SPACE_1)
                .padding(Gaps::new(0.0, SPACE_2, 0.0, SPACE_2))
                .corner_radius(SPACE_1)
                .background_style(match shown == Some(index) {
                    true => ShapeStyle::Role(Role::SelectedContent),
                    false => ShapeStyle::Clear,
                })
                .children(names.into_iter().enumerate().flat_map(|(at, name)| {
                    let name = Text::new(name).font(SUBHEADLINE).line_limit(1);
                    let separator = Text::new(SEPARATOR)
                        .font(SUBHEADLINE)
                        .foreground_style(ShapeStyle::Role(Role::SecondaryLabel));
                    [
                        Some(name.into_element()),
                        (at < last).then(|| separator.into_element()),
                    ]
                    .into_iter()
                    .flatten()
                }))
                .on_press(move |_| leave.call(path.clone()))
                .into_element()
        });
        let listed = !rows.is_empty();
        VStack::new()
            .width(Size::px(PANEL_SIZE.0 as f32))
            .spacing(0.0)
            .on_global_key_down(move |event: Event<KeyboardEventData>| {
                if event.key == Key::Named(NamedKey::Escape) {
                    dismiss.dismiss();
                }
            })
            .child(
                rect()
                    .padding(Gaps::new(SPACE_1, SPACE_2, SPACE_1, SPACE_2))
                    .child(
                        SearchField::new(text, tr!("go-to-placeholder"))
                            .width(Size::fill())
                            .auto_focus(true)
                            .on_navigate(on_key)
                            .tab_navigates(true)
                            .style(|style| SearchFieldStyle {
                                icon_size: 0.0,
                                icon_gap: 0.0,
                                glyph: (0.0, 0.0),
                                background: StateValue::new(ShapeStyle::Clear),
                                border: StateValue::new(ShapeStyle::Clear),
                                ..style
                            }),
                    ),
            )
            .maybe_child(listed.then(Divider::new))
            .maybe_child((listed && typed.is_empty()).then(|| {
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(SPACE_2, SPACE_3, 0.0, SPACE_3))
                    .child(
                        Text::new(tr!("go-to-recents"))
                            .font(CAPTION_2)
                            .foreground_style(ShapeStyle::Role(Role::SecondaryLabel)),
                    )
            }))
            .maybe_child(listed.then(|| {
                rect().padding(Gaps::new_all(SPACE_1)).child(
                    ScrollView::new()
                        .width(Size::fill())
                        .height(Size::px(rows.len().min(ROWS_SHOWN) as f32 * row_height))
                        .controller(scroll)
                        .child(
                            VStack::new()
                                .width(Size::fill())
                                .spacing(0.0)
                                .children(list),
                        ),
                )
            }))
    }
}

/// The folder Go to Folder shows for `target` and what it selects there: a folder itself, or a file's folder with it.
pub fn destination(target: &Path) -> Option<(PathBuf, Vec<PathBuf>)> {
    // The window says that the volume does not answer.
    if crate::live::on_silent_volume(target) {
        return Some((target.to_path_buf(), Vec::new()));
    }
    match fs::metadata(target).ok()? {
        metadata if metadata.is_dir() => Some((target.to_path_buf(), Vec::new())),
        _ => Some((target.parent()?.to_path_buf(), vec![target.to_path_buf()])),
    }
}

/// The name a missing path gets in Finder's alert: the path as typed, or the home folder's name for "~".
pub fn shown_name(typed: &str, home: &Path) -> String {
    match typed.trim() {
        "~" => platform::display_name(home),
        typed => typed.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    #[test]
    fn resolve_expands_the_home_folder_and_relative_paths() {
        let (home, current) = (Path::new("/home/ana"), Path::new("/srv/data"));
        assert_eq!(resolve("~", home, current), home);
        assert_eq!(
            resolve("~/Documentos", home, current),
            home.join("Documentos")
        );
        assert_eq!(resolve("/etc", home, current), Path::new("/etc"));
        assert_eq!(resolve("logs", home, current), current.join("logs"));
        assert_eq!(resolve("../x/./y", home, current), Path::new("/srv/x/y"));
        assert_eq!(resolve("/usr/lib/..", home, current), Path::new("/usr"));
        assert_eq!(resolve("/..", home, current), Path::new("/"));
        // Recents and searches have no folder of their own.
        assert_eq!(resolve("logs", home, Path::new("")), home.join("logs"));
        // `~user`: root's home is /root on Linux, /var/root on macOS.
        let root = resolve("~root/x", home, current);
        assert!(root.is_absolute() && root.ends_with("root/x"));
        assert_eq!(
            resolve("~no-such-user-fushi", home, current),
            current.join("~no-such-user-fushi")
        );
    }

    #[test]
    fn breadcrumb_cuts_the_leading_names_then_the_last_folder() {
        let path = Path::new(
            "/Ext-SSD/Música/Canciones/Esta es/03 Gané - Recreación/Capa electro-dubstep.wav",
        );
        assert_eq!(
            breadcrumb(path, 200).join(" › "),
            "Ext-SSD › Música › Canciones › Esta es › 03 Gané - Recreación › Capa electro-dubstep.wav"
        );
        assert_eq!(
            breadcrumb(path, 72).join(" › "),
            "Ext › Mús › Can › Est › 03 Gané - Recreación › Capa electro-dubstep.wav"
        );
        assert_eq!(
            breadcrumb(path, 58).join(" › "),
            "Ex › Mú › Ca › Es › 03 Gané -… › Capa electro-dubstep.wav"
        );
        assert_eq!(breadcrumb(Path::new("/"), 58), ["/"]);
        assert_eq!(breadcrumb(Path::new("/etc"), 2), ["etc"]);
    }

    #[test]
    fn tab_in_the_panel_completes_the_typed_path_and_return_goes_there() {
        thread_local! {
            static WENT: RefCell<Option<(PathBuf, String)>> = const { RefCell::new(None) };
        }
        let dir = std::env::temp_dir().join(format!("fushi-goto-tab-{}", std::process::id()));
        fs::create_dir_all(dir.join("Documentos")).unwrap();
        let current = dir.clone();
        let app = Application::new(crate::ID).window("Go to Folder", move || {
            GoToPanel(GoToFolder {
                current: current.clone(),
                go: Callback::new(|went| WENT.set(Some(went))),
            })
        });
        let mut window =
            bk::testing::TestWindow::new(app, torin::prelude::Size2D::new(600.0, 300.0));
        // The field takes the focus a frame after it mounts.
        window.runner.sync_and_update();
        window.runner.write_text(format!("{}/doc", dir.display()));
        for key in [NamedKey::Tab, NamedKey::Enter] {
            window.runner.press_key(Key::Named(key));
        }
        let _ = fs::remove_dir_all(&dir);
        let completed = format!("{}/Documentos/", dir.display());
        assert_eq!(WENT.take(), Some((dir.join("Documentos"), completed)));
    }

    #[test]
    fn completions_and_tab_follow_the_typed_prefix() {
        let dir = std::env::temp_dir().join(format!("fushi-goto-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for folder in ["Documentos", "Descargas", "Desktop", ".oculta"] {
            fs::create_dir_all(dir.join(folder)).unwrap();
        }
        fs::write(dir.join("Deberes.txt"), "").unwrap();
        let typed = format!("{}/de", dir.display());
        let found = completions(&typed, &dir, &dir);
        assert_eq!(found, vec![dir.join("Descargas"), dir.join("Desktop")]);
        assert_eq!(
            complete(&typed, &found).unwrap(),
            format!("{}/Des", dir.display())
        );
        let doc = completions(&format!("{}/doc", dir.display()), &dir, &dir);
        assert_eq!(
            complete(&format!("{}/doc", dir.display()), &doc).unwrap(),
            format!("{}/Documentos/", dir.display())
        );
        let clash = [dir.join("Documents"), dir.join("docs")];
        let typed = format!("{}/do", dir.display());
        assert_eq!(complete(&typed, &clash).unwrap(), typed);
        assert!(
            completions(&format!("{}/", dir.display()), &dir, &dir)
                .iter()
                .all(|path| !path.ends_with(".oculta"))
        );
        assert_eq!(
            destination(&dir.join("Deberes.txt")).unwrap(),
            (dir.clone(), vec![dir.join("Deberes.txt")])
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
