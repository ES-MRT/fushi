use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use bk::app::{
    COPY, MAIN_WINDOW, OpenWindowAction, PASTE, Publisher, REDO, SELECT_ALL, UNDO, set_default,
    use_defaults, use_dismiss_window, use_menu_action, use_open_window, use_published,
};
use bk::drag::DragPayload;
use bk::main_menu::{
    use_menu_checked, use_menu_enabled, use_menu_hidden, use_menu_label, use_menu_update,
    use_submenu_items,
};
use bk::menu::{MenuIcon, MenuItem};
use bk::pasteboard::Pasteboard;
use bk::prelude::*;
use bk::trash;
use bk::views::feedback::Alert;
use bk::views::navigation::History;
use bk::views::split::SidebarLayout;
use bk::views::split_panes::SplitPanes;
use bk::views::table::SortOrder;
use torin::prelude::{Area, CursorPoint, Gaps, Position};

use crate::batch_rename;
use crate::clipboard;
use crate::connect;
use crate::customize;
use crate::desktop::{self, StackBy};
use crate::edit_tags;
use crate::folder::{self, Item, ItemData, is_folder};
use crate::go_to;
use crate::info::{self, Info, Inspector, Summary};
use crate::live::DeviceFolder;
use crate::localize::tr;
use crate::location::{self, Location};
use crate::menus::*;
use crate::ops::{self, Change, Refusal, Rename, Step};
use crate::places::{Place, PlaceKind};
use crate::platform::{App, Show, ShowRequest, Volume};
use crate::pool::Priority;
use crate::preview_options::{self, PreviewOptions};
use crate::progress::{self, Job, PROGRESS_ID, Progress};
use crate::quick_look;
use crate::search;
use crate::settings::Preferences;
use crate::split::{self, Focus, PaneId, Split};
use crate::suggest;
use crate::tags;
use crate::tools::windows::{Command, Shown};
use crate::view_options::{self, ViewOptions};
use crate::views::ViewMode;
use crate::{ID, bars, icons, panels, platform, resume, sidebar, toolbar, views};

/// The scene of the windows that open on a folder (`Open`), beside the first window's.
pub const FOLDER_WINDOW: &str = "folder";
const RECENT_FOLDERS_KEPT: usize = 10;
const RECENT_FOLDER: &str = "recent-folder:";
const CLEAR_RECENT_FOLDERS: &str = "clear-recent-folders";
const OPEN_WITH_APP: &str = "open-with:";
const OPEN_WITH_OTHER: &str = "open-with-other";

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from)
}

/// The user's folders, the home folder and the computer.
pub fn all_places(home: &Path) -> Vec<Place> {
    let mut places = platform::places(home);
    places.push(Place {
        kind: PlaceKind::Home,
        path: home.to_path_buf(),
    });
    places.push(Place {
        kind: PlaceKind::Computer,
        path: PathBuf::from("/"),
    });
    places
}

// The desktop entry starts Fushi with `%U`: a folder as a file:// URI or a path.
fn launch_argument() -> Option<PathBuf> {
    let argument = std::env::args().nth(1)?;
    let path = bk::portal::file_path(&argument).unwrap_or_else(|| PathBuf::from(&argument));
    std::path::absolute(path).ok()
}

/// What a second `fushi`, FileManager1 or the Dock asked to open before any window was there: the first one starts on it.
fn requested() -> Option<Open> {
    crate::INSTANCE.get()?.take_open(|url| {
        let request = ShowRequest::from_opened(url)?;
        match request.show {
            Show::Folders => {
                let folder = request.paths.into_iter().next()?;
                Some(Open::at(Location::Local(folder), Vec::new()))
            }
            Show::Items => {
                let folder = request.paths.first()?.parent()?.to_path_buf();
                let together = (request.paths.iter()).all(|path| path.parent() == Some(&folder));
                together.then(|| Open::at(Location::Local(folder), request.paths))
            }
            Show::Servers => Open::server(request.paths.first()?),
            Show::ItemProperties => None,
        }
    })
}

// Without a session bus nothing hands the start's folder over: the first window reads it.
static FIRST_WINDOW_OPENED: AtomicBool = AtomicBool::new(false);

/// The folder a window opens on and the items it selects there: a value of the "folder" window group, as Finder opens a
/// window per folder for a second `fushi`, FileManager1 and Open in New Window.
#[derive(Clone, Debug, PartialEq)]
pub struct Open {
    pub folder: Location,
    pub select: Vec<PathBuf>,
    /// New Smart Folder's window, which opens on a search over the whole computer with a Kind row.
    pub smart_folder: bool,
    /// Find… with no window in front: the search field open.
    pub searching: bool,
    /// The URI of a server or cloud account the window connects to, then opens.
    pub server: Option<String>,
    /// The desktop, on `~/Desktop`: no window chrome, Finder's desktop grid and look (docs/desktop.md).
    pub desktop: bool,
    /// Where the window is now. BK fronts the window whose value equals the wanted one, so a window that has moved to
    /// another folder no longer answers for the one it opened on.
    pub current: Rc<RefCell<Location>>,
}

impl Open {
    pub fn at(folder: Location, select: Vec<PathBuf>) -> Self {
        Self {
            current: Rc::new(RefCell::new(folder.clone())),
            folder,
            select,
            smart_folder: false,
            searching: false,
            server: None,
            desktop: false,
        }
    }

    /// A window on the home folder that connects to `uri` and opens its share.
    fn server(uri: &Path) -> Option<Self> {
        Some(Self {
            server: Some(uri.to_str()?.to_owned()),
            ..Self::at(Location::Local(home()), Vec::new())
        })
    }
}

/// A Finder window: on `Open`'s folder, or on the start's folder or the New Window setting's place.
#[derive(PartialEq)]
pub struct FinderWindow(pub Option<Open>);

// The mockup marks the active pane with an accent line under the toolbar; a line, not a bar, so a revealed full-screen bar covers it.
#[derive(PartialEq)]
struct ActivePaneLine;

impl Component for ActivePaneLine {
    fn render(&self) -> impl IntoElement {
        rect()
            .position(
                Position::new_absolute()
                    .top(use_safe_area_insets().top)
                    .left(0.0),
            )
            .width(Size::fill())
            .height(Size::px(2.0))
            .background_style(ShapeStyle::Accent)
    }
}

impl Component for FinderWindow {
    fn render(&self) -> impl IntoElement {
        let home = use_hook(home);
        let places = use_hook(|| all_places(&home));
        let preferences = use_defaults::<Preferences>(ID);
        icons::use_folder_colors(preferences.read().folder_tints());
        tags::set_colored(preferences.read().tag_colors());
        // shortcut: File ▸ Share points at the last press in the window, not at the item; measure where Finder's points.
        let pressed_at = use_hook(|| Rc::new(std::cell::Cell::new(CursorPoint::default())));
        let pressing = pressed_at.clone();
        // The selected item's icon, as each view lays it out: Finder's popovers point at it.
        let item_frame = use_hook(|| Rc::new(std::cell::Cell::new(Area::default())));
        let framing = item_frame.clone();
        let customizing = customize::use_customize_folder();
        let customize_forward = use_state(|| None::<String>);
        let editing_tags = edit_tags::use_edit_tags();
        let tags_anchor = use_state(Area::default);
        let share_anchor = use_state(Area::default);
        let sharing = use_state(|| false);
        let share_pressed = pressed_at.clone();
        // A menu-bar action runs outside Freya's scope, where `spawn` panics: the arm records the files, this spawns.
        let mut mailing = use_state(Vec::<PathBuf>::new);
        use_side_effect(move || {
            let paths = mailing.read().clone();
            if !paths.is_empty() {
                mailing.set(Vec::new());
                spawn(async move { bk::portal::compose_email(paths).await });
            }
        });
        let recent_tags = use_app_storage("recent_tags", Vec::<String>::new());
        let opened = use_hook(|| self.0.clone().or_else(requested));
        let start = use_hook(|| {
            opened
                .as_ref()
                .map(|open| open.folder.clone())
                .or_else(|| {
                    launch_argument()
                        .filter(|path| {
                            crate::INSTANCE.get().is_none()
                                && !FIRST_WINDOW_OPENED.swap(true, Ordering::Relaxed)
                                && path.is_dir()
                        })
                        .map(Location::Local)
                })
                .or_else(|| preferences.peek().new_window_folder(&places))
                .unwrap_or_else(|| Location::Local(home.clone()))
        });
        let mut history = use_state(|| History::new(start.clone()));
        let moved = opened.as_ref().map(|open| open.current.clone());
        use_side_effect(move || {
            if let Some(current) = &moved {
                current.replace(history.read().current().clone());
            }
        });
        let place = use_state(|| start.clone());
        // ⇧⌘. is kept in the settings file every window watches, so it shows dot files in all of them, as Finder's.
        let hidden_files = use_defaults::<HiddenFiles>(ID);
        let show_hidden = use_memo(move || hidden_files.read().show_hidden_files);
        let mode = use_state(|| ViewMode::Icons);
        let selection = use_state(Vec::<usize>::new);
        let column_path = use_state(Vec::<usize>::new);
        let column_space = use_state(|| None::<Vec<usize>>);
        // The browser's whole path: the columns from the volume root, then `column_path` in the window's folder.
        let browser_path = use_state(Vec::<usize>::new);
        // The rows chosen in the column of the browser path's last node, several with ⌘ or ⇧.
        let column_rows = use_state(Vec::<usize>::new);
        // A folder chosen in column view opens in column view, then and through Back and Forward, as Finder's
        // browser keeps its view.
        let browsing = use_hook(|| Rc::new(RefCell::new(HashSet::<PathBuf>::new())));
        // Once here, not in `views::content`, which Split View calls a second time only while it shows.
        let restyled = icons::use_icon_updates();
        let expanded = use_state(HashSet::<PathBuf>::new);
        let content_size = use_state(|| (0.0f32, 0.0f32));
        // What the preview pane covers of that width, where the views lay out under it.
        let covered = use_state(|| 0.0f32);
        let grouping = use_state(|| None::<views::GroupBy>);
        let snaps_to_grid = use_state(|| false);
        // View ▸ Show View Options: the folder's options for each view.
        let view_settings = use_state(view_options::Options::default);
        // The folder's list columns: View Options, the header's menu, its drags and its dividers edit them.
        let list_columns = view_options::use_list_columns(view_settings);
        let sort_order = use_state(|| {
            Some(SortOrder {
                column: views::NAME,
                ascending: true,
            })
        });
        // Icon view's Sort By is its own, as Finder keeps one per view; a new folder's is None (free).
        let arrangement = use_state(|| None::<SortOrder>);
        // Finder keeps these four for the next windows and launches (ShowSidebar, ShowPreviewPane, ShowPathbar, ShowStatusBar).
        let sidebar_shown = use_app_storage("show_sidebar", true);
        let preview_shown = use_app_storage("show_preview", false);
        // Gallery view keeps its preview column with the folder's View Options; the other views share Show Preview.
        let preview_on = move || match *mode.read() {
            ViewMode::Gallery => view_settings.read().gallery_preview,
            _ => *preview_shown.read(),
        };
        // Finder keeps the pane's width app-wide, as `PreviewPaneWidth` in its defaults.
        let preview_width = use_app_storage("preview_pane_width", views::PREVIEW_PANE_WIDTH);
        // Finder's path bar is off for a new user (docs/finder-behavior/first-launch.md); a saved choice wins.
        let path_bar_shown = use_app_storage("show_path_bar", false);
        // Finder shows a hidden path bar while ⌥ is held (Apple's «Path bar»).
        let option_held = use_state(|| false);
        let status_bar_shown = use_app_storage("show_status_bar", false);
        // Finder's status bar grows or shrinks the window by its height, top edge fixed (micro-animations.md §9).
        let status_bar_was = use_hook(|| Rc::new(Cell::new(*status_bar_shown.peek())));
        let desktop = opened.as_ref().is_some_and(|open| open.desktop);
        // The desktop shows no status bar, so it never grows for one.
        if status_bar_was.get() != *status_bar_shown.read() && !desktop {
            status_bar_was.set(*status_bar_shown.peek());
            let height = match *status_bar_shown.peek() {
                true => bars::STATUS_BAR_HEIGHT,
                false => -bars::STATUS_BAR_HEIGHT,
            };
            bk::platform::WindowControls::get().grow_height(height);
        }
        let toolbar_shown = use_app_storage("show_toolbar", true);
        // Finder's new windows take the sidebar width last set.
        let sidebar_width = use_app_storage("sidebar_width", 229.0f32);
        let search = use_state(String::new);
        let smart_start = opened.as_ref().is_some_and(|open| open.smart_folder);
        let search_start = opened.as_ref().is_some_and(|open| open.searching);
        let server_start = opened.as_ref().and_then(|open| open.server.clone());
        let search_presented = use_state(|| smart_start || search_start);
        // The criteria rows under the scope bar (search.md): their keywords join the typed text.
        let criteria = use_state(|| match smart_start {
            true => vec![search::Row::new(0)],
            false => Vec::new(),
        });
        // The save sheet's name and «Agregar a la barra lateral», as Finder's (on at first).
        let save_name = use_state(String::new);
        let save_to_sidebar = use_state(|| true);
        // The field's tokens as shown, and the keywords they search as; BK only pops the last token or clears all.
        let tokens = use_state(Vec::<String>::new);
        let token_keywords = use_state(Vec::<String>::new);
        use_side_effect(move || {
            let shown = tokens.read().len();
            if token_keywords.peek().len() > shown {
                let mut keywords = token_keywords;
                keywords.write().truncate(shown);
            }
        });
        // The day a search counts its dates from: a window left open past midnight searches again.
        let today = use_state(|| search::day_of(std::time::SystemTime::now()));
        let day_ticker = use_hook(move || {
            bk::platform::Timers::get().every(std::time::Duration::from_secs(60), move || {
                let mut today = today;
                today.set_if_modified(search::day_of(std::time::SystemTime::now()));
            })
        });
        use_drop(move || day_ticker.invalidate());
        let query = use_memo(move || {
            let keywords = criteria
                .read()
                .iter()
                .filter_map(search::Row::keyword)
                .collect::<Vec<_>>();
            token_keywords
                .read()
                .iter()
                .cloned()
                .chain([search.read().trim().to_owned()])
                .chain(keywords)
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        });
        // New Smart Folder's search, titled as Finder's until it ends.
        let smart_folder = use_state(|| smart_start);
        // An opened saved search's name, the window's title while its search shows.
        let saved_title = use_state(|| None::<String>);
        // Closing the field ends the search, rows and all.
        use_side_effect(move || {
            if !*search_presented.read() && search.read().is_empty() && tokens.read().is_empty() {
                let (mut criteria, mut smart, mut title) = (criteria, smart_folder, saved_title);
                criteria.set_if_modified(Vec::new());
                smart.set_if_modified(false);
                title.set_if_modified(None);
            }
        });
        let icon_size = use_state(|| CollectionViewStyle::tengen().icon_size);
        let revision = use_state(|| 0u64);
        // Each pane's own count of the changes other apps made in its folder (`live::stale_after`).
        let (relisted, other_relisted) = (use_state(|| 0u64), use_state(|| 0u64));
        // Split View, a Linux extra (docs/split-view.md): the window's state is the active pane's; the other pane keeps
        // its folder, selection and look here, and the two trade places when the other one becomes active.
        let split_view = use_app_storage("split", Split::default());
        // Each window shows its own split, and a new one opens unsplit: F3 in one window leaves the others and the desktop.
        let split_shown_here = use_state(|| false);
        let focus = use_state(Focus::default);
        let other_history = use_state(|| {
            let right = split_view.peek().right.clone();
            History::new(
                right
                    .filter(|right| right.as_local().is_some_and(Path::is_dir))
                    .unwrap_or_else(|| start.clone()),
            )
        });
        let other_selection = use_state(Vec::<usize>::new);
        let other_reveal = use_state(Vec::<PathBuf>::new);
        let other_sort = use_state(|| None::<SortOrder>);
        let other_column_path = use_state(Vec::<usize>::new);
        let other_column_rows = use_state(Vec::<usize>::new);
        let other_column_space = use_state(|| None::<Vec<usize>>);
        let other_expanded = use_state(HashSet::<PathBuf>::new);
        let shown_place = history.read().current().clone();
        let listed_revision = *revision.read();
        let recents = use_task(
            (shown_place == Location::Recent).then_some(listed_revision),
            Vec::new(),
            |asked| {
                asked
                    .map(|_| items_at(&platform::recents()))
                    .unwrap_or_default()
            },
        );
        let known_tags = use_task(
            (shown_place == Location::AllTags).then(|| (home.clone(), listed_revision)),
            Vec::new(),
            |asked| {
                asked
                    .map(|(root, _)| tags::known(&root))
                    .unwrap_or_default()
            },
        );
        let tagged = use_task(
            match &shown_place {
                Location::Tag(tag) => Some((home.clone(), tag.clone(), listed_revision)),
                _ => None,
            },
            (String::new(), Vec::new()),
            |asked| {
                asked
                    .map(|(root, tag, _)| {
                        let found = items_at(&tags::tagged(&root, &tag));
                        (tag, found)
                    })
                    .unwrap_or_default()
            },
        );
        // Typed text searches by name (`platform::search`) where the scope bar points; the results stand in for the folder.
        let previous_in_folder = use_app_storage("previous_search_in_folder", false);
        let search_in_folder = use_state(|| smart_start.then_some(false));
        let in_folder = search_in_folder.read().unwrap_or_else(|| {
            preferences
                .peek()
                .searches_folder(*previous_in_folder.peek())
        });
        // The scope bar's buttons and its narrow pop-up: 0 This Mac, 1 the window's folder; a choice is also the previous scope.
        let scope_choice = view_options::use_field(
            search_in_folder,
            move |chosen: &Option<bool>| {
                usize::from(chosen.unwrap_or_else(|| {
                    preferences
                        .peek()
                        .searches_folder(*previous_in_folder.peek())
                }))
            },
            move |chosen, index| {
                let mut previous = previous_in_folder;
                previous.set(index == 1);
                *chosen = Some(index == 1);
            },
        );
        let scope = match history.peek().current().as_local() {
            Some(folder) if in_folder && is_folder(folder) => folder.to_path_buf(),
            _ => platform::this_computer(),
        };
        // The shown view's order, Name A to Z as None: switching views lists again only when it differs.
        let listed_order = use_memo(move || {
            let order = match *mode.read() {
                ViewMode::Icons => *arrangement.read(),
                _ => *sort_order.read(),
            };
            order.filter(|order| order.column != views::NAME || !order.ascending)
        });
        // Every item's tags only where the view orders by them, and in the column view, which reports no rows on
        // screen; the other views read the tags of the rows they show (`live::ShownDetails`).
        let all_tags = listed_order
            .read()
            .is_some_and(|order| order.column == views::TAGS)
            || *grouping.read() == Some(views::GroupBy::Tags)
            || view_settings.read().stacks == Some(StackBy::Tags)
            || *mode.read() == ViewMode::Columns;
        // Search results come without Kind and tags but where the view orders or groups by them.
        let all_kinds = listed_order
            .read()
            .is_some_and(|order| order.column == views::KIND)
            || grouping.read().is_some();
        let found = crate::live::use_search(
            query.read().clone(),
            *today.read(),
            scope.clone(),
            all_tags || all_kinds,
        );
        let volumes = crate::live::use_volumes();
        // The desktop shows no sidebar, the only place that lists devices.
        let phones = crate::live::use_phones(preferences.read().sidebar_ios_devices && !desktop);
        let silent = crate::live::use_silent_volumes(&volumes.read());
        let network = crate::live::use_network_items(
            *history.read().current() == Location::Network,
            *revision.read(),
        );
        let applications = crate::live::use_applications(
            *history.read().current() == Location::Applications,
            *revision.read(),
        );
        // A folder lists on a thread of its own, so a window shows at once and fills once its folder is listed. A
        // silent volume's folder is not listed: a dead server would hold the thread.
        let unsilent = move |place: &Location| {
            place
                .as_local()
                .filter(|path| !crate::live::on_any(&silent.read(), path))
                .map(Path::to_path_buf)
        };
        let extensions = preferences.read().show_all_extensions;
        platform::show_all_extensions(extensions);
        let listed = crate::live::use_listing(
            unsilent(&shown_place).map(|path| {
                let changed = (extensions, listed_revision, *relisted.read());
                (path, *show_hidden.read(), changed)
            }),
            all_tags,
            Priority::Visible,
        );
        // A folder on an iOS device lists through Fushi's own AFC client (docs/ios-devices.md).
        let device_folder = crate::live::use_device_folder(
            shown_place
                .on_device()
                .is_some()
                .then(|| shown_place.clone()),
            *show_hidden.read(),
            (listed_revision, phones.read().clone()),
        );
        let listing_pending = use_memo(move || {
            let hidden = *show_hidden.read();
            let listed = listed.read();
            let current = history.read().current().clone();
            if current.on_device().is_some() {
                return match &*device_folder.read() {
                    DeviceFolder::Items(at, _) | DeviceFolder::Failed(at, _) => *at != current,
                    DeviceFolder::Loading => true,
                };
            }
            history.read().current().as_local().is_some_and(|path| {
                !crate::live::on_silent_volume(path)
                    && listed
                        .as_ref()
                        .is_none_or(|(at, shown, ..)| at != path || *shown != hidden)
            })
        });
        // The settings the listing reads, alone: a change in another one does not sort the folder again.
        let listed_preferences = use_memo(move || {
            let all = preferences.read();
            Preferences {
                show_all_extensions: all.show_all_extensions,
                folders_on_top: all.folders_on_top,
                desktop_folders_on_top: all.desktop_folders_on_top,
                desktop_hard_disks: all.desktop_hard_disks,
                desktop_external_disks: all.desktop_external_disks,
                desktop_removable_media: all.desktop_removable_media,
                desktop_servers: all.desktop_servers,
                tags: all.tags.clone(),
                ..Preferences::default()
            }
        });
        let listing = use_memo(move || {
            revision.read();
            silent.read();
            // Names follow «Mostrar extensiones…»: set before listing, so a change lists again.
            platform::show_all_extensions(listed_preferences.read().show_all_extensions);
            let folder = history.read().current().clone();
            let searching = !query.read().is_empty()
                || !criteria.read().is_empty()
                || !tokens.read().is_empty();
            let mut items = if searching {
                found
                    .read()
                    .iter()
                    .flat_map(|batch| batch.iter().cloned())
                    .collect()
            } else if let Location::Tag(tag) = &folder {
                let tagged = tagged.read();
                match tagged.0 == *tag {
                    true => tagged.1.clone(),
                    false => Vec::new(),
                }
            } else if folder == Location::Recent {
                recents.read().clone()
            } else if folder == Location::Computer {
                // Finder's Computer view ends with Network, which Fushi has on Linux (GVfs's `network:///`).
                let network = platform::BROWSES_NETWORK
                    .then(|| place_item(tr!("network"), &Location::Network.to_uri()));
                volumes
                    .read()
                    .iter()
                    .filter_map(volume_item)
                    .chain(network)
                    .collect()
            } else if folder == Location::AllTags {
                // Settings ▸ Tags' order stands, as Finder lists the tags.
                return tag_items(&listed_preferences.read(), &known_tags.read());
            } else if folder == Location::Applications {
                // Finder names an app without its `.app`; an app's name here is its entry's, so it sorts by that.
                applications
                    .read()
                    .iter()
                    .filter_map(|path| folder::item(path))
                    .map(|item| {
                        Item::from(ItemData {
                            name: item.display.clone(),
                            ..(*item).clone()
                        })
                    })
                    .collect()
            } else if folder == Location::Network {
                network
                    .read()
                    .iter()
                    .map(|(name, target)| place_item(name, target))
                    .collect()
            } else if folder.on_device().is_some() {
                match &*device_folder.read() {
                    DeviceFolder::Items(at, items) if *at == folder => items.clone(),
                    _ => Vec::new(),
                }
            } else {
                let hidden = *show_hidden.read();
                let listed = listed.read();
                folder
                    .as_local()
                    .and_then(|path| {
                        listed
                            .as_ref()
                            .filter(|(at, shown, ..)| at == path && *shown == hidden)
                    })
                    .map(|(.., items)| items.clone())
                    .unwrap_or_default()
            };
            let order = *listed_order.read();
            views::sort(&mut items, order);
            if searching && order.is_none() {
                let words = crate::search::parse(&query.read(), 0).words;
                items.sort_by_cached_key(|item| !platform::name_has_words(&item.path, &words));
            }
            let by_name = order.is_none_or(|order| order.column == views::NAME);
            let folders_on_top = match desktop {
                true => listed_preferences.read().desktop_folders_on_top,
                false => listed_preferences.read().folders_on_top,
            };
            if folders_on_top && by_name {
                items.sort_by_key(|item| !item.is_dir);
            }
            if desktop {
                let preferences = listed_preferences.read();
                let shown = volumes.read();
                let root = Path::new("/");
                // Finder's startup disk is a hard disk; without UDisks2 no mount lists the root, so it comes first.
                let startup = (preferences.desktop_hard_disks
                    && !shown
                        .iter()
                        .any(|volume| volume.path.as_deref() == Some(root)))
                .then(|| place_item(&platform::display_name(root), "/"));
                let disks = shown
                    .iter()
                    .filter(|volume| preferences.shows_on_desktop(volume));
                items.splice(
                    0..0,
                    startup.into_iter().chain(disks.filter_map(volume_item)),
                );
            }
            items
        });
        // View Options' «Calcular todos los tamaños»: list view's folders, measured off the UI thread.
        let folder_sizes = view_options::use_folder_sizes(move || {
            (*mode.read() == ViewMode::List && view_settings.read().calculate_sizes).then(|| {
                listing
                    .read()
                    .iter()
                    .filter(|item| item.is_dir)
                    .map(|item| item.path.clone())
                    .collect()
            })
        });
        // Disclosed and column folders list on the pool (`views::listed`); each one that lands runs these memos again.
        let listings = views::use_listings();
        // The column view reads its folders while it renders.
        listings.read();
        use_side_effect(move || {
            revision.read();
            views::forget_listings(|_| true);
        });
        // The desktop's open stacks, by their tiles' paths; every stack is closed again when Fushi starts.
        let open_stacks = use_state(HashSet::<PathBuf>::new);
        let items = use_memo(move || {
            listings.read();
            let mut items = listing.read().clone();
            views::sort_by_folder_sizes(&mut items, *listed_order.read(), &folder_sizes.read());
            // Finder's gallery shows no groups, so it keeps the name order (sweep V25).
            match (*grouping.read()).filter(|_| *mode.read() != ViewMode::Gallery) {
                _ if desktop => {
                    if let Some(by) = view_settings.read().stacks {
                        let folder = history.read().current().as_local().map(Path::to_path_buf);
                        let today = *today.read();
                        let folder = folder.unwrap_or_default();
                        items = desktop::stacked(items, &folder, by, &open_stacks.read(), today);
                    }
                }
                Some(views::GroupBy::Kind) => items.sort_by_cached_key(views::kind_group),
                Some(views::GroupBy::Tags) => items.sort_by_key(views::tag_group),
                None => {}
            }
            // Shared, so a render's views take the items without copying them.
            Rc::new(views::disclose(
                items,
                &expanded.read(),
                (*sort_order.read(), *show_hidden.read()),
            ))
        });
        let shown_details =
            crate::live::use_shown_details(&items.read(), *revision.read() + *relisted.read());
        // The browser's path is indexes: a new listing finds the chosen items again by path, as Finder keeps its
        // columns open while their folders change.
        let column_chosen = use_state(Vec::<PathBuf>::new);
        use_side_effect(move || {
            let path = column_path.read().clone();
            let listing = (*sort_order.peek(), *show_hidden.peek());
            let mut column_chosen = column_chosen;
            column_chosen.set(views::column_items(&items.peek(), &path, listing));
        });
        use_side_effect(move || {
            let listing = (*sort_order.peek(), *show_hidden.peek());
            let kept = views::column_path_to(&items.read(), &column_chosen.peek(), listing);
            let mut column_path = column_path;
            column_path.set_if_modified(kept);
        });
        let stacks = use_memo(move || view_settings.read().stacks);
        use_side_effect(move || {
            sort_order.read();
            stacks.read();
            let mut selection = selection;
            selection.set(Vec::new());
        });
        // A header's first click asks for ascending order; Finder starts dates and sizes newest and largest first.
        let mut sorted_column = use_state(|| None::<usize>);
        use_side_effect(move || {
            let Some(order) = *sort_order.read() else {
                return;
            };
            if *sorted_column.peek() != Some(order.column) {
                sorted_column.set(Some(order.column));
                if order.ascending && views::descending_first(order.column) {
                    let mut sort_order = sort_order;
                    sort_order.set(Some(SortOrder {
                        ascending: false,
                        ..order
                    }));
                }
            }
        });
        // The browser chooses by path; an item of the first column is the window's selection, as the other views'.
        use_side_effect(move || {
            let path = column_path.read().clone();
            let (mut selection, mut column_space) = (selection, column_space);
            if column_space
                .peek()
                .as_ref()
                .is_some_and(|space| *space != path)
            {
                column_space.set(None);
            }
            if *mode.peek() == ViewMode::Columns {
                let rows = column_rows.read().clone();
                selection.set(match &path[..] {
                    [lead] if rows.len() > 1 && rows.contains(lead) => rows,
                    [_] => path,
                    _ => Vec::new(),
                });
            }
        });
        let column = use_memo(move || {
            let path = column_path.read().clone();
            let inside = column_space.read().as_ref() == Some(&path);
            let listing = (*sort_order.read(), *show_hidden.read());
            (*mode.read() == ViewMode::Columns)
                .then(|| views::column_target(&items.read(), &path, inside, listing))
                .flatten()
        });
        // Finder keeps the selection across views: column view opens on it, and closing list view's
        // folders drops a selection that may sit inside them.
        use_side_effect(move || {
            let mode = *mode.read();
            let (mut selection, mut column_path, mut expanded) = (selection, column_path, expanded);
            if mode != ViewMode::List && !expanded.peek().is_empty() {
                expanded.set(HashSet::new());
                selection.set(Vec::new());
            }
            column_path.set(match (mode, &selection.peek()[..]) {
                (ViewMode::Columns, &[only]) => vec![only],
                _ => Vec::new(),
            });
        });
        // Gallery view always shows an item: the first when nothing is selected.
        use_side_effect(move || {
            if *mode.read() == ViewMode::Gallery
                && selection.read().is_empty()
                && !items.read().is_empty()
            {
                let mut selection = selection;
                selection.set(vec![0]);
            }
        });
        let location = history.read().current().clone();
        // File operations work on a path; a virtual place (Recents, a tag) has none.
        let current = location
            .as_local()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let recent_folders = use_app_storage("recent_folders", Vec::<PathBuf>::new());
        // A folder opens with the view it was left in (views::FolderView); only a change made in it is kept.
        let old_folder_views = use_app_storage(
            "folder_views",
            BTreeMap::<PathBuf, views::FolderView>::new(),
        );
        // The desktop keeps its view and positions apart from a window on ~/Desktop, as Finder's DesktopViewSettings.
        let (views_key, positions_key) = match desktop {
            true => ("desktop_views", "desktop_positions"),
            false => ("folder_views_v2", "folder_positions_v2"),
        };
        // One map for every window (BK's shared app storage), so two windows never write over each other's views.
        let folder_views = use_app_storage(
            views_key,
            location::migrated(old_folder_views.peek().clone()),
        );
        // Free icon positions per folder (Sort By None), by file name; never `.DS_Store` files.
        let old_folder_positions = use_app_storage(
            "folder_positions",
            BTreeMap::<PathBuf, views::Positions>::new(),
        );
        let folder_positions = use_app_storage(
            positions_key,
            location::migrated(old_folder_positions.peek().clone()),
        );
        // The other pane lists its folder with the look that folder was left in.
        let other_view = use_memo(move || {
            let folder = other_history.read().current().clone();
            let other = match focus.read().active {
                PaneId::A => PaneId::B,
                PaneId::B => PaneId::A,
            };
            views::stored_view(&folder_views.read(), &folder)
                .unwrap_or(preferences.read().default_view(Some(other)))
        });
        let other_list_columns =
            view_options::use_shown_list_columns(move || other_view.read().options);
        let other_shown = preferences.read().split_view && *split_shown_here.read();
        let other_all_tags = {
            let view = other_view.read();
            view.sort_order()
                .is_some_and(|order| order.column == views::TAGS)
                || view.grouping() == Some(views::GroupBy::Tags)
                || view.mode == ViewMode::Columns
        };
        let other_listed = crate::live::use_listing(
            unsilent(other_history.read().current())
                .filter(|_| other_shown)
                .map(|path| {
                    (
                        path,
                        *show_hidden.read(),
                        (listed_revision, *other_relisted.read()),
                    )
                }),
            other_all_tags,
            Priority::Background,
        );
        let other_items = use_memo(move || {
            let mut items = other_listed
                .read()
                .as_ref()
                .map(|(.., items)| items.clone())
                .unwrap_or_default();
            views::sort(&mut items, other_view.read().sort_order());
            Rc::new(items)
        });
        let other_details = crate::live::use_shown_details(
            &other_items.read(),
            *revision.read() + *other_relisted.read(),
        );
        use_side_effect(move || {
            let listed = other_items.read();
            let wanted = other_reveal.peek().clone();
            if !wanted.is_empty() {
                let (mut selection, mut reveal) = (other_selection, other_reveal);
                selection.set(
                    listed
                        .iter()
                        .enumerate()
                        .filter(|(_, item)| wanted.contains(&item.path))
                        .map(|(index, _)| index)
                        .collect(),
                );
                reveal.set(Vec::new());
            }
        });
        // A folder with no view of its own follows Settings ▸ Visualización's, and changes with it.
        let reset_seen = use_hook(|| {
            std::rc::Rc::new(std::cell::Cell::new(preferences.peek().folder_views_reset))
        });
        let restoring = browsing.clone();
        let desktop_place = desktop.then(|| start.clone());
        // The desktop's history leaves ~/Desktop only until a window opens on the place chosen.
        let leaving =
            move |place: &Location| desktop_place.as_ref().is_some_and(|own| own != place);
        let (kept_view, kept_place) = (leaving.clone(), leaving);
        use_side_effect(move || {
            let folder = history.read().current().clone();
            let preferences = preferences.read();
            if kept_view(&folder) {
                return;
            }
            // «Restablecer todas las carpetas…» drops every folder's own view.
            if reset_seen.replace(preferences.folder_views_reset) != preferences.folder_views_reset
            {
                let mut folder_views = folder_views;
                folder_views.write().clear();
            }
            if folder
                .as_local()
                .is_some_and(|folder| restoring.borrow().contains(folder))
            {
                return;
            }
            // While each Split View pane has its own view, the active pane's folder takes that pane's.
            let pane = split_shown_here.read().then_some(focus.read().active);
            let view = views::stored_view(&folder_views.peek(), &folder)
                .unwrap_or(desktop::default_view(&preferences, pane, desktop));
            let (mut mode, mut sort_order) = (mode, sort_order);
            let (mut icon_size, mut grouping) = (icon_size, grouping);
            mode.set_if_modified(view.mode);
            sort_order.set_if_modified(view.sort_order());
            let mut arrangement = arrangement;
            arrangement.set_if_modified(view.arrangement());
            icon_size.set_if_modified(view.icon_size);
            grouping.set_if_modified(view.grouping());
            let mut snaps_to_grid = snaps_to_grid;
            snaps_to_grid.set_if_modified(view.snaps_to_grid);
            let mut view_settings = view_settings;
            view_settings.set_if_modified(view.options);
        });
        let live_view = move || {
            let mut view = views::FolderView::new(
                *mode.read(),
                (*sort_order.read(), *arrangement.read()),
                *icon_size.read(),
                grouping.read().is_some(),
                *snaps_to_grid.read(),
            );
            view.group_by_tags = *grouping.read() == Some(views::GroupBy::Tags);
            view.options = *view_settings.read();
            view
        };
        let view_changed = use_hook(|| std::rc::Rc::new(std::cell::Cell::new(false)));
        use_side_effect(move || {
            let mut view = live_view();
            if !view_changed.replace(true) {
                return;
            }
            let folder = history.peek().current().clone();
            view.always_open = always_opens(&folder_views.peek(), &folder);
            // Showing the defaults, or the view a folder above browses in, does not give a folder a view of its own.
            let stored = views::stored_view(&folder_views.peek(), &folder);
            let pane = split_shown_here.peek().then_some(focus.peek().active);
            if stored.unwrap_or(desktop::default_view(&preferences.peek(), pane, desktop)) != view {
                let mut folder_views = folder_views;
                folder_views.write().insert(folder, view);
            }
        });
        // View ▸ Show View Options: the panel shows this window's view while it is active, and changes it.
        let asked = view_options::use_front(move || view_options::Shown {
            folder: history.read().current().display_name(),
            desktop,
            view: live_view(),
            own: always_opens(&folder_views.read(), history.read().current()),
        });
        let applied = use_hook(|| std::rc::Rc::new(std::cell::Cell::new(0u64)));
        use_side_effect(move || {
            let (number, Some(change)) = *asked.read() else {
                return;
            };
            if applied.replace(number) == number {
                return;
            }
            let folder = history.peek().current().clone();
            let mut folder_views = folder_views;
            let view = match change {
                view_options::Change::View(view) => view,
                view_options::Change::Own(true) => {
                    let mut view = live_view();
                    view.always_open = true;
                    folder_views.write().insert(folder, view);
                    return;
                }
                view_options::Change::Own(false) => {
                    folder_views.write().remove(&folder);
                    let pane = split_shown_here.peek().then_some(focus.peek().active);
                    desktop::default_view(&preferences.peek(), pane, desktop)
                }
            };
            let (mut mode, mut sort_order, mut arrangement) = (mode, sort_order, arrangement);
            let (mut icon_size, mut grouping, mut snaps_to_grid) =
                (icon_size, grouping, snaps_to_grid);
            mode.set_if_modified(view.mode);
            sort_order.set_if_modified(view.sort_order());
            arrangement.set_if_modified(view.arrangement());
            icon_size.set_if_modified(view.icon_size);
            grouping.set_if_modified(view.grouping());
            snaps_to_grid.set_if_modified(view.snaps_to_grid);
            let mut view_settings = view_settings;
            view_settings.set_if_modified(view.options);
        });
        use_side_effect({
            let mut shown = None::<Location>;
            let trash_folder = sidebar::place_of(&places, PlaceKind::Trash);
            move || {
                let (mut place, mut selection, mut recent_folders) =
                    (place, selection, recent_folders);
                let current = history.read().current().clone();
                if kept_place(&current) {
                    return;
                }
                place.set_if_modified(current.clone());
                // Split View trades histories on one folder too: only a new folder drops the selection and open folders.
                if shown.replace(current.clone()).as_ref() != Some(&current) {
                    selection.set(Vec::new());
                    let mut expanded = expanded;
                    expanded.set(HashSet::new());
                }
                // Recents, the Trash and the other places that are not folders stay out of Go ▸ Recent Folders.
                if let Some(folder) = current.as_local().filter(|folder| {
                    !desktop && is_folder(folder) && trash_folder.as_deref() != Some(*folder)
                }) {
                    let mut recent = recent_folders.peek().clone();
                    recent.retain(|listed| listed != folder);
                    recent.insert(0, folder.to_path_buf());
                    recent.truncate(RECENT_FOLDERS_KEPT);
                    if *recent_folders.peek() != recent {
                        platform::add_recent_folder(folder.to_path_buf());
                        recent_folders.set(recent);
                    }
                }
            }
        });
        // A saved search opens as its search where it was saved, from the sidebar or a view.
        let open_saved_search = move |path: &Path| {
            let Some((text, scope)) = platform::read_saved_search(path) else {
                return;
            };
            let (mut history, mut in_folder, mut search, mut presented) =
                (history, search_in_folder, search, search_presented);
            let here = scope != platform::this_computer();
            if here {
                history.write().push(Location::Local(scope));
            }
            in_folder.set(Some(here));
            // As Finder's Smart Folder: titled with its name, its criteria back as tokens.
            let (made, rest) = search::tokens_of(&text);
            let (mut shown, mut keywords, mut title) = (tokens, token_keywords, saved_title);
            shown.set(made.iter().map(|(label, _)| label.clone()).collect());
            keywords.set(made.into_iter().map(|(_, keyword)| keyword).collect());
            title.set(
                path.file_stem()
                    .map(|name| name.to_string_lossy().into_owned()),
            );
            search.set(rest);
            presented.set(true);
        };
        use_side_effect(move || {
            let chosen = place.read().clone();
            match chosen.as_local().filter(|path| is_saved_search(path)) {
                Some(path) => open_saved_search(path),
                // A write notifies even when the place is already current, which would list the folder again.
                None if *history.peek().current() != chosen => history.write().push(chosen),
                None => {}
            }
        });
        let window = use_hook(|| WAKES.fetch_add(1, Ordering::Relaxed) + 1);
        let woken = use_published(0, move |publisher| {
            platform::lock(&WINDOWS).push((window, publisher))
        });
        use_drop(move || {
            platform::lock(&WINDOWS).retain(|(open, _)| *open != window);
            crate::tools::windows::forget(window);
            wake(window);
        });
        let files = Files {
            history,
            items,
            selection,
            column,
            revision,
            undo: use_hook(|| undo_stacks().0),
            redo: use_hook(|| undo_stacks().1),
            reveal: use_state(|| {
                opened.map(|open| Reveal {
                    paths: open.select,
                    kept: None,
                })
            }),
            renaming: use_state(|| None),
            rename_text: use_state(String::new),
            rename_suggestions: use_state(Vec::new),
            fixing: use_state(|| None),
            prompt: use_state(|| Prompt::Notice(String::new(), String::new())),
            alert_shown: use_state(|| false),
            queued: use_state(Vec::new),
            runner: use_state(|| Runner { window }),
            preferences,
        };
        // The panes trade places: the window's state takes the other pane's folder and selection and gives it its own.
        let trade = move || {
            let selected = |listed: &[Item], chosen: &[usize]| -> Vec<PathBuf> {
                chosen
                    .iter()
                    .filter_map(|&index| listed.get(index).map(|item| item.path.clone()))
                    .collect()
            };
            let live_paths = selected(&items.peek(), &selection.peek());
            let other_paths = selected(&other_items.peek(), &other_selection.peek());
            let (mut live, mut other) = (history, other_history);
            let (here, there) = (live.peek().clone(), other.peek().clone());
            let same_folder = here.current() == there.current();
            live.set(there);
            other.set(here);
            // Both panes on one folder list nothing new, and a reveal waits for a new listing.
            if same_folder {
                let at = |listed: &[Item], paths: &[PathBuf]| -> Vec<usize> {
                    (0..listed.len())
                        .filter(|&index| paths.contains(&listed[index].path))
                        .collect()
                };
                let (mut selection, mut other_selection) = (selection, other_selection);
                selection.set(at(&items.peek(), &other_paths));
                other_selection.set(at(&other_items.peek(), &live_paths));
            } else {
                let (mut reveal, mut other_reveal) = (files.reveal, other_reveal);
                reveal.set(Some(Reveal {
                    paths: other_paths,
                    kept: None,
                }));
                other_reveal.set(live_paths);
            }
        };
        let activate = move |pane: PaneId| {
            let mut focus = focus;
            if focus.write().focus(pane, *split_shown_here.peek()) {
                trade();
            }
        };
        use_side_effect(move || {
            let right = match focus.read().active {
                PaneId::A => other_history.read().current().clone(),
                PaneId::B => history.read().current().clone(),
            };
            if split_view.peek().right.as_ref() != Some(&right) {
                let mut split_view = split_view;
                split_view.write().right = Some(right);
            }
        });
        // Finder shows at once what other apps change: the folders on screen are watched and listed again.
        let on_screen = use_memo(move || {
            let mut folders: Vec<PathBuf> = history
                .read()
                .current()
                .as_local()
                .map(Path::to_path_buf)
                .into_iter()
                .collect();
            folders.extend(expanded.read().iter().cloned());
            // The split's other pane, as the window's own.
            if preferences.read().split_view && *split_shown_here.read() {
                folders.extend(
                    other_history
                        .read()
                        .current()
                        .as_local()
                        .map(Path::to_path_buf),
                );
                folders.extend(other_expanded.read().iter().cloned());
            }
            let listing = (*sort_order.read(), *show_hidden.read());
            folders.extend(views::column_folders(
                &items.read(),
                &column_path.read(),
                listing,
            ));
            // Opening a folder to watch it would wait on a volume that does not answer.
            folders.retain(|folder| !crate::live::on_any(&silent.read(), folder));
            folders
        });
        let (changes, changed) = crate::live::use_folder_changes(on_screen.read().clone());
        let answering = |location: &Location| {
            location
                .as_local()
                .filter(|path| !crate::live::on_any(&silent.read(), path))
                .map(Path::to_path_buf)
        };
        let free_space =
            crate::live::use_free_space(answering(history.read().current()), items.read().len());
        let device_space = crate::live::use_device_free_space(
            history
                .read()
                .current()
                .on_device()
                .map(|(udid, _)| udid.to_owned()),
            items.read().len(),
        );
        let other_free_space = crate::live::use_free_space(
            answering(other_history.read().current()),
            other_items.read().len(),
        );
        use_side_effect(move || {
            if *restyled.read() > 0 {
                files.refresh(Vec::new());
            }
        });
        // Only what a change touched lists again: the folders that changed and those that show their rows.
        use_side_effect(move || {
            changes.read();
            let changed = std::mem::take(&mut *platform::lock(&changed));
            if changed.is_empty() {
                return;
            }
            views::forget_listings(|folder| crate::live::stale_after(&changed, folder));
            let stale = |history: State<History<Location>>| {
                (history.peek().current().as_local())
                    .is_some_and(|folder| crate::live::stale_after(&changed, folder))
            };
            if stale(history) {
                files.relist(Vec::new(), relisted);
            }
            if stale(other_history) {
                let mut other_relisted = other_relisted;
                *other_relisted.write() += 1;
            }
        });
        // BK closes an alert after its button's callback, so a prompt raised there waits until it has closed.
        use_side_effect(move || {
            let shown = *files.alert_shown.read();
            let next = files.queued.read().first().cloned();
            if let (false, Some(next)) = (shown, next) {
                let (mut prompt, mut queued, mut alert_shown) =
                    (files.prompt, files.queued, files.alert_shown);
                prompt.set(next);
                queued.write().remove(0);
                alert_shown.set(true);
            }
        });
        // The listing refreshes in its own task, so the items an operation touched are selected once it lands.
        use_side_effect(move || {
            if *listing_pending.read() {
                return;
            }
            let listed = items.read();
            let (mut reveal, mut selection, mut renaming) =
                (files.reveal, selection, files.renaming);
            if renaming
                .peek()
                .as_ref()
                .is_some_and(|path| !listed.iter().any(|item| item.path == *path))
            {
                renaming.set(None);
            }
            let wanted = reveal.peek().clone();
            if let Some(wanted) = wanted {
                let paths = wanted.wanted(&selection.peek());
                let chosen: Vec<usize> = listed
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| paths.contains(&item.path))
                    .map(|(index, _)| index)
                    .collect();
                if let ([only], ViewMode::Columns) = (&chosen[..], *mode.peek()) {
                    let mut column_path = column_path;
                    column_path.set(vec![*only]);
                }
                selection.set(chosen);
                reveal.set(None);
            }
        });
        // Finder's status bar counts the column the selection is in: past the window's own, the folder of the path's
        // last node, with its chosen rows.
        let deeper_folder = use_memo(move || {
            listings.read();
            let listing = (*sort_order.read(), *show_hidden.read());
            let chosen = views::column_items(&items.read(), &column_path.read(), listing);
            let parent = chosen.len().checked_sub(2).map(|at| chosen[at].clone());
            parent.filter(|_| *mode.read() == ViewMode::Columns)
        });
        // The column already listed the folder: its count follows that listing, and changes with it.
        let deeper_count = use_memo(move || {
            listings.read();
            views::listed_len(deeper_folder.read().as_deref()?, *show_hidden.read())
        });
        let column_chain = use_memo(move || {
            listings.read();
            let listing = (*sort_order.read(), *show_hidden.read());
            match (*mode.read(), history.read().current().as_local()) {
                (ViewMode::Columns, Some(folder)) => views::column_chain(folder, listing),
                _ => Vec::new(),
            }
        });
        // Another folder chooses no rows yet.
        use_side_effect(move || {
            column_chain.read();
            let mut column_rows = column_rows;
            column_rows.set(Vec::new());
        });
        // A chosen item leads the browser's rows; with none, the browser's keys act in the window folder's own column,
        // as Finder's type-select, Tab and arrows do there.
        use_side_effect(move || {
            let prefix = views::chain_prefix(&column_chain.read());
            let inside = column_path.read().clone();
            if let Some(&last) = inside.last()
                && column_rows.peek().is_empty()
            {
                let mut column_rows = column_rows;
                column_rows.set(vec![last]);
            }
            let mut browser_path = browser_path;
            browser_path.set_if_modified([prefix, inside].concat());
        });
        // A choice in a column above the window's folder moves the window, as Finder's shows the chosen folder,
        // or a chosen file's folder with the file chosen. A path that goes on inside that folder, as a drag's
        // spring-back to the folder a spring left, chooses its rows again once the folder is listed (L69).
        let returning =
            use_hook(|| Rc::new(RefCell::new(None::<(PathBuf, Vec<usize>, Vec<usize>)>)));
        let returned = returning.clone();
        use_side_effect(move || {
            let path = browser_path.read().clone();
            let chain = column_chain.peek();
            let prefix = views::chain_prefix(&chain);
            if let Some(inside) = path.strip_prefix(&prefix[..]) {
                let mut column_path = column_path;
                column_path.set_if_modified(inside.to_vec());
                return;
            }
            let Some((depth, row, inside)) = views::chain_exit(&path, &prefix) else {
                return;
            };
            let chosen = chain.get(depth).and_then(|(items, _)| items.get(row));
            let shown = match chosen {
                Some(item) if item.is_dir => {
                    if !inside.is_empty() {
                        let rows = column_rows.peek().clone();
                        *returning.borrow_mut() = Some((item.path.clone(), inside.to_vec(), rows));
                    }
                    Some((item.path.clone(), Vec::new()))
                }
                Some(item) if inside.is_empty() => item
                    .path
                    .parent()
                    .map(|folder| (folder.to_path_buf(), vec![item.path.clone()])),
                _ => None,
            };
            if let Some((folder, paths)) = shown {
                browsing.borrow_mut().insert(folder.clone());
                files.select_in(folder, paths);
            }
        });
        use_side_effect(move || {
            items.read();
            if *listing_pending.read() {
                return;
            }
            let current = history.peek().current().as_local().map(Path::to_path_buf);
            let back = returned
                .borrow_mut()
                .take_if(|(folder, ..)| current.as_ref() == Some(folder));
            if let Some((_, path, rows)) = back {
                let listing = (*sort_order.peek(), *show_hidden.peek());
                let (mut chosen, mut column_path, mut column_rows) =
                    (column_chosen, column_path, column_rows);
                chosen.set(views::column_items(&items.peek(), &path, listing));
                column_path.set(path);
                column_rows.set(rows);
            }
        });
        // shortcut: the Trash is purged when a window opens or a setting changes; a Fushi left open for days waits for that.
        // Finder's «Remove items from the Trash after 30 days», by the Trash spec's DeletionDate as GNOME's old-files-age.
        let purged_trash = sidebar::place_of(&places, PlaceKind::Trash);
        use_side_effect(move || {
            let month_ago = std::time::SystemTime::now()
                .checked_sub(std::time::Duration::from_secs(30 * 24 * 60 * 60));
            if let (true, Some(files), Some(month_ago)) = (
                preferences.read().remove_old_trash_items && !EMPTYING.load(Ordering::Relaxed),
                purged_trash.clone(),
                month_ago,
            ) {
                std::thread::spawn(move || trash::purge_trash(&files, month_ago));
            }
        });
        let open_with = use_task(
            open_with_target(&items.read(), &selection.read()),
            None,
            |path| path.map(|path| (path.clone(), platform::open_with_apps(&path))),
        );
        // File ▸ Print: the desktop's print dialog for each document, started from an effect as the chooser is.
        let printing = use_state(Vec::<PathBuf>::new);
        use_side_effect(move || {
            for path in printing.read().clone() {
                let title = platform::display_name(&path);
                spawn(bk::portal::print_file(path, title));
            }
        });
        // Open With ▸ Other…: a menu action runs outside the window's tasks, so an effect starts the chooser.
        let choosing_app = use_state(|| None::<PathBuf>);
        let chooser = bk::platform::WindowControls::get();
        use_side_effect(move || {
            if let Some(path) = choosing_app.read().clone() {
                spawn(platform::open_with_other(path, chooser.clone()));
            }
        });
        // Fix Alias…: an alert button has no window to present the open panel from, so an effect does it.
        let fixer = bk::platform::WindowControls::get();
        use_side_effect(move || {
            if let Some(alias) = files.fixing.read().clone() {
                let window = fixer.clone();
                spawn(async move {
                    let title = tr!("fix-alias-choose", name = platform::display_name(&alias));
                    let chosen = bk::file_dialog::FileDialog::open()
                        .title(title)
                        .try_present(&window)
                        .await;
                    match chosen {
                        None => files.notice(tr!("no-file-chooser"), ""),
                        Some(chosen) => {
                            if let Some(target) = chosen.into_iter().next() {
                                let _ = ops::relink(&alias, &target);
                            }
                        }
                    }
                });
            }
        });
        let open_window = use_open_window();
        // The desktop only ever shows ~/Desktop: a place chosen from its menus opens a window, as Finder's.
        use_side_effect({
            let (open_window, start) = (open_window.clone(), start.clone());
            move || {
                let mut history = history;
                let current = history.read().current().clone();
                if desktop && current != start {
                    history.set(History::new(start.clone()));
                    let mut reveal = files.reveal;
                    let select = reveal
                        .write()
                        .take()
                        .map_or_else(Vec::new, |reveal| reveal.paths);
                    open_window.open_value(Open::at(current, select));
                }
            }
        });
        // A drop on this window's tab goes into its folder; folders dropped on its tab bar's «+» open in new tabs.
        let tab_opener = open_window.clone();
        bk::app::use_tab_drop(move |(paths, new_tab): (Vec<PathBuf>, bool)| {
            let current = files.current();
            match new_tab {
                true => paths
                    .into_iter()
                    .filter(|path| path.is_dir())
                    .for_each(|folder| open_folder(&tab_opener, Location::Local(folder), true)),
                false if is_folder(&current) => files.drop_into(paths, current),
                false => {}
            }
        });
        let rename_shown = use_state(|| false);
        let rename_items = use_state(Vec::<PathBuf>::new);
        let go_to_recents = use_app_storage("go_to_folder", Vec::<PathBuf>::new());
        let go_to_folder = Callback::new({
            let (home, go_to_window) = (home.clone(), open_window.clone());
            move |(target, typed): (PathBuf, String)| match go_to::destination(&target) {
                Some((folder, select)) => {
                    let mut recents = go_to_recents;
                    let mut kept = recents.peek().clone();
                    kept.retain(|known| *known != target);
                    kept.insert(0, target);
                    kept.truncate(RECENT_FOLDERS_KEPT);
                    recents.set(kept);
                    // The desktop only ever shows ~/Desktop: with no window in front, Finder opens one.
                    match desktop {
                        true => go_to_window.open_value(Open::at(Location::Local(folder), select)),
                        false => files.select_in(folder, select),
                    }
                }
                None => files.notice(
                    tr!("folder-not-found", name = go_to::shown_name(&typed, &home)),
                    "",
                ),
            }
        });
        let connect_shown = use_state(|| server_start.is_some());
        let connect_address = use_state(String::new);
        let connecting = use_state(|| server_start);
        let dismiss = use_dismiss_window();
        let (quick_look_key, quick_look_steps) = quick_look::use_steps();
        let panels_open = panels::use_open_panels();
        // Space and File ▸ Quick Look open the shared panel on the selection, or close it.
        let toggle_quick_look = std::rc::Rc::new({
            let (open_window, dismiss) = (open_window.clone(), dismiss.clone());
            move || {
                if quick_look::is_open() {
                    dismiss.dismiss_id(quick_look::ID);
                } else if !files.selected().is_empty() {
                    quick_look::show(&open_window, quick_look_key, files.selected());
                }
            }
        });
        use_side_effect(move || {
            selection.read();
            items.read();
            quick_look::follow(quick_look_key, files.selected());
        });
        let agent = {
            let open_window = open_window.clone();
            move |command: Command| match command {
                Command::View(view) => {
                    let mut mode = mode;
                    mode.set(view);
                }
                Command::Tab(folder) => open_folder(&open_window, Location::Local(folder), true),
                Command::Reveal(folder, paths) => files.select_in(folder, paths),
                Command::Open(paths, app) => {
                    for path in paths {
                        match &app {
                            Some(app) => {
                                let _ = platform::open_with(&path, app);
                            }
                            None => platform::open(&path),
                        }
                    }
                }
                Command::Restyle(paths) => icons::restyle(&paths),
                Command::EmptyTrash => {
                    files.alert(Prompt::EmptyTrash(all_trashes(&volumes.peek())))
                }
            }
        };
        // What the window's operations on threads finish comes back here, on the window's thread.
        use_side_effect({
            let open_window = open_window.clone();
            move || {
                woken.read();
                for done in finished_for(window) {
                    match done {
                        Finished::Agent(command) => agent(command),
                        done => files.take(done, &open_window),
                    }
                }
            }
        });
        let window_status = bk::platform::WindowControls::get().status;
        use_side_effect(move || {
            if desktop {
                return;
            }
            let location = match &*files.column.read() {
                Some((folder, _)) => folder.to_string_lossy().into_owned(),
                None => {
                    let history = history.read();
                    let current = history.current();
                    current
                        .as_local()
                        .map(|path| path.to_string_lossy().into_owned())
                        .unwrap_or_else(|| current.to_uri())
                }
            };
            selection.read();
            items.read();
            crate::tools::windows::publish(
                window,
                Shown {
                    location,
                    view: *mode.read(),
                    selection: files.selected(),
                    activated: window_status.read().activated,
                },
            );
        });
        // A share whose account is removed or whose password expired goes with no change in its folder: the window leaves
        // it as it leaves an ejected volume.
        let shares = use_hook(|| Rc::new(RefCell::new(Vec::<PathBuf>::new())));
        use_side_effect(move || {
            let now: Vec<PathBuf> = (volumes.read().iter())
                .filter_map(|volume| volume.path.clone())
                .filter(|path| platform::is_share(path))
                .collect();
            let current = files.current();
            let gone = |share: &PathBuf| !now.contains(share) && current.starts_with(share);
            if shares.borrow().iter().any(gone) {
                files.select_in(self::home(), Vec::new());
            }
            shares.replace(now);
        });
        // The inspector follows the selection the user changes, or the folder when nothing is selected.
        use_side_effect(move || {
            selection.read();
            files.column.read();
            let (selected, current) = (files.selected(), files.current());
            info::inspect(match selected.is_empty() && is_folder(&current) {
                true => vec![current],
                false => selected,
            });
        });
        // The panel's arrow keys step through the window's items, and the panel follows.
        use_side_effect(move || {
            let (serial, by) = *quick_look_steps.read();
            let mut selection = selection;
            let last = items.peek().len().saturating_sub(1);
            let at = selection.peek().last().copied().filter(|_| serial > 0);
            if let Some(at) = at {
                selection.set(vec![at.saturating_add_signed(by).min(last)]);
            }
        });
        // A second `fushi <path>`, FileManager1 and `Application.Open` hand their files over through BK's `launch`; the
        // desktop takes none, so they open a window.
        use_hook(|| {
            if let Some(instance) = crate::INSTANCE.get().filter(|_| !desktop) {
                instance.listen();
            }
        });
        let opener = open_window.clone();
        let opened = move |url: OpenedUrl| {
            if let Some(request) = ShowRequest::from_opened(url) {
                files.show(request, &opener);
            }
        };
        let trash_folder = sidebar::place_of(&places, PlaceKind::Trash);
        let in_trash = trash_folder.as_deref() == history.read().current().as_local();

        let menu_places = places.clone();
        let menu_home = home.clone();
        let menu_trash = trash_folder.clone();
        let folder_opener = open_window.clone();
        let open_rows = move |rows: Vec<usize>| {
            for item in folder::chosen(&items.peek(), &rows) {
                if *history.peek().current() == Location::AllTags {
                    let mut history = history;
                    history.write().push(Location::Tag(item.name.clone()));
                } else if views::is_folder(&item) {
                    let mut history = history;
                    let target = item.path.to_string_lossy().into_owned();
                    match (item.path.is_absolute(), Location::parse(&target)) {
                        // The desktop opens a window for each folder.
                        (true, _) if desktop => {
                            open_folder(&folder_opener, Location::Local(item.path.clone()), false)
                        }
                        (true, _) => history.write().push(Location::Local(item.path.clone())),
                        (false, Some(location)) if location.on_device().is_some() => {
                            history.write().push(location)
                        }
                        (false, Some(location @ (Location::Local(_) | Location::Network))) => {
                            history.write().push(location)
                        }
                        // A place on the network mounts through Connect to Server, which then opens its folder.
                        (false, _) => {
                            let (mut uri, mut shown) = (connecting, connect_shown);
                            uri.set(Some(target));
                            shown.set(true);
                        }
                    }
                } else if let Some(on_device) = crate::location::device_item(&item.path) {
                    files.open_from_device(on_device);
                } else if ops::expandable(&item.path) {
                    files.expand(&item.path);
                } else if is_saved_search(&item.path) {
                    open_saved_search(&item.path);
                } else {
                    platform::open(&item.path);
                }
            }
        };
        // Finder's Command-double-click opens each folder in a tab or a window of its own; ⌘↓ and a spring-load reach
        // here too with ⌘ held, but no click just before, and open in place.
        let row_open = open_rows.clone();
        let row_opener = open_window.clone();
        let pressed_at = use_hook(|| Rc::new(Cell::new(None::<std::time::Instant>)));
        // The folder a file drag found the window on, and whether the drag dropped here: a drag that leaves or is
        // cancelled takes the window back from the folders it spring-loaded, as Finder's.
        let drag_origin = use_hook(|| Rc::new(RefCell::new(None::<Location>)));
        let dropped_here = use_hook(|| Rc::new(Cell::new(false)));
        let last_press = pressed_at.clone();
        let closer = dismiss.clone();
        let double_click = move |mut rows: Vec<usize>| {
            // A click already opened or closed the stack: only File ▸ Open opens its files.
            rows.retain(|&index| {
                let items = items.peek();
                items.get(index).is_some_and(|item| item.stack.is_empty())
            });
            let held = bk::platform::modifier_flags();
            let command = held.contains(Modifiers::CONTROL);
            let since_press = last_press.get().map(|at| at.elapsed());
            let shows_toolbar = *toolbar_shown.peek() && !desktop;
            if !opens_apart(command, since_press, shows_toolbar) {
                // Folders open in place here, so the window goes once a file opens from it.
                let file = rows.iter().any(|index| {
                    items
                        .peek()
                        .get(*index)
                        .is_some_and(|item| !item.is_dir || platform::is_package(&item.path))
                });
                row_open(rows);
                if file && closes_origin(held.contains(Modifiers::ALT), command, since_press) {
                    // shortcut: a fixed wait covers the activation token's round trip and the launch on Linux, where
                    // closing the last window ends Fushi; wait on the launch itself if a slow compositor misses it.
                    let closer = closer.clone();
                    bk::platform::Timers::get().after(CLOSE_AFTER_OPEN, move || closer.dismiss());
                }
                return;
            }
            let folder = |index: &usize| {
                items
                    .peek()
                    .get(*index)
                    .filter(|item| {
                        item.is_dir && item.path.is_absolute() && !platform::is_package(&item.path)
                    })
                    .map(|item| item.path.clone())
            };
            let (folders, rest): (Vec<usize>, Vec<usize>) =
                rows.into_iter().partition(|index| folder(index).is_some());
            let tabbed = preferences.peek().open_folders_in_tabs && shows_toolbar;
            for path in folders.iter().filter_map(folder) {
                open_folder(&row_opener, Location::Local(path), tabbed);
            }
            row_open(rest);
        };
        let menu_quick_look = toggle_quick_look.clone();
        let place_opener = open_window.clone();
        let settings_opener = open_window.clone();
        let space_opener = open_window.clone();
        let handle = std::rc::Rc::new(move |id: &str| {
            let (mut history, mut mode, mut selection) = (history, mode, selection);
            let (mut sidebar_shown, mut path_bar_shown, mut status_bar_shown) =
                (sidebar_shown, path_bar_shown, status_bar_shown);
            let mut toolbar_shown = toolbar_shown;
            let go = move |path: Option<PathBuf>| {
                if let Some(path) = path {
                    let mut history = history;
                    history.write().push(Location::Local(path));
                }
            };
            let place = |kind| sidebar::place_of(&menu_places, kind);
            match id {
                _ if id == CUSTOMIZE_TOOLBAR.id => bk::titlebar::run_customization_palette(),
                _ if id == SPLIT_VIEW.id => {
                    if preferences.peek().split_view && !desktop {
                        let (mut shown, mut focus) = (split_shown_here, focus);
                        let swaps = focus.write().toggled(&mut shown.write());
                        if swaps {
                            trade();
                        }
                    }
                }
                _ if id == PANEL_FOCUS_LEFT.id => activate(PaneId::A),
                _ if id == PANEL_FOCUS_RIGHT.id => activate(PaneId::B),
                _ if id == PANEL_COPY.id || id == PANEL_MOVE.id => {
                    let other = other_history
                        .peek()
                        .current()
                        .as_local()
                        .map(Path::to_path_buf);
                    if let Some(folder) = other {
                        files.transfer_to(files.selected(), folder, id == PANEL_MOVE.id, false);
                    }
                }
                _ if id == PANEL_OPEN.id => {
                    if let Some(folder) = files.selected().into_iter().find(|path| path.is_dir()) {
                        let mut other = other_history;
                        other.write().push(Location::Local(folder));
                    }
                }
                _ if id == PANEL_SYNC.id => {
                    let here = history.peek().current().clone();
                    let mut other = other_history;
                    other.write().push(here);
                }
                _ if id == AS_ICONS.id => mode.set(ViewMode::Icons),
                _ if id == AS_LIST.id => mode.set(ViewMode::List),
                _ if id == AS_COLUMNS.id => mode.set(ViewMode::Columns),
                _ if id == AS_GALLERY.id => mode.set(ViewMode::Gallery),
                _ if id.starts_with(desktop::STACK) => {
                    let (mut open, mut selection) = (open_stacks, selection);
                    let tile = PathBuf::from(id);
                    let opens = !open.peek().contains(&tile);
                    let tiles = match bk::platform::modifier_flags().contains(Modifiers::ALT) {
                        true => items
                            .peek()
                            .iter()
                            .filter(|item| !item.stack.is_empty())
                            .map(|item| item.path.clone())
                            .collect(),
                        false => vec![tile],
                    };
                    // Its files come and go after the tile, so a chosen index would name another item.
                    selection.set(Vec::new());
                    let mut open = open.write();
                    match opens {
                        true => open.extend(tiles),
                        false => open.retain(|path| !tiles.contains(path)),
                    }
                }
                _ if desktop
                    && (id == USE_GROUPS.id
                        || id == toolbar::GROUP_NONE
                        || desktop::STACK_KEYS
                            .iter()
                            .flatten()
                            .any(|key| key.0.id == id)) =>
                {
                    let mut view_settings = view_settings;
                    let mut options = *view_settings.peek();
                    options.stacks = desktop::stacks_after(id, options.stacks);
                    view_settings.set(options);
                }
                _ if id == USE_GROUPS.id
                    || id == GROUP_BY_KIND.id
                    || id == GROUP_BY_TAGS.id
                    || id == toolbar::GROUP_NONE =>
                {
                    let mut grouping = grouping;
                    let by = match id {
                        _ if id == GROUP_BY_KIND.id => Some(views::GroupBy::Kind),
                        _ if id == GROUP_BY_TAGS.id => Some(views::GroupBy::Tags),
                        _ if id == toolbar::GROUP_NONE => None,
                        _ => grouping.peek().xor(Some(views::GroupBy::Kind)),
                    };
                    grouping.set(by);
                }
                _ if id == SORT_BY_NONE.id || id == SNAP_TO_GRID.id => {
                    let (mut arrangement, mut snaps_to_grid) = (arrangement, snaps_to_grid);
                    arrangement.set(None);
                    snaps_to_grid.set(id == SNAP_TO_GRID.id);
                }
                _ if id == CLEAN_UP.id
                    || id == CLEAN_UP_SELECTION.id
                    || views::is_clean_up_by(id) =>
                {
                    let folder = history.peek().current().clone();
                    let mut folder_positions = folder_positions;
                    let stored = folder_positions.peek().get(&folder).cloned();
                    let listed = items.peek();
                    let (pitch, columns) = views::icon_grid(
                        *icon_size.peek(),
                        *view_settings.peek(),
                        content_size.peek().0 - *covered.peek(),
                    );
                    let cleaned: Vec<usize> = match id == CLEAN_UP.id {
                        true => (0..listed.len()).collect(),
                        false => selection.peek().clone(),
                    };
                    let arranged = match views::is_clean_up_by(id) {
                        false => {
                            views::clean_up(&listed, &stored.unwrap_or_default(), &cleaned, pitch)
                        }
                        true if desktop => {
                            let rows = desktop::rows(*content_size.peek(), pitch);
                            Some(desktop::clean_up_by(
                                &views::sorted_names(id, &listed),
                                rows,
                            ))
                        }
                        true => Some(views::clean_up_by(id, &listed, columns)),
                    };
                    if let Some(arranged) = arranged {
                        folder_positions
                            .write()
                            .entry(folder)
                            .or_default()
                            .extend(arranged);
                    }
                }
                _ if views::sort_for(id).is_some() => {
                    let mut sorted = match *mode.peek() {
                        ViewMode::Icons => arrangement,
                        _ => sort_order,
                    };
                    sorted.set(views::sort_for(id));
                }
                // The split view slides its sidebar only inside an animation.
                _ if id == TOGGLE_SIDEBAR.id => {
                    with_animation(Animation::default(), || sidebar_shown.toggle())
                }
                _ if id == TOGGLE_PREVIEW.id => match *mode.peek() {
                    ViewMode::Gallery => {
                        let mut view_settings = view_settings;
                        let mut options = *view_settings.peek();
                        options.gallery_preview = !options.gallery_preview;
                        view_settings.set(options);
                    }
                    _ => {
                        let mut preview_shown = preview_shown;
                        preview_shown.toggle();
                    }
                },
                _ if id == TOGGLE_PATH_BAR.id => path_bar_shown.toggle(),
                _ if id == TOGGLE_STATUS_BAR.id => status_bar_shown.toggle(),
                _ if id == TOGGLE_TOOLBAR.id => {
                    with_animation(Animation::default(), || toolbar_shown.toggle())
                }
                // The desktop has no search field, so Finder searches in a window of its own.
                _ if desktop && [SEARCH.id, SEARCH_BY_NAME.id].contains(&id) => open_window
                    .open_value(Open {
                        searching: true,
                        ..Open::at(history.peek().current().clone(), Vec::new())
                    }),
                _ if id == SEARCH.id => {
                    let mut presented = search_presented;
                    presented.set(true);
                }
                // Search by Name starts a search with a Name row.
                _ if id == SEARCH_BY_NAME.id => {
                    let (mut presented, mut rows) = (search_presented, criteria);
                    presented.set(true);
                    bars::add_criterion(criteria, None);
                    if let Some(row) = rows.write().last_mut() {
                        row.attribute = search::Attribute::Name;
                    }
                }
                // New Smart Folder opens a window of its own on a search over the whole computer with a Kind row,
                // titled «Nueva carpeta inteligente» until something is typed, as Finder's.
                _ if id == NEW_SMART_FOLDER.id => open_window.open_value(Open {
                    smart_folder: true,
                    ..Open::at(history.read().current().clone(), Vec::new())
                }),
                _ if id == BACK.id => history.write().back(),
                _ if id == FORWARD.id => history.write().forward(),
                _ if id == ENCLOSING_FOLDER.id => {
                    // Column view's target is its last choice, the window's folder with none: ⌘↑ chooses one column to
                    // the left, as Finder's browser, whose columns stay (column-view.md "Selecting a folder vs a file").
                    let columns = *mode.peek() == ViewMode::Columns;
                    let path = column_path.peek().clone();
                    if let Some((_, rest)) = path.split_last().filter(|_| columns) {
                        let (mut column_path, mut column_rows) = (column_path, column_rows);
                        column_rows.set(rest.last().copied().into_iter().collect());
                        column_path.set(rest.to_vec());
                        return;
                    }
                    let here = history.read().current().clone();
                    let here = match enclosing(&here, &volumes.peek()) {
                        Some(parent @ Location::Local(_)) if columns => parent,
                        _ => here,
                    };
                    match enclosing_choosing(&here, &volumes.peek()) {
                        Some((Location::Local(parent), chosen)) => files.select_in(parent, chosen),
                        Some((parent, _)) => history.write().push(parent),
                        None => {}
                    }
                }
                _ if id == RECENTS.id => history.write().push(Location::Recent),
                _ if id == NETWORK.id => history.write().push(Location::Network),
                _ if id == DOCUMENTS.id => go(place(PlaceKind::Documents)),
                _ if id == DESKTOP.id => go(place(PlaceKind::Desktop)),
                _ if id == DOWNLOADS.id => go(place(PlaceKind::Downloads)),
                _ if id == APPLICATIONS.id && platform::LISTS_APPLICATIONS => {
                    history.write().push(Location::Applications)
                }
                _ if id == APPLICATIONS.id => go(place(PlaceKind::Applications)),
                _ if id == UTILITIES.id => go(platform::utilities()),
                _ if [EJECT.id, EJECT_CONTROL.id, EJECT_OPTION.id].contains(&id) => {
                    let volume = selection.peek().iter().find_map(|&index| {
                        let path = items.peek().get(index)?.path.clone();
                        crate::live::volume_at(&volumes.peek(), &path)
                    });
                    match volume {
                        Some(volume) if id == EJECT.id => files.eject_asking(volume),
                        Some(volume) => files.eject(volume, false, id == EJECT_CONTROL.id),
                        None => {}
                    }
                }
                _ if id == HOME.id => go(Some(menu_home.clone())),
                _ if id == COMPUTER.id => history.write().push(Location::Computer),
                _ if id == SELECT_ALL.id => {
                    let all: Vec<usize> = (0..items.read().len()).collect();
                    // shortcut: column view chooses all of the window's own column, where Finder takes the focused one.
                    if *mode.peek() == ViewMode::Columns && !all.is_empty() {
                        let lead = column_path
                            .peek()
                            .first()
                            .copied()
                            .filter(|lead| *lead < all.len());
                        let (mut rows, mut path) = (column_rows, column_path);
                        rows.set(all.clone());
                        path.set(vec![lead.unwrap_or(0)]);
                    }
                    selection.set(all)
                }
                _ if id == DESELECT_ALL.id => selection.set(Vec::new()),
                _ if id == OPEN.id => open_rows(selection.peek().clone()),
                _ if id == CLEAR_RECENT_FOLDERS => {
                    let mut recent_folders = recent_folders;
                    recent_folders.set(Vec::new());
                    platform::clear_recent_folders();
                }
                _ if id.starts_with(RECENT_FOLDER) => {
                    let folder = id[RECENT_FOLDER.len()..]
                        .parse::<usize>()
                        .ok()
                        .and_then(|index| recent_folders.peek().get(index).cloned());
                    go(folder);
                }
                _ if id == NEW_FOLDER.id => files.new_folder(),
                _ if id == NEW_FOLDER_WITH_SELECTION.id => files.new_folder_with_selection(),
                _ if id == RENAME.id && files.selected().len() > 1 => {
                    let (mut items, mut shown) = (rename_items, rename_shown);
                    items.set(files.selected());
                    shown.set(true);
                }
                _ if id == RENAME.id => files.start_renaming(),
                _ if id == DUPLICATE.id => files.duplicate(false),
                _ if id == DUPLICATE_EXACTLY.id => files.duplicate(true),
                _ if id == MAKE_ALIAS.id => files.make_alias(),
                _ if id == SHOW_ORIGINAL.id => files.show_original(),
                _ if id == views::ROTATE_LEFT || id == views::ROTATE_RIGHT => {
                    files.rotate(id == views::ROTATE_RIGHT)
                }
                _ if id == views::CHANGE_WALLPAPER => platform::open_wallpaper_settings(),
                _ if id == views::EDIT_WIDGETS => platform::edit_widgets(),
                _ if id == views::SET_DESKTOP_PICTURE => {
                    if let [picture] = files.selected().as_slice() {
                        bk::prelude::spawn_global(bk::portal::set_desktop_image(picture.clone()));
                    }
                }
                _ if id.starts_with(views::QUICK_ACTION) => {
                    files.run_quick_action(id[views::QUICK_ACTION.len()..].to_owned());
                }
                _ if id == COPY.id || id == COPY_AS_LINK.id => {
                    let selected = files.selected();
                    match id == COPY.id {
                        true => Pasteboard::general().copy(&selected),
                        false => Pasteboard::general().copy(&links(&selected)),
                    };
                    let mut revision = files.revision;
                    *revision.write() += 1;
                }
                _ if id == CLEAR_TAGS => files.clear_tags(),
                _ if TAG_DOTS.contains(&id) => {
                    if let Some(index) = TAG_DOTS.iter().position(|dot| *dot == id) {
                        // A dot applies the favorite tag in its place; a tag it adds is recently used.
                        let (name, _) = tags::favorite(index);
                        if files.toggle_tag(&files.selected(), &name) {
                            let mut recent_tags = recent_tags;
                            recent_tags.set(preferences.peek().recent_with(&name));
                        }
                    }
                }
                _ if id == PRINT.id => {
                    let mut printing = printing;
                    printing.set(
                        files
                            .selected()
                            .into_iter()
                            .filter(|path| !path.is_dir())
                            .collect(),
                    );
                }
                _ if id == ADD_TO_SIDEBAR.id => {
                    if let Err(error) = sidebar::add_favorites(&files.selected()) {
                        files.notice(tr!("operation-failed"), error.to_string());
                    }
                }
                _ if id == ADD_TO_DOCK.id => platform::add_to_dock(
                    files
                        .selected()
                        .into_iter()
                        .filter(|path| path.is_dir())
                        .collect(),
                ),
                _ if id == EDIT_TAGS.id && !files.selected().is_empty() => {
                    let prefs = preferences.peek();
                    let color = |name: &String| {
                        let entry = prefs.tags.iter().find(|tag| tag.name == *name);
                        (name.clone(), entry.and_then(|tag| tag.color))
                    };
                    // The toolbar's button, else the item: File ▸ Tags… and the overflow menu have no frame.
                    let anchor = match *tags_anchor.peek() {
                        area if area.width() > 0.0 => area,
                        _ => item_frame.get(),
                    };
                    let mut editing_tags = editing_tags;
                    editing_tags.set(Some(edit_tags::Request {
                        paths: files.selected(),
                        favorites: prefs.favorite_tags.iter().map(color).collect(),
                        all: prefs.tags.iter().map(|tag| color(&tag.name)).collect(),
                        anchor,
                    }));
                }
                _ if id == SHARE.id => {
                    let mut sharing = sharing;
                    sharing.set(true);
                }
                _ if id == toolbar::SHARE_MAIL => {
                    let mut mailing = mailing;
                    mailing.set(files.selected());
                }
                _ if id == CUSTOMIZE_FOLDER.id => {
                    if let [folder] = &files.selected()[..] {
                        let mut customizing = customizing;
                        customizing.set(Some(customize::Request {
                            folder: folder.clone(),
                            color_tags: tags::COLORS
                                .map(|color| preferences.peek().color_tag_name(color))
                                .to_vec(),
                            plain_tags: preferences
                                .peek()
                                .tags
                                .iter()
                                .filter(|tag| tag.color.is_none())
                                .map(|tag| tag.name.clone())
                                .collect(),
                            forward: customize_forward,
                            anchor: item_frame.get(),
                        }));
                    }
                }
                _ if id == COPY_PATHNAME.id => {
                    let selected = files.selected();
                    let paths = match selected.is_empty() {
                        true => vec![files.current()],
                        false => selected,
                    };
                    let quoted = preferences.peek().copy_pathname_quoted;
                    Pasteboard::general().copy(&pathnames(&paths, quoted));
                    let mut revision = files.revision;
                    *revision.write() += 1;
                }
                _ if id == PASTE.id => files.paste(false, false),
                _ if id == MOVE_ITEM_HERE.id => files.paste(true, false),
                _ if id == MOVE_TO_TRASH.id && menu_trash.as_ref() == Some(&files.current()) => {
                    files.put_back()
                }
                _ if id == MOVE_TO_TRASH.id => files.move_to_trash(),
                _ if id == EMPTY_TRASH_NOW.id => {
                    if menu_trash.is_some() {
                        files.empty_trash(all_trashes(&volumes.peek()));
                    }
                }
                _ if id == EMPTY_TRASH.id => {
                    if menu_trash.is_some() {
                        let trashes = all_trashes(&volumes.peek());
                        if preferences.peek().warn_before_emptying_trash {
                            files.alert(Prompt::EmptyTrash(trashes));
                        } else {
                            files.empty_trash(trashes);
                        }
                    }
                }
                _ if id == GET_INFO.id => files.get_info(&open_window),
                _ if id == SHOW_CLIPBOARD.id => open_window.open_value(clipboard::Clipboard),
                _ if id == SHOW_PROGRESS_WINDOW.id => match panels::is_open(PROGRESS_ID) {
                    true => dismiss.dismiss_id(PROGRESS_ID),
                    false => open_window.open_value(Progress),
                },
                _ if id == SHOW_INSPECTOR.id => match info::inspector_open() {
                    true => dismiss.dismiss_id(info::INSPECTOR_ID),
                    false => open_window.open_value(Inspector),
                },
                _ if id == SHOW_VIEW_OPTIONS.id => match panels::is_open(view_options::ID) {
                    true => dismiss.dismiss_id(view_options::ID),
                    false => open_window.open_value(ViewOptions),
                },
                _ if id == SHOW_PREVIEW_OPTIONS.id => match panels::is_open(preview_options::ID) {
                    true => dismiss.dismiss_id(preview_options::ID),
                    false => open_window.open_value(PreviewOptions),
                },
                _ if id == GO_TO_FOLDER.id => {
                    if !panels::is_open(go_to::ID) {
                        open_window.open_value(go_to::GoToFolder {
                            current: files.current(),
                            go: go_to_folder.clone(),
                        });
                    }
                }
                _ if id == CONNECT_TO_SERVER.id => {
                    let (mut address, mut busy, mut shown) =
                        (connect_address, connecting, connect_shown);
                    address.set(String::new());
                    busy.set(None);
                    shown.set(true);
                }
                _ if id == QUICK_LOOK.id => menu_quick_look(),
                _ if id == SLIDESHOW.id => {
                    let selected = files.selected();
                    if !selected.is_empty() {
                        quick_look::slideshow(&open_window, quick_look_key, selected);
                    }
                }
                _ if id == COMPRESS.id => files.compress(),
                _ if id == RESUME_COPY.id => {
                    let copy = files.selected().first().and_then(|path| resume::take(path));
                    if let Some(copy) = copy {
                        files.resume_copy(copy);
                    }
                }
                _ if id == GET_SUMMARY_INFO.id => {
                    let selected = files.selected();
                    if !selected.is_empty() {
                        open_window.open_value(Summary(selected));
                    }
                }
                _ if id == SHOW_PACKAGE_CONTENTS.id => {
                    let package = files
                        .selected()
                        .into_iter()
                        .find(|path| platform::is_package(path));
                    if let Some(package) = package {
                        history.write().push(Location::Local(package));
                    }
                }
                _ if id == OPEN_IN_NEW_WINDOW.id => files.open_in_windows(&open_window, false),
                _ if id == OPEN_IN_NEW_TAB.id => {
                    files.open_in_windows(&open_window, preferences.peek().open_folders_in_tabs)
                }
                _ if id == OPEN_AND_CLOSE.id => {
                    files.open_in_windows(&open_window, false);
                    dismiss.dismiss();
                }
                _ if id == CLOSE_ALL.id => {
                    for scene in [MAIN_WINDOW, FOLDER_WINDOW] {
                        dismiss.dismiss_id(scene);
                    }
                }
                // Holding Option on Enclosing Folder leaves this window for one on the parent (feature-catalogue.md, not measured).
                _ if id == ENCLOSING_FOLDER_ALONE.id => {
                    let current = files.current();
                    if let Some(parent) = current.parent().filter(|_| is_folder(&current)) {
                        open_window.open_value(Open::at(
                            Location::Local(parent.to_path_buf()),
                            vec![current.clone()],
                        ));
                        dismiss.dismiss();
                    }
                }
                _ if id == ENCLOSING_FOLDER_NEW_WINDOW.id => {
                    let current = files.current();
                    if let Some(parent) = current.parent().filter(|_| is_folder(&current)) {
                        open_window.open_value(Open::at(
                            Location::Local(parent.to_path_buf()),
                            vec![current.clone()],
                        ));
                    }
                }
                _ if id == DELETE_IMMEDIATELY.id => {
                    let selected = files.selected();
                    if !selected.is_empty() {
                        files.alert(Prompt::DeleteImmediately(selected));
                    }
                }
                _ if id == PASTE_EXACTLY.id => files.paste(false, true),
                _ if id.starts_with(OPEN_WITH_APP) => {
                    let app = id[OPEN_WITH_APP.len()..]
                        .parse::<usize>()
                        .ok()
                        .and_then(|index| {
                            open_with
                                .peek()
                                .as_ref()
                                .and_then(|(_, apps)| apps.get(index).cloned())
                        });
                    if let Some(app) = app {
                        files.open_with(&app);
                    }
                }
                _ if id == OPEN_WITH_OTHER => {
                    if let Some((path, _)) = open_with.peek().clone() {
                        let mut choosing_app = choosing_app;
                        choosing_app.set(Some(path));
                    }
                }
                _ if id == UNDO.id => files.revert(true),
                _ if id == REDO.id => files.revert(false),
                _ => {}
            }
        });
        let menu_handle = handle.clone();
        let key_handle = handle.clone();
        // Customize Folder's «+» menu asks its window for these from the popover.
        let forwarded = handle.clone();
        use_side_effect(move || {
            let Some(id) = customize_forward.read().clone() else {
                return;
            };
            let mut customize_forward = customize_forward;
            customize_forward.set(None);
            match id == customize::EDIT_ALL_TAGS {
                true => crate::settings::show_tags(&settings_opener),
                false => forwarded(&id),
            }
        });
        use_menu_action(move |id| menu_handle(id));
        let on_action = Callback::new(move |id: String| handle(&id));
        // File ▸ Share… arrives from the menu bar, outside Freya: the menu opens from here, under the toolbar's Share.
        use_side_effect({
            let on_action = on_action.clone();
            move || {
                let mut sharing = sharing;
                if !*sharing.read() {
                    return;
                }
                sharing.set(false);
                let chosen = folder::chosen(&items.peek(), &selection.peek());
                let anchor = match *share_anchor.peek() {
                    area if area.width() > 0.0 => area,
                    _ => {
                        let at = share_pressed.get();
                        Area::new((at.x as f32, at.y as f32).into(), (1.0, 1.0).into())
                    }
                };
                bk::menu::pop_up_centered(toolbar::share_items(&chosen), anchor, on_action.clone());
            }
        });
        let has_selection = !selection.read().is_empty();
        use_menu_enabled(BACK.id, history.read().can_go_back());
        use_menu_enabled(FORWARD.id, history.read().can_go_forward());
        let real_folder = is_folder(&current);
        use_menu_enabled(
            ENCLOSING_FOLDER.id,
            real_folder && enclosing(&location, &volumes.read()).is_some(),
        );
        use_menu_enabled(OPEN.id, has_selection);
        use_menu_enabled(OPEN_IN_NEW_TAB.id, has_selection);
        // Finder's Control alternate of Open follows the tabs setting (finder-menus.md §2, FV7/FV17).
        use_menu_label(
            OPEN_IN_NEW_TAB.id,
            match preferences.read().open_folders_in_tabs {
                true => tr!("open-in-new-tab"),
                false => tr!("open-in-new-window"),
            },
        );
        use_menu_enabled(QUICK_LOOK.id, has_selection);
        use_menu_enabled(SLIDESHOW.id, has_selection);
        use_menu_enabled(SHARE.id, has_selection);
        use_menu_enabled(SELECT_ALL.id, !items.read().is_empty());
        use_menu_enabled(DESELECT_ALL.id, !selection.read().is_empty());
        use_menu_enabled(
            APPLICATIONS.id,
            platform::LISTS_APPLICATIONS
                || sidebar::place_of(&places, PlaceKind::Applications).is_some(),
        );
        use_menu_enabled(UTILITIES.id, platform::utilities().is_some());
        use_submenu_items(RECENT_FOLDERS, recent_folder_items(&recent_folders.read()));
        let selected = folder::chosen(&items.read(), &selection.read());
        // The path bar runs on to the one chosen item; in column view, through every chosen column (column-view.md).
        let trail: Vec<PathBuf> = match (*mode.read() == ViewMode::Columns, &selected[..]) {
            (true, _) => {
                let mut chosen = column_chosen.read().clone();
                if column_rows.read().len() > 1 {
                    chosen.pop();
                }
                chosen
            }
            (false, [item]) => vec![item.path.clone()],
            _ => Vec::new(),
        };
        let ejectable = selected
            .iter()
            .find_map(|item| crate::live::volume_at(&volumes.read(), &item.path));
        for id in [EJECT.id, EJECT_CONTROL.id, EJECT_OPTION.id] {
            use_menu_enabled(id, ejectable.is_some());
        }
        let (eject_label, only_label, all_label) = match &ejectable {
            Some(volume) => (
                tr!("eject-volume", name = volume.name.clone()),
                tr!("eject-only", name = volume.name.clone()),
                tr!("eject-all").to_owned(),
            ),
            None => (
                tr!("eject").to_owned(),
                tr!("eject").to_owned(),
                tr!("eject").to_owned(),
            ),
        };
        use_menu_label(EJECT.id, eject_label);
        use_menu_label(EJECT_CONTROL.id, only_label);
        use_menu_label(EJECT_OPTION.id, all_label);
        // Finder names the folder while nothing is selected, and nothing once something is (docs/finder-menus.md, File #23).
        use_menu_label(
            QUICK_LOOK.id,
            match has_selection {
                true => tr!("quick-look").to_owned(),
                false => tr!("quick-look-item", name = platform::display_name(&current)),
            },
        );
        use_menu_label(
            SLIDESHOW.id,
            match &selected[..] {
                [] => tr!("slideshow", name = platform::display_name(&current)),
                [item] => tr!("slideshow", name = item.display.clone()),
                several => tr!("slideshow-items", count = several.len()),
            },
        );
        let first_name = selected
            .first()
            .map_or_else(String::new, |item| item.display.clone());
        // The gallery draws no name field, so a rename that starts there (New Folder) ends at once.
        use_side_effect(move || {
            if *mode.read() == ViewMode::Gallery && files.renaming.read().is_some() {
                let mut renaming = files.renaming;
                renaming.set(None);
            }
        });
        let rename = files.rename();
        let editing = rename.is_some();
        // Fushi only reads an iOS device: nothing on it is created, renamed, tagged or removed.
        let on_device = history.read().current().on_device().is_some();
        let writable = has_selection && !in_trash && !on_device;
        use_menu_enabled(NEW_FOLDER.id, real_folder && !in_trash);
        use_menu_enabled(NEW_FOLDER_WITH_SELECTION.id, writable && real_folder);
        let device_root = history
            .read()
            .current()
            .on_device()
            .is_some_and(|(_, path)| path == "/");
        use_menu_enabled(
            GET_INFO.id,
            (has_selection || real_folder || device_root) && !(on_device && has_selection),
        );
        let apps: Vec<App> = open_with
            .read()
            .as_ref()
            .filter(|(path, _)| {
                Some(path) == open_with_target(&items.read(), &selection.read()).as_ref()
            })
            .map(|(_, apps)| apps.clone())
            .unwrap_or_default();
        // «Otro…» is there for every file, so Open With is enabled before its apps are listed.
        use_menu_enabled(
            OPEN_WITH,
            open_with_target(&items.read(), &selection.read()).is_some(),
        );
        use_submenu_items(OPEN_WITH, open_with_items(&apps));
        use_menu_label(
            NEW_FOLDER_WITH_SELECTION.id,
            if has_selection {
                tr!(
                    "new-folder-with",
                    count = selected.len(),
                    name = first_name.clone()
                )
            } else {
                tr!("new-folder-with-selection").to_owned()
            },
        );
        // One item renames in place; several open Finder's Rename window, which the gallery also allows.
        let chosen = selection.read().len();
        use_menu_enabled(
            RENAME.id,
            !editing
                && !in_trash
                && !on_device
                && (chosen > 1 || chosen == 1 && *mode.read() != ViewMode::Gallery),
        );
        use_menu_label(
            RENAME.id,
            match chosen {
                0 | 1 => RENAME.title().to_owned(),
                count => tr!("batch-rename-items", count = count),
            },
        );
        use_menu_enabled(DUPLICATE.id, writable);
        use_menu_enabled(DUPLICATE_EXACTLY.id, writable);
        use_menu_enabled(GO_TO_FOLDER.id, true);
        use_menu_enabled(CONNECT_TO_SERVER.id, platform::can_connect());
        use_menu_enabled(COMPRESS.id, writable && real_folder);
        use_menu_enabled(GET_SUMMARY_INFO.id, has_selection);
        use_menu_enabled(SHOW_INSPECTOR.id, true);
        use_menu_label(
            SHOW_INSPECTOR.id,
            match panels_open.read().contains(info::INSPECTOR_ID) {
                true => tr!("hide-inspector"),
                false => tr!("show-inspector"),
            },
        );
        use_menu_enabled(SHOW_VIEW_OPTIONS.id, true);
        use_menu_enabled(SHOW_PREVIEW_OPTIONS.id, preview_on());
        use_menu_label(
            SHOW_VIEW_OPTIONS.id,
            match panels_open.read().contains(view_options::ID) {
                true => tr!("hide-view-options"),
                false => tr!("show-view-options"),
            },
        );
        use_menu_enabled(SHOW_PROGRESS_WINDOW.id, true);
        use_menu_enabled(SHOW_CLIPBOARD.id, true);
        use_menu_label(
            SHOW_PROGRESS_WINDOW.id,
            match panels_open.read().contains(PROGRESS_ID) {
                true => tr!("hide-progress-window"),
                false => tr!("show-progress-window"),
            },
        );
        use_menu_label(
            COMPRESS.id,
            tr!(
                "compress-items",
                count = selected.len(),
                name = first_name.clone()
            ),
        );
        use_menu_enabled(MAKE_ALIAS.id, writable);
        use_menu_enabled(
            SHOW_ORIGINAL.id,
            selected
                .iter()
                .any(|item| !platform::on_share(&item.path) && item.path.is_symlink()),
        );
        use_menu_enabled(
            MOVE_TO_TRASH.id,
            !editing
                && !on_device
                && if in_trash {
                    selected
                        .iter()
                        .any(|item| trash::original_path(&item.path).is_some())
                } else {
                    has_selection
                },
        );
        use_menu_label(
            MOVE_TO_TRASH.id,
            if in_trash {
                tr!("put-back")
            } else {
                tr!("move-to-trash")
            },
        );
        use_menu_enabled(
            EMPTY_TRASH.id,
            trash_folder.is_some()
                && all_trashes(&volumes.read())
                    .iter()
                    .any(|files| trash::has_items(files)),
        );
        use_menu_enabled(COPY.id, has_selection);
        use_menu_enabled(COPY_AS_LINK.id, has_selection);
        // Split View is a Linux extra: its View entries exist only while Settings ▸ General turns it on.
        let split_enabled = preferences.read().split_view;
        let split_shown = split_enabled && *split_shown_here.read();
        use_menu_hidden(SPLIT_VIEW.id, !split_enabled);
        use_menu_hidden(PANEL, !split_enabled);
        use_menu_label(
            SPLIT_VIEW.id,
            match split_shown {
                true => tr!("hide-split-view"),
                false => tr!("show-split-view"),
            },
        );
        use_menu_enabled(PANEL, split_shown);
        let other_folder = other_history
            .read()
            .current()
            .as_local()
            .is_some_and(Path::is_dir);
        use_menu_enabled(PANEL_COPY.id, split_shown && has_selection && other_folder);
        use_menu_enabled(PANEL_MOVE.id, split_shown && writable && other_folder);
        use_menu_enabled(
            PANEL_OPEN.id,
            split_shown && selected.iter().any(|item| item.is_dir),
        );
        // A dot reads "Remove Tag" once every selected item has its tag (N160.1), else "Add" (TG5).
        files.revision.read();
        let selected_paths: Vec<PathBuf> = selected.iter().map(|item| item.path.clone()).collect();
        let one_folder = matches!(&selected_paths[..], [folder] if customize::offered(folder));
        use_menu_hidden(EDIT_TAGS.id, one_folder);
        // Finder's File ▸ Tags… works on any selection.
        use_menu_enabled(EDIT_TAGS.id, !selected_paths.is_empty() && !on_device);
        use_menu_enabled(ADD_TO_SIDEBAR.id, !selected_paths.is_empty() && !on_device);
        // Malaysia's Dock keeps folders; Finder's also keeps files and apps.
        use_menu_enabled(
            ADD_TO_DOCK.id,
            platform::ADDS_TO_DOCK && !on_device && selected.iter().any(|item| item.is_dir),
        );
        // Finder prints documents; a folder has nothing to print.
        use_menu_enabled(PRINT.id, selected.iter().any(|item| !item.is_dir));
        use_menu_hidden(CUSTOMIZE_FOLDER.id, !one_folder);
        use_menu_enabled(CUSTOMIZE_FOLDER.id, one_folder && !in_trash);
        // The dots stand for Settings ▸ Tags' favorites, each with the color its tag has.
        tags::set_favorites({
            let preferences = preferences.read();
            let colors = preferences.tag_colors();
            preferences
                .favorite_tags
                .iter()
                .map(|name| {
                    let color = colors
                        .iter()
                        .find(|(tag, _)| tag == name)
                        .map(|(_, color)| *color);
                    (name.clone(), color)
                })
                .collect()
        });
        for (index, &id) in TAG_DOTS.iter().enumerate() {
            let (name, color) = tags::favorite(index);
            use_menu_update(id, color, |item, color| {
                if let MenuItem::Action { icon, .. } = item {
                    *icon = Some(dot_icon(*color));
                }
            });
            use_menu_enabled(id, has_selection && !in_trash);
            use_menu_label(
                id,
                match tags::all_have(&selected_paths, &name) {
                    true => tr!("remove-tag", name = name),
                    false => tr!("add-tag", name = name),
                },
            );
        }
        use_menu_enabled(COPY_PATHNAME.id, has_selection || real_folder);
        use_menu_label(
            COPY_PATHNAME.id,
            match has_selection {
                true => tr!(
                    "copy-pathname",
                    count = selected.len(),
                    name = first_name.clone()
                ),
                false => tr!(
                    "copy-pathname",
                    count = 1,
                    name = platform::display_name(&current)
                ),
            },
        );
        use_menu_enabled(
            ENCLOSING_FOLDER_ALONE.id,
            real_folder && current.parent().is_some(),
        );
        use_menu_label(
            COPY.id,
            if has_selection {
                tr!("copy-items", count = selected.len(), name = first_name)
            } else {
                COPY.title().to_owned()
            },
        );
        // shortcut: the board is read on each render (Copy bumps `revision` to force one), so a copy made in another app shows once the window redraws; upgrade with a menu-will-open hook in BK.
        files.revision.read();
        let pasteable = Pasteboard::general()
            .paste::<Vec<PathBuf>>()
            .map_or(0, |paths| paths.len());
        let pasteable_here = pasteable > 0 && !in_trash && real_folder;
        use_menu_enabled(PASTE.id, pasteable_here);
        use_menu_enabled(MOVE_ITEM_HERE.id, pasteable_here);
        use_menu_enabled(PASTE_EXACTLY.id, pasteable_here);
        use_menu_label(
            PASTE_EXACTLY.id,
            tr!("paste-items-exactly", count = pasteable.max(1)),
        );
        use_menu_enabled(
            DELETE_IMMEDIATELY.id,
            has_selection && !editing && !on_device,
        );
        use_menu_enabled(OPEN_AND_CLOSE.id, has_selection);
        use_menu_enabled(
            ENCLOSING_FOLDER_NEW_WINDOW.id,
            real_folder && current.parent().is_some(),
        );
        use_menu_label(
            MOVE_ITEM_HERE.id,
            tr!("move-items-here", count = pasteable.max(1)),
        );
        use_menu_label(
            PASTE.id,
            if pasteable > 0 {
                tr!("paste-items", count = pasteable)
            } else {
                PASTE.title().to_owned()
            },
        );
        for (action, steps, undo) in [(UNDO, files.undo, true), (REDO, files.redo, false)] {
            let steps = steps.read();
            use_menu_enabled(action.id, !steps.is_empty());
            use_menu_label(
                action.id,
                steps
                    .last()
                    .map_or_else(|| action.title().to_owned(), |step| step_title(undo, step)),
            );
        }
        use_menu_checked(AS_ICONS.id, *mode.read() == ViewMode::Icons);
        use_menu_checked(AS_LIST.id, *mode.read() == ViewMode::List);
        use_menu_enabled(AS_COLUMNS.id, true);
        use_menu_checked(AS_COLUMNS.id, *mode.read() == ViewMode::Columns);
        use_menu_enabled(AS_GALLERY.id, true);
        use_menu_enabled(USE_GROUPS.id, true);
        let stacks = view_settings.read().stacks.filter(|_| desktop);
        use_menu_checked(
            USE_GROUPS.id,
            stacks.is_some() || !desktop && grouping.read().is_some(),
        );
        use_menu_label(
            USE_GROUPS.id,
            match desktop {
                true => tr!("use-stacks"),
                false => tr!("use-groups"),
            },
        );
        use_menu_label(
            GROUP_BY,
            match desktop {
                true => tr!("group-stacks-by"),
                false => tr!("group-by"),
            },
        );
        use_menu_checked(AS_GALLERY.id, *mode.read() == ViewMode::Gallery);
        let icons = *mode.read() == ViewMode::Icons;
        let shown_sort = match icons {
            true => *arrangement.read(),
            false => *sort_order.read(),
        };
        let free = icons
            && shown_sort.is_none()
            && stacks.is_none()
            && (desktop || grouping.read().is_none());
        use_submenu_items(SORT_BY, sort_items(icons));
        use_submenu_items(
            GROUP_BY,
            match desktop {
                true => desktop::stack_items(stacks),
                false => toolbar::group_items(*grouping.read(), true),
            },
        );
        use_menu_checked(SORT_BY_NONE.id, free && !*snaps_to_grid.read());
        use_menu_checked(SNAP_TO_GRID.id, free && *snaps_to_grid.read());
        let arrangeable = free && !items.read().is_empty();
        use_menu_enabled(CLEAN_UP.id, arrangeable);
        use_menu_enabled(
            CLEAN_UP_SELECTION.id,
            arrangeable && !selection.read().is_empty(),
        );
        use_menu_enabled(CLEAN_UP_BY, arrangeable);
        for (action, _) in views::CLEAN_UP_ORDERS {
            use_menu_enabled(action.id, arrangeable);
        }
        for (action, order) in views::SORT_MENU {
            use_menu_enabled(action.id, true);
            use_menu_checked(
                action.id,
                shown_sort.is_some_and(|sorted| sorted.column == order.column),
            );
        }
        use_menu_enabled(TOGGLE_PREVIEW.id, *mode.read() != ViewMode::Columns);
        use_menu_label(
            TOGGLE_PREVIEW.id,
            if preview_on() {
                tr!("hide-preview")
            } else {
                tr!("show-preview")
            },
        );
        use_menu_label(
            TOGGLE_SIDEBAR.id,
            if *sidebar_shown.read() {
                tr!("hide-sidebar")
            } else {
                tr!("show-sidebar")
            },
        );
        use_menu_label(
            TOGGLE_PATH_BAR.id,
            if *path_bar_shown.read() {
                tr!("hide-path-bar")
            } else {
                tr!("show-path-bar")
            },
        );
        use_menu_enabled(SEARCH.id, true);
        use_menu_enabled(SEARCH_BY_NAME.id, true);
        use_menu_enabled(NEW_SMART_FOLDER.id, true);
        use_menu_label(
            TOGGLE_TOOLBAR.id,
            if *toolbar_shown.read() {
                tr!("hide-toolbar")
            } else {
                tr!("show-toolbar")
            },
        );
        use_menu_label(
            TOGGLE_STATUS_BAR.id,
            if *status_bar_shown.read() {
                tr!("hide-status-bar")
            } else {
                tr!("show-status-bar")
            },
        );

        let user_favorites = sidebar::use_favorites();
        // A drop on a sidebar row or a path bar folder: into the folder (the Trash trashes), or a tag added to the files.
        let drop_on =
            Callback::new(
                move |(location, paths): (Location, Vec<PathBuf>)| match location {
                    Location::Local(folder) => files.drop_into(paths, folder),
                    Location::Tag(name)
                        if !tags::all_have(&paths, &name) && files.toggle_tag(&paths, &name) =>
                    {
                        let mut recent_tags = recent_tags;
                        recent_tags.set(preferences.peek().recent_with(&name));
                    }
                    _ => {}
                },
            );
        let path_menu = {
            let open_window = place_opener.clone();
            Callback::new(move |(id, location): (String, Location)| {
                let path = location.as_local().map(Path::to_path_buf);
                match path {
                    _ if id == OPEN_IN_NEW_TAB.id => open_folder(&open_window, location, true),
                    Some(path) if id == SHOW_IN_ENCLOSING_FOLDER.id => {
                        if let Some(parent) = path.parent() {
                            open_window.open_value(Open::at(
                                Location::Local(parent.to_path_buf()),
                                vec![path.clone()],
                            ));
                        }
                    }
                    Some(path) if id == GET_INFO.id => open_window.open_value(Info(path)),
                    Some(path) if id == OPEN_IN_TERMINAL.id => {
                        if let Err(error) = platform::open_in_terminal(&path) {
                            files.notice(tr!("operation-failed"), error.to_string());
                        }
                    }
                    Some(path) if id == COPY_PATHNAME.id => {
                        Pasteboard::general().copy(&path.to_string_lossy().into_owned());
                        let mut revision = files.revision;
                        *revision.write() += 1;
                    }
                    _ => {}
                }
            })
        };
        let sidebar = sidebar::sidebar(
            &places,
            &preferences.read(),
            place,
            &volumes.read(),
            &user_favorites.read(),
            &phones.read(),
            Callback::new(move |volume| files.eject_asking(volume)),
            Callback::new(move |udid: String| crate::idevice::eject(&udid)),
            drop_on.clone(),
            {
                let places = places.clone();
                let (path_menu, on_action) = (path_menu.clone(), on_action.clone());
                Some(Callback::new(move |(id, location): (String, Location)| {
                    if id == REMOVE_FROM_SIDEBAR.id {
                        if let Err(error) = sidebar::remove(&places, &preferences.peek(), &location)
                        {
                            files.notice(tr!("operation-failed"), error.to_string());
                        }
                    } else if id == EJECT.id {
                        let volume = location
                            .as_local()
                            .and_then(|path| crate::live::volume_at(&volumes.peek(), path));
                        if let Some(volume) = volume {
                            files.eject_asking(volume);
                        }
                    } else if id == EMPTY_TRASH.id {
                        on_action.call(id);
                    } else {
                        path_menu.call((id, location));
                    }
                }))
            },
        );

        // The item menu's Open With lists the clicked item's apps at once; the menu's ids index the same list.
        let open_with_menu = Callback::new(move |targets: Vec<usize>| {
            let Some(path) = open_with_target(&items.peek(), &targets) else {
                return Vec::new();
            };
            let apps = platform::open_with_apps(&path);
            let menu = open_with_items(&apps);
            let mut open_with = open_with;
            open_with.set(Some((path, apps)));
            menu
        });
        let searching =
            !search.read().is_empty() || !criteria.read().is_empty() || !tokens.read().is_empty();
        // Column view titles the window with the deepest chosen folder, as Finder's (column-view.md "Selecting a
        // folder vs a file").
        let titled = views::column_folders(
            &items.read(),
            &column_path.read(),
            (*sort_order.read(), *show_hidden.read()),
        )
        .pop()
        .filter(|_| *mode.read() == ViewMode::Columns)
        .map_or_else(|| location.clone(), Location::Local);
        // Sort By None in icon view is Finder's free arrangement; groups and search results stay arranged. The desktop
        // always hangs from its right edge: sorted or stacked it fills Finder's way and keeps the stored positions.
        let arranged = desktop && (arrangement.read().is_some() || stacks.is_some());
        let free_arrangement = (*mode.read() == ViewMode::Icons
            && (desktop || arrangement.read().is_none() && grouping.read().is_none())
            && !searching)
            .then(|| {
                let folder = location.clone();
                let stored = folder_positions
                    .read()
                    .get(&location)
                    .cloned()
                    .unwrap_or_default();
                // The desktop stores columns from the right and fills Finder's way; the view counts from the left.
                let grid = desktop.then(|| {
                    let (pitch, columns) = views::icon_grid(
                        *icon_size.read(),
                        *view_settings.read(),
                        content_size.read().0,
                    );
                    let leading = desktop::leading(content_size.read().0, pitch, columns);
                    (columns, desktop::rows(*content_size.read(), pitch), leading)
                });
                let positions = match grid {
                    Some((columns, rows, _)) => {
                        let names: Vec<String> =
                            items.read().iter().map(views::position_key).collect();
                        let filled = match arranged {
                            true => desktop::clean_up_by(&names, rows),
                            false => desktop::fill(&stored, &names, rows, columns),
                        };
                        filled
                            .into_iter()
                            .map(|(name, cell)| (name, desktop::on_screen(cell, columns)))
                            .collect()
                    }
                    None => stored,
                };
                views::Arrangement {
                    positions,
                    snaps: *snaps_to_grid.read(),
                    arranged,
                    on_move: Callback::new(move |moved: views::Positions| {
                        if arranged {
                            return;
                        }
                        let moved = moved.into_iter().map(|(name, cell)| match grid {
                            Some((columns, _, _)) => (name, desktop::on_screen(cell, columns)),
                            None => (name, cell),
                        });
                        let mut folder_positions = folder_positions;
                        let mut stored = folder_positions.write();
                        stored.entry(folder.clone()).or_default().extend(moved);
                    }),
                    leading: grid.map_or(0.0, |(_, _, leading)| leading),
                }
            });
        // The context menus' place: the Trash puts back and deletes for good; a folder does everything.
        let place = views::MenuPlace {
            abilities: match (in_trash, location.on_device().is_some()) {
                (true, _) => views::Abilities::TRASH,
                // Fushi only reads an iOS device: copies come off it, nothing changes on it.
                (_, true) => views::Abilities::READ_ONLY,
                // Recents, a tag and the like are no folder: New Folder and Compress are off, as in the menu bar.
                (false, false) => views::Abilities {
                    folder: real_folder,
                    trash: !platform::on_share(&current),
                    tags: !platform::on_share(&current),
                    ..views::Abilities::FOLDER
                },
            },
            pasteable: if pasteable_here { pasteable } else { 0 },
            sort: shown_sort,
            snaps: *snaps_to_grid.read(),
            preview: preview_on(),
            desktop,
            stacks,
        };
        let content = views::content(
            *mode.read(),
            (&items.read(), &shown_details),
            selection,
            double_click,
            Callback::new(move |folder: PathBuf| {
                let mut history = history;
                history.write().push(Location::Local(folder));
            }),
            on_action.clone(),
            rename,
            Callback::new(move |index| files.start_renaming_at(index)),
            *icon_size.read(),
            sort_order,
            column_space,
            (browser_path, column_rows, &column_chain.read()),
            *show_hidden.read(),
            (&current, expanded),
            grouping.read().filter(|_| !desktop),
            open_with_menu,
            Callback::new(move |(sources, folder)| files.drop_into(sources, folder)),
            free_arrangement,
            place,
            Callback::new(move |frame| framing.set(frame)),
            view_settings
                .read()
                .with_columns(preferences.read().column_view),
            list_columns,
            &folder_sizes.read(),
        );
        // A device folder that cannot be read says why in its place (the mockup's in-folder states).
        // A device's root is Finder's device page; its folders list as any folder.
        let device_root = location
            .on_device()
            .filter(|(_, path)| path == "/")
            .map(|(udid, _)| udid.to_owned());
        // Finder's device page is the whole view: no preview pane, second pane, path or status bar while it shows;
        // their settings stay for the next folder.
        let device_page = device_root.is_some() && !searching;
        let unreadable = !desktop
            && !searching
            && listed.read().as_ref().is_some_and(|(at, _, failed, _)| {
                *failed && location.as_local() == Some(at.as_path())
            });
        let content = match &*device_folder.read() {
            DeviceFolder::Items(at, _)
                if *at == location && !searching && device_root.is_some() =>
            {
                crate::device_page::DeviceView(
                    device_root.unwrap_or_default(),
                    Callback::new(move |folder: Location| {
                        let mut history = history;
                        history.write().push(folder);
                    }),
                )
                .into_element()
            }
            DeviceFolder::Failed(at, access) if *at == location && !searching => {
                let device = std::iter::successors(Some(location.clone()), Location::parent).last();
                device_problem(
                    access,
                    &device.unwrap_or_else(|| location.clone()).display_name(),
                )
            }
            _ if unreadable => unreadable_folder(&location.display_name()),
            _ => content,
        };
        // Finder's scope bar stands under the toolbar while a search shows its results.
        let content = match searching {
            true => rect()
                .width(Size::fill())
                .height(Size::fill())
                .child(content)
                .safe_area_bar(
                    VerticalEdge::Top,
                    VStack::new()
                        .spacing(0.0)
                        .width(Size::fill())
                        .child(bars::scope_bar(
                            &current,
                            scope_choice,
                            Callback::new({
                                let (text, scope) = (query.read().clone(), scope.clone());
                                move |()| {
                                    let mut name = save_name;
                                    name.set(search.peek().trim().to_owned());
                                    files.alert(Prompt::SaveSearch {
                                        text: text.clone(),
                                        scope: scope.clone(),
                                        name: save_name,
                                        to_sidebar: save_to_sidebar,
                                    });
                                }
                            }),
                            Callback::new(move |()| bars::add_criterion(criteria, None)),
                        ))
                        .child(bars::criteria_bar(criteria)),
                )
                .into_element(),
            false => content,
        };

        let preview_pane = views::preview_pane(&items.read(), selection, on_action.clone());
        let status_bar = || {
            let (count, chosen) = match *deeper_count.read() {
                Some(count) => (count, column_rows.read().len().max(1)),
                None => (items.read().len(), selected.len()),
            };
            bars::status_bar(
                free_space.read().or(*device_space.read()),
                count,
                chosen,
                (*mode.read() == ViewMode::Icons).then_some(icon_size),
            )
        };
        // With the toolbar hidden Finder moves the status bar to the top, under the title (Apple's «Toolbar»).
        let status_on_top =
            *status_bar_shown.read() && !*toolbar_shown.read() && !desktop && !device_page;
        let content = match status_on_top {
            true => rect()
                .width(Size::fill())
                .height(Size::fill())
                .child(content)
                .safe_area_bar(VerticalEdge::Top, status_bar())
                .into_element(),
            false => content,
        };
        // Finder's path and status bars float over the views, which scroll behind them.
        let path_root = preferences
            .read()
            .path_bar_root_at_home
            .then(|| home.clone());
        let live_pane = rect()
            .width(Size::fill())
            .height(Size::fill())
            .child(content)
            .safe_area_bar(
                VerticalEdge::Bottom,
                // Finder's status bar meets the path bar with no gap.
                VStack::new()
                    .spacing(0.0)
                    .maybe_child(
                        (!desktop
                            && !device_page
                            && (*path_bar_shown.read() || *option_held.read()))
                        .then(|| {
                            bars::path_bar(
                                &location,
                                trail.clone(),
                                &volumes.read(),
                                history,
                                path_menu.clone(),
                                drop_on.clone(),
                                path_root.as_deref(),
                            )
                        }),
                    )
                    .maybe_child(
                        (!desktop && !device_page && *status_bar_shown.read() && !status_on_top)
                            .then(status_bar),
                    ),
            );
        let panes = match split_shown && !device_page {
            false => live_pane.into_element(),
            true => {
                let active = focus.read().active;
                let other = match active {
                    PaneId::A => PaneId::B,
                    PaneId::B => PaneId::A,
                };
                let live = rect()
                    .width(Size::fill())
                    .height(Size::fill())
                    .child(live_pane)
                    .child(ActivePaneLine)
                    .into_element();
                let folder = other_history.read().current().clone();
                let path = folder.as_local().map(Path::to_path_buf).unwrap_or_default();
                let view = *other_view.read();
                let pane_menu = path_menu.clone();
                let pane_drop = drop_on.clone();
                let parked = rect()
                    .width(Size::fill())
                    .height(Size::fill())
                    .on_press(move |_| activate(other))
                    .child(views::content(
                        view.mode,
                        (&other_items.read(), &other_details),
                        other_selection,
                        move |_| activate(other),
                        Callback::new(move |_: PathBuf| activate(other)),
                        Callback::new(move |_: String| activate(other)),
                        None,
                        Callback::new(move |_: usize| activate(other)),
                        view.icon_size,
                        other_sort,
                        other_column_space,
                        (other_column_path, other_column_rows, &[]),
                        *show_hidden.read(),
                        (&path, other_expanded),
                        view.grouping(),
                        Callback::new(|_: Vec<usize>| Vec::new()),
                        Callback::new(move |(sources, folder)| files.drop_into(sources, folder)),
                        None,
                        views::MenuPlace {
                            abilities: views::Abilities::FOLDER,
                            pasteable: 0,
                            sort: None,
                            snaps: false,
                            preview: false,
                            desktop: false,
                            stacks: None,
                        },
                        Callback::new(|_: Area| ()),
                        view.options.with_columns(preferences.read().column_view),
                        other_list_columns,
                        &HashMap::new(),
                    ))
                    // The pane that is not active dims its bars, as Finder's inactive window does.
                    .safe_area_bar(
                        VerticalEdge::Bottom,
                        VStack::new()
                            .spacing(0.0)
                            .opacity(0.6)
                            .maybe_child((*path_bar_shown.read() || *option_held.read()).then(
                                || {
                                    bars::path_bar(
                                        &folder,
                                        Vec::new(),
                                        &volumes.read(),
                                        other_history,
                                        pane_menu,
                                        pane_drop,
                                        path_root.as_deref(),
                                    )
                                },
                            ))
                            .maybe_child(status_bar_shown.read().then(|| {
                                bars::status_bar(
                                    *other_free_space.read(),
                                    other_items.read().len(),
                                    other_selection.read().len(),
                                    None,
                                )
                            })),
                    )
                    .into_element();
                let (left, right) = match active {
                    PaneId::A => (live, parked),
                    PaneId::B => (parked, live),
                };
                let ratio = split::clamped(split_view.read().ratio);
                SplitPanes::new(tr!("split-view"), Direction::Horizontal)
                    .pane(left)
                    .pane(right)
                    .ratios(vec![ratio, 1.0 - ratio])
                    .on_ratios(move |ratios: Vec<f32>| {
                        if let Some(&left) = ratios.first() {
                            let mut split_view = split_view;
                            split_view.write().ratio = split::clamped(left);
                        }
                    })
                    .into_element()
            }
        };
        // Finder's toolbar and bottom bars float over the views, which scroll behind them blurred.
        let detail = rect().width(Size::fill()).height(Size::fill()).child(
            rect()
                .width(Size::fill())
                .height(Size::fill())
                .on_global_pointer_down(move |_| pressed_at.set(Some(std::time::Instant::now())))
                .on_global_file_hover({
                    let origin = drag_origin.clone();
                    move |_| {
                        let mut origin = origin.borrow_mut();
                        if origin.is_none() {
                            *origin = Some(history.peek().current().clone());
                        }
                    }
                })
                .on_file_drop({
                    let dropped = dropped_here.clone();
                    move |_| dropped.set(true)
                })
                .on_global_file_hover_cancelled(move |_| {
                    let origin = drag_origin.borrow_mut().take();
                    if let Some(origin) = origin.filter(|_| !dropped_here.replace(false)) {
                        let mut history = history;
                        spring_return(&mut history.write(), &origin);
                    }
                })
                .on_key_down({
                    let toggle_quick_look = toggle_quick_look.clone();
                    move |event: Event<KeyboardEventData>| {
                        let plain = !event
                            .modifiers
                            .intersects(Modifiers::META | Modifiers::CONTROL | Modifiers::ALT);
                        let typing = files.renaming.peek().is_some();
                        if matches!(&event.key, Key::Character(typed) if typed == " ")
                            && plain
                            && !typing
                        {
                            toggle_quick_look();
                        }
                        // ⌥Space types a no-break space on macOS, so the key is matched by its code.
                        let option_only = event.modifiers.contains(Modifiers::ALT)
                            && !event
                                .modifiers
                                .intersects(Modifiers::META | Modifiers::CONTROL);
                        let selected = files.selected();
                        if event.code == Code::Space
                            && option_only
                            && !typing
                            && !selected.is_empty()
                        {
                            quick_look::full_screen(&space_opener, quick_look_key, selected);
                        }
                    }
                })
                // Finder's hidden ⇧⌘. shows and hides the dot files in every view; it is no menu item.
                // shortcut: an ⌥ released while another window has the focus leaves the path bar up until the next key.
                .on_global_key_up(move |event: Event<KeyboardEventData>| {
                    if event.key == Key::Named(NamedKey::Alt) {
                        let mut option_held = option_held;
                        option_held.set_if_modified(false);
                    }
                })
                .on_global_key_down(move |event: Event<KeyboardEventData>| {
                    let held = event.modifiers;
                    let mut option_held = option_held;
                    option_held.set_if_modified(
                        held.contains(Modifiers::ALT) || event.key == Key::Named(NamedKey::Alt),
                    );
                    let command = held.intersects(Modifiers::META | Modifiers::CONTROL);
                    if command && held.contains(Modifiers::SHIFT) && event.code == Code::Period {
                        let shown = !*show_hidden.peek();
                        let _ = set_default(ID, "show_hidden_files", &shown);
                    }
                    // Finder's ⌃1–⌃7 toggle the File menu's tag dots and ⌃0 removes every tag; the kit reads the
                    // Mac's Control as Super.
                    let only_control = held.contains(Modifiers::META)
                        && !held.intersects(Modifiers::CONTROL | Modifiers::ALT | Modifiers::SHIFT);
                    if let Some(key) = tag_key(event.code).filter(|_| only_control) {
                        key_handle(key);
                    }
                    // Finder's hidden ⌥⌘S hides and shows the sidebar, as View ▸ ⌃⌘S does.
                    let option_command = command
                        && held.contains(Modifiers::ALT)
                        && !held.intersects(Modifiers::META | Modifiers::SHIFT);
                    if option_command && event.code == Code::KeyS {
                        key_handle(TOGGLE_SIDEBAR.id);
                    }
                    // Finder's hidden ⌥⌘F (Set Focus to Search Field) puts the cursor in the search field.
                    if option_command && event.code == Code::KeyF {
                        key_handle(SEARCH.id);
                    }
                    // Finder's hidden ⌘+ and ⌘− (Increase / Decrease Icon Size) step the icon view's size, which
                    // the slider and View Options write too.
                    let bigger = match &event.key {
                        Key::Character(typed) if command && (typed == "+" || typed == "=") => {
                            Some(true)
                        }
                        Key::Character(typed) if command && typed == "-" => Some(false),
                        _ => None,
                    };
                    if let Some(bigger) = bigger.filter(|_| *mode.peek() == ViewMode::Icons) {
                        let mut size = icon_size;
                        let next = icon_step(*size.peek(), bigger);
                        size.set_if_modified(next);
                    }
                })
                .on_sized(move |event: Event<SizedEventData>| {
                    let mut content_size = content_size;
                    content_size.set_if_modified((event.area.width(), event.area.height()));
                })
                .child(views::CoveredWidth(covered))
                .child(panes),
        );
        // The desktop has no window chrome: its grid is the whole surface.
        let detail = match desktop {
            true => detail.into_element(),
            false => detail
                .safe_area_bar(
                    VerticalEdge::Top,
                    toolbar::toolbar(
                        match searching {
                            true if saved_title.read().is_some() => {
                                saved_title.read().clone().unwrap_or_default()
                            }
                            true if *smart_folder.read() && search.read().is_empty() => {
                                tr!("new-smart-folder").to_owned()
                            }
                            true => tr!(
                                "searching-in",
                                scope = match in_folder {
                                    true => platform::display_name(&current),
                                    false => platform::this_computer_labels().0.to_string(),
                                }
                            ),
                            false => match (
                                preferences.read().show_posix_path_in_title,
                                titled.as_local(),
                            ) {
                                (true, Some(path)) => path.display().to_string(),
                                _ => sidebar::location_name(&places, &titled),
                            },
                        },
                        history,
                        *mode.read(),
                        toolbar::Chosen {
                            items: selected.clone(),
                            open_with: open_with_items(&apps),
                            writable: real_folder && !in_trash,
                            pasteable,
                            folder: platform::display_name(&current),
                            tags_anchor,
                            share_anchor,
                            page: device_page,
                        },
                        on_action,
                        *toolbar_shown.read(),
                        search,
                        *grouping.read(),
                        search_presented,
                        (
                            tokens,
                            search::suggestions(
                                &search.read(),
                                &preferences
                                    .read()
                                    .tags
                                    .iter()
                                    .map(|tag| tag.name.clone())
                                    .collect::<Vec<_>>(),
                            ),
                            Callback::new(move |id: String| {
                                let text = search.peek().clone();
                                if let Some((label, keyword)) = search::token(&id, &text) {
                                    let (mut tokens, mut keywords, mut search) =
                                        (tokens, token_keywords, search);
                                    tokens.write().push(label);
                                    keywords.write().push(keyword);
                                    search.set(String::new());
                                }
                            }),
                        ),
                        drop_on.clone(),
                    )
                    // The mockup names the active pane beside the title while Split View shows.
                    .maybe(split_shown && !device_page, |bar| {
                        bar.subtitle(match focus.read().active {
                            PaneId::A => tr!("left-pane"),
                            PaneId::B => tr!("right-pane"),
                        })
                    }),
                )
                .into_element(),
        };

        rect()
            .width(Size::fill())
            .height(Size::fill())
            .on_global_pointer_down(move |event: Event<PointerEventData>| {
                pressing.set(event.global_location());
            })
            .child(match desktop {
                true => detail.into_element(),
                false => SplitView::new(sidebar, detail)
                    .style(|style| SplitViewStyle {
                        inspector_width: views::PREVIEW_PANE_WIDTH,
                        background: finder_window(style.background),
                        ..style
                    })
                    .automatically_adjusts_safe_area_insets(true)
                    .inspector_column_width(
                        views::PREVIEW_PANE_MIN,
                        views::PREVIEW_PANE_MAX,
                        preview_width,
                    )
                    .sidebar_width(*sidebar_width.peek())
                    .on_layout(move |layout: SidebarLayout| {
                        if layout.visible {
                            let mut sidebar_width = sidebar_width;
                            sidebar_width.set_if_modified(layout.width);
                        }
                    })
                    .sidebar_visible(*sidebar_shown.read() && *toolbar_shown.read())
                    // View ▸ Show Preview: Finder's preview pane is the window's glass inspector.
                    .inspector(
                        preview_pane,
                        preview_on() && *mode.read() != ViewMode::Columns && !device_page,
                    )
                    .into_element(),
            })
            // The opened files wait in one queue; the desktop only ever shows ~/Desktop, so it leaves them to a window.
            .maybe(!desktop, |content| content.on_open_url(opened))
            .sheet(rename_shown, move || {
                batch_rename::RenamePanel {
                    items: rename_items.read().clone(),
                    rename: Callback::new(move |planned| {
                        let mut shown = rename_shown;
                        shown.set(false);
                        files.rename_all(planned);
                    }),
                    close: Callback::new(move |()| {
                        let mut shown = rename_shown;
                        shown.set(false);
                    }),
                }
                .into_element()
            })
            .sheet(connect_shown, move || {
                let close = move || {
                    let mut shown = connect_shown;
                    shown.set(false);
                };
                connect::ConnectPanel {
                    address: connect_address,
                    connecting,
                    done: Callback::new(move |share: Option<PathBuf>| {
                        close();
                        if let Some(share) = share {
                            files.select_in(share, Vec::new());
                        }
                    }),
                    failed: Callback::new(move |message: String| {
                        close();
                        files.notice(tr!("operation-failed"), message);
                    }),
                    browse: Callback::new(move |()| {
                        close();
                        let mut history = history;
                        history.write().push(Location::Network);
                    }),
                }
                .into_element()
            })
            .alert(files.alert_shown, move || files.alert_view())
    }
}

const APP_ICON: &[u8] =
    include_bytes!("../data/icons/hicolor/scalable/apps/org.malaysia.Fushi.svg");

/// Whether an open is Finder's ⌘-double-click, which opens folders apart: ⌘ held and a press just before.
fn opens_apart(
    command: bool,
    since_press: Option<std::time::Duration>,
    shows_toolbar: bool,
) -> bool {
    // With the toolbar hidden a double click opens a folder in a new window (Apple's «Open folders»).
    let double_click =
        since_press.is_some_and(|since| since < std::time::Duration::from_millis(500));
    double_click && (command || !shows_toolbar)
}

/// Goes back through the folders a drag spring-loaded until the window shows `origin` again.
fn spring_return(history: &mut History<Location>, origin: &Location) {
    while history.current() != origin && history.can_go_back() {
        history.back();
    }
}

/// How long ⌥-double-click keeps its window after the open, so the launch is sent before Fushi can end (lab L35).
const CLOSE_AFTER_OPEN: std::time::Duration = std::time::Duration::from_millis(600);

/// Whether an open is Finder's ⌥-double-click, which closes the window the item was in.
fn closes_origin(option: bool, command: bool, since_press: Option<std::time::Duration>) -> bool {
    option
        && !command
        && since_press.is_some_and(|since| since < std::time::Duration::from_millis(500))
}

/// An alert as Finder's: Fushi's icon badged on the caution sign, as Finder's warnings badge its own
/// (fushi-lab qa/shots/ops-rename-*-finder.png).
pub fn warning(
    title: impl Into<Cow<'static, str>>,
    message: impl Into<Cow<'static, str>>,
) -> Alert {
    // Finder's badge art is 28 pt of the 32 pt badge.
    wide(Alert::new(title, message)).critical().icon(
        rect()
            .padding(Gaps::new_all(2.0))
            .child(Image::data(APP_ICON).size(28.0)),
    )
}

/// Finder's alerts grow to 304 pt before their texts wrap (item-flows.md, "Invalid names"); BK's stop at `NSAlert`'s 260.
pub fn wide(alert: Alert) -> Alert {
    alert.style(|style| AlertStyle {
        max_width: 304.0,
        ..style
    })
}

/// The app's choice of ⇧⌘., as Finder's `AppleShowAllFiles`: one for every window.
#[derive(Clone, Default, PartialEq, serde::Deserialize)]
#[serde(default)]
struct HiddenFiles {
    show_hidden_files: bool,
}

/// Finder's alert for a typed name whose extension differs from the item's: its title, then Use and Keep.
pub fn extension_question(old: &str, new: &str) -> (String, String, String) {
    let (old, new) = (old.to_owned(), new.to_owned());
    match (old.is_empty(), new.is_empty()) {
        (true, _) => (
            tr!("extension-add-question", extension = new),
            tr!("add-extension").to_owned(),
            tr!("dont-add-extension").to_owned(),
        ),
        (_, true) => (
            tr!("extension-remove-question", extension = old.clone()),
            tr!("remove-extension").to_owned(),
            tr!("keep-extension", extension = old),
        ),
        _ => (
            tr!(
                "extension-change-question",
                old = old.clone(),
                new = new.clone()
            ),
            tr!("use-extension", extension = new),
            tr!("keep-extension", extension = old),
        ),
    }
}

/// Whether the user checked «Abrir siempre en…» for `folder`, which a view kept on its own does not do.
fn always_opens(folder_views: &BTreeMap<Location, views::FolderView>, folder: &Location) -> bool {
    folder_views
        .get(folder)
        .is_some_and(|view| view.always_open)
}

/// What to select once the next listing lands: `paths`, unless the selection moved away from `kept`'s
/// chosen rows of the listing before it, or there are no `paths`, as when the folder changed by itself; then the rows
/// chosen now, found by path in the new listing.
#[derive(Clone, PartialEq)]
struct Reveal {
    paths: Vec<PathBuf>,
    kept: Option<(Vec<usize>, Vec<PathBuf>)>,
}

impl Reveal {
    fn wanted(self, chosen_now: &[usize]) -> Vec<PathBuf> {
        match self.kept {
            Some((chosen, before)) if chosen_now != chosen || self.paths.is_empty() => chosen_now
                .iter()
                .filter_map(|&index| before.get(index).cloned())
                .collect(),
            _ => self.paths,
        }
    }
}

// shortcut: Finder's own pasteboard flavor for Copy as Link was not read; this is the file URL as text and as an anchor.
/// Copy as Link's board: one `file://` URL per line, and an HTML anchor per item named as the item.
fn links(paths: &[PathBuf]) -> DragPayload {
    let escape = |text: &str| {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    let uris: Vec<String> = paths
        .iter()
        .map(|path| bk::portal::file_uri(path))
        .collect();
    let anchors: Vec<String> = paths
        .iter()
        .zip(&uris)
        .map(|(path, uri)| {
            let name = escape(&platform::display_name(path));
            format!("<a href=\"{}\">{name}</a>", escape(uri))
        })
        .collect();
    DragPayload::Html {
        text: uris.join("\n"),
        html: anchors.join("<br>"),
    }
}

#[derive(Clone, PartialEq)]
enum Prompt {
    /// The home trash's `files/` and each volume trash's.
    EmptyTrash(Vec<PathBuf>),
    Notice(String, String),
    DeleteImmediately(Vec<PathBuf>),
    /// Show Original on a link whose original is gone (Finder's N6): Delete Alias or Fix Alias….
    BrokenAlias(PathBuf),
    /// A volume in use, which Force Eject unmounts anyway (Finder's NE31); `bool` is Eject Only.
    EjectBusy(platform::Volume, bool),
    /// A volume on a disk with this many volumes: Eject only it, or Eject All (Finder's N202, N203).
    EjectSeveral(platform::Volume, usize),
    /// A rename to `name` that changes, removes or adds the extension (`old`, `new`, with their dots; Finder's RN12,
    /// RN14, RN8): Return takes the new name, Escape keeps the old extension.
    ExtensionChange {
        from: PathBuf,
        name: String,
        old: String,
        new: String,
    },
    /// Guardar in the scope bar: the search's text and scope, saved under the name the sheet asks for.
    SaveSearch {
        text: String,
        scope: PathBuf,
        name: State<String>,
        to_sidebar: State<bool>,
    },
    /// A saved search's name already taken: the save panel's «¿Quieres reemplazarlo?», then the save.
    ReplaceSavedSearch {
        path: PathBuf,
        text: String,
        scope: PathBuf,
        to_sidebar: bool,
    },
}

fn is_saved_search(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension == platform::SAVED_SEARCH_EXTENSION)
}

/// What to do with an item whose name the folder already has, as Finder's conflict alert offers.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Choice {
    Replace,
    KeepBoth,
    Skip,
    Merge,
}

/// A Paste or Move Item Here under way: the items still to go, the changes so far, and a choice for every further conflict.
#[derive(Clone, Debug, PartialEq)]
struct Transfer {
    moving: bool,
    /// Paste Exactly: copies keep the owner and group of their originals.
    exact: bool,
    folder: PathBuf,
    left: Vec<PathBuf>,
    changes: Vec<Change>,
    all: Option<Choice>,
    name: String,
    /// The item a stopped copy left half made, until Stop's question keeps or removes it.
    partial: Option<PathBuf>,
}

fn step_title(undo: bool, step: &Step) -> String {
    let (action, count, name) = (step.action, step.count, step.name.clone());
    if undo {
        tr!("undo-title", action = action, count = count, name = name)
    } else {
        tr!("redo-title", action = action, count = count, name = name)
    }
}

/// Compress's archive name, as Finder's: «uno.txt.zip», then «uno 2.txt.zip»; «Archivo.zip», then «Archivo 2.zip».
pub fn archive_name(name: &str, whole: bool, n: u32) -> String {
    format!("{}.zip", ops::renamed(name, whole, n, ops::numbered))
}

pub fn copy_stem(stem: &str, n: u32) -> String {
    let template = tr!("copy-name", name = "\0", number = 1);
    tr!(
        "copy-name",
        name = original_stem(stem, &template),
        number = n
    )
}

/// `stem` without the copy name around it, as Finder duplicates «Copia de nota» as «Copia de nota 2», never
/// «Copia de Copia de nota»; `template` is the copy name of a NUL.
fn original_stem<'a>(stem: &'a str, template: &str) -> &'a str {
    let Some((prefix, suffix)) = template.split_once('\0') else {
        return stem;
    };
    let unnumbered = stem
        .rsplit_once(' ')
        .filter(|(_, n)| !n.is_empty() && n.bytes().all(|byte| byte.is_ascii_digit()))
        .map_or(stem, |(rest, _)| rest);
    [unnumbered, stem]
        .into_iter()
        .find_map(|name| {
            name.strip_prefix(prefix)?
                .strip_suffix(suffix)
                .filter(|base| !base.is_empty())
        })
        .unwrap_or(stem)
}

fn alias_stem(stem: &str, n: u32) -> String {
    tr!("alias-name", name = stem, number = n)
}

pub fn items_at(paths: &[PathBuf]) -> Vec<Item> {
    paths.iter().filter_map(|path| folder::item(path)).collect()
}

// «Todas las etiquetas»: Settings ▸ Tags' tags in their order, then the others the items carry, each an item whose own tag
// draws its dot.
pub fn tag_items(preferences: &Preferences, known: &[String]) -> Vec<Item> {
    let listed = preferences.tags.iter().map(|tag| tag.name.clone());
    let others = known
        .iter()
        .filter(|name| !preferences.tags.iter().any(|tag| tag.name == **name))
        .cloned();
    listed
        .chain(others)
        .map(|name| ItemData {
            display: name.clone(),
            path: Path::new(tags::TAG_ROWS).join(&name),
            is_dir: true,
            size: 0,
            modified: None,
            created: None,
            tags: vec![name.clone()],
            kind: tr!("folder").to_owned(),
            stack: Vec::new(),
            name,
        })
        .map(Item::from)
        .collect()
}

// A folder that could not be read, as one of a server that went away: an empty view would say its files are gone.
fn unreadable_folder(name: &str) -> Element {
    bk::views::feedback::ContentUnavailableView::new(
        tr!("device-unreadable", name = name).to_owned(),
        Symbol::ExclamationMarkTriangle,
    )
    .description(tr!("folder-unreadable-hint").to_owned())
    .into_element()
}

// Why a device folder shows nothing, and what the person can do about it.
fn device_problem(access: &crate::idevice::Access, name: &str) -> Element {
    use crate::idevice::Access;
    let (symbol, title, description) = match access {
        Access::NotTrusted => (
            Symbol::Lock,
            tr!("device-not-trusted", name = name),
            tr!("device-not-trusted-hint"),
        ),
        Access::Locked => (
            Symbol::Lock,
            tr!("device-locked", name = name),
            tr!("device-locked-hint"),
        ),
        Access::Disconnected => (
            Symbol::ExclamationMarkTriangle,
            tr!("device-disconnected", name = name),
            tr!("device-disconnected-hint"),
        ),
        Access::Failed(_) | Access::Ready => (
            Symbol::ExclamationMarkTriangle,
            tr!("device-unreadable", name = name),
            tr!("device-unreadable-hint"),
        ),
    };
    bk::views::feedback::ContentUnavailableView::new(title.to_owned(), symbol)
        .description(description.to_owned())
        .into_element()
}

/// The alert for a copy off a device that failed: Finder's «Could not copy … because the iPhone … disconnected» when
/// the connection broke, with the raw error only in the log; the error's own text otherwise.
pub(crate) fn device_copy_failure(
    phone: Option<&crate::idevice::Phone>,
    item: &str,
    error: io::Error,
) -> (String, io::Error) {
    if !crate::idevice::connection_lost(&error) {
        return (tr!("operation-failed").to_owned(), error);
    }
    eprintln!("fushi: copying {item} off the device: {error}");
    let title = tr!(
        "device-lost-copy",
        item = item,
        device = phone.map_or_else(
            || tr!("ios-device").to_owned(),
            crate::device_page::device_word
        ),
        name = phone.map_or("", |phone| phone.name.as_str())
    );
    (title.to_owned(), io::Error::new(error.kind(), ""))
}

// A place that opens by its URI (the Network item, a network place): it is no file, so it has no size, date or tags.
fn place_item(name: &str, target: &str) -> Item {
    Item::from(ItemData {
        name: name.to_owned(),
        display: name.to_owned(),
        path: PathBuf::from(target),
        is_dir: true,
        size: 0,
        modified: None,
        created: None,
        tags: Vec::new(),
        kind: tr!("folder").to_owned(),
        stack: Vec::new(),
    })
}

// Built from the mount list alone: a volume that stops answering must not hold up the window.
fn volume_item(volume: &Volume) -> Option<Item> {
    Some(Item::from(ItemData {
        name: volume.name.clone(),
        display: volume.name.clone(),
        path: volume.path.clone()?,
        is_dir: true,
        size: 0,
        modified: None,
        created: None,
        tags: Vec::new(),
        kind: tr!("folder").to_owned(),
        stack: Vec::new(),
    }))
}

/// The folder Enclosing Folder opens: from a volume's root, the Computer view, as Finder's.
fn enclosing(location: &Location, volumes: &[Volume]) -> Option<Location> {
    let volume_root = location.as_local().is_some_and(|path| {
        path == Path::new("/")
            || volumes
                .iter()
                .any(|volume| volume.path.as_deref() == Some(path))
    });
    match volume_root {
        true => Some(Location::Computer),
        false => location.parent(),
    }
}

/// The home trash's `files/` and this user's trash on each mounted volume, which Empty Trash empties together.
// A volume that does not answer is left out: its trash would hold the UI thread. A share has none.
pub fn all_trashes(volumes: &[Volume]) -> Vec<PathBuf> {
    let tops: Vec<PathBuf> = volumes
        .iter()
        .filter_map(|volume| volume.path.clone())
        .filter(|top| !crate::live::on_silent_volume(top) && !platform::is_share(top))
        .collect();
    trash::trash_directories(&tops)
}

// The server or cloud account `path` lies in, if any.
fn share_of(path: &Path) -> Option<&Path> {
    path.ancestors().find(|folder| platform::is_share(folder))
}

// shortcut: what Finder's FXCopyAsPathnameQuoted does was not measured; double quotes are its likely form.
/// Copy as Pathname's text: one path per line, each in double quotes (with `\` and `"` escaped) when `quoted`.
fn pathnames(paths: &[PathBuf], quoted: bool) -> String {
    paths
        .iter()
        .map(|path| {
            let text = path.to_string_lossy();
            match quoted {
                true => format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\"")),
                false => text.into_owned(),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The menu id a Control-digit runs: ⌃1–⌃7 the File menu's tag dots, ⌃0 the removal of every tag.
fn tag_key(code: Code) -> Option<&'static str> {
    let digit = [
        Code::Digit0,
        Code::Digit1,
        Code::Digit2,
        Code::Digit3,
        Code::Digit4,
        Code::Digit5,
        Code::Digit6,
        Code::Digit7,
    ]
    .iter()
    .position(|key| *key == code)?;
    match digit {
        0 => Some(CLEAR_TAGS),
        n => TAG_DOTS.get(n - 1).copied(),
    }
}

/// ⌃0's id: it is no menu item in Finder.
const CLEAR_TAGS: &str = "clear-tags";

// shortcut: Finder's ⌘+ step was not measured; 16 pt is the slider's tick, within its 16–512 range.
/// The icon size ⌘+ (`bigger`) or ⌘− gives: the next 16 pt step up or down, within `bars::ICON_SIZES`.
fn icon_step(size: f32, bigger: bool) -> f32 {
    let step = match bigger {
        true => (size / 16.0).floor() * 16.0 + 16.0,
        false => (size / 16.0).ceil() * 16.0 - 16.0,
    };
    step.clamp(*bars::ICON_SIZES.start(), *bars::ICON_SIZES.end())
}

/// Where Enclosing Folder goes from `location`, and what it selects there: the folder it came from, as Finder's.
fn enclosing_choosing(location: &Location, volumes: &[Volume]) -> Option<(Location, Vec<PathBuf>)> {
    let parent = enclosing(location, volumes)?;
    let chosen = location
        .as_local()
        .map(Path::to_path_buf)
        .into_iter()
        .collect();
    Some((parent, chosen))
}

/// Opens `folder` in a tab of this window or in a window of its own.
fn open_folder(open_window: &OpenWindowAction, folder: Location, tabbed: bool) {
    let open = Open::at(folder, Vec::new());
    match tabbed {
        true => open_window.open_value_in_tab(open),
        false => open_window.open_value(open),
    }
}

/// The file File ▸ Open With lists apps for: the first selected item, unless it is a folder or an alias, as in Finder.
fn open_with_target(items: &[Item], selection: &[usize]) -> Option<PathBuf> {
    selection
        .first()
        .and_then(|&index| items.get(index))
        .filter(|item| !item.is_dir && !item.path.is_symlink() && item.stack.is_empty())
        .map(|item| item.path.clone())
}

// Finder lists Open With's apps with their 16 pt icons.
const MENU_APP_ICON: f32 = 16.0;

/// Finder's Open With submenu: the default app with its suffix, a separator, the others by name, then Other….
// App Store… is Apple's, so it is not listed.
fn open_with_items(apps: &[App]) -> Vec<MenuItem> {
    let item = |(index, app): (usize, &App)| {
        let label = match app.is_default {
            true => tr!("default-app", name = app.name.clone()),
            false => app.name.clone(),
        };
        let item = MenuItem::action(format!("{OPEN_WITH_APP}{index}"), label);
        match icons::icon(&app.path, MENU_APP_ICON) {
            Some(png) => item.with_icon(MenuIcon::Image(png)),
            None => item,
        }
    };
    let mut others: Vec<(usize, &App)> = apps
        .iter()
        .enumerate()
        .filter(|(_, app)| !app.is_default)
        .collect();
    others.sort_by(|a, b| folder::natural_order(&a.1.name, &b.1.name));
    let defaults: Vec<MenuItem> = apps
        .iter()
        .enumerate()
        .filter(|(_, app)| app.is_default)
        .map(item)
        .collect();
    let separator = (!defaults.is_empty() && !others.is_empty()).then_some(MenuItem::Separator);
    let listed = !apps.is_empty();
    defaults
        .into_iter()
        .chain(separator)
        .chain(others.into_iter().map(item))
        .chain(listed.then_some(MenuItem::Separator))
        .chain([MenuItem::action(OPEN_WITH_OTHER, tr!("open-with-other"))])
        .collect()
}

/// Finder reports a failed copy in its «Copiar» window, with OK (PE18 for a full disk).
fn report(transfer: &Transfer, error: &io::Error, open_window: &OpenWindowAction) {
    let message = match error.kind() {
        io::ErrorKind::StorageFull => tr!("disk-full").to_owned(),
        _ if transfer.moving => format!("{} ({error})", tr!("operation-failed")),
        _ => format!("{} ({error})", tr!("copy-failed")),
    };
    progress::ask(progress::Question {
        heading: None,
        message,
        item: transfer.left.first().cloned().unwrap_or_default(),
        buttons: vec![("ok", tr!("ok").to_owned())],
        marked: false,
        apply_all: false,
        reply: Box::new(|_, _| {}),
    });
    if !panels::is_open(PROGRESS_ID) {
        open_window.open_value(Progress);
    }
}

/// Places the items left in turn, `first` answering the first one's conflict; stops at the next taken name (with
/// whether Merge applies), at an error, or when Stop is pressed, which keeps what was placed.
fn place_left(
    transfer: &mut Transfer,
    mut first: Option<Choice>,
    job: &Job,
) -> io::Result<Option<(PathBuf, bool)>> {
    // Each item is measured as its turn comes: a full du of everything up front counted the whole paste
    // twice, and the total here grows as each measure lands, which the progress window reads per render.
    job.prepare(tr!("calculating-size").to_owned());
    let mut placed = 0usize;
    let outcome = loop {
        let Some(from) = transfer.left.get(placed).cloned() else {
            break Ok(None);
        };
        if job.stopped() {
            break Ok(None);
        }
        let size = info::measure(&from).0;
        job.grow_total(size);
        let choice = match first.take() {
            Some(choice) => Some(choice),
            None => {
                let target = from.file_name().map(|name| transfer.folder.join(name));
                let here = from.parent() == Some(transfer.folder.as_path());
                let taken = !here && target.is_some_and(|target| target.symlink_metadata().is_ok());
                let merge = taken && !transfer.moving && can_merge(&from, &transfer.folder);
                match (taken, transfer.all) {
                    (false, _) => None,
                    (true, Some(Choice::Merge)) if !merge => break Ok(Some((from, merge))),
                    (true, Some(choice)) => Some(choice),
                    (true, None) => break Ok(Some((from, merge))),
                }
            }
        };
        // shortcut: the pie follows the source's name; an item kept beside one of the same name draws none.
        job.set_target(from.file_name().map(|name| transfer.folder.join(name)));
        if let Err(error) = place(transfer, &from, choice, &|bytes| job.advance(bytes)) {
            break Err(error);
        }
        // A move renames, so its bytes count once the item is in place.
        if transfer.moving {
            job.advance(size);
        }
        placed += 1;
    };
    // What was placed leaves `left` in one drain, not one shift per item; the rest waits, first of all the
    // item a question asks about.
    transfer.left.drain(..placed);
    job.set_target(None);
    outcome
}

/// Copies `from` beside itself under Finder's copy name ("name copy", then "name copy 2").
fn duplicate_one(from: &Path, job: &Job, exact: bool) -> io::Result<Change> {
    let (name, is_dir) = name_and_kind(from)?;
    let parent = from.parent().ok_or(io::ErrorKind::InvalidInput)?;
    ops::create_free(
        parent,
        |n| ops::renamed(&name, is_dir, n, copy_stem),
        |to| {
            job.set_target(Some(to.to_path_buf()));
            ops::copy_item_counted(from, to, &|bytes| job.advance(bytes))?;
            match exact {
                true => ops::keep_owner(from, to),
                false => Ok(()),
            }
        },
    )
    .map(Change::Created)
}

/// Puts `from` in the transfer's folder and records the change: under its name, under Finder's copy name in its own
/// folder, as "name 2" to keep both, or in place of the item it replaces, which goes to the Trash first.
fn place(
    transfer: &mut Transfer,
    from: &Path,
    choice: Option<Choice>,
    keep_going: &dyn Fn(u64) -> bool,
) -> io::Result<()> {
    let (shown_name, is_dir) = name_and_kind(from)?;
    let name = from.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let here = from
        .parent()
        .is_some_and(|parent| ops::same_file(parent, &transfer.folder));
    let (moving, exact) = (transfer.moving, transfer.exact);
    let stopped_at = RefCell::new(None);
    // A stopped Replace drops its hidden half copy: the menu that resumes one needs an item the folder shows.
    let copy = match choice {
        Some(Choice::Replace) => ops::copy_item_counted,
        _ => ops::copy_item_resumable,
    };
    let put = |to: &Path| match moving {
        true => ops::move_item(from, to, keep_going),
        false => copy(from, to, keep_going)
            .inspect_err(|error| {
                if ops::is_stopped(error) {
                    stopped_at.replace(Some(to.to_path_buf()));
                }
            })
            .and_then(|()| match exact {
                true => ops::keep_owner(from, to),
                false => Ok(()),
            }),
    };
    let placed = |to: PathBuf| match moving {
        true => Change::Moved(from.to_path_buf(), to),
        false => Change::Created(to),
    };
    let placing = match choice {
        Some(Choice::Skip) => Ok(()),
        _ if moving && here => Ok(()),
        Some(Choice::Merge) => {
            let plan = ops::merge_plan(from, &transfer.folder.join(name))
                .ok_or(io::ErrorKind::AlreadyExists)?;
            for (source, target) in plan {
                ops::copy_item_counted(&source, &target, keep_going)?;
                transfer.changes.push(Change::Created(target));
            }
            Ok(())
        }
        Some(Choice::Replace) => {
            let target = transfer.folder.join(name);
            let (trashed, placing) =
                ops::replace_item(from, &target, moving, put, trash::trash_item)?;
            transfer
                .changes
                .extend(trashed.map(|trashed| Change::Trashed {
                    original: target.clone(),
                    trashed,
                }));
            placing?;
            transfer.changes.push(placed(target));
            Ok(())
        }
        // No `?` here: a stopped copy still has to leave its half item in `partial`.
        Some(Choice::KeepBoth) | None => ops::create_free(
            &transfer.folder,
            |n| match here && !moving {
                true => ops::renamed(&shown_name, is_dir, n, copy_stem).into(),
                false => ops::placed_name(name, is_dir, n),
            },
            put,
        )
        .map(|to| transfer.changes.push(placed(to))),
    };
    // A file on its way to or from a share leaves no half.
    transfer.partial = stopped_at
        .into_inner()
        .filter(|to| to.symlink_metadata().is_ok());
    placing
}

/// Finder's question after Stop on a copy (NE111): «Conservar copia reanudable» keeps the partial item and the copy's
/// plan for «Reanudar copia»; Stop, or closing the window, removes the partial item.
fn offer_resumable(transfer: &Transfer, partial: PathBuf, open_window: &OpenWindowAction) {
    let copy = resume::Resumable {
        partial: partial.clone(),
        folder: transfer.folder.clone(),
        left: transfer.left.clone(),
        identity: None,
    };
    progress::ask(progress::Question {
        heading: None,
        message: tr!("keep-resumable-message").to_owned(),
        item: partial,
        buttons: vec![
            ("stop", tr!("stop").to_owned()),
            ("keep", tr!("keep-resumable").to_owned()),
        ],
        marked: false,
        apply_all: false,
        reply: Box::new(move |id, _| {
            let _ = match id {
                "keep" => resume::keep(copy.clone()),
                _ => ops::remove_item(&copy.partial),
            };
        }),
    });
    if !panels::is_open(PROGRESS_ID) {
        open_window.open_value(Progress);
    }
}

/// Whether Finder offers Merge for folder `from` against the folder of its name in `folder`: it holds items the other lacks
/// and no file both hold differs.
fn can_merge(from: &Path, folder: &Path) -> bool {
    let Some(target) = from.file_name().map(|name| folder.join(name)) else {
        return false;
    };
    let folders = [from, target.as_path()]
        .iter()
        .all(|path| fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir()));
    folders && ops::merge_plan(from, &target).is_some_and(|plan| !plan.is_empty())
}

/// Finder's conflict question: it names a newer or older item by the dates, the extension apart, and folders' merge.
fn conflict_message(from: &Path, target: &Path, moving: bool, merge: bool) -> String {
    let date = |path: &Path| {
        fs::symlink_metadata(path)
            .and_then(|metadata| metadata.modified())
            .ok()
    };
    let age = match (date(target), date(from)) {
        (Some(ours), Some(theirs)) if ours > theirs => "newer",
        (Some(ours), Some(theirs)) if ours < theirs => "older",
        _ => "same",
    };
    let Ok((name, is_dir)) = name_and_kind(from) else {
        return String::new();
    };
    let folder = is_dir && !moving;
    if folder {
        let merge = if merge { "yes" } else { "no" };
        return tr!("conflict-folder", name = name, age = age, merge = merge);
    }
    // Finder names the extension apart only when the name it shows hides it (PE63 against PE64).
    let shown_whole = platform::display_name(from) == name;
    let (stem, extension) = match (age, ops::split_extension(&name, is_dir)) {
        ("same", _) | (_, (_, "")) => (name.as_str(), "none"),
        _ if shown_whole => (name.as_str(), "none"),
        (_, split) => split,
    };
    let moving = if moving { "yes" } else { "no" };
    tr!(
        "conflict-item",
        name = stem,
        extension = extension,
        age = age,
        moving = moving
    )
}

fn name_and_kind(path: &Path) -> io::Result<(String, bool)> {
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    Ok((
        name.to_string_lossy().into_owned(),
        fs::symlink_metadata(path)?.is_dir(),
    ))
}

/// The window state that file operations read and change; each operation is one undo step.
#[derive(Clone, Copy)]
struct Files {
    history: State<History<Location>>,
    items: Memo<Rc<Vec<Item>>>,
    selection: State<Vec<usize>>,
    /// Column view's folder and chosen item past its first column (`views::column_target`).
    column: Memo<Option<(PathBuf, Vec<PathBuf>)>>,
    revision: State<u64>,
    undo: State<Vec<Step>>,
    redo: State<Vec<Step>>,
    reveal: State<Option<Reveal>>,
    renaming: State<Option<PathBuf>>,
    rename_text: State<String>,
    rename_suggestions: State<Vec<String>>,
    /// A broken link whose new original Fix Alias… is choosing.
    fixing: State<Option<PathBuf>>,
    prompt: State<Prompt>,
    alert_shown: State<bool>,
    queued: State<Vec<Prompt>>,
    runner: State<Runner>,
    preferences: Memo<Preferences>,
}

/// The window an operation on a thread reports to.
#[derive(Clone)]
struct Runner {
    window: u64,
}

/// What an operation on a thread hands back to its window.
enum Finished {
    /// A paste that ended (`Ok(None)`), stopped at a taken name (the item and whether Merge applies), or failed.
    Transfer(Transfer, io::Result<Option<(PathBuf, bool)>>),
    Step(Step, Option<(String, io::Error)>),
    /// An Undo (`true`) or a Redo: the step that reverts it and, if a change failed, the step left with the error.
    Reverted(bool, Step, Option<(Step, io::Error)>),
    Emptied(io::Result<()>),
    /// How many volumes share the disk of a volume to eject.
    Counted(platform::Volume, usize),
    /// An eject of the volume (`true`: Eject Only) that ended.
    Ejected(platform::Volume, bool, io::Result<()>),
    /// A Quick Action that did not start.
    QuickAction(io::Error),
    /// The operation has run for `progress::SHOWN_AFTER`: Finder opens its progress window then.
    Slow,
    /// The progress window's answer to a transfer's name conflict (`None` is Stop) and its «Aplicar a todo».
    Answer(Transfer, Option<Choice>, bool),
    /// What a tool of `org.malaysia.Tools1` asks of the window.
    Agent(Command),
    /// Another module's work for the UI thread.
    Ui(Box<dyn FnOnce(&OpenWindowAction) + Send>),
}

// Finder's Undo is app-wide: every browser window, Get Info and the Edit Tags popover share one stack, so every
// window's Edit ▸ Undo reads the same title.
type Stacks = (State<Vec<Step>>, State<Vec<Step>>);

thread_local! {
    static STACKS: Cell<Option<Stacks>> = const { Cell::new(None) };
}

/// The app's Undo and Redo stacks, made by the first window that asks.
pub fn undo_stacks() -> Stacks {
    STACKS.with(|stacks| {
        stacks.get().unwrap_or_else(|| {
            let made = (
                State::create_global(Vec::new()),
                State::create_global(Vec::new()),
            );
            stacks.set(Some(made));
            made
        })
    })
}

/// Records an edit made outside a browser window (Get Info, Edit Tags) as one undo step.
pub fn record(step: Step) {
    if step.changes.is_empty() {
        return;
    }
    let (mut undo, mut redo) = undo_stacks();
    undo.write().push(step);
    redo.write().clear();
}

static WAKES: AtomicU64 = AtomicU64::new(0);
static EMPTYING: AtomicBool = AtomicBool::new(false);
// An Undo or Redo under way on a thread: the steps revert in order, so the next one waits for the person to ask again.
static REVERTING: AtomicBool = AtomicBool::new(false);
// App-wide, as the Undo stacks: what an operation finished outlives the window that started it.
static FINISHED: Mutex<Vec<(u64, Finished)>> = Mutex::new(Vec::new());
static WINDOWS: Mutex<Vec<(u64, Publisher<u64>)>> = Mutex::new(Vec::new());

/// Wakes `window` to take what finished, or the first open window when it has closed.
fn wake(window: u64) {
    let windows = platform::lock(&WINDOWS);
    let waker = windows.iter().find(|(open, _)| *open == window);
    if let Some((_, waker)) = waker.or(windows.first()) {
        waker.send(WAKES.fetch_add(1, Ordering::Relaxed) + 1);
    }
}

/// Hands `command` to `window`, or to the first open window when it has closed.
pub fn command(window: u64, command: Command) {
    platform::lock(&FINISHED).push((window, Finished::Agent(command)));
    wake(window);
}

/// Records a change a tool made off the UI thread as one undo step, in the first open window, or in the next one
/// that opens.
pub fn record_from_thread(step: Step) {
    platform::lock(&FINISHED).push((0, Finished::Step(step, None)));
    wake(0);
}

/// Runs `work` on the UI thread in the first open window, the desktop one too, or in the next one that opens.
pub fn on_ui(work: impl FnOnce(&OpenWindowAction) + Send + 'static) {
    platform::lock(&FINISHED).push((0, Finished::Ui(Box::new(work))));
    wake(0);
}

/// What finished for `window`, and for windows that have closed.
fn finished_for(window: u64) -> Vec<Finished> {
    let open: Vec<u64> = platform::lock(&WINDOWS).iter().map(|(id, _)| *id).collect();
    let mut finished = platform::lock(&FINISHED);
    let (taken, left) = std::mem::take(&mut *finished)
        .into_iter()
        .partition(|(owner, _)| *owner == window || !open.contains(owner));
    *finished = left;
    taken.into_iter().map(|(_, done)| done).collect()
}

impl Runner {
    fn send(&self, finished: Finished) {
        platform::lock(&FINISHED).push((self.window, finished));
        wake(self.window);
    }
}

impl Files {
    fn current(&self) -> PathBuf {
        if let Some((folder, _)) = &*self.column.peek() {
            return folder.clone();
        }
        self.history
            .peek()
            .current()
            .as_local()
            .map(Path::to_path_buf)
            .unwrap_or_default()
    }

    fn selected(&self) -> Vec<PathBuf> {
        if let Some((_, chosen)) = &*self.column.peek() {
            return chosen.clone();
        }
        folder::chosen(&self.items.peek(), &self.selection.peek())
            .iter()
            .map(|item| item.path.clone())
            .collect()
    }

    fn alert(mut self, prompt: Prompt) {
        self.queued.write().push(prompt);
    }

    fn run_quick_action(self, id: String) {
        let (runner, paths) = (self.runner.peek().clone(), self.selected());
        // systemd gives the action its own unit over the session bus, which can hang.
        std::thread::spawn(move || {
            if let Err(error) = platform::run_quick_action(&paths, &id) {
                runner.send(Finished::QuickAction(error));
            }
        });
    }

    /// File ▸ Eject and the sidebar's eject button: a volume that shares its disk asks Eject or Eject All first.
    fn eject_asking(self, volume: platform::Volume) {
        let runner = self.runner.peek().clone();
        // UDisks2 answers the count over the system bus, which can hang: the window never waits on it.
        std::thread::spawn(move || {
            let count = platform::disk_volumes(&volume);
            runner.send(Finished::Counted(volume, count));
        });
    }

    /// Ejects the volume's disk, or only the volume; a disk in use asks to force it, as Finder's alert does.
    fn eject(self, volume: platform::Volume, force: bool, only: bool) {
        let runner = self.runner.peek().clone();
        // A dead network mount can hold umount or UDisks2 for good: the window never waits on it.
        std::thread::spawn(move || {
            let ejected = platform::eject(&volume, force, only);
            runner.send(Finished::Ejected(volume, only, ejected));
        });
    }

    fn ejected(self, volume: platform::Volume, only: bool, ejected: io::Result<()>) {
        match ejected {
            // Finder leaves the folders of a volume it ejects; a GVfs share's folder sends no change of its own.
            Ok(()) => {
                if volume
                    .path
                    .as_ref()
                    .is_some_and(|root| self.current().starts_with(root))
                {
                    self.select_in(home(), Vec::new());
                }
            }
            Err(error) if error.kind() == io::ErrorKind::ResourceBusy => {
                self.alert(Prompt::EjectBusy(volume, only))
            }
            Err(error) => self.notice(tr!("operation-failed"), error.to_string()),
        }
    }

    /// Quick Actions' Rotate Left or Right on the selected pictures, one undo step (Finder's QK20, QK21).
    fn rotate(self, clockwise: bool) {
        let paths = self.selected();
        let Some(first) = paths.first() else {
            return;
        };
        let name = platform::display_name(first);
        let mut changes = Vec::new();
        for path in &paths {
            match crate::rotate::rotate(path, clockwise) {
                Ok(()) => changes.push(ops::Change::Rotated {
                    path: path.clone(),
                    clockwise,
                }),
                Err(error) => {
                    self.notice(tr!("operation-failed"), error.to_string());
                    break;
                }
            }
        }
        icons::restyle(&paths);
        record(Step {
            action: if clockwise {
                "rotate-right"
            } else {
                "rotate-left"
            },
            name,
            count: changes.len(),
            changes,
        });
        // The rotated files are written anew, so the listing changes: keep them chosen through it.
        self.refresh(paths);
    }

    fn notice(self, title: impl Into<String>, message: impl Into<String>) {
        self.alert(Prompt::Notice(title.into(), message.into()));
    }

    fn alert_view(self) -> Alert {
        match self.prompt.read().clone() {
            Prompt::ReplaceSavedSearch {
                path,
                text,
                scope,
                to_sidebar,
            } => {
                let name = path
                    .file_name()
                    .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
                let folder = path
                    .parent()
                    .map(platform::display_name)
                    .unwrap_or_default();
                warning(
                    tr!("saved-search-exists", name = name),
                    tr!("saved-search-exists-hint", folder = folder),
                )
                .destructive()
                .confirm(tr!("replace"), move |_| {
                    self.write_saved_search(path.clone(), &text, &scope, to_sidebar)
                })
            }
            Prompt::SaveSearch {
                text,
                scope,
                name,
                to_sidebar,
            } => wide(Alert::new(tr!("save-search-title"), ""))
                // Wide for its 260 pt name field.
                .accessory_view(
                    VStack::new()
                        .spacing(8.0)
                        .cross_align(Alignment::Start)
                        .child(TextField::new(name, "").width(Size::px(260.0)))
                        .child(Checkbox::new(tr!("add-to-sidebar"), to_sidebar)),
                )
                .confirm(tr!("search-save"), move |_| {
                    self.save_search(&name.peek(), &text, &scope, *to_sidebar.peek())
                }),
            Prompt::EmptyTrash(trash) => warning(tr!("empty-trash-question"), tr!("cannot-undo"))
                .destructive()
                .confirm(tr!("empty-trash-button"), move |_| {
                    self.empty_trash(trash.clone())
                }),
            Prompt::Notice(title, message) => warning(title, message)
                .confirm(tr!("ok"), |_| {})
                .single_button(),
            // shortcut: Finder's button order for N6 was not seen on screen.
            Prompt::BrokenAlias(alias) => {
                let fixed = alias.clone();
                warning(
                    tr!("original-missing", name = platform::display_name(&alias)),
                    "",
                )
                .confirm(tr!("ok"), |_| {})
                .add_button(tr!("delete-alias"), move |_| {
                    self.trash_items(vec![alias.clone()])
                })
                .add_button(tr!("fix-alias"), move |_| {
                    let mut fixing = self.fixing;
                    fixing.set(Some(fixed.clone()));
                })
                .single_button()
            }
            Prompt::ExtensionChange {
                from,
                name,
                old,
                new,
            } => {
                let (title, apply, keep) = extension_question(&old, &new);
                // Finder's Keep appends the old extension to the typed name; Don't Add renames nothing.
                let kept = (!old.is_empty()).then(|| (from.clone(), format!("{name}{old}")));
                // Finder's default is Keep, on the right, and Use stands left of it (item-flows.md, "Invalid names").
                warning(title, tr!("extension-change-hint"))
                    .confirm(keep, move |_| {
                        if let Some((from, kept)) = kept.clone() {
                            self.rename_to(from, kept);
                        }
                    })
                    .cancel(apply, move |_| self.rename_to(from.clone(), name.clone()))
            }
            Prompt::EjectBusy(volume, only) => {
                warning(tr!("disk-in-use", name = volume.name.clone()), "")
                    .destructive()
                    .confirm(tr!("force-eject"), move |_| {
                        self.eject(volume.clone(), true, only)
                    })
            }
            // shortcut: Finder's button order and default were not seen on screen; Eject All is the default here.
            Prompt::EjectSeveral(volume, count) => {
                let name = volume.name.clone();
                let only = volume.clone();
                warning(
                    tr!("eject-several-question", count = count, name = name.clone()),
                    tr!("eject-several-hint", count = count, name = name),
                )
                .confirm(tr!("eject-all"), move |_| {
                    self.eject(volume.clone(), false, false)
                })
                .add_button(tr!("eject"), move |_| self.eject(only.clone(), false, true))
            }
            Prompt::DeleteImmediately(paths) => {
                let (count, name) = (
                    paths.len(),
                    paths
                        .first()
                        .map(|path| platform::display_name(path))
                        .unwrap_or_default(),
                );
                warning(
                    tr!("delete-question", count = count, name = name),
                    tr!("delete-warning", count = count),
                )
                .destructive()
                .confirm(tr!("delete-button"), move |_| self.delete_now(&paths))
            }
        }
    }

    /// Lists the folder again and selects `paths` once the new listing lands.
    fn refresh(self, paths: Vec<PathBuf>) {
        self.relist(paths, self.revision);
    }

    /// As `refresh`, going up `count`: the revision lists all again, a pane's own count its folder alone.
    fn relist(mut self, paths: Vec<PathBuf>, mut count: State<u64>) {
        let chosen = self.selection.peek().clone();
        let listed = self
            .items
            .peek()
            .iter()
            .map(|item| item.path.clone())
            .collect();
        self.reveal.set(Some(Reveal {
            paths,
            kept: Some((chosen, listed)),
        }));
        *count.write() += 1;
    }

    /// Runs `work` on a thread of its own, listed as `title` in the progress window, which opens if it runs long.
    fn background(
        self,
        title: String,
        item: PathBuf,
        work: impl FnOnce(&Job) -> Finished + Send + 'static,
    ) {
        let runner = self.runner.peek().clone();
        let job = progress::start(title, item);
        let (watched, watcher) = (job.clone(), runner.clone());
        std::thread::spawn(move || {
            std::thread::sleep(progress::SHOWN_AFTER);
            if progress::listed(&watched) {
                watcher.send(Finished::Slow);
            }
        });
        std::thread::spawn(move || {
            let finished = work(&job);
            progress::end(&job);
            runner.send(finished);
        });
    }

    /// Takes what an operation finished; Stop is no failure, so it raises no alert.
    fn take(self, done: Finished, open_window: &OpenWindowAction) {
        let failed = |error: &io::Error| !ops::is_stopped(error);
        match done {
            Finished::Transfer(transfer, Ok(Some((from, merge)))) => {
                self.ask(transfer, &from, merge, open_window)
            }
            Finished::Transfer(transfer, Ok(None)) => self.end_transfer(transfer),
            Finished::Transfer(mut transfer, Err(error)) => {
                if failed(&error) {
                    report(&transfer, &error, open_window);
                } else if let Some(partial) = transfer.partial.take() {
                    offer_resumable(&transfer, partial, open_window);
                }
                self.end_transfer(transfer)
            }
            Finished::Step(step, error) => {
                self.finish(step, error.filter(|(_, error)| failed(error)))
            }
            Finished::Reverted(undo, inverse, failed) => self.reverted(undo, inverse, failed),
            Finished::Emptied(emptied) => self.emptied(emptied),
            Finished::Counted(volume, 1) => self.eject(volume, false, false),
            Finished::Counted(volume, count) => self.alert(Prompt::EjectSeveral(volume, count)),
            Finished::Ejected(volume, only, ejected) => self.ejected(volume, only, ejected),
            Finished::QuickAction(error) => self.notice(tr!("operation-failed"), error.to_string()),
            Finished::Slow => {
                if !panels::is_open(PROGRESS_ID) {
                    open_window.open_value(Progress);
                }
            }
            Finished::Answer(transfer, choice, all) => self.resume(transfer, choice, all),
            Finished::Agent(_) => {}
            Finished::Ui(work) => work(open_window),
        }
    }

    fn finish(self, step: Step, error: Option<(String, io::Error)>) {
        self.refresh(
            step.changes
                .iter()
                .map(|change| change.path().to_path_buf())
                .collect(),
        );
        self.record(step);
        if let Some((title, error)) = error {
            self.notice(title, error.to_string());
        }
    }

    fn record(mut self, step: Step) {
        match step.action {
            _ if step.changes.is_empty() => {}
            // Finder registers no Undo for Make Alias or Compress, and Undo reads disabled after them (item-flows.md).
            "alias" | "compress" => {
                self.undo.write().clear();
                self.redo.write().clear();
            }
            // Archive Utility expands an archive, so Finder's own Undo stays as it was.
            "expand" => {}
            _ => {
                self.undo.write().push(step);
                self.redo.write().clear();
            }
        }
    }

    /// Runs `each` over `paths` until one fails, as one undo step named `action`; `failure` titles the alert for the failed path.
    fn apply(
        self,
        action: &'static str,
        paths: Vec<PathBuf>,
        failure: impl Fn(&Path) -> String,
        each: impl Fn(&Path) -> io::Result<Change>,
    ) {
        let Some(first) = paths.first() else {
            return;
        };
        let mut error = None;
        let changes: Vec<Change> = paths
            .iter()
            .map_while(|path| {
                each(path)
                    .map_err(|failed| error = Some((failure(path), failed)))
                    .ok()
            })
            .collect();
        self.finish(
            Step {
                action,
                name: platform::display_name(first),
                count: changes.len(),
                changes,
            },
            error,
        );
    }

    fn new_folder(self) {
        self.commit_rename();
        let made = ops::create_free(
            &self.current(),
            |n| ops::numbered(tr!("untitled-folder"), n),
            |path| fs::create_dir(path),
        );
        match made {
            Ok(folder) => {
                self.finish(
                    Step {
                        action: "new-folder",
                        name: String::new(),
                        count: 1,
                        changes: vec![Change::Created(folder.clone())],
                    },
                    None,
                );
                self.edit_name(&folder);
            }
            Err(error) => self.notice(tr!("operation-failed"), error.to_string()),
        }
    }

    fn new_folder_with_selection(self) {
        self.commit_rename();
        let selected = self.selected();
        let Some(first) = selected.first() else {
            return;
        };
        let made = ops::create_free(
            &self.current(),
            |n| ops::numbered(tr!("folder-with-items"), n),
            |path| fs::create_dir(path),
        );
        let folder = match made {
            Ok(folder) => folder,
            Err(error) => return self.notice(tr!("operation-failed"), error.to_string()),
        };
        let mut error = None;
        let moved = selected.iter().map_while(|from| {
            let to = folder.join(from.file_name()?);
            ops::move_item(from, &to, &|_| true)
                .map(|()| Change::Moved(from.clone(), to))
                .map_err(|failed| error = Some((tr!("operation-failed").to_owned(), failed)))
                .ok()
        });
        let changes: Vec<Change> = [Change::Created(folder.clone())]
            .into_iter()
            .chain(moved)
            .collect();
        self.finish(
            Step {
                action: "new-folder-with",
                name: platform::display_name(first),
                count: changes.len() - 1,
                changes,
            },
            error,
        );
        self.edit_name(&folder);
    }

    /// The Rename window's names, in turn, as one Undo step; a refused or taken name stops it there.
    fn rename_all(self, planned: Vec<(PathBuf, String)>) {
        let name = planned
            .first()
            .map(|(path, _)| platform::display_name(path))
            .unwrap_or_default();
        let refused = batch_rename::clashes(&planned)
            || planned.iter().any(|(from, name)| {
                let changes = from
                    .file_name()
                    .is_some_and(|old| old.to_string_lossy() != name.as_str());
                changes && (name.is_empty() || ops::refusal(name).is_some())
            });
        let mut error = refused.then(|| {
            let refused = io::ErrorKind::InvalidInput.into();
            (tr!("rename-failed").to_owned(), refused)
        });
        let steps = match refused {
            true => Vec::new(),
            false => batch_rename::steps(&planned),
        };
        let changes: Vec<Change> = steps
            .into_iter()
            .map_while(|(from, to)| {
                ops::rename_item(&from, &to)
                    .map(|()| Change::Moved(from, to))
                    .map_err(|failed| error = Some((tr!("rename-failed").to_owned(), failed)))
                    .ok()
            })
            .collect();
        self.finish(
            Step {
                action: "rename",
                name,
                // A parked item takes two renames.
                count: changes.len().min(planned.len()),
                changes,
            },
            error,
        );
    }

    /// Duplicate, or Duplicate Exactly (`exact`), which keeps the owner and group as Finder's ⌥⇧ alternate.
    fn duplicate(self, exact: bool) {
        let paths = self.selected();
        let Some(first) = paths.first() else {
            return;
        };
        let name = platform::display_name(first);
        let title = tr!(
            "duplicating-items",
            count = paths.len(),
            name = name.clone(),
            folder = platform::display_name(&self.current())
        );
        let preparing = tr!(
            "preparing-duplicate",
            folder = platform::display_name(&self.current())
        );
        self.background(title, first.clone(), move |job| {
            job.prepare(preparing);
            job.set_total(paths.iter().map(|path| info::measure(path).0).sum());
            let mut error = None;
            let changes: Vec<Change> = paths
                .iter()
                .take_while(|_| !job.stopped())
                .map_while(|from| {
                    duplicate_one(from, job, exact)
                        .map_err(|failed| {
                            error = Some((tr!("duplicate-failed").to_owned(), failed))
                        })
                        .ok()
                })
                .collect();
            Finished::Step(
                Step {
                    action: "duplicate",
                    name,
                    count: changes.len(),
                    changes,
                },
                error,
            )
        });
    }

    // Finder's alias is a bookmark file; a freedesktop file manager makes a symlink, which Fushi also makes on macOS.
    fn make_alias(self) {
        self.apply(
            "alias",
            self.selected(),
            |_| tr!("operation-failed").to_owned(),
            |from| {
                let (name, is_dir) = name_and_kind(from)?;
                let parent = from.parent().ok_or(io::ErrorKind::InvalidInput)?;
                ops::create_free(
                    parent,
                    |n| ops::renamed(&name, is_dir, n, alias_stem),
                    |to| symlink(from, to),
                )
                .map(Change::Created)
            },
        );
    }

    fn show_original(self) {
        let Some(alias) = self.selected().into_iter().find(|path| path.is_symlink()) else {
            return;
        };
        let Some((original, folder)) = fs::canonicalize(&alias).ok().and_then(|original| {
            let folder = original.parent()?.to_path_buf();
            Some((original, folder))
        }) else {
            return self.alert(Prompt::BrokenAlias(alias));
        };
        self.select_in(folder, vec![original]);
    }

    /// Shows `folder` with `paths` selected, at once when the window already shows it.
    fn select_in(mut self, folder: PathBuf, paths: Vec<PathBuf>) {
        if folder == self.current() {
            let indices = self
                .items
                .peek()
                .iter()
                .enumerate()
                .filter(|(_, item)| paths.contains(&item.path))
                .map(|(index, _)| index)
                .collect();
            self.selection.set(indices);
        } else {
            self.reveal.set(Some(Reveal { paths, kept: None }));
            self.history.write().push(Location::Local(folder));
        }
    }

    /// FileManager1 and a second `fushi`: a window per folder, with the items selected, or their Info windows.
    pub fn show(self, request: ShowRequest, open_window: &OpenWindowAction) {
        match request.show {
            Show::Folders => {
                for folder in request.paths.into_iter().filter(|path| path.is_dir()) {
                    open_window.open_value(Open::at(Location::Local(folder), Vec::new()));
                }
            }
            Show::Items => {
                let mut folders: Vec<(PathBuf, Vec<PathBuf>)> = Vec::new();
                for path in request.paths {
                    let Some(folder) = path.parent().map(Path::to_path_buf) else {
                        continue;
                    };
                    match folders.iter_mut().find(|(known, _)| *known == folder) {
                        Some((_, select)) => select.push(path),
                        None => folders.push((folder, vec![path])),
                    }
                }
                for (folder, select) in folders {
                    open_window.open_value(Open::at(Location::Local(folder), select));
                }
            }
            Show::Servers => (request.paths.iter())
                .filter_map(|uri| Open::server(uri))
                .for_each(|open| open_window.open_value(open)),
            Show::ItemProperties => request
                .paths
                .into_iter()
                .for_each(|path| open_window.open_value(Info(path))),
        }
    }

    /// File ▸ Compress: the items into "name.zip", or "Archive.zip" for several, beside them, on a thread.
    fn compress(self) {
        let selected = self.selected();
        let Some(first) = selected.first() else {
            return;
        };
        let name = match selected.len() {
            1 => first
                .file_name()
                .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
            _ => tr!("archive-name").to_owned(),
        };
        // «Archivo» and a folder's name have no extension to keep; a file's does, so its number goes before it.
        let whole = selected.len() > 1 || first.is_dir();
        let (folder, first_name) = (self.current(), platform::display_name(first));
        let title = tr!(
            "compressing-items",
            count = selected.len(),
            name = first_name.clone(),
            archive = format!("{name}.zip")
        );
        let preparing = tr!(
            "preparing-compress",
            folder = platform::display_name(&folder)
        );
        self.background(title, first.clone(), move |job| {
            job.prepare(preparing);
            job.set_total(selected.iter().map(|path| info::measure(path).0).sum());
            let made = ops::create_free(
                &folder,
                |n| archive_name(&name, whole, n),
                |archive| crate::zip::compress(&selected, archive, &|bytes| job.advance(bytes)),
            );
            let (changes, error) = match made {
                Ok(archive) => (vec![Change::Created(archive)], None),
                Err(error) => (Vec::new(), Some((tr!("compress-failed").to_owned(), error))),
            };
            Finished::Step(
                Step {
                    action: "compress",
                    name: first_name,
                    count: selected.len(),
                    changes,
                },
                error,
            )
        });
    }

    /// Opening a ZIP archive expands it beside itself, as Finder hands it to Archive Utility.
    fn expand(self, archive: &Path) {
        let (archive, name) = (archive.to_path_buf(), platform::display_name(archive));
        self.background(
            tr!("expanding-item", name = name.clone()),
            archive.clone(),
            move |job| {
                let (changes, error) = match ops::expand(&archive, &|| !job.stopped()) {
                    Ok(placed) => (vec![Change::Created(placed)], None),
                    Err(error) if ops::is_stopped(&error) => (Vec::new(), None),
                    Err(error) => (
                        Vec::new(),
                        Some((tr!("operation-failed").to_owned(), error)),
                    ),
                };
                Finished::Step(
                    Step {
                        action: "expand",
                        name,
                        count: 1,
                        changes,
                    },
                    error,
                )
            },
        );
    }

    /// One Info window per selected item, or for the folder when nothing is selected, as Finder's ⌘I.
    fn get_info(self, open_window: &OpenWindowAction) {
        let selected = self.selected();
        // A device's root opens Finder's device page; its items have no local file to describe.
        let location = self.history.peek().current().clone();
        if let Some((udid, path)) = location.on_device() {
            if selected.is_empty() && path == "/" {
                open_window.open_value(crate::device_page::DevicePage(udid.to_owned()));
            }
            return;
        }
        let paths = match selected.is_empty() {
            true => vec![self.current()],
            false => selected,
        };
        paths
            .into_iter()
            .for_each(|path| open_window.open_value(Info(path)));
    }

    fn open_with(self, app: &App) {
        let failed = self
            .selected()
            .iter()
            .filter(|path| !path.is_dir())
            .find_map(|path| platform::open_with(path, app).err());
        if let Some(error) = failed {
            self.notice(tr!("operation-failed"), error.to_string());
        }
    }

    /// Edit ▸ Paste copies the board's items here, Move Item Here (`moving`) moves them.
    fn paste(self, moving: bool, exact: bool) {
        let Some(sources) = Pasteboard::general().paste::<Vec<PathBuf>>() else {
            return;
        };
        self.transfer_to(sources, self.current(), moving, exact);
    }

    /// Copies or moves `sources` into `folder` as Paste does, asking about taken names in the progress window.
    fn transfer_to(self, sources: Vec<PathBuf>, folder: PathBuf, moving: bool, exact: bool) {
        if sources.is_empty() || self.copied_from_device(&sources, &folder) {
            return;
        }
        if let Some(source) = sources.iter().find(|source| ops::inside(&folder, source)) {
            return self.notice(
                tr!("paste-into-itself", name = platform::display_name(source)),
                "",
            );
        }
        let name = sources
            .first()
            .map(|first| platform::display_name(first))
            .unwrap_or_default();
        self.transfer(Transfer {
            moving,
            exact,
            folder,
            left: sources,
            changes: Vec::new(),
            all: None,
            name,
            partial: None,
        });
    }

    /// «Reanudar copia»: copies what the kept copy had left into its folder.
    // shortcut: the interrupted item is copied again whole, not from its last byte; continue its bytes if large items
    // make that slow.
    fn resume_copy(self, copy: resume::Resumable) {
        match ops::remove_item(&copy.partial) {
            Ok(()) => self.transfer_to(copy.left, copy.folder, false, false),
            Err(error) => self.notice(tr!("operation-failed"), error.to_string()),
        }
    }

    /// ⌃0: the selected items lose every tag, one undo step (Finder's N79.2).
    fn clear_tags(self) {
        let paths = self.selected();
        let changes: Vec<Change> = paths
            .iter()
            .filter_map(|path| {
                let before = tags::tags(path);
                if before.is_empty() {
                    return None;
                }
                match tags::set_tags(path, &[]) {
                    Ok(()) => Some(Change::Tagged {
                        path: path.clone(),
                        before,
                        after: Vec::new(),
                    }),
                    Err(error) => {
                        self.notice(tr!("operation-failed"), error.to_string());
                        None
                    }
                }
            })
            .collect();
        icons::restyle(&paths);
        self.record(Step {
            action: "tag-clear",
            name: String::new(),
            count: changes.len(),
            changes,
        });
        // A listing sorted or grouped by tags reorders; the selection follows its items, not their rows.
        self.refresh(paths);
    }

    fn toggle_tag(self, paths: &[PathBuf], name: &str) -> bool {
        let adding = !tags::all_have(paths, name);
        let before: Vec<Vec<String>> = paths.iter().map(|path| tags::tags(path)).collect();
        let added = match tags::toggle(paths, name) {
            Err(error) => {
                self.notice(tr!("operation-failed"), error.to_string());
                false
            }
            Ok(()) => {
                let changes: Vec<Change> = paths
                    .iter()
                    .zip(before)
                    .filter_map(|(path, before)| {
                        let after = tags::tags(path);
                        (after != before).then(|| Change::Tagged {
                            path: path.clone(),
                            before,
                            after,
                        })
                    })
                    .collect();
                self.record(Step {
                    action: if adding { "tag-add" } else { "tag-remove" },
                    name: name.to_owned(),
                    count: changes.len(),
                    changes,
                });
                adding
            }
        };
        icons::restyle(paths);
        self.refresh(paths.to_vec());
        added
    }

    /// A drop into `folder`, as Finder's: a move within a volume and a copy across one; ⌥ copies, ⌘ moves
    /// and ⌥⌘ makes aliases there. Items dropped into themselves are left out.
    fn drop_into(self, sources: Vec<PathBuf>, folder: PathBuf) {
        if self.copied_from_device(&sources, &folder) {
            return;
        }
        let sources: Vec<PathBuf> = sources
            .into_iter()
            .filter(|source| !ops::inside(&folder, source))
            .collect();
        // A drop on the Trash is Move to Trash, so the trash records each item and Put Back finds it.
        let trash = platform::places(&home())
            .into_iter()
            .any(|place| place.kind == PlaceKind::Trash && place.path == folder);
        if trash {
            return self.trash_items(sources);
        }
        let Some(first) = sources.first() else {
            return;
        };
        let same_volume = first
            .symlink_metadata()
            .and_then(|from| fs::metadata(&folder).map(|to| from.dev() == to.dev()))
            .unwrap_or(false)
            // GVfs's shares are all on one device.
            && share_of(first) == share_of(&folder);
        let name = platform::display_name(first);
        match views::drop_operation(bk::platform::modifier_flags(), same_volume) {
            views::DropOperation::Alias => self.apply(
                "alias",
                sources,
                |_| tr!("operation-failed").to_owned(),
                |from| {
                    let (name, is_dir) = name_and_kind(from)?;
                    ops::create_free(
                        &folder,
                        |n| ops::renamed(&name, is_dir, n, alias_stem),
                        |to| symlink(from, to),
                    )
                    .map(Change::Created)
                },
            ),
            operation => self.transfer(Transfer {
                moving: operation == views::DropOperation::Move,
                exact: false,
                folder,
                left: sources,
                changes: Vec::new(),
                all: None,
                name,
                partial: None,
            }),
        }
    }

    /// Copies `sources` off an iOS device into `folder` when they come from one, and says whether they did; a device
    /// takes nothing, so items dropped or pasted onto one are refused.
    fn copied_from_device(self, sources: &[PathBuf], folder: &Path) -> bool {
        if crate::location::device_item(folder).is_some() || folder.as_os_str().is_empty() {
            return true;
        }
        let items: Vec<Location> = sources
            .iter()
            .filter_map(|source| crate::location::device_item(source))
            .collect();
        if items.is_empty() {
            return false;
        }
        let folder = folder.to_path_buf();
        let name = items[0].display_name();
        let title = tr!(
            "copying-items",
            count = items.len(),
            name = name.clone(),
            folder = platform::display_name(&folder)
        );
        let preparing = tr!("preparing-copy", folder = platform::display_name(&folder));
        self.background(title, PathBuf::from(items[0].to_uri()), move |job| {
            job.prepare(preparing);
            let on_device =
                |item: &Location| item.on_device().map(|(udid, path)| (udid.to_owned(), path));
            job.set_total(
                items
                    .iter()
                    .filter_map(|item| {
                        let (udid, path) = on_device(item)?;
                        crate::idevice::size(&udid, &path).ok()
                    })
                    .sum(),
            );
            let mut changes = Vec::new();
            let mut error = None;
            for item in &items {
                let Some((udid, path)) = on_device(item) else {
                    continue;
                };
                let name = item.file_name().unwrap_or_default();
                let phone = crate::idevice::phone(&udid);
                let is_dir = crate::idevice::info(&udid, &path).is_ok_and(|info| info.is_dir);
                let copied = Cell::new(0u64);
                // shortcut: a taken name keeps both, as Finder's Keep Both, without asking; ask through the progress
                // window as `transfer` does if people want Replace.
                let placed = ops::create_free(
                    &folder,
                    |n| ops::renamed(&name, is_dir, n, ops::numbered),
                    |to| {
                        crate::idevice::copy_out(&udid, &path, to, &mut |bytes| {
                            let more = job.advance(bytes.saturating_sub(copied.get()));
                            copied.set(bytes);
                            more
                        })
                        .map(drop)
                    },
                );
                match placed {
                    Ok(to) => changes.push(Change::Created(to)),
                    Err(failed) => {
                        error = (!ops::is_stopped(&failed)
                            && failed.kind() != io::ErrorKind::Interrupted)
                            .then(|| device_copy_failure(phone.as_ref(), &name, failed));
                        break;
                    }
                }
            }
            Finished::Step(
                Step {
                    action: "copy",
                    name,
                    count: changes.len(),
                    changes,
                },
                error,
            )
        });
        true
    }

    /// Opens a file on an iOS device: copied into a folder of its own (`idevice::copy_to_open`), then opened from there.
    fn open_from_device(self, item: Location) {
        let Some((udid, path)) = item.on_device().map(|(udid, path)| (udid.to_owned(), path))
        else {
            return;
        };
        let name = item.file_name().unwrap_or_default();
        let title = tr!(
            "copying-items",
            count = 1,
            name = name.clone(),
            folder = name.clone()
        );
        self.background(title, PathBuf::from(item.to_uri()), move |job| {
            let phone = crate::idevice::phone(&udid);
            let opened = crate::idevice::copy_to_open(&udid, &path, &name, &mut |_| !job.stopped());
            match opened {
                Ok(target) => {
                    platform::open(&target);
                    Finished::Step(Step::default(), None)
                }
                Err(error) => Finished::Step(
                    Step::default(),
                    Some(device_copy_failure(phone.as_ref(), &name, error)),
                ),
            }
        });
    }

    /// Places the items left on a thread until one's name is taken here; then asks as Finder does.
    fn transfer(self, transfer: Transfer) {
        self.run_transfer(transfer, None);
    }

    fn run_transfer(self, transfer: Transfer, first: Option<Choice>) {
        let (count, name) = (transfer.left.len(), transfer.name.clone());
        let folder = platform::display_name(&transfer.folder);
        let title = match transfer.moving {
            true => tr!(
                "moving-items",
                count = count,
                name = name,
                folder = folder.clone()
            ),
            false => tr!(
                "copying-items",
                count = count,
                name = name,
                folder = folder.clone()
            ),
        };
        let preparing = match transfer.moving {
            true => tr!("preparing-move", folder = folder),
            false => tr!("preparing-copy", folder = folder),
        };
        let item = transfer.left.first().cloned().unwrap_or_default();
        self.background(title, item, move |job| {
            job.prepare(preparing);
            let mut transfer = transfer;
            let outcome = place_left(&mut transfer, first, job);
            Finished::Transfer(transfer, outcome)
        });
    }

    /// Asks about `from`'s taken name in the progress window, as Finder does; the answer brings the transfer back, so
    /// several run at once.
    fn ask(self, transfer: Transfer, from: &Path, merge: bool, open_window: &OpenWindowAction) {
        let message = from
            .file_name()
            .map(|name| conflict_message(from, &transfer.folder.join(name), transfer.moving, merge))
            .unwrap_or_default();
        let more = transfer.left.len() > 1;
        // Finder's buttons, left to right, Replace last as the default.
        let buttons = [
            Some(("keep-both", tr!("keep-both").to_owned())),
            merge.then(|| ("merge", tr!("merge").to_owned())),
            more.then(|| ("skip", tr!("skip").to_owned())),
            Some(("stop", tr!("stop").to_owned())),
            Some(("replace", tr!("replace").to_owned())),
        ];
        let runner = self.runner.peek().clone();
        progress::ask(progress::Question {
            heading: None,
            message,
            item: from.to_path_buf(),
            buttons: buttons.into_iter().flatten().collect(),
            marked: false,
            apply_all: more,
            reply: Box::new(move |id, all| {
                let choice = match id {
                    "replace" => Some(Choice::Replace),
                    "keep-both" => Some(Choice::KeepBoth),
                    "merge" => Some(Choice::Merge),
                    "skip" => Some(Choice::Skip),
                    _ => None,
                };
                runner.send(Finished::Answer(transfer.clone(), choice, all));
            }),
        });
        if !panels::is_open(PROGRESS_ID) {
            open_window.open_value(Progress);
        }
    }

    /// Delete Immediately…: removes the items for good, after Finder's alert, with no Undo.
    // On a thread listed in the progress window (MT13), so a large delete leaves the window free; Stop ends it
    // between items.
    fn delete_now(self, paths: &[PathBuf]) {
        let Some(first) = paths.first().cloned() else {
            return;
        };
        let (paths, name) = (paths.to_vec(), platform::display_name(&first));
        let title = tr!("deleting-items", count = paths.len(), name = name.clone());
        self.background(title, first, move |job| {
            // Every item goes, failed ones included: Finder keeps removing, and only the first failure is
            // reported.
            let mut error = None;
            for path in &paths {
                if job.stopped() {
                    break;
                }
                if let Err(failed) = ops::remove_item_until(path, &|| !job.stopped())
                    && failed.kind() != io::ErrorKind::Interrupted
                {
                    error.get_or_insert((tr!("operation-failed").to_owned(), failed));
                }
            }
            Finished::Step(
                Step {
                    action: "delete",
                    name,
                    count: 0,
                    changes: Vec::new(),
                },
                error,
            )
        });
    }

    /// Opens each selected folder in a window of its own, or a tab of this one, as Open in New Window or Tab; files
    /// open in their app.
    // Finder's Action menu opens the shown folder while nothing is selected.
    fn open_in_windows(self, open_window: &OpenWindowAction, tabbed: bool) {
        let selected = self.selected();
        let paths = match selected.is_empty() {
            true => vec![self.current()],
            false => selected,
        };
        for path in paths {
            match path.is_dir() {
                true => open_folder(open_window, Location::Local(path), tabbed),
                false => platform::open(&path),
            }
        }
    }

    /// The conflict question's answer: `None` is Stop, which keeps what was already placed.
    fn resume(self, mut transfer: Transfer, choice: Option<Choice>, all: bool) {
        let Some(choice) = choice else {
            return self.end_transfer(transfer);
        };
        if all {
            transfer.all = Some(choice);
        }
        self.run_transfer(transfer, Some(choice));
    }

    fn end_transfer(self, transfer: Transfer) {
        let count = transfer
            .changes
            .iter()
            .filter(|change| !matches!(change, Change::Trashed { .. }))
            .count();
        let action = match transfer.moving {
            true => "move",
            false => "copy",
        };
        self.finish(
            Step {
                action,
                name: transfer.name,
                count,
                changes: transfer.changes,
            },
            None,
        );
    }

    fn move_to_trash(self) {
        self.trash_items(self.selected());
    }

    /// Move to Trash on a thread listed in the progress window (MT8), which Stop ends between items; one undo step.
    fn trash_items(self, mut paths: Vec<PathBuf>) {
        paths.retain(|path| !ops::is_mount_point(path));
        // A server or a cloud account has no Trash: Finder asks, then deletes for good.
        if paths.iter().any(|path| platform::on_share(path)) {
            return self.alert(Prompt::DeleteImmediately(paths));
        }
        let Some(first) = paths.first().cloned() else {
            return;
        };
        let name = platform::display_name(&first);
        let title = tr!("trashing-items", count = paths.len(), name = name.clone());
        self.background(title, first, move |job| {
            // Every item goes, failed ones included: Finder keeps trashing, and only the first failure is
            // reported.
            let mut error = None;
            let changes: Vec<Change> = paths
                .iter()
                .take_while(|_| !job.stopped())
                .filter_map(|path| match trash::trash_item(path) {
                    Ok(trashed) => Some(Change::Trashed {
                        original: path.clone(),
                        trashed,
                    }),
                    Err(failed) => {
                        error.get_or_insert((tr!("trash-failed").to_owned(), failed));
                        None
                    }
                })
                .collect();
            Finished::Step(
                Step {
                    action: "move",
                    name,
                    count: changes.len(),
                    changes,
                },
                error,
            )
        });
    }

    fn put_back(self) {
        if EMPTYING.load(Ordering::Relaxed) {
            return self.notice(tr!("operation-in-progress"), "");
        }
        self.apply(
            "move",
            self.selected(),
            |path| {
                tr!(
                    "put-back-failed",
                    count = 1,
                    name = platform::display_name(path)
                )
            },
            |trashed| {
                let original = trash::original_path(trashed).ok_or(io::ErrorKind::NotFound)?;
                trash::put_back(trashed, &original).map(|()| Change::Created(original))
            },
        );
    }

    fn empty_trash(mut self, trashes: Vec<PathBuf>) {
        let Some(first) = trashes.first().cloned() else {
            return;
        };
        // A step that would put back an erased item could bring back another one trashed under its name.
        self.undo.write().retain(|step| !step.trashes());
        self.redo.write().retain(|step| !step.trashes());
        EMPTYING.store(true, Ordering::Relaxed);
        self.background(tr!("emptying-trash").to_owned(), first, move |_| {
            let emptied = trashes
                .iter()
                .try_for_each(|files| trash::empty_trash(files));
            // Reset here, on the thread: no window has to live to take the result.
            EMPTYING.store(false, Ordering::Relaxed);
            Finished::Emptied(emptied)
        });
    }

    fn emptied(self, emptied: io::Result<()>) {
        if let Err(error) = emptied {
            self.notice(tr!("operation-failed"), error.to_string());
        }
        self.refresh(Vec::new());
    }

    /// Undo (`true`) and Redo of the Edit menu: reverts the stack's last step, on a thread when it moves items back
    /// across disks, as that copies them.
    fn revert(mut self, undo: bool) {
        if REVERTING.load(Ordering::Relaxed) {
            return self.notice(tr!("operation-in-progress"), "");
        }
        let popped = match undo {
            true => self.undo.write().pop(),
            false => self.redo.write().pop(),
        };
        let Some(step) = popped else {
            return;
        };
        let copied = step.moved_across_disks();
        let Some(first) = copied.first().cloned() else {
            let (inverse, failed) = step.revert(&|_| true);
            return self.reverted(undo, inverse, failed);
        };
        REVERTING.store(true, Ordering::Relaxed);
        self.background(step_title(undo, &step), first, move |job| {
            job.prepare(tr!("calculating-size").to_owned());
            job.set_total(copied.iter().map(|path| info::measure(path).0).sum());
            let (inverse, failed) = step.revert(&|bytes| job.advance(bytes));
            // Reset here, on the thread: no window has to live to take the result.
            REVERTING.store(false, Ordering::Relaxed);
            Finished::Reverted(undo, inverse, failed)
        });
    }

    /// Keeps what redoes a reverted step, and a step a failure or Stop left half reverted, in their stacks.
    fn reverted(self, undo: bool, inverse: Step, failed: Option<(Step, io::Error)>) {
        let (mut from, mut to) = match undo {
            true => (self.undo, self.redo),
            false => (self.redo, self.undo),
        };
        self.refresh(
            inverse
                .changes
                .iter()
                .map(|change| change.path().to_path_buf())
                .collect(),
        );
        if !inverse.changes.is_empty() {
            to.write().push(inverse);
        }
        if let Some((left, error)) = failed {
            from.write().push(left);
            if !ops::is_stopped(&error) {
                self.notice(tr!("operation-failed"), error.to_string());
            }
        }
    }

    fn edit_name(mut self, path: &Path) {
        let name = path
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        // A hidden extension stays out of the field, as Finder's, and comes back on commit.
        let hidden = platform::hides_extension(path);
        let unextended = |name: String| match hidden {
            true => ops::split_extension(&name, false).0.to_owned(),
            false => name,
        };
        let suggestions = match bk::app::load_defaults::<Preferences>(ID).suggest_file_names {
            true => {
                let siblings: Vec<String> = self
                    .items
                    .peek()
                    .iter()
                    .filter_map(|item| Some(item.path.file_name()?.to_string_lossy().into_owned()))
                    .collect();
                suggest::names(path, path.is_dir(), &siblings)
            }
            false => Vec::new(),
        };
        self.rename_suggestions
            .set(suggestions.into_iter().map(unextended).collect());
        self.rename_text.set(unextended(name));
        self.renaming.set(Some(path.to_path_buf()));
    }

    fn start_renaming_at(self, index: usize) {
        let items = self.items.peek();
        let named = items.get(index).filter(|item| item.stack.is_empty());
        let path = named.map(|item| item.path.clone());
        drop(items);
        if let Some(path) = path {
            self.edit_name(&path);
        }
    }

    fn start_renaming(self) {
        if let [index] = self.selection.peek()[..] {
            self.start_renaming_at(index);
        }
    }

    fn rename(self) -> Option<Rename> {
        let renaming = self.renaming.read();
        let items = self.items.read();
        let index = items
            .iter()
            .position(|item| Some(&item.path) == renaming.as_ref())?;
        Some(Rename {
            index,
            name: self.rename_text,
            stem: match platform::hides_extension(&items[index].path) {
                true => self.rename_text.peek().chars().count(),
                false => ops::stem_len(&items[index].name, items[index].is_dir),
            },
            suggestions: self.rename_suggestions.read().clone(),
            commit: Callback::new(move |()| self.commit_rename()),
            cancel: Callback::new(move |()| {
                let mut renaming = self.renaming;
                renaming.set(None);
            }),
        })
    }

    fn commit_rename(mut self) {
        let Some(from) = self.renaming.peek().clone() else {
            return;
        };
        self.renaming.set(None);
        let mut name = self.rename_text.peek().clone();
        let old = from
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        if !name.is_empty() && platform::hides_extension(&from) {
            name.push_str(ops::split_extension(&old, false).1);
        }
        if name.is_empty() || name == old {
            return;
        }
        let unusable = || {
            self.notice(
                tr!("name-unusable", name = name.clone()),
                tr!("name-unusable-hint"),
            )
        };
        match ops::refusal(&name) {
            Some(Refusal::Dot) => return self.notice(tr!("name-begins-with-dot"), ""),
            Some(Refusal::Unusable) => return unusable(),
            None => {}
        }
        let is_dir = fs::symlink_metadata(&from).is_ok_and(|metadata| metadata.is_dir());
        let (old_extension, new_extension) = (
            ops::split_extension(&old, is_dir).1,
            ops::split_extension(&name, is_dir).1,
        );
        if !old_extension.eq_ignore_ascii_case(new_extension)
            && self.preferences.peek().warn_before_changing_extension
        {
            return self.alert(Prompt::ExtensionChange {
                from,
                old: old_extension.to_owned(),
                new: new_extension.to_owned(),
                name,
            });
        }
        self.rename_to(from, name);
    }

    /// Saves the search as `name` in the saved searches' folder and, with `to_sidebar`, lists it under Favorites; a name
    /// the disk refuses is told, and one in use asks the save panel's replace question first.
    fn save_search(self, name: &str, text: &str, scope: &Path, to_sidebar: bool) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        if ops::refusal(name).is_some() {
            return self.notice(tr!("name-unusable", name = name.to_owned()), "");
        }
        let path = platform::saved_searches_dir()
            .join(format!("{name}.{}", platform::SAVED_SEARCH_EXTENSION));
        match path.exists() {
            true => self.alert(Prompt::ReplaceSavedSearch {
                path,
                text: text.to_owned(),
                scope: scope.to_path_buf(),
                to_sidebar,
            }),
            false => self.write_saved_search(path, text, scope, to_sidebar),
        }
    }

    fn write_saved_search(self, path: PathBuf, text: &str, scope: &Path, to_sidebar: bool) {
        let dir = platform::saved_searches_dir();
        if let Err(error) =
            fs::create_dir_all(&dir).and_then(|()| platform::save_search(&path, text, scope))
        {
            return self.notice(tr!("operation-failed"), error.to_string());
        }
        let mut listed = self.preferences.peek().saved_searches.clone();
        if to_sidebar && !listed.contains(&path) {
            listed.push(path);
            let _ = set_default(ID, "saved_searches", &listed);
        }
    }

    /// Renames `from` to `name` as one undo step, or tells why it cannot.
    fn rename_to(self, from: PathBuf, name: String) {
        let old = from
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        if name == old {
            return;
        }
        let to = from.with_file_name(&name);
        match ops::rename_item(&from, &to) {
            Ok(()) => {
                // A press elsewhere commits too: what is selected now stays selected, the renamed item by its new name.
                let selected = self
                    .selected()
                    .into_iter()
                    .map(|path| if path == from { to.clone() } else { path })
                    .collect();
                self.record(Step {
                    action: "rename",
                    name: old,
                    count: 1,
                    changes: vec![Change::Moved(from, to)],
                });
                self.refresh(selected);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                let is_dir = fs::symlink_metadata(&from).is_ok_and(|metadata| metadata.is_dir());
                let taken = match ops::split_extension(&name, is_dir) {
                    (stem, "") => tr!("name-taken", name = stem),
                    (stem, extension) => {
                        tr!("name-extension-taken", name = stem, extension = extension)
                    }
                };
                self.notice(taken, "")
            }
            Err(error) if error.kind() == io::ErrorKind::InvalidFilename => self.notice(
                tr!("name-unusable", name = name.clone()),
                tr!("name-unusable-hint"),
            ),
            Err(error) => self.notice(tr!("rename-failed"), error.to_string()),
        }
    }
}

// Finder lists the recent folders by name, then "Clear Menu" (docs/finder-menus.md, Go ▸ Recent Folders).
fn recent_folder_items(folders: &[PathBuf]) -> Vec<MenuItem> {
    let mut named: Vec<(usize, String)> = folders
        .iter()
        .map(|folder| platform::display_name(folder))
        .enumerate()
        .collect();
    named.sort_by(|a, b| folder::natural_order(&a.1, &b.1));
    named
        .into_iter()
        .map(|(index, name)| MenuItem::action(format!("{RECENT_FOLDER}{index}"), name))
        .chain([
            MenuItem::Separator,
            MenuItem::action(CLEAR_RECENT_FOLDERS, tr!("clear-menu")),
        ])
        .collect()
}

// Finder's window is AppKit's white `windowBackgroundColor`, not SwiftUI's gray: where the two differ (light) it
// takes the content color, which the sidebar's glass reads too; over a backdrop and in dark it keeps the kit's.
pub(crate) fn window_surface() -> ShapeStyle {
    let palette = Palette::current();
    match palette.content_background != palette.window_background {
        true => ShapeStyle::Role(Role::ContentBackground),
        false => ShapeStyle::Role(Role::WindowBackground),
    }
}

fn finder_window(kit: StateValue<ShapeStyle>) -> StateValue<ShapeStyle> {
    let palette = Palette::current();
    match kit == StateValue::new(ShapeStyle::WindowBackground)
        && palette.content_background != palette.window_background
    {
        true => StateValue::new(ShapeStyle::Role(Role::ContentBackground)),
        false => kit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_answers_for_its_folder_only_while_it_shows_it() {
        let folder = || Open::at(Location::Local(PathBuf::from("/a")), Vec::new());
        let window = folder();
        assert_eq!(window, folder());
        window.current.replace(Location::Local(PathBuf::from("/b")));
        assert_ne!(window, folder());
        window.current.replace(window.folder.clone());
        assert_eq!(window, folder());
    }

    #[test]
    fn a_folder_that_changes_by_itself_keeps_the_selection_by_path() {
        let before = vec![PathBuf::from("a"), PathBuf::from("b")];
        let reveal = |paths: Vec<PathBuf>| Reveal {
            paths,
            kept: Some((vec![1], before.clone())),
        };
        assert_eq!(reveal(Vec::new()).wanted(&[1]), vec![PathBuf::from("b")]);
        assert_eq!(
            reveal(vec![PathBuf::from("c")]).wanted(&[1]),
            vec![PathBuf::from("c")]
        );
        assert_eq!(
            reveal(vec![PathBuf::from("c")]).wanted(&[0]),
            vec![PathBuf::from("a")]
        );
    }

    #[test]
    fn enclosing_folder_goes_from_a_volume_root_to_the_computer() {
        let volumes = [Volume {
            name: "Card".to_owned(),
            path: Some(PathBuf::from("/media/ana/Card")),
            ejectable: true,
            id: String::new(),
        }];
        let at = |path: &str| enclosing(&Location::Local(PathBuf::from(path)), &volumes);
        assert_eq!(at("/media/ana/Card"), Some(Location::Computer));
        assert_eq!(at("/"), Some(Location::Computer));
        assert_eq!(
            at("/media/ana/Card/Fotos"),
            Some(Location::Local(PathBuf::from("/media/ana/Card")))
        );
        assert_eq!(enclosing(&Location::Computer, &volumes), None);
    }

    thread_local! {
        static SEEN: Cell<usize> = const { Cell::new(0) };
    }

    #[derive(PartialEq)]
    struct Recorder;

    impl Component for Recorder {
        fn render(&self) -> impl IntoElement {
            use_hook(|| {
                record(Step {
                    action: "rename",
                    name: "nota.txt".into(),
                    count: 1,
                    changes: vec![Change::Moved("a".into(), "b".into())],
                })
            });
            rect()
        }
    }

    #[derive(PartialEq)]
    struct Reader;

    impl Component for Reader {
        fn render(&self) -> impl IntoElement {
            let undo = use_hook(|| undo_stacks().0);
            SEEN.set(undo.read().len());
            rect()
        }
    }

    #[test]
    fn pathnames_are_one_per_line_and_quoted_on_request() {
        let paths = [PathBuf::from("/a b/c.txt"), PathBuf::from("/say \"hi\"")];
        assert_eq!(pathnames(&paths, false), "/a b/c.txt\n/say \"hi\"");
        assert_eq!(
            pathnames(&paths, true),
            "\"/a b/c.txt\"\n\"/say \\\"hi\\\"\""
        );
    }

    #[test]
    fn icon_size_steps_by_sixteen_within_the_sliders_range() {
        assert_eq!(icon_step(64.0, true), 80.0);
        assert_eq!(icon_step(64.0, false), 48.0);
        assert_eq!(icon_step(70.0, true), 80.0);
        assert_eq!(icon_step(70.0, false), 64.0);
        assert_eq!(icon_step(512.0, true), 512.0);
        assert_eq!(icon_step(16.0, false), 16.0);
    }

    #[test]
    fn enclosing_folder_selects_the_folder_it_came_from() {
        let here = Location::Local("/home/user/Fotos".into());
        assert_eq!(
            enclosing_choosing(&here, &[]),
            Some((
                Location::Local("/home/user".into()),
                vec![PathBuf::from("/home/user/Fotos")]
            ))
        );
    }

    #[test]
    fn spring_return_goes_back_to_the_folder_the_drag_found() {
        let (home, a, b) = (
            Location::Local("/h".into()),
            Location::Local("/h/a".into()),
            Location::Local("/h/a/b".into()),
        );
        let mut history = History::new(home.clone());
        history.push(a);
        history.push(b);
        spring_return(&mut history, &home);
        assert_eq!(history.current(), &home);
        // An origin no longer behind it stops at the oldest folder.
        spring_return(&mut history, &Location::Local("/elsewhere".into()));
        assert_eq!(history.current(), &home);
    }

    #[test]
    fn only_a_command_double_click_opens_folders_apart() {
        let just = Some(std::time::Duration::from_millis(80));
        assert!(opens_apart(true, just, true));
        assert!(!opens_apart(false, just, true));
        // ⌘↓, or a spring-load long after the press that started the drag.
        assert!(!opens_apart(true, None, true));
        assert!(!opens_apart(
            true,
            Some(std::time::Duration::from_secs(2)),
            true
        ));
        // With the toolbar hidden any double click opens apart, and Open still opens in place.
        assert!(opens_apart(false, just, false));
        assert!(!opens_apart(false, None, false));
    }

    #[test]
    fn links_hold_escaped_urls_and_anchors() {
        let DragPayload::Html { text, html } = links(&[PathBuf::from("/tmp/a <b>.txt")]) else {
            panic!("links copy rich text");
        };
        assert_eq!(text, "file:///tmp/a%20%3Cb%3E.txt");
        assert_eq!(
            html,
            "<a href=\"file:///tmp/a%20%3Cb%3E.txt\">a &lt;b&gt;.txt</a>"
        );
    }

    #[test]
    fn two_windows_share_one_undo_stack_and_empty_trash_drops_trash_steps() {
        let app =
            Application::new(crate::ID).window("Fushi", || rect().child(Recorder).child(Reader));
        let _window = bk::testing::TestWindow::new(app, torin::prelude::Size2D::new(100.0, 100.0));
        assert_eq!(SEEN.get(), 1);
        let (undo, _) = undo_stacks();
        assert_eq!(undo.peek()[0].name, "nota.txt");
        // A step that trashed something leaves the shared stack when the Trash empties, as in any window.
        let mut undo = undo;
        undo.write().push(Step {
            action: "move",
            name: "x".into(),
            count: 1,
            changes: vec![Change::Trashed {
                original: "x".into(),
                trashed: "t".into(),
            }],
        });
        undo.write().retain(|step| !step.trashes());
        assert_eq!(undo.peek().len(), 1);
    }

    #[test]
    fn archive_name_numbers_before_the_items_extension() {
        assert_eq!(archive_name("uno.txt", false, 1), "uno.txt.zip");
        assert_eq!(archive_name("uno.txt", false, 2), "uno 2.txt.zip");
        assert_eq!(archive_name("Archivo", true, 2), "Archivo 2.zip");
        assert_eq!(archive_name("Fotos.v2", true, 3), "Fotos.v2 3.zip");
    }

    #[test]
    fn original_stem_drops_a_copy_name_in_either_language() {
        let spanish = "Copia de \0";
        assert_eq!(original_stem("Copia de nota", spanish), "nota");
        assert_eq!(original_stem("Copia de nota 2", spanish), "nota");
        assert_eq!(original_stem("nota", spanish), "nota");
        assert_eq!(original_stem("Copia de ", spanish), "Copia de ");
        assert_eq!(original_stem("nota copy 3", "\0 copy"), "nota");
        assert_eq!(original_stem("Alias de nota", spanish), "Alias de nota");
    }

    fn transfer(folder: &Path, moving: bool) -> Transfer {
        Transfer {
            moving,
            exact: false,
            folder: folder.to_path_buf(),
            left: Vec::new(),
            changes: Vec::new(),
            all: None,
            name: String::new(),
            partial: None,
        }
    }

    #[test]
    fn place_keeps_both_skips_and_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("fushi-place-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("from")).unwrap();
        fs::create_dir_all(dir.join("to")).unwrap();
        fs::write(dir.join("from/nota.txt"), "new").unwrap();
        fs::write(dir.join("to/nota.txt"), "old").unwrap();
        let mut copying = transfer(&dir.join("to"), false);
        place(
            &mut copying,
            &dir.join("from/nota.txt"),
            Some(Choice::Skip),
            &|_| true,
        )
        .unwrap();
        place(
            &mut copying,
            &dir.join("from/nota.txt"),
            Some(Choice::KeepBoth),
            &|_| true,
        )
        .unwrap();
        place(&mut copying, &dir.join("from/nota.txt"), None, &|_| true).unwrap();
        assert_eq!(fs::read_to_string(dir.join("to/nota.txt")).unwrap(), "old");
        assert_eq!(
            fs::read_to_string(dir.join("to/nota 2.txt")).unwrap(),
            "new"
        );
        assert_eq!(
            copying.changes,
            vec![
                Change::Created(dir.join("to/nota 2.txt")),
                Change::Created(dir.join("to/nota 3.txt")),
            ]
        );
        let mut moving = transfer(&dir.join("to"), true);
        place(&mut moving, &dir.join("to/nota.txt"), None, &|_| true).unwrap();
        place(
            &mut moving,
            &dir.join("from/nota.txt"),
            Some(Choice::KeepBoth),
            &|_| true,
        )
        .unwrap();
        assert!(!dir.join("from/nota.txt").exists());
        assert_eq!(
            moving.changes,
            vec![Change::Moved(
                dir.join("from/nota.txt"),
                dir.join("to/nota 4.txt")
            )]
        );
        fs::remove_dir_all(dir).unwrap();
    }

    // A folder `from/Fotos` of two files, and an empty folder `to`.
    fn photos(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fushi-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("from/Fotos")).unwrap();
        fs::create_dir_all(dir.join("to")).unwrap();
        fs::write(dir.join("from/Fotos/a"), "a").unwrap();
        fs::write(dir.join("from/Fotos/b"), "b").unwrap();
        dir
    }

    #[test]
    fn a_stopped_copy_names_its_half_item() {
        let dir = photos("stopped-copy");
        let mut copying = transfer(&dir.join("to"), false);
        let stopped = place(&mut copying, &dir.join("from/Fotos"), None, &|_| false).unwrap_err();
        assert!(ops::is_stopped(&stopped));
        assert_eq!(fs::read_dir(dir.join("to/Fotos")).unwrap().count(), 1);
        assert_eq!(copying.partial, Some(dir.join("to/Fotos")));
        assert_eq!(copying.changes, []);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_stopped_replace_is_no_failure_and_leaves_only_the_old_item() {
        let dir = photos("stopped-replace");
        fs::write(dir.join("to/Fotos"), "old").unwrap();
        let mut replacing = transfer(&dir.join("to"), false);
        let from = dir.join("from/Fotos");
        let stopped = place(&mut replacing, &from, Some(Choice::Replace), &|_| false).unwrap_err();
        assert!(ops::is_stopped(&stopped), "{stopped}");
        assert_eq!(replacing.partial, None);
        assert_eq!(fs::read_to_string(dir.join("to/Fotos")).unwrap(), "old");
        assert_eq!(fs::read_dir(dir.join("to")).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_item_keeps_the_bytes_of_a_name_that_is_not_utf8() {
        use std::ffi::{OsStr, OsString};
        use std::os::unix::ffi::OsStrExt;
        let dir = photos("name-bytes");
        let name = OsStr::from_bytes(b"caf\xe9.txt");
        let from = dir.join("from").join(name);
        // APFS takes no such name.
        if fs::write(&from, "x").is_err() {
            return;
        }
        let names = |folder: &str| -> Vec<OsString> {
            let mut names: Vec<_> = fs::read_dir(dir.join(folder))
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            names.sort();
            names
        };
        place(&mut transfer(&dir.join("to"), false), &from, None, &|_| {
            true
        })
        .unwrap();
        assert_eq!(names("to"), [name]);
        let both = Some(Choice::KeepBoth);
        place(&mut transfer(&dir.join("to"), false), &from, both, &|_| {
            true
        })
        .unwrap();
        assert_eq!(names("to"), [name, OsStr::new("caf\u{fffd} 2.txt")]);
        fs::create_dir(dir.join("moved")).unwrap();
        place(
            &mut transfer(&dir.join("moved"), true),
            &from,
            None,
            &|_| true,
        )
        .unwrap();
        assert_eq!(names("moved"), [name]);
        assert!(!from.exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
