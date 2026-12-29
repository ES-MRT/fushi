//! macOS's open and save panels over the FileChooser portal: `fushi --panel` is a process of its own, so a failure here
//! never closes the desktop, and each request is one window of it.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use bk::app::{
    Launch, SELECT_ALL, Shortcut, WindowGroup, launch, use_app_storage, use_defaults,
    use_menu_action, use_published, use_task,
};
use bk::buttons::MenuButton;
use bk::main_menu::use_menu_enabled;
use bk::menu::{CheckState, MenuIcon, MenuItem, measure_text};
use bk::platform::{RunError, WindowControls};
use bk::prelude::*;
use bk::token_field::TokenField;
use bk::views::feedback::Alert;
use bk::views::navigation::History;
use bk::views::table::{SortOrder, Visibility};
use bk::views::text_view::{KeyPress, TextView};
use torin::prelude::{Content, Gaps, Position};

use crate::folder::Item;
use crate::live::{self, ShownDetails};
use crate::localize::tr;
use crate::location::Location;
use crate::menus::{
    AS_ICONS, AS_LIST, BACK, DESKTOP, DOCUMENTS, DOWNLOADS, ENCLOSING_FOLDER, FORWARD,
    GROUP_BY_KIND, GROUP_BY_TAGS, HOME, RECENTS,
};
use crate::places::{Place, PlaceKind};
use crate::platform::file_requests::{
    Answer, Choice, Filter, Pattern, Request, Save, attach, finish, request,
};
use crate::pool::Priority;
use crate::settings::Preferences;
use crate::view_options::{self, Options};
use crate::views::{self, GroupBy, ViewMode};
use crate::{ID, icons, ops, platform, search, sidebar, tags, toolbar, tools, window};

pub const ARGUMENT: &str = "--panel";
const PANEL_ID: &str = "org.malaysia.Fushi.Panel";
const PANEL_WINDOW: &str = "panel";
const REQUEST: &str = "fushi-panel:";

// The open panel of macOS 27.3, measured on 2026-12-25 in points.
const SIZE: (u32, u32) = (880, 448);
// shortcut: one minimum for every panel, the compact save panel's; the kit cannot change a window's while it is open.
const MIN_SIZE: (u32, u32) = (380, 180);
const BROWSER_MIN: (f32, f32) = (640.0, 320.0);
const SIDEBAR_WIDTH: f32 = 204.0;
const BAR_HEIGHT: f32 = 63.0;
const INSET: f32 = 20.0;
const GAP: f32 = 8.0;
const CONTROL_HEIGHT: f32 = 24.0;
const CONTROL_RADIUS: f32 = 6.0;
const ARROWS_WIDTH: f32 = 46.0;
const ARROWS_LINE: f32 = 16.0;
const VIEW_WIDTH: f32 = 67.0;
const GROUP_WIDTH: f32 = 66.0;
const CHEVRON_GAP: f32 = 20.0;
const SEARCH: (f32, f32) = (196.0, 26.0);
const OPTIONS_HEIGHT: f32 = 44.0;
const FOOTER_HEIGHT: f32 = 65.0;
const BUTTON_WIDTH: f32 = 79.0;
/// What the first row of icons leaves above it, over the kit's own inset.
const TILES_TOP: f32 = 11.0;
const SIDEBAR_TOP_LESS: f32 = 7.0;
const LOCATION_ICON_GAP: f32 = 3.0;
const TILE: (f32, f32) = (127.0, 130.0);

// The save panel of the same system, compact and expanded.
const FORM_TOP: f32 = 14.0;
const FORM_ROW: f32 = 36.5;
const FORM_FIELD: f32 = 232.0;
const FORM_SIDES: f32 = 79.0;
const FIELD_LINE: f32 = 0.5;
const COMPACT_FOOTER: f32 = 58.0;
/// How much higher the expanded panel's toolbar sits under the form than under the window's top.
const BAR_RISE: f32 = 6.0;

fn asked(url: OpenedUrl) -> Option<Asked> {
    let OpenedUrl::Other(uri) = url else {
        return None;
    };
    Some(Asked(uri.strip_prefix(REQUEST)?.parse().ok()?))
}

/// One request's window, a value of the "panel" window group.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Asked(u64);

pub fn run() -> Result<(), RunError> {
    bk::i18n::use_app_language(ID);
    let Ok(Launch::Primary(instance)) = launch(PANEL_ID) else {
        return Ok(());
    };
    let _ = crate::INSTANCE.set(instance.clone());
    let opener = instance.clone();
    if platform::serve_file_chooser(move |id| opener.open(vec![format!("{REQUEST}{id}")], None))
        .is_err()
    {
        return Ok(());
    }
    std::thread::spawn(platform::warm);
    let options = |window: WindowOptions| {
        window
            .size(SIZE)
            .min_size(Some(MIN_SIZE))
            .window_style(WindowStyle::Plain)
            .standard_window_buttons_hidden(true)
    };
    Application::new(PANEL_ID)
        .window(tr!("open"), move || {
            // A bare activation asks for nothing: its panel finds no request and closes.
            OpenPanel(use_hook(|| {
                instance.take_open(asked).unwrap_or(Asked(u64::MAX))
            }))
        })
        .options(options)
        .scene(WindowGroup::for_value(PANEL_WINDOW, tr!("open"), OpenPanel).options(options))
        .run()
}

/// Whether a person can save a file under `name`.
fn usable(name: &str) -> bool {
    !["", ".", ".."].contains(&name.trim())
        && !name.contains(|typed: char| typed == '/' || typed.is_control())
}

/// What Save does: go into the chosen folder, or answer the file called `name` in the folder shown.
fn saving(name: &str, chosen: &[(PathBuf, bool)], folder: Option<&Path>) -> Opening {
    match (chosen, folder) {
        ([(folder, true)], _) => Opening::Enter(folder.clone()),
        (_, Some(folder)) if usable(name) => Opening::Answer(vec![folder.join(name)]),
        _ => Opening::Nothing,
    }
}

/// Where files that keep their names go in `folder`: a taken name gets Finder's number, so nothing is replaced.
fn free_paths(folder: &Path, names: &[OsString]) -> Vec<PathBuf> {
    names.iter().fold(Vec::new(), |mut paths, name| {
        let free = (1..)
            .map(|n| folder.join(ops::placed_name(name, false, n)))
            .find(|path| !paths.contains(path) && fs::symlink_metadata(path).is_err());
        paths.extend(free);
        paths
    })
}

/// The extensions of a filter's `*.ext` patterns; GTK writes each letter in both cases, as `*.[pP][nN][gG]`.
fn extensions(filter: &Filter) -> Vec<String> {
    let extension = |pattern: &Pattern| {
        let Pattern::Glob(glob) = pattern else {
            return None;
        };
        let mut plain = String::new();
        let mut rest = glob.strip_prefix("*.")?.chars();
        while let Some(letter) = rest.next() {
            plain.push(match letter {
                '[' => {
                    let first = rest.next()?;
                    rest.by_ref().find(|&letter| letter == ']')?;
                    first
                }
                '*' | '?' | '\\' => return None,
                letter => letter,
            });
        }
        Some(plain)
    };
    filter.patterns.iter().filter_map(extension).collect()
}

/// `name` with the extension of the format just chosen, when it ends in another format's.
fn retyped(filters: &[Filter], filter: usize, name: &str) -> Option<String> {
    let ends = |extension: &String| {
        let at = name.len().checked_sub(extension.len())?;
        let (stem, end) = (name.get(..at)?.strip_suffix('.')?, name.get(at..)?);
        (!stem.is_empty() && end.eq_ignore_ascii_case(extension)).then_some(stem)
    };
    let wanted = extensions(filters.get(filter)?);
    if wanted.iter().any(|extension| ends(extension).is_some()) {
        return None;
    }
    let stem = filters
        .iter()
        .flat_map(extensions)
        .filter_map(|extension| ends(&extension))
        .min_by_key(|stem| stem.len())?;
    Some(format!("{stem}.{}", wanted.first()?))
}

/// Tags `file` once the app writes it, and again when it swaps the file for another as it finishes.
// shortcut: a file that takes longer than this, as a big download, stays without its tags; the panel's process ends
// 10 seconds after its last window, so waiting more needs a way to hold it.
fn tag_when_saved(file: PathBuf, tags: Vec<String>) {
    let written = |file: &Path| {
        let data = fs::metadata(file).ok()?;
        Some((data.ino(), data.mtime(), data.mtime_nsec()))
    };
    let before = written(&file);
    std::thread::spawn(move || {
        let mut tagged = None;
        for _ in 0..36 {
            std::thread::sleep(Duration::from_millis(250));
            let now = written(&file).filter(|now| Some(*now) != before);
            if let Some((inode, ..)) = now
                && tagged != Some(inode)
                && tags::set_tags(&file, &tags).is_ok()
            {
                tagged = Some(inode);
            }
        }
    });
}

/// Whether the panel lets `path` be chosen or opened; a folder always is, to go into it.
fn allows(request: &Request, filter: usize, path: &Path, is_dir: bool) -> bool {
    is_dir
        || !request.folders
            && request
                .filters
                .get(filter)
                .is_none_or(|filter| filter.patterns.iter().any(|pattern| pattern.matches(path)))
}

/// What Open does with the chosen items: go into a lone folder, unless the app asks for folders, or answer.
#[derive(Clone, Debug, PartialEq)]
enum Opening {
    Nothing,
    Enter(PathBuf),
    Answer(Vec<PathBuf>),
}

fn opening(request: &Request, chosen: &[(PathBuf, bool)], current: Option<&Path>) -> Opening {
    let paths = || chosen.iter().map(|(path, _)| path.clone()).collect();
    // A tag's row stands for no folder on disk.
    if chosen
        .iter()
        .any(|(path, _)| path.starts_with(tags::TAG_ROWS))
    {
        return match chosen {
            [(tag, _)] => Opening::Enter(tag.clone()),
            _ => Opening::Nothing,
        };
    }
    match (request.folders, chosen) {
        (true, []) => current.map_or(Opening::Nothing, |folder| {
            Opening::Answer(vec![folder.to_path_buf()])
        }),
        (true, _) => Opening::Answer(paths()),
        (false, []) => Opening::Nothing,
        (false, [(folder, true)]) => Opening::Enter(folder.clone()),
        (false, _) if chosen.iter().any(|(_, is_dir)| *is_dir) => Opening::Nothing,
        (false, _) => Opening::Answer(paths()),
    }
}

/// What the panel asks or tells over itself.
#[derive(Clone, PartialEq)]
enum Prompt {
    Replace(PathBuf),
    NewFolder(PathBuf),
    Notice(String, String),
}

#[derive(PartialEq)]
struct OpenPanel(Asked);

impl Component for OpenPanel {
    fn render(&self) -> impl IntoElement {
        let Asked(id) = self.0;
        let open_window = use_open_window();
        let dismiss = use_dismiss_window();
        let request = use_hook(|| Rc::new(request(id).unwrap_or_default()));
        use_hook(|| {
            if let Some(instance) = crate::INSTANCE.get() {
                instance.listen();
            }
        });
        let withdrawn = use_published(false, move |publisher| attach(id, publisher));
        use_hook(|| {
            if !request.title.is_empty() {
                WindowControls::get().set_title(request.title.clone());
            } else if request.save.is_some() {
                WindowControls::get().set_title(tr!("search-save"));
            }
        });
        use_side_effect({
            let dismiss = dismiss.clone();
            move || {
                if *withdrawn.read() {
                    dismiss.dismiss();
                }
            }
        });
        use_drop(move || finish(id, None));

        let home = use_hook(window::home);
        let places = use_hook(|| window::all_places(&home));
        let preferences = use_defaults::<Preferences>(ID);
        use_hook(|| {
            if !preferences.peek().panels_float {
                WindowControls::get().attach_to(&request.parent);
            }
        });
        icons::use_folder_colors(preferences.read().folder_tints());
        tags::set_colored(preferences.read().tag_colors());
        let last_folders = use_app_storage("last_folders", BTreeMap::<String, PathBuf>::new());
        let start = use_hook(|| {
            let folder = (request.folder.clone().into_iter())
                .chain(last_folders.peek().get(&request.app).cloned())
                .find(|folder| folder.is_dir());
            match (folder, &request.save) {
                (Some(folder), _) => Location::Local(folder),
                (None, None) => Location::Recent,
                (None, Some(_)) => Location::Local(
                    sidebar::place_of(&places, PlaceKind::Documents)
                        .filter(|folder| folder.is_dir())
                        .unwrap_or_else(|| home.clone()),
                ),
            }
        });
        let saves_file = matches!(request.save, Some(Save::File(_)));
        let name = use_state(|| match &request.save {
            Some(Save::File(name)) => name.clone(),
            _ => String::new(),
        });
        let tokens = use_state(Vec::<String>::new);
        let mut save_expanded = use_app_storage("save_expanded", false);
        let compact = saves_file && !*save_expanded.read();
        let prompt = use_state(|| None::<Prompt>);
        let alert_shown = use_state(|| false);
        let folder_name = use_state(String::new);
        let ask = move |asked: Prompt| {
            let (mut prompt, mut alert_shown) = (prompt, alert_shown);
            prompt.set(Some(asked));
            alert_shown.set(true);
        };
        let mut history = use_state(|| History::new(start.clone()));
        let place = use_state(|| start.clone());
        let mut view = use_app_storage("view", ViewMode::Icons);
        let mut grouping = use_state(|| None::<GroupBy>);
        let selection = use_state(Vec::<usize>::new);
        let mut show_hidden = use_state(|| false);
        let query = use_state(String::new);
        let filter = use_state(|| request.filter);
        let mut options_shown = use_state(|| false);
        let sort_order = use_state(|| {
            Some(SortOrder {
                column: views::NAME,
                ascending: true,
            })
        });
        let view_settings = use_state(Options::default);
        let list_columns = view_options::use_list_columns(view_settings);
        let restyled = icons::use_icon_updates();
        restyled.read();
        let choices = use_choices(&request);

        let go = move |location: Location| {
            let (mut history, mut query) = (history, query);
            query.set_if_modified(String::new());
            if *history.peek().current() != location {
                history.write().push(location);
            }
        };
        use_side_effect(move || {
            let mut place = place;
            place.set_if_modified(history.read().current().clone());
        });
        use_side_effect(move || go(place.read().clone()));
        let multiple = request.multiple;
        use_side_effect(move || {
            let last = selection.read().last().copied();
            if !multiple && selection.peek().len() > 1 {
                let mut selection = selection;
                selection.set(last.into_iter().collect());
            }
        });

        let shown_place = history.read().current().clone();
        let volumes = live::use_volumes();
        live::use_silent_volumes(&volumes.read());
        let (items, details) = use_items(ItemsShown {
            place: shown_place.clone(),
            home: home.clone(),
            query,
            show_hidden: *show_hidden.read(),
            sort_order,
            grouping,
            preferences,
        });
        // The selection counts rows: it follows its files when the listing changes, so Open never answers another one.
        use_side_effect({
            let mut before: Rc<Vec<Item>> = Rc::default();
            move || {
                let now = items.read().clone();
                let kept: Vec<usize> = selection
                    .peek()
                    .iter()
                    .filter_map(|&row| before.get(row))
                    .filter_map(|item| now.iter().position(|shown| shown.path == item.path))
                    .collect();
                let mut selection = selection;
                selection.set_if_modified(kept);
                before = now;
            }
        });
        use_side_effect({
            let (request, mut before) = (request.clone(), request.filter);
            move || {
                let now = *filter.read();
                let mut selection = selection;
                selection.set_if_modified(Vec::new());
                if std::mem::replace(&mut before, now) != now && saves_file {
                    let retyped = retyped(&request.filters, now, &name.peek());
                    if let Some(retyped) = retyped {
                        let mut name = name;
                        name.set(retyped);
                    }
                }
            }
        });
        // A file chosen in the save panel gives its name.
        use_side_effect(move || {
            let chosen = match selection.read()[..] {
                [row] if saves_file => items.peek().get(row).cloned(),
                _ => None,
            };
            if let Some(file) = chosen.filter(|item| !item.is_dir)
                && let Some(file) = file.path.file_name()
            {
                let mut name = name;
                name.set_if_modified(file.to_string_lossy().into_owned());
            }
        });
        use_menu_action({
            let request = request.clone();
            move |id| {
                if id == SELECT_ALL.id && multiple {
                    let all = (items.peek().iter().enumerate())
                        .filter(|(_, item)| {
                            allows(&request, *filter.peek(), &item.path, item.is_dir)
                        })
                        .map(|(index, _)| index)
                        .collect();
                    let mut selection = selection;
                    selection.set(all);
                }
            }
        });
        use_menu_enabled(SELECT_ALL.id, multiple);
        let items = items.read().clone();
        let unselectable = {
            let (items, request, filter) = (items.clone(), request.clone(), *filter.read());
            move |index: usize| {
                items
                    .get(index)
                    .is_none_or(|item| !allows(&request, filter, &item.path, item.is_dir))
            }
        };

        let chosen: Vec<(PathBuf, bool)> = selection
            .read()
            .iter()
            .filter_map(|&index| items.get(index))
            .map(|item| (item.path.clone(), item.is_dir))
            .collect();
        let decided = match saves_file {
            true => saving(&name.read(), &chosen, shown_place.as_local()),
            false => opening(&request, &chosen, shown_place.as_local()),
        };
        let can_open = decided != Opening::Nothing;
        let answer = Callback::new({
            let (request, dismiss, choices) = (request.clone(), dismiss.clone(), choices.clone());
            let current = shown_place.as_local().map(Path::to_path_buf);
            move |paths: Vec<PathBuf>| {
                if let Some(folder) = &current {
                    let mut last_folders = last_folders;
                    last_folders
                        .write()
                        .insert(request.app.clone(), folder.clone());
                }
                // A comma would split a tag in two where tags are kept comma-separated.
                let tags = tags::parse(tokens.peek().join(",").as_bytes());
                if let ([file], true) = (&paths[..], saves_file && !tags.is_empty()) {
                    tag_when_saved(file.clone(), tags);
                }
                finish(
                    id,
                    Some(Answer {
                        paths,
                        choices: choices.values(),
                        filter: *filter.peek(),
                    }),
                );
                dismiss.dismiss();
            }
        });
        let confirm = Callback::new({
            let (request, answer) = (request.clone(), answer.clone());
            let denied = move || {
                ask(Prompt::Notice(
                    tr!("save-denied").to_owned(),
                    tr!("save-denied-hint").to_owned(),
                ))
            };
            move |opening: Opening| match opening {
                Opening::Nothing => {}
                Opening::Enter(folder) => go(entered(folder)),
                Opening::Answer(paths) => match (&request.save, &paths[..]) {
                    (Some(Save::File(_)), [file]) if file.is_dir() => go(entered(file.clone())),
                    (Some(Save::File(_)), [file]) => {
                        let folder = file.parent().unwrap_or(file);
                        if !tools::files::writable(file) && !tools::files::writable(folder) {
                            denied();
                        } else if fs::symlink_metadata(file).is_ok() {
                            ask(Prompt::Replace(file.clone()));
                        } else {
                            answer.call(paths);
                        }
                    }
                    (Some(Save::Files(names)), [folder]) => match tools::files::writable(folder) {
                        true => answer.call(free_paths(folder, names)),
                        false => denied(),
                    },
                    _ => answer.call(paths),
                },
            }
        });
        let alert = move || match prompt.read().clone() {
            Some(Prompt::Replace(file)) => {
                let name = file.file_name().unwrap_or_default().to_string_lossy();
                let folder = file.parent().map(platform::display_name);
                let answer = answer.clone();
                window::warning(
                    tr!("saved-search-exists", name = name.into_owned()),
                    tr!(
                        "saved-search-exists-hint",
                        folder = folder.unwrap_or_default()
                    ),
                )
                .destructive()
                .confirm(tr!("replace"), move |_| answer.call(vec![file.clone()]))
            }
            Some(Prompt::NewFolder(folder)) => Alert::new(
                tr!("new-folder"),
                tr!(
                    "new-folder-inside",
                    folder = platform::display_name(&folder)
                ),
            )
            .accessory_view(NameField(folder_name, tr!("new-folder")))
            .confirm(tr!("create"), move |_| {
                let name = folder_name.peek().clone();
                let made = folder.join(&name);
                if !usable(&name) {
                    return ask(Prompt::Notice(
                        tr!("name-unusable", name = name),
                        tr!("name-unusable-hint").to_owned(),
                    ));
                }
                match fs::create_dir(&made) {
                    Ok(()) => go(Location::Local(made)),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => ask(
                        Prompt::Notice(tr!("name-taken", name = name), String::new()),
                    ),
                    Err(error) => ask(Prompt::Notice(
                        tr!("operation-failed").to_owned(),
                        error.to_string(),
                    )),
                }
            }),
            Some(Prompt::Notice(title, message)) => window::warning(title, message)
                .confirm(tr!("ok"), |_| {})
                .single_button(),
            None => Alert::new("", ""),
        };
        // A double click goes into a folder even where the app asks for folders.
        let open_items = {
            let (items, confirm, request) = (items.clone(), confirm.clone(), request.clone());
            move |rows: Vec<usize>| {
                let chosen: Vec<(PathBuf, bool)> = rows
                    .iter()
                    .filter_map(|&index| items.get(index))
                    .map(|item| (item.path.clone(), item.is_dir))
                    .collect();
                confirm.call(match &chosen[..] {
                    [(folder, true)] => Opening::Enter(folder.clone()),
                    _ => opening(&request, &chosen, None),
                });
            }
        };

        let content = match *view.read() {
            ViewMode::List => views::list_view(
                (&items, &details),
                selection,
                open_items,
                sort_order,
                *view_settings.read(),
                (list_columns, &Default::default()),
            )
            .selection_disabled(unselectable)
            .into_element(),
            _ => {
                let counted = items.clone();
                views::icon_view(
                    (&items, &details),
                    selection,
                    open_items,
                    CollectionViewStyle::tengen().icon_size,
                    *grouping.read(),
                    *view_settings.read(),
                    (false, Callback::new(|_| {})),
                )
                .style(|style| CollectionViewStyle {
                    tile_width: TILE.0,
                    tile_height: TILE.1,
                    ..style
                })
                // Only a folder says what it holds, as the open panel's icons.
                .item_info(move |index| {
                    counted
                        .get(index)
                        .filter(|item| item.is_dir)
                        .and_then(view_options::item_info)
                })
                .selection_disabled(unselectable)
                .environment(SafeAreaInsets {
                    top: TILES_TOP,
                    bottom: 0.0,
                    trailing: 0.0,
                })
                .into_element()
            }
        };

        let shown_preferences = Preferences {
            sidebar_applications: false,
            sidebar_trash: false,
            sidebar_ios_devices: false,
            sidebar_this_computer: false,
            ..preferences.read().clone()
        };
        let favorites = sidebar::use_favorites();
        let sidebar = sidebar::sidebar(
            &places,
            &shown_preferences,
            place,
            &volumes.read(),
            &favorites.read(),
            &[],
            Callback::new(|_| {}),
            Callback::new(|_| {}),
            Callback::new(|_| {}),
            None,
        )
        .traffic_lights(false)
        .style(|style| SidebarStyle {
            padding_top: style.padding_top - SIDEBAR_TOP_LESS,
            ..style
        });

        // The save panel has its format and choices in its form.
        let has_options = !saves_file && (request.filters.len() > 1 || !request.choices.is_empty());
        let on_action = Callback::new(move |id: String| match id.as_str() {
            id if id == AS_ICONS.id => view.set(ViewMode::Icons),
            id if id == AS_LIST.id => view.set(ViewMode::List),
            id if id == GROUP_BY_KIND.id => grouping.set(Some(GroupBy::Kind)),
            id if id == GROUP_BY_TAGS.id => grouping.set(Some(GroupBy::Tags)),
            _ => grouping.set(None),
        });
        let location = LocationButton::new(&places, &shown_place, Callback::new(go));
        let toggle = saves_file.then(|| {
            let (symbol, title) = match compact {
                true => (Symbol::ChevronDown, tr!("expand-panel")),
                false => (Symbol::ChevronUp, tr!("collapse-panel")),
            };
            tool_group()
                .child(tool(symbol, title, CONTROL_HEIGHT).on_press(move |_| {
                    let mut selection = selection;
                    selection.set_if_modified(Vec::new());
                    save_expanded.toggle();
                }))
                .into_element()
        });
        let mut rows = match saves_file {
            true => form_rows(&request, (name, tokens, filter), &choices),
            false => Vec::new(),
        };
        let (location, toggle) = match compact {
            true => {
                let control = rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .spacing(GAP)
                    .child(rect().width(Size::flex(1.0)).child(location))
                    .maybe_child(toggle);
                rows.push((tr!("save-where").to_owned(), control.into_element()));
                (None, None)
            }
            false => (Some(location), toggle),
        };
        let labels = rows
            .iter()
            .map(|(label, _)| measure_text(label, BODY.size as f32).ceil())
            .fold(0.0, f32::max);
        let size = match compact {
            true => (
                (labels + GAP + FORM_FIELD + FORM_SIDES) as u32,
                (FORM_TOP + rows.len() as f32 * FORM_ROW + COMPACT_FOOTER).ceil() as u32,
            ),
            false => SIZE,
        };
        let (size, controls) = (use_reactive(&size), use_hook(WindowControls::get));
        let shown = use_hook(|| Platform::get().current_window().root_size);
        // A window starts at the size of the last one, which a compact panel leaves too small for a browser.
        use_side_effect(move || {
            let (size, shown) = (*size.read(), *shown.peek());
            let browses = shown.width >= BROWSER_MIN.0 && shown.height >= BROWSER_MIN.1;
            if size != SIZE || !browses {
                controls.set_content_size(size);
            }
        });
        let form = form(rows, labels, compact);
        let bar = location.map(|location| {
            panel_bar(
                history,
                (*view.read(), *grouping.read()),
                (location, toggle),
                query,
                on_action,
            )
        });
        let accept = match (&decided, &request.accept_label, &request.save) {
            (Opening::Enter(_), _, Some(_)) => tr!("open").to_owned(),
            (_, Some(label), _) => label.clone(),
            (_, None, Some(_)) => tr!("search-save").to_owned(),
            (_, None, None) => tr!("open").to_owned(),
        };
        let new_folder = (request.folders || saves_file && !compact).then(|| {
            let folder = shown_place.as_local().map(Path::to_path_buf);
            Button::new(tr!("new-folder"))
                .disabled(folder.is_none())
                .on_press(move |_| {
                    let Some(folder) = folder.clone() else {
                        return;
                    };
                    let untitled = |n| ops::numbered(tr!("untitled-folder"), n);
                    let free = (1..)
                        .map(untitled)
                        .find(|name| fs::symlink_metadata(folder.join(name)).is_err());
                    let mut folder_name = folder_name;
                    folder_name.set(free.unwrap_or_default());
                    ask(Prompt::NewFolder(folder));
                })
        });
        let footer = rect()
            .width(Size::fill())
            .height(Size::px(match compact {
                true => COMPACT_FOOTER,
                false => FOOTER_HEIGHT,
            }))
            .direction(Direction::Horizontal)
            .cross_align(Alignment::Center)
            .content(Content::Flex)
            .spacing(GAP)
            .padding(Gaps::new(
                0.0,
                INSET,
                if compact { BAR_RISE } else { 0.0 },
                INSET,
            ))
            .maybe_child(new_folder)
            .maybe_child(has_options.then(|| {
                Button::new(match *options_shown.read() {
                    true => tr!("hide-options"),
                    false => tr!("show-options"),
                })
                .on_press(move |_| options_shown.toggle())
            }))
            .child(rect().width(Size::flex(1.0)))
            .child(
                Button::new(tr!("cancel-button"))
                    .width(Size::px(BUTTON_WIDTH))
                    .keyboard_shortcut(Shortcut::CANCEL_ACTION)
                    .on_press({
                        let dismiss = dismiss.clone();
                        move |_| dismiss.dismiss()
                    }),
            )
            .child(
                Button::new(accept)
                    .width(Size::px(BUTTON_WIDTH))
                    .keyboard_shortcut(Shortcut::DEFAULT_ACTION)
                    .maybe(can_open, |open| open.style(ButtonStyle::bordered_prominent))
                    .disabled(!can_open)
                    .on_press(move |_| confirm.call(decided.clone())),
            );
        let shortcuts = places.clone();
        rect()
            .expanded()
            .direction(Direction::Horizontal)
            .background_style(ShapeStyle::Role(Role::ContentBackground))
            .on_global_key_down(move |event: Event<KeyboardEventData>| {
                let command = event
                    .modifiers
                    .intersects(Modifiers::META | Modifiers::CONTROL);
                if command
                    && event.modifiers.contains(Modifiers::SHIFT)
                    && event.code == Code::Period
                {
                    show_hidden.toggle();
                }
                let pressed = |action: bk::app::Action| {
                    action
                        .shortcut
                        .is_some_and(|shortcut| shortcut.matches(event.modifiers, &event.key))
                };
                let to = [
                    (DESKTOP, PlaceKind::Desktop),
                    (DOCUMENTS, PlaceKind::Documents),
                    (DOWNLOADS, PlaceKind::Downloads),
                    (HOME, PlaceKind::Home),
                ]
                .into_iter()
                .find(|(action, _)| pressed(*action))
                .and_then(|(_, kind)| sidebar::place_of(&shortcuts, kind))
                .map(Location::Local);
                if let Some(to) = to {
                    go(to);
                } else if pressed(RECENTS) {
                    go(Location::Recent);
                } else if pressed(ENCLOSING_FOLDER) {
                    if let Some(above) = shown_place.parent() {
                        go(above);
                    }
                } else if pressed(BACK) {
                    history.write().back();
                } else if pressed(FORWARD) {
                    history.write().forward();
                }
            })
            .on_open_url(move |url| {
                if let Some(asked) = asked(url) {
                    open_window.open_value(asked);
                }
            })
            .maybe_child((!compact).then(|| rect().width(Size::px(SIDEBAR_WIDTH)).child(sidebar)))
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::fill())
                    .content(Content::Flex)
                    .maybe_child(form)
                    .maybe_child(bar.map(|bar| {
                        let rise = if saves_file { -BAR_RISE } else { 0.0 };
                        rect()
                            .width(Size::fill())
                            .margin(Gaps::new(rise, 0.0, 0.0, 0.0))
                            .child(bar)
                            .child(Divider::new())
                    }))
                    .maybe_child((!compact).then(|| {
                        rect()
                            .width(Size::fill())
                            .height(Size::flex(1.0))
                            .child(content)
                    }))
                    .maybe_child((has_options && *options_shown.read()).then(|| {
                        rect()
                            .width(Size::fill())
                            .child(Divider::new())
                            .child(options_band(&request, filter, &choices))
                    }))
                    .maybe_child((!compact).then(Divider::new))
                    .child(footer),
            )
            .alert(alert_shown, alert)
    }
}

/// A tag's row or a folder's, as Fushi's window opens it.
fn entered(folder: PathBuf) -> Location {
    match folder.strip_prefix(tags::TAG_ROWS) {
        Ok(tag) => Location::Tag(tag.to_string_lossy().into_owned()),
        Err(_) => Location::Local(folder),
    }
}

/// The app's extra controls, each with the state its control edits.
#[derive(Clone, PartialEq)]
struct Choices(Rc<Vec<(Choice, ChoiceState)>>);

#[derive(Clone, Copy, PartialEq)]
enum ChoiceState {
    Checked(State<bool>),
    Chosen(State<usize>),
}

fn use_choices(request: &Request) -> Choices {
    use_hook(|| {
        let made = request.choices.iter().map(|choice| {
            let state = match choice.options.is_empty() {
                true => ChoiceState::Checked(State::create(choice.initial == "true")),
                false => ChoiceState::Chosen(State::create(
                    choice
                        .options
                        .iter()
                        .position(|(id, _)| *id == choice.initial)
                        .unwrap_or(0),
                )),
            };
            (choice.clone(), state)
        });
        Choices(Rc::new(made.collect()))
    })
}

impl Choices {
    /// A label and its control for each; a checkbox says its own.
    fn rows(&self, width: Size) -> Vec<(String, Element)> {
        let row = |(choice, state): &(Choice, ChoiceState)| match *state {
            ChoiceState::Checked(checked) => {
                let checkbox = Checkbox::new(choice.label.clone(), checked);
                (String::new(), checkbox.into_element())
            }
            ChoiceState::Chosen(chosen) => {
                let menu = choice.options.iter().fold(
                    PopUpButton::new(choice.label.clone(), chosen),
                    |menu, (_, label)| menu.item(label.clone()),
                );
                (
                    choice.label.clone(),
                    menu.width(width.clone()).into_element(),
                )
            }
        };
        self.0.iter().map(row).collect()
    }

    fn values(&self) -> Vec<(String, String)> {
        self.0
            .iter()
            .map(|(choice, state)| {
                let value = match state {
                    ChoiceState::Checked(checked) => checked.peek().to_string(),
                    ChoiceState::Chosen(chosen) => choice.options[*chosen.peek()].0.clone(),
                };
                (choice.id.clone(), value)
            })
            .collect()
    }
}

fn options_band(request: &Request, filter: State<usize>, choices: &Choices) -> Element {
    let labeled = |(label, control): (String, Element)| {
        rect()
            .direction(Direction::Horizontal)
            .cross_align(Alignment::Center)
            .spacing(GAP)
            .maybe_child((!label.is_empty()).then(|| Text::new(label)))
            .child(control)
            .into_element()
    };
    let filters = filter_row(tr!("panel-show"), request, filter, Size::auto());
    rect()
        .width(Size::fill())
        .height(Size::px(OPTIONS_HEIGHT))
        .direction(Direction::Horizontal)
        .center()
        .spacing(INSET)
        .children(
            filters
                .into_iter()
                .chain(choices.rows(Size::auto()))
                .map(labeled),
        )
        .into_element()
}

/// The app's filters under `label`, when there is one to choose.
fn filter_row(
    label: &'static str,
    request: &Request,
    filter: State<usize>,
    width: Size,
) -> Option<(String, Element)> {
    let menu = PopUpButton::new(label, filter);
    let menu = (request.filters.iter()).fold(menu, |menu, filter| menu.item(filter.name.clone()));
    (request.filters.len() > 1).then(|| (label.to_owned(), menu.width(width).into_element()))
}

/// The save panel's rows: a label and its control.
fn form_rows(
    request: &Request,
    (name, tokens, filter): (State<String>, State<Vec<String>>, State<usize>),
    choices: &Choices,
) -> Vec<(String, Element)> {
    let tags = TokenField::new(tokens, "")
        .width(Size::fill())
        .accessibility_label(tr!("save-tags"));
    [
        (
            tr!("save-as").to_owned(),
            NameField(name, tr!("save-as")).into_element(),
        ),
        (tr!("save-tags").to_owned(), tags.into_element()),
    ]
    .into_iter()
    .chain(filter_row(
        tr!("save-format"),
        request,
        filter,
        Size::fill(),
    ))
    .chain(choices.rows(Size::fill()))
    .collect()
}

/// The rows, `labels` wide on the left; expanded, as wide a space on the right keeps the fields in the middle.
fn form(rows: Vec<(String, Element)>, labels: f32, compact: bool) -> Option<Element> {
    let row = |(label, control): (String, Element)| {
        rect()
            .width(Size::fill())
            .height(Size::px(FORM_ROW))
            .direction(Direction::Horizontal)
            .center()
            .spacing(GAP)
            .child(
                rect()
                    .width(Size::px(labels))
                    .cross_align(Alignment::End)
                    .child(
                        Text::new(label)
                            .line_limit(1)
                            .foreground_style(ShapeStyle::Role(Role::SecondaryLabel)),
                    ),
            )
            .child(rect().width(Size::px(FORM_FIELD)).child(control))
            .maybe_child((!compact).then(|| rect().width(Size::px(labels))))
            .into_element()
    };
    (!rows.is_empty()).then(|| {
        rect()
            .width(Size::fill())
            .padding(Gaps::new(FORM_TOP, 0.0, 0.0, 0.0))
            .child(drag_area())
            .children(rows.into_iter().map(row))
            .into_element()
    })
}

/// A name to change, whose extension does not start selected, and its label for a screen reader.
#[derive(PartialEq)]
struct NameField(State<String>, &'static str);

impl Component for NameField {
    fn render(&self) -> impl IntoElement {
        let name = self.0;
        let style = TextFieldStyle::tengen();
        let room = FORM_FIELD - 2.0 * style.padding_x - 2.0;
        let long = measure_text(&name.read(), style.font.size as f32) > room;
        let stem = use_hook(|| ops::stem_len(&name.peek(), false));
        let mut focused = use_state(|| true);
        // shortcut: only the kit's TextField scrolls to its caret, and it cannot select a part; a name that starts
        // longer than the field uses it, whole.
        if use_hook(|| long) {
            return TextField::new(name, "")
                .auto_focus(true)
                .accessibility_label(self.1)
                .into_element();
        }
        let look = bk::theme::resolved();
        // An inactive window draws no ring, as the kit's fields; an alert popup has no window and is active.
        let active = try_consume_root_context::<WindowControls>()
            .is_none_or(|controls| controls.status.read().activated);
        let ringed = active && *focused.read();
        rect()
            .width(Size::fill())
            .height(Size::px(style.height))
            .padding(Gaps::new(0.0, style.padding_x, 0.0, style.padding_x))
            .main_align(Alignment::Center)
            .cross_align(if long {
                Alignment::End
            } else {
                Alignment::Start
            })
            .overflow(Overflow::Clip)
            .corner_radius(CONTROL_RADIUS)
            .background_style(ShapeStyle::Role(Role::TextBackground))
            .maybe(ringed, |field| {
                field.focus_ring(CONTROL_RADIUS, look.focus_ring)
            })
            .maybe(!ringed, |field| {
                field.border(
                    Border::new()
                        .width(FIELD_LINE)
                        .alignment(BorderAlignment::Outer)
                        .fill(color(Palette::current().control_border)),
                )
            })
            .child(
                TextView::new(
                    name,
                    style.font.family,
                    style.font.size as f32,
                    style.font.line_height as f32,
                    color(Palette::current().label),
                )
                // The field pads its text itself.
                .style(|style| TextViewStyle {
                    padding_x: 0.0,
                    ..style
                })
                .width(if long { Size::auto() } else { Size::fill() })
                .auto_focus(true)
                .selection(0..stem)
                .accessibility_label(self.1)
                .on_focus_change(move |focus: bool| focused.set_if_modified(focus))
                // Return, Escape and Tab are the panel's, not letters of a name.
                .on_key(|press: KeyPress| {
                    matches!(
                        press.key,
                        Key::Named(NamedKey::Enter | NamedKey::Escape | NamedKey::Tab)
                    )
                }),
            )
            .into_element()
    }
}

struct ItemsShown {
    place: Location,
    home: PathBuf,
    query: State<String>,
    show_hidden: bool,
    sort_order: State<Option<SortOrder>>,
    grouping: State<Option<GroupBy>>,
    preferences: Memo<Preferences>,
}

/// The items of a place or of the search in it, in the order shown, and what their rows read as they show.
fn use_items(shown: ItemsShown) -> (Memo<Rc<Vec<Item>>>, ShownDetails) {
    let ItemsShown {
        place,
        home,
        query,
        show_hidden,
        sort_order,
        grouping,
        preferences,
    } = shown;
    let folder = place.as_local().map(Path::to_path_buf);
    let (changes, _) = live::use_folder_changes(folder.iter().cloned().collect());
    let changed = *changes.read();
    let extensions = preferences.read().show_all_extensions;
    platform::show_all_extensions(extensions);
    let listed = live::use_listing(
        folder
            .clone()
            .filter(|folder| !live::on_silent_volume(folder))
            .map(|folder| (folder, show_hidden, (extensions, changed))),
        false,
        Priority::Visible,
    );
    let recents = use_task(
        (place == Location::Recent).then_some(changed),
        Vec::new(),
        |asked| {
            asked
                .map(|_| window::items_at(&platform::recents()))
                .unwrap_or_default()
        },
    );
    let tag = match &place {
        Location::Tag(tag) => Some((home.clone(), tag.clone())),
        _ => None,
    };
    let tagged = use_task(tag, Vec::new(), |asked| {
        asked
            .map(|(root, tag)| window::items_at(&tags::tagged(&root, &tag)))
            .unwrap_or_default()
    });
    let known = use_task(
        (place == Location::AllTags).then_some(home),
        Vec::new(),
        |asked| asked.map(|root| tags::known(&root)).unwrap_or_default(),
    );
    let found = live::use_search(
        query.read().trim().to_owned(),
        search::day_of(std::time::SystemTime::now()),
        folder.unwrap_or_else(platform::this_computer),
        // Search results come without Kind and tags but where the view orders or groups by them.
        grouping.read().is_some()
            || sort_order
                .read()
                .is_some_and(|order| [views::KIND, views::TAGS].contains(&order.column)),
    );
    let place = use_reactive(&place);
    let items = use_memo(move || {
        let place = place.read().clone();
        let mut items: Vec<Item> = if !query.read().trim().is_empty() {
            let found = found.read();
            found
                .iter()
                .flat_map(|batch| batch.iter().cloned())
                .collect()
        } else {
            match &place {
                Location::Local(folder) => listed
                    .read()
                    .as_ref()
                    .filter(|(at, ..)| at == folder)
                    .map(|(_, _, items)| items.clone())
                    .unwrap_or_default(),
                Location::Recent => recents.read().clone(),
                Location::Tag(_) => tagged.read().clone(),
                Location::AllTags => window::tag_items(&preferences.read(), &known.read()),
                _ => Vec::new(),
            }
        };
        let order = *sort_order.read();
        // Recents stay newest first until the person sorts them.
        let by_name = order.is_none_or(|order| order.column == views::NAME && order.ascending);
        if place != Location::Recent || !by_name {
            views::sort(&mut items, order);
        }
        if preferences.read().folders_on_top && by_name {
            items.sort_by_key(|item| !item.is_dir);
        }
        match *grouping.read() {
            Some(GroupBy::Kind) => items.sort_by_cached_key(views::kind_group),
            Some(GroupBy::Tags) => items.sort_by_key(views::tag_group),
            None => {}
        }
        Rc::new(items)
    });
    let details = live::use_shown_details(&items.read(), changed);
    (items, details)
}

fn panel_bar(
    history: State<History<Location>>,
    (view, grouping): (ViewMode, Option<GroupBy>),
    (location, toggle): (LocationButton, Option<Element>),
    query: State<String>,
    on_action: Callback<String, ()>,
) -> Element {
    let field = |width: f32| {
        move |style: MenuButtonStyle| MenuButtonStyle {
            height: CONTROL_HEIGHT,
            icon_only_size: (width, CONTROL_HEIGHT),
            icon_only_background: style.background.clone(),
            chevron: StateValue::new(ShapeStyle::Role(Role::Label)),
            chevron_gap: CHEVRON_GAP,
            shape: control_shape(),
            ..style
        }
    };
    rect()
        .width(Size::fill())
        .height(Size::px(BAR_HEIGHT))
        .direction(Direction::Horizontal)
        .cross_align(Alignment::Center)
        .content(Content::Flex)
        .spacing(GAP)
        .padding(Gaps::new(0.0, INSET, 0.0, INSET))
        .child(drag_area())
        .child(arrows(history))
        .child(
            view_menu(view, on_action.clone())
                .style(field(VIEW_WIDTH))
                .width(Size::px(VIEW_WIDTH)),
        )
        .child(
            toolbar::group_menu(grouping, view, on_action)
                .style(field(GROUP_WIDTH))
                .width(Size::px(GROUP_WIDTH)),
        )
        .child(rect().width(Size::flex(1.0)).child(location))
        .maybe_child(toggle)
        .child(
            SearchField::new(query, tr!("search"))
                .width(Size::px(SEARCH.0))
                .style(|style| SearchFieldStyle {
                    height: SEARCH.1,
                    shape: control_shape(),
                    ..style
                }),
        )
        .into_element()
}

/// The panel has no title bar: it moves by the free space of its form and toolbar, under their controls.
fn drag_area() -> Rect {
    rect()
        .position(Position::new_absolute().top(0.0).left(0.0))
        .width(Size::fill())
        .height(Size::fill())
        .on_mouse_down(|_| WindowControls::get().move_window())
}

// shortcut: macOS's panel also has columns; they come once the panel's columns can gray files out.
fn view_menu(view: ViewMode, on_action: Callback<String, ()>) -> MenuButton {
    let item = |action: bk::app::Action, mode: ViewMode| {
        MenuItem::action(action.id, action.title()).with_check(CheckState::Checkbox(view == mode))
    };
    let symbol = match view {
        ViewMode::List => Symbol::ListBullet,
        _ => Symbol::SquareGrid,
    };
    MenuButton::system_image(
        tr!("view"),
        symbol,
        vec![
            item(AS_ICONS, ViewMode::Icons),
            item(AS_LIST, ViewMode::List),
        ],
    )
    .menu_indicator(Visibility::Visible)
    .on_activate(on_action)
}

fn control_shape() -> Shape {
    Shape::RoundedRectangle {
        radius: CONTROL_RADIUS,
        style: CornerStyle::Continuous,
    }
}

fn arrows(mut history: State<History<Location>>) -> Element {
    let (back, forward) = {
        let history = history.read();
        (history.can_go_back(), history.can_go_forward())
    };
    let arrow = |symbol: Symbol, title: &'static str, enabled: bool| {
        tool(symbol, title, (ARROWS_WIDTH - 1.0) / 2.0).disabled(!enabled)
    };
    tool_group()
        .child(
            arrow(Symbol::ChevronLeft, BACK.title(), back)
                .on_press(move |_| history.write().back()),
        )
        .child(
            rect()
                .width(Size::px(1.0))
                .height(Size::px(ARROWS_LINE))
                .background_style(ShapeStyle::Role(Role::Separator)),
        )
        .child(
            arrow(Symbol::ChevronRight, FORWARD.title(), forward)
                .on_press(move |_| history.write().forward()),
        )
        .into_element()
}

fn tool(symbol: Symbol, title: &'static str, width: f32) -> IconButton {
    // The ink of the pop-ups beside it; the kit's borderless button is gray.
    IconButton::new(symbol, title).style(move |style| IconButtonStyle {
        size: (width, CONTROL_HEIGHT),
        icon: StateValue::new(ShapeStyle::Role(Role::Label))
            .disabled(ShapeStyle::Role(Role::TertiaryLabel)),
        ..style
    })
}

/// Flat as macOS's, on the gray of the pop-ups beside it: the kit's own group is a toolbar's, always of glass.
fn tool_group() -> Rect {
    rect()
        .direction(Direction::Horizontal)
        .height(Size::px(CONTROL_HEIGHT))
        .cross_align(Alignment::Center)
        .corner_radius(CONTROL_RADIUS)
        .background_style(ShapeStyle::Role(Role::ControlBackground))
}

/// The pop-up with the place shown, the folders above it and, after them, the person's own folders.
#[derive(PartialEq)]
struct LocationButton {
    places: Vec<Location>,
    above: usize,
    name: String,
    go: Callback<Location, ()>,
}

impl LocationButton {
    fn new(places: &[Place], current: &Location, go: Callback<Location, ()>) -> Self {
        let mut shown: Vec<Location> =
            std::iter::successors(Some(current.clone()), Location::parent).collect();
        let above = shown.len();
        let own = [
            PlaceKind::Desktop,
            PlaceKind::Documents,
            PlaceKind::Downloads,
            PlaceKind::Home,
        ];
        let own = own.map(|kind| sidebar::place_of(places, kind).map(Location::Local));
        shown.extend(own.into_iter().flatten());
        Self {
            places: shown,
            above,
            name: sidebar::location_name(places, current),
            go,
        }
    }
}

impl Component for LocationButton {
    fn render(&self) -> impl IntoElement {
        let mut chosen = use_state(|| 0usize);
        let places = use_reactive(&self.places);
        let go = self.go.clone();
        use_side_effect(move || {
            let at = *chosen.read();
            if at > 0 {
                chosen.set(0);
                if let Some(place) = places.peek().get(at) {
                    go.call(place.clone());
                }
            }
        });
        self.places
            .iter()
            .enumerate()
            .fold(
                PopUpButton::new(tr!("panel-location"), chosen),
                |menu, (index, place)| {
                    let name = match index {
                        0 => self.name.clone(),
                        _ => place.display_name(),
                    };
                    let icon = place
                        .as_local()
                        .and_then(|path| icons::icon(path, 16.0))
                        .map_or(MenuIcon::System(Symbol::Folder), MenuIcon::Image);
                    match index == self.above {
                        true => menu.separator().icon_item(name, icon),
                        false => menu.icon_item(name, icon),
                    }
                },
            )
            .style(|style| PopUpButtonStyle {
                height: CONTROL_HEIGHT,
                gap: LOCATION_ICON_GAP,
                shape: control_shape(),
                ..style
            })
            .width(Size::fill())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pictures() -> Request {
        let patterns = |globs: &[&str]| -> Vec<Pattern> {
            globs
                .iter()
                .map(|glob| Pattern::Glob(glob.to_string()))
                .collect()
        };
        Request {
            filters: vec![
                Filter {
                    name: "Pictures".to_owned(),
                    patterns: patterns(&["*.png", "*.[jJ][pP][gG]"]),
                },
                Filter {
                    name: "All".to_owned(),
                    patterns: patterns(&["*"]),
                },
            ],
            ..Request::default()
        }
    }

    #[test]
    fn a_filter_grays_the_files_it_leaves_out_and_never_a_folder() {
        let request = pictures();
        assert!(allows(&request, 0, Path::new("/a/sea.png"), false));
        assert!(allows(&request, 0, Path::new("/a/sea.JPG"), false));
        assert!(!allows(&request, 0, Path::new("/a/notes.txt"), false));
        assert!(allows(&request, 1, Path::new("/a/notes.txt"), false));
        assert!(allows(&request, 0, Path::new("/a/Trip"), true));
        let folders = Request {
            folders: true,
            ..Request::default()
        };
        assert!(!allows(&folders, 0, Path::new("/a/sea.png"), false));
    }

    #[test]
    fn open_enters_a_folder_answers_files_and_takes_the_shown_folder_only_when_asked_for_one() {
        let (file, folder) = (
            (PathBuf::from("/a/sea.png"), false),
            (PathBuf::from("/a/Trip"), true),
        );
        let here = Some(Path::new("/a"));
        let files = Request::default();
        assert_eq!(opening(&files, &[], here), Opening::Nothing);
        assert_eq!(
            opening(&files, std::slice::from_ref(&folder), here),
            Opening::Enter(folder.0.clone())
        );
        assert_eq!(
            opening(&files, std::slice::from_ref(&file), here),
            Opening::Answer(vec![file.0.clone()])
        );
        assert_eq!(
            opening(&files, &[file, folder.clone()], here),
            Opening::Nothing
        );
        let folders = Request {
            folders: true,
            ..Request::default()
        };
        assert_eq!(
            opening(&folders, &[], here),
            Opening::Answer(vec![PathBuf::from("/a")])
        );
        assert_eq!(
            opening(&folders, std::slice::from_ref(&folder), here),
            Opening::Answer(vec![folder.0.clone()])
        );
        let tag = Path::new(tags::TAG_ROWS).join("Red");
        assert_eq!(
            opening(&folders, &[(tag.clone(), true)], None),
            Opening::Enter(tag)
        );
    }

    #[test]
    fn save_answers_only_a_usable_name_in_the_folder_shown_and_enters_a_chosen_folder() {
        let here = Some(Path::new("/a"));
        let answer = |name: &str| Opening::Answer(vec![Path::new("/a").join(name)]);
        assert_eq!(saving("b.txt", &[], here), answer("b.txt"));
        assert_eq!(saving(".profile", &[], here), answer(".profile"));
        for name in ["", " ", ".", "..", "../b", "/etc/b", "b\n"] {
            assert_eq!(saving(name, &[], here), Opening::Nothing, "{name:?}");
        }
        assert_eq!(saving("b.txt", &[], None), Opening::Nothing);
        let folder = (PathBuf::from("/a/Trip"), true);
        assert_eq!(
            saving("b.txt", std::slice::from_ref(&folder), here),
            Opening::Enter(folder.0.clone())
        );
        let file = (PathBuf::from("/a/old.txt"), false);
        assert_eq!(saving("b.txt", &[file], here), answer("b.txt"));
    }

    #[test]
    fn another_format_changes_only_an_extension_the_app_offers() {
        let filter = |globs: &[&str]| Filter {
            name: String::new(),
            patterns: (globs.iter())
                .map(|glob| Pattern::Glob(glob.to_string()))
                .collect(),
        };
        let filters = [
            filter(&["*.html", "*.htm"]),
            filter(&["*.[tT][xX][tT]"]),
            filter(&["*.gz"]),
            filter(&["*.tar.gz"]),
            filter(&["*"]),
        ];
        let to = |filter, name| retyped(&filters, filter, name);
        assert_eq!(to(1, "page.HTM").as_deref(), Some("page.txt"));
        assert_eq!(to(0, "a.b.txt").as_deref(), Some("a.b.html"));
        assert_eq!(to(1, "a.tar.gz").as_deref(), Some("a.txt"));
        for (filter, name) in [
            (0, "a.htm"),
            (0, "a.png"),
            (0, "a"),
            (0, ".txt"),
            (4, "a.txt"),
        ] {
            assert_eq!(to(filter, name), None, "{name}");
        }
    }

    #[test]
    fn several_files_never_replace_one_nor_each_other() {
        let folder = std::env::temp_dir().join(format!("fushi-save-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("a.txt"), "kept").unwrap();
        let names = ["a.txt", "a.txt", "b.txt"].map(OsString::from);
        let paths = free_paths(&folder, &names);
        fs::remove_dir_all(&folder).unwrap();
        let expected = ["a 2.txt", "a 3.txt", "b.txt"].map(|name| folder.join(name));
        assert_eq!(paths, expected);
    }

    #[test]
    fn tags_wait_for_the_app_to_write_the_file_and_follow_a_swapped_one() {
        let folder = std::env::temp_dir().join(format!("fushi-tag-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let (file, part) = (folder.join("a.txt"), folder.join("a.part"));
        let tag = vec!["Red".to_owned()];
        let tagged = |file: &Path| {
            (0..40).any(|_| {
                std::thread::sleep(Duration::from_millis(100));
                tags::tags(file) == ["Red"]
            })
        };
        tag_when_saved(file.clone(), tag);
        fs::write(&file, "").unwrap();
        let first = tagged(&file);
        fs::write(&part, "whole").unwrap();
        fs::rename(&part, &file).unwrap();
        let swapped = tagged(&file);
        fs::remove_dir_all(&folder).unwrap();
        assert!(first && swapped);
    }
}
