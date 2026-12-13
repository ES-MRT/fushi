use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use bk::app::{
    OpenWindowAction, Publisher, SETTINGS_WINDOW, set_default, use_defaults, use_published,
};
use bk::drag::DRAG;
use bk::menu::MenuIcon;
use bk::platform::WindowControls;
use bk::prelude::*;
use bk::views::collection::{COLLECTION, FieldEditor};
use bk::views::feedback::Alert;
use bk::views::table::{SortOrder, Table};
use serde::{Deserialize, Serialize};
use torin::prelude::{Area, Gaps, Position};

use crate::ID;
use crate::bars::ICON_SIZES;
use crate::localize::tr;
use crate::location::Location;
use crate::menus::SORT_BY_NONE;
use crate::places::{Place, PlaceKind};
use crate::platform::{self, Volume};
use crate::split::PaneId;
use crate::tags::{self, COLORS, TagColor};
use crate::view_options::{ColumnView, Options, TEXT_SIZES, use_field};
use crate::views::{self, FolderView, ViewMode};
use crate::{icons, ops, sidebar, window};

#[derive(Clone, Copy)]
enum NewWindow {
    Computer,
    Place(PlaceKind),
    Recents,
}

/// The choices of Finder's «New Finder windows show:» pop-up that Fushi has, in its order, a separator after the
/// startup disk: no iCloud Drive.
const NEW_WINDOW_PLACES: [NewWindow; 6] = [
    NewWindow::Computer,
    NewWindow::Place(PlaceKind::Computer),
    NewWindow::Place(PlaceKind::Home),
    NewWindow::Place(PlaceKind::Desktop),
    NewWindow::Place(PlaceKind::Documents),
    NewWindow::Recents,
];
/// `new_windows_show_v2` past the places: the folder chosen with Other….
const CHOSEN_FOLDER: usize = NEW_WINDOW_PLACES.len();

/// How many recently used tags the sidebar keeps.
// shortcut: Finder's own count is not documented (`FXSidebarShowLessTagCount`); ten until it is measured.
const RECENT_TAGS: usize = 10;
/// The favorites box holds seven dots, as Finder's File menu shows seven.
const FAVORITE_TAGS: usize = 7;

/// Finder's tag checkbox: the dash (default) lists the tag in the sidebar while recently used, checked always, unchecked never.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
pub enum TagSidebar {
    #[default]
    Recent,
    Always,
    Never,
}

impl TagSidebar {
    /// AppKit's cycle for a checkbox that allows the mixed state: mixed, on, off.
    fn next(self) -> Self {
        match self {
            Self::Recent => Self::Always,
            Self::Always => Self::Never,
            Self::Never => Self::Recent,
        }
    }
}

/// A tag of Settings ▸ Tags, in the table's order; files carry its name in `user.xdg.tags`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct TagEntry {
    pub name: String,
    #[serde(default)]
    pub color: Option<TagColor>,
    #[serde(default)]
    pub sidebar: TagSidebar,
}

/// Finder's tags on a new account: the seven colors, then Work, Home and Important (TG_DEFAULT_1–3).
fn default_tags() -> Vec<TagEntry> {
    let colored = COLORS.map(|color| TagEntry {
        name: color.name(),
        color: Some(color),
        sidebar: TagSidebar::Recent,
    });
    let plain =
        [tr!("tag-work"), tr!("tag-home-place"), tr!("tag-important")].map(|name| TagEntry {
            name: name.to_owned(),
            color: None,
            sidebar: TagSidebar::Recent,
        });
    colored.into_iter().chain(plain).collect()
}

/// Finder's «When performing a search:» choices, in its order.
const THIS_COMPUTER: usize = 0;
const CURRENT_FOLDER: usize = 1;

/// The settings the main window reads; each field is a key the Settings window saves with `use_app_storage`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default)]
pub struct Preferences {
    pub new_windows_show: usize,
    pub new_windows_show_v2: Option<usize>,
    pub new_window_folder: PathBuf,
    pub tags: Vec<TagEntry>,
    pub favorite_tags: Vec<String>,
    pub recent_tags: Vec<String>,
    pub sidebar_recents: bool,
    pub sidebar_applications: bool,
    pub sidebar_desktop: bool,
    pub sidebar_documents: bool,
    pub sidebar_downloads: bool,
    pub sidebar_movies: bool,
    pub sidebar_music: bool,
    pub sidebar_pictures: bool,
    pub sidebar_home: bool,
    pub sidebar_this_computer: bool,
    /// The sidebar's Tags section is open.
    pub sidebar_tags_open: bool,
    pub sidebar_computer: bool,
    pub sidebar_external_disks: bool,
    pub sidebar_connected_servers: bool,
    pub sidebar_trash: bool,
    pub sidebar_recent_tags: bool,
    /// Settings ▸ Advanced «Mostrar extensiones de los nombres de archivo», Finder's `AppleShowAllExtensions`.
    pub show_all_extensions: bool,
    /// Saved searches shown under Favorites, as the save sheet's «Agregar a la barra lateral» adds them.
    pub saved_searches: Vec<PathBuf>,
    pub warn_before_changing_extension: bool,
    pub warn_before_emptying_trash: bool,
    /// Finder's hidden `FXCopyAsPathnameQuoted`: no Settings row, only the key in Fushi's defaults.
    pub copy_pathname_quoted: bool,
    pub remove_old_trash_items: bool,
    pub folders_on_top: bool,
    /// Settings ▸ Advanced «Keep folders on top: On Desktop».
    pub desktop_folders_on_top: bool,
    /// Settings ▸ General «Show these items on the desktop», Finder's `Show…OnDesktop` keys.
    pub desktop_hard_disks: bool,
    pub desktop_external_disks: bool,
    pub desktop_removable_media: bool,
    pub desktop_servers: bool,
    /// Finder's hidden `_FXShowPosixPathInTitle` and `PathBarRootAtHome`: set only in the settings file.
    pub show_posix_path_in_title: bool,
    pub path_bar_root_at_home: bool,
    pub search_scope: usize,
    pub open_folders_in_tabs: bool,
    /// Settings ▸ General «Suggest file names» (macOS 27), on in a new account.
    pub suggest_file_names: bool,
    pub split_view: bool,
    /// Settings ▸ Visualización: the view of every folder that has none of its own.
    pub view_defaults: FolderView,
    /// «Restablecer todas las carpetas…» bumps it; each window then drops the folders' own views.
    pub folder_views_reset: u64,
    /// «Usar una vista distinta en cada panel»: while the split shows, each pane opens its folders in its own mode.
    pub split_pane_views: bool,
    pub split_left_view: ViewMode,
    pub split_right_view: ViewMode,
    /// Settings ▸ Tags «Tint folders based on tags» (`AppleDisableTagBasedIconTinting` inverted).
    pub tint_folders: bool,
    /// View Options in column view, the same for every folder.
    pub column_view: ColumnView,
}

// Finder's defaults on a new account (docs/finder-window.md and Finder Settings).
impl Default for Preferences {
    fn default() -> Self {
        Self {
            // Recents (one past this older key), a new Mac's choice per community guides; a saved choice keeps its key.
            new_windows_show: 4,
            new_windows_show_v2: None,
            new_window_folder: PathBuf::new(),
            tags: default_tags(),
            favorite_tags: COLORS.map(TagColor::name).to_vec(),
            // The sidebar starts with the seven colors, as Finder's did before tags were recent.
            recent_tags: COLORS.map(TagColor::name).to_vec(),
            sidebar_recents: true,
            sidebar_applications: true,
            sidebar_desktop: true,
            sidebar_documents: true,
            sidebar_downloads: true,
            sidebar_movies: false,
            sidebar_music: false,
            sidebar_pictures: false,
            sidebar_home: false,
            sidebar_this_computer: false,
            sidebar_tags_open: true,
            sidebar_computer: false,
            sidebar_external_disks: true,
            sidebar_connected_servers: true,
            sidebar_trash: true,
            sidebar_recent_tags: true,
            show_all_extensions: false,
            saved_searches: Vec::new(),
            warn_before_changing_extension: true,
            warn_before_emptying_trash: true,
            copy_pathname_quoted: false,
            remove_old_trash_items: false,
            folders_on_top: false,
            desktop_folders_on_top: false,
            // A new Mac's desktop shows external disks and removable media only (docs/desktop.md §1).
            desktop_hard_disks: false,
            desktop_external_disks: true,
            desktop_removable_media: true,
            desktop_servers: false,
            show_posix_path_in_title: false,
            path_bar_root_at_home: false,
            search_scope: THIS_COMPUTER,
            open_folders_in_tabs: true,
            suggest_file_names: true,
            split_view: false,
            tint_folders: true,
            column_view: ColumnView::default(),
            // A new folder opens as icons in a free arrangement; the list and column views sort it by name.
            view_defaults: FolderView::new(
                ViewMode::Icons,
                (
                    Some(SortOrder {
                        column: views::NAME,
                        ascending: true,
                    }),
                    None,
                ),
                COLLECTION.icon,
                false,
                false,
            ),
            folder_views_reset: 0,
            split_pane_views: false,
            split_left_view: ViewMode::Icons,
            split_right_view: ViewMode::List,
        }
    }
}

impl Preferences {
    /// The view a folder without one of its own opens with; in `pane` of a shown Split View, in that pane's mode
    /// when each pane has one (the folder's own view always wins, the owner's decision).
    pub fn default_view(&self, pane: Option<PaneId>) -> FolderView {
        let mut view = self.view_defaults;
        match pane.filter(|_| self.split_pane_views) {
            Some(PaneId::A) => view.mode = self.split_left_view,
            Some(PaneId::B) => view.mode = self.split_right_view,
            None => {}
        }
        view
    }

    pub fn shows(&self, kind: PlaceKind) -> bool {
        match kind {
            PlaceKind::Applications => self.sidebar_applications,
            PlaceKind::Desktop => self.sidebar_desktop,
            PlaceKind::Documents => self.sidebar_documents,
            PlaceKind::Downloads => self.sidebar_downloads,
            PlaceKind::Movies => self.sidebar_movies,
            PlaceKind::Music => self.sidebar_music,
            PlaceKind::Pictures => self.sidebar_pictures,
            PlaceKind::Home => self.sidebar_home,
            PlaceKind::Computer => self.sidebar_computer,
            PlaceKind::Trash => self.sidebar_trash,
        }
    }

    /// The setting of `shows(kind)`, as Settings ▸ Sidebar saves its box.
    pub fn sidebar_key(kind: PlaceKind) -> &'static str {
        match kind {
            PlaceKind::Applications => "sidebar_applications",
            PlaceKind::Desktop => "sidebar_desktop",
            PlaceKind::Documents => "sidebar_documents",
            PlaceKind::Downloads => "sidebar_downloads",
            PlaceKind::Movies => "sidebar_movies",
            PlaceKind::Music => "sidebar_music",
            PlaceKind::Pictures => "sidebar_pictures",
            PlaceKind::Home => "sidebar_home",
            PlaceKind::Computer => "sidebar_computer",
            PlaceKind::Trash => "sidebar_trash",
        }
    }

    /// A volume row of the sidebar's Locations: mounts UDisks2 does not manage are servers (sshfs, NFS, SMB), ejectable
    /// disks are external ones, the others internal disks; the startup disk is the Computer place's row.
    pub fn shows_volume(&self, volume: &Volume) -> bool {
        match (volume.id.is_empty(), volume.ejectable) {
            _ if volume.path.as_deref() == Some(Path::new("/")) => false,
            (true, _) => self.sidebar_connected_servers,
            (false, true) => self.sidebar_external_disks,
            (false, false) => self.sidebar_computer,
        }
    }

    /// The desktop shows `volume` per Settings ▸ General; an optical drive (UDisks2's `sr` block) is removable media.
    pub fn shows_on_desktop(&self, volume: &Volume) -> bool {
        match (volume.id.is_empty(), volume.ejectable) {
            (true, _) => self.desktop_servers,
            _ if volume.id.contains("block_devices/sr") => self.desktop_removable_media,
            (false, true) => self.desktop_external_disks,
            (false, false) => self.desktop_hard_disks,
        }
    }

    /// The tags the sidebar's Tags section lists, in the table's order.
    pub fn sidebar_tags(&self) -> Vec<TagEntry> {
        self.tags
            .iter()
            .filter(|tag| match tag.sidebar {
                TagSidebar::Always => true,
                TagSidebar::Never => false,
                TagSidebar::Recent => {
                    self.sidebar_recent_tags && self.recent_tags.contains(&tag.name)
                }
            })
            .cloned()
            .collect()
    }

    /// The tags that tint folders, by name: each tag with a color, while folders are tinted.
    pub fn folder_tints(&self) -> Vec<(String, TagColor)> {
        match self.tint_folders {
            true => self.tag_colors(),
            false => Vec::new(),
        }
    }

    /// Every tag with a color, by name, which the views draw as dots.
    pub fn tag_colors(&self) -> Vec<(String, TagColor)> {
        self.tags
            .iter()
            .filter_map(|tag| Some((tag.name.clone(), tag.color?)))
            .collect()
    }

    /// The name a File-menu color dot applies: the first tag of that color, else the color's own name.
    pub fn color_tag_name(&self, color: TagColor) -> String {
        self.tags
            .iter()
            .find(|tag| tag.color == Some(color))
            .map_or_else(|| color.name(), |tag| tag.name.clone())
    }

    /// The recently used tags with `name` used now: first, without repeats, at most `RECENT_TAGS`.
    pub fn recent_with(&self, name: &str) -> Vec<String> {
        std::iter::once(name.to_owned())
            .chain(
                self.recent_tags
                    .iter()
                    .filter(|kept| *kept != name)
                    .cloned(),
            )
            .take(RECENT_TAGS)
            .collect()
    }

    /// The pop-up's choice; one saved before the computer led the list moves down with the others.
    fn new_window_choice(&self) -> usize {
        self.new_windows_show_v2
            .unwrap_or(self.new_windows_show + 1)
    }

    /// The folder ⌘N opens; none when the chosen place or folder is gone.
    pub fn new_window_folder(&self, places: &[Place]) -> Option<Location> {
        match NEW_WINDOW_PLACES.get(self.new_window_choice()) {
            Some(NewWindow::Computer) => Some(Location::Computer),
            Some(NewWindow::Recents) => Some(Location::Recent),
            Some(NewWindow::Place(kind)) => sidebar::place_of(places, *kind).map(Location::Local),
            None => Some(self.new_window_folder.clone())
                .filter(|folder| folder.is_dir())
                .map(Location::Local),
        }
    }

    /// Whether a new search looks in the window's folder rather than the computer; `previous` is the scope bar's last choice.
    pub fn searches_folder(&self, previous: bool) -> bool {
        match self.search_scope {
            THIS_COMPUTER => false,
            CURRENT_FOLDER => true,
            _ => previous,
        }
    }
}

fn heading(title: &'static str) -> Text {
    Text::new(title)
}

// Finder's Sidebar settings head each group with an 11-point semibold secondary label.
fn section_header(title: &'static str) -> Text {
    Text::new(title).style(|_| TextStyle {
        foreground: StateValue::new(ShapeStyle::Role(Role::SecondaryLabel)),
        font: Font {
            weight: 600,
            ..SUBHEADLINE
        },
    })
}

fn checkbox(label: impl Into<Cow<'static, str>>, key: &'static str, default: bool) -> Checkbox {
    Checkbox::new(label, use_app_storage(key, default))
}

/// A desktop setting: it acts only where Fushi draws the desktop (not on macOS, where Finder does).
fn desktop_checkbox(
    label: impl Into<Cow<'static, str>>,
    key: &'static str,
    default: bool,
) -> Checkbox {
    checkbox(label, key, default).disabled(!platform::OWNS_DESKTOP)
}

/// A pane of Finder's settings, `width` wide (each tab sizes the window), with `top` below the toolbar and `bottom`
/// above the window's edge (docs/finder-behavior/settings.md).
fn pane(width: f32, top: f32, bottom: f32) -> VStack {
    VStack::new()
        .width(Size::px(width))
        .padding(Gaps::new(top, 0.0, bottom, 0.0))
        .spacing(0.0)
        .cross_align(Alignment::Start)
}

/// A row of a pane: `height` down to the next row, its control `x` from the window's left edge.
fn row(height: f32, x: f32, control: impl IntoElement) -> Rect {
    rect()
        .height(Size::px(height))
        .padding(Gaps::new(0.0, 0.0, 0.0, x))
        .child(control)
}

/// A Finder setting Fushi has no service behind yet (network browsing, optical media):
/// drawn disabled in Finder's place and state, storing nothing, until the feature exists.
fn unavailable(label: impl Into<Cow<'static, str>>, checked: bool) -> Checkbox {
    Checkbox::new(label, use_state(|| checked)).disabled(true)
}

/// A checkbox with its label wrapped at `width`, as Finder's two-line settings.
fn wrapped(control: Checkbox, label: &'static str, width: f32, enabled: bool) -> HStack {
    let style = CheckboxStyle::tengen();
    HStack::new()
        .spacing(style.label_gap)
        .cross_align(Alignment::Start)
        .child(control.style(|style| CheckboxStyle {
            label_position: None,
            ..style
        }))
        .child(
            rect()
                .opacity(if enabled { 1.0 } else { style.disabled_opacity })
                .child(Text::new(label).width(Size::px(width))),
        )
}

/// The 10-point explanation under a Finder setting.
fn hint(text: &'static str, width: f32) -> Text {
    Text::new(text)
        .style(|_| TextStyle {
            foreground: StateValue::new(ShapeStyle::Role(Role::SecondaryLabel)),
            font: FOOTNOTE,
        })
        .width(Size::px(width))
}

// The Tags tab's place in `SettingsView`.
const TAGS_TAB: usize = 1;

/// Opens Settings on its Tags tab, as Customize Folder's «Editar todas las etiquetas…» does.
pub fn show_tags(open_window: &OpenWindowAction) {
    // Without the saved tab Settings opens on the one shown last, as Finder's.
    let _ = set_default(crate::ID, "settings_tab", &TAGS_TAB);
    open_window.open(SETTINGS_WINDOW);
}

#[derive(PartialEq)]
pub struct SettingsView;

impl Component for SettingsView {
    fn render(&self) -> impl IntoElement {
        use_hook(|| WindowControls::get().set_title(tr!("settings-title")));
        // Finder opens its settings on the tab shown last.
        let tab = use_app_storage("settings_tab", 0usize);
        TabView::new(tr!("settings-title"))
            .style(|_| TabViewStyle::toolbar())
            .selection(tab)
            .tab(Symbol::GearShape, tr!("general"), General.into_element())
            .tab(Symbol::Tag, tr!("tags"), TagsPane.into_element())
            .tab(Symbol::SidebarLeft, tr!("sidebar"), sidebar_pane())
            .tab(Symbol::GearShape2, tr!("advanced"), advanced_pane())
            // Fushi's own tab, after Finder's four: the view every folder without one of its own opens with.
            .tab(Symbol::SquareGrid, tr!("view"), ViewPane.into_element())
    }
}

#[derive(PartialEq)]
struct General;

impl Component for General {
    fn render(&self) -> impl IntoElement {
        let defaults = Preferences::default();
        let saved = use_defaults::<Preferences>(ID);
        let mut target = use_app_storage("new_windows_show_v2", saved.peek().new_window_choice());
        let mut folder = use_app_storage("new_window_folder", defaults.new_window_folder);
        let mut shown = use_state(|| *target.peek());
        let window = WindowControls::get();
        let home = use_hook(window::home);
        // Finder lists the folder chosen with Other… above Other…, and Cancel keeps the choice before it.
        use_side_effect(move || {
            let chosen = *shown.read();
            let other = CHOSEN_FOLDER + usize::from(!folder.peek().as_os_str().is_empty());
            if chosen == *target.peek() {
                return;
            }
            if chosen < other {
                target.set(chosen);
                return;
            }
            let window = window.clone();
            spawn(async move {
                let picked = FileDialog::open()
                    .allowed_content_types(vec![ContentType::Folder])
                    .present(&window)
                    .await;
                match picked.into_iter().next() {
                    Some(path) => {
                        folder.set(path);
                        target.set(CHOSEN_FOLDER);
                        shown.set(CHOSEN_FOLDER);
                    }
                    None => shown.set(*target.peek()),
                }
            });
        });
        let item = |popup: PopUpButton, title: String, path: Option<&Path>| match path
            .and_then(|path| icons::icon(path, POPUP_ICON))
        {
            Some(png) => popup.icon_item(title, MenuIcon::Image(png)),
            None => popup.item(title),
        };
        let places = platform::places(&home);
        let popup = NEW_WINDOW_PLACES.iter().enumerate().fold(
            PopUpButton::new(tr!("new-windows-show"), shown),
            |popup, (index, &choice)| {
                let popup = match choice {
                    NewWindow::Computer => popup.icon_item(
                        Location::Computer.display_name(),
                        MenuIcon::System(Symbol::DesktopComputer),
                    ),
                    NewWindow::Recents => {
                        popup.icon_item(tr!("recents").to_owned(), MenuIcon::System(Symbol::Clock))
                    }
                    NewWindow::Place(kind) => {
                        let path = match kind {
                            PlaceKind::Computer => Some(PathBuf::from("/")),
                            PlaceKind::Home => Some(home.clone()),
                            kind => sidebar::place_of(&places, kind),
                        };
                        let title = match (kind, &path) {
                            (PlaceKind::Desktop | PlaceKind::Documents, _) | (_, None) => {
                                kind.title().to_owned()
                            }
                            (_, Some(path)) => platform::display_name(path),
                        };
                        item(popup, title, path.as_deref())
                    }
                };
                match index {
                    1 => popup.separator(),
                    _ => popup,
                }
            },
        );
        let chosen = folder.read().clone();
        let popup = match chosen.as_os_str().is_empty() {
            true => popup.separator(),
            false => item(
                popup.separator(),
                platform::display_name(&chosen),
                Some(&chosen),
            ),
        }
        .item(tr!("other-folder"))
        .width(Size::px(284.0));
        // iCloud Desktop & Documents sync has no Linux side, so it is left out and the next setting moves up.
        pane(377.0, 16.0, 16.0)
            .child(row(24.0, 30.0, heading(tr!("show-on-desktop"))))
            .child(row(
                22.0,
                48.0,
                desktop_checkbox(
                    tr!("hard-disks"),
                    "desktop_hard_disks",
                    defaults.desktop_hard_disks,
                ),
            ))
            .child(row(
                22.0,
                48.0,
                desktop_checkbox(
                    tr!("external-disks"),
                    "desktop_external_disks",
                    defaults.desktop_external_disks,
                ),
            ))
            .child(row(
                22.0,
                48.0,
                desktop_checkbox(
                    tr!("cds-dvds-ipods"),
                    "desktop_removable_media",
                    defaults.desktop_removable_media,
                ),
            ))
            .child(row(
                39.5,
                48.0,
                desktop_checkbox(
                    tr!("connected-servers"),
                    "desktop_servers",
                    defaults.desktop_servers,
                ),
            ))
            .child(row(24.5, 30.0, heading(tr!("new-windows-show"))))
            .child(row(52.8, 48.0, popup))
            // Finder's rows sit 51 pt apart here; Split View lives in Visualización.
            .child(row(
                51.0,
                30.0,
                wrapped(
                    checkbox(
                        tr!("open-folders-in-tabs"),
                        "open_folders_in_tabs",
                        defaults.open_folders_in_tabs,
                    ),
                    tr!("open-folders-in-tabs"),
                    229.0,
                    true,
                ),
            ))
            // The last setting, its label then its explanation, both 48 pt in, as Finder's (measured on macOS 27.2.1).
            .child(row(
                18.0,
                30.0,
                checkbox(
                    tr!("suggest-file-names"),
                    "suggest_file_names",
                    defaults.suggest_file_names,
                ),
            ))
            .child(row(39.0, 48.0, hint(tr!("suggest-file-names-hint"), 266.0)))
    }
}

const POPUP_ICON: f32 = 16.0;

/// What Settings ▸ Tags asks before it acts.
#[derive(Clone, PartialEq)]
enum TagPrompt {
    /// Finder's delete question (TG13, TG13.1), with how many items carry the tags.
    Delete { names: Vec<String>, count: usize },
    /// A rename to a name another tag has (TG12).
    Taken(String),
    /// A rename with a comma, which `user.xdg.tags` uses between names (RN31, RN32).
    Unusable(String),
}

/// A tag the pointer holds in Settings ▸ Tags: from a table `row` or a `favorite` dot, where it went down and is now.
#[derive(Clone, PartialEq)]
struct TagDrag {
    name: String,
    row: Option<usize>,
    favorite: Option<usize>,
    start: (f64, f64),
    at: (f64, f64),
    moving: bool,
}

/// Where the pane, the table and the favorites box lie in the window.
#[derive(Clone, Copy, Default, PartialEq)]
struct TagAreas {
    pane: Area,
    table: Area,
    favorites: Area,
}

const TAG_ROW: f32 = 20.0;
static TAGS_WALKED: AtomicBool = AtomicBool::new(false);
/// The favorites box's first dot and the distance between dots (Finder: cells 32 apart, dots 9 into them).
const FAVORITE_X: f32 = 25.0;
const FAVORITE_PITCH: f32 = 31.8;

/// The lists Settings ▸ Tags edits, saved in the app's settings the main window reads.
#[derive(Clone, Copy, PartialEq)]
struct TagLists {
    entries: State<Vec<TagEntry>>,
    favorites: State<Vec<String>>,
    recent: State<Vec<String>>,
    selection: State<Vec<usize>>,
    /// The saved settings: Finder windows add recent tags while this pane is open.
    saved: Memo<Preferences>,
    /// Names renamed or deleted here, which the walk that started before must not bring back.
    forgotten: State<Vec<String>>,
}

impl TagLists {
    fn rename(self, index: usize, old: &str, name: &str) {
        let (mut entries, mut favorites, mut recent, mut forgotten) =
            (self.entries, self.favorites, self.recent, self.forgotten);
        let renamed = |list: &mut Vec<String>| {
            list.iter_mut()
                .filter(|kept| *kept == old)
                .for_each(|kept| *kept = name.to_owned())
        };
        entries.with_mut(|mut list| list[index].name = name.to_owned());
        favorites.with_mut(|mut list| renamed(&mut list));
        let mut used = self.saved.peek().recent_tags.clone();
        renamed(&mut used);
        recent.set(used);
        forgotten.with_mut(|mut list| list.push(old.to_owned()));
    }

    fn delete(self, names: &[String]) {
        let (mut entries, mut favorites, mut recent, mut selection, mut forgotten) = (
            self.entries,
            self.favorites,
            self.recent,
            self.selection,
            self.forgotten,
        );
        entries.with_mut(|mut list| list.retain(|tag| !names.contains(&tag.name)));
        favorites.with_mut(|mut list| list.retain(|name| !names.contains(name)));
        let mut used = self.saved.peek().recent_tags.clone();
        used.retain(|name| !names.contains(name));
        recent.set(used);
        forgotten.with_mut(|mut list| list.extend_from_slice(names));
        selection.set(Vec::new());
    }

    /// Adds Finder's untitled tag (TG17), numbered when the name is taken, and returns its row.
    fn add(self) -> (usize, String) {
        let mut entries = self.entries;
        let taken = |name: &str| entries.peek().iter().any(|tag| tag.name == name);
        let name = (1..)
            .map(|n| ops::numbered(tr!("untitled-tag"), n))
            .find(|name| !taken(name))
            .expect("some numbered name is free");
        entries.with_mut(|mut list| {
            list.push(TagEntry {
                name: name.clone(),
                color: None,
                sidebar: TagSidebar::Recent,
            })
        });
        (entries.peek().len() - 1, name)
    }

    fn move_tag(self, row: usize, before: usize) {
        let (mut entries, mut selection) = (self.entries, self.selection);
        let mut list = entries.peek().clone();
        if let Some(to) = moved(&mut list, row, before) {
            entries.set(list);
            selection.set(vec![to]);
        }
    }

    fn place_favorite(self, name: &str, slot: usize, from: Option<usize>) {
        let mut favorites = self.favorites;
        let list = placed(&favorites.peek(), name, slot, from);
        if let Some(list) = list {
            favorites.set(list);
        }
    }

    fn remove_favorite(self, index: usize) {
        let mut favorites = self.favorites;
        if index < favorites.peek().len() {
            favorites.with_mut(|mut list| {
                list.remove(index);
            });
        }
    }

    // Finder: a drop on the favorites box adds or moves the tag there, on the table it reorders, elsewhere a favorite leaves.
    fn drop(self, drag: &TagDrag, areas: TagAreas) {
        let (x, y) = (drag.at.0 as f32, drag.at.1 as f32);
        let inside = |area: Area| {
            x >= area.min_x() && x < area.max_x() && y >= area.min_y() && y < area.max_y()
        };
        if inside(areas.favorites) {
            let first_center = areas.favorites.min_x() + FAVORITE_X + 8.0;
            let slot = (x - first_center + FAVORITE_PITCH / 2.0) / FAVORITE_PITCH;
            self.place_favorite(&drag.name, slot.max(0.0) as usize, drag.favorite);
        } else if let (true, Some(row)) = (inside(areas.table), drag.row) {
            self.move_tag(
                row,
                row_boundary(y - areas.table.min_y(), self.entries.peek().len()),
            );
        } else if let Some(index) = drag.favorite {
            self.remove_favorite(index);
        }
    }
}

/// Moves the item at `from` before the item `before` (`list.len()`: last) and returns where it lands, if it moves.
fn moved<T>(list: &mut Vec<T>, from: usize, before: usize) -> Option<usize> {
    let to = if before > from { before - 1 } else { before };
    if from >= list.len() || to == from {
        return None;
    }
    let item = list.remove(from);
    let to = to.min(list.len());
    list.insert(to, item);
    Some(to)
}

/// The favorites with `name` before the dot `slot`, moved if it is there (`from`, or by name); none when new and full.
fn placed(
    favorites: &[String],
    name: &str,
    slot: usize,
    from: Option<usize>,
) -> Option<Vec<String>> {
    let mut list = favorites.to_vec();
    match from.or_else(|| list.iter().position(|kept| kept == name)) {
        Some(index) => {
            let before = slot.min(list.len());
            moved(&mut list, index, before);
            Some(list)
        }
        None if list.len() >= FAVORITE_TAGS => None,
        None => {
            list.insert(slot.min(list.len()), name.to_owned());
            Some(list)
        }
    }
}

/// The row boundary nearest to `y` points down the table, from 0 (above the first row) to `rows` (below the last).
fn row_boundary(y: f32, rows: usize) -> usize {
    ((y / TAG_ROW).round().max(0.0) as usize).min(rows)
}

/// `color` as `#rrggbb`, for an SVG.
pub fn hex(color: Rgba) -> String {
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!(
        "#{:02x}{:02x}{:02x}",
        channel(color.r),
        channel(color.g),
        channel(color.b)
    )
}

// An SVG, so lists that tint their icons keep the color: Finder's dot with its 1-point rim, or a ring without a color.
pub fn tag_dot(color: Option<TagColor>, diameter: f32) -> Image {
    let radius = (diameter - 1.0) / 2.0;
    match color {
        Some(color) => Image::data(
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><circle cx="8" cy="8" r="{radius}" fill="{}" stroke="{}" stroke-width="1"/></svg>"#,
                hex(color.rgba()),
                hex(color.rim()),
            )
            .into_bytes(),
        ),
        None => Image::system(Symbol::Circle).style(|style| ImageStyle {
            foreground: StateValue::new(ShapeStyle::Role(Role::SecondaryLabel)),
            ..style
        }),
    }
}

#[derive(PartialEq)]
struct TagsPane;

impl Component for TagsPane {
    fn render(&self) -> impl IntoElement {
        let defaults = Preferences::default();
        let lists = TagLists {
            entries: use_app_storage("tags", defaults.tags),
            favorites: use_app_storage("favorite_tags", defaults.favorite_tags),
            recent: use_app_storage("recent_tags", defaults.recent_tags),
            selection: use_state(Vec::new),
            saved: use_defaults::<Preferences>(ID),
            forgotten: use_state(Vec::new),
        };
        let mut entries = lists.entries;
        let mut editing = use_state(|| None::<usize>);
        let mut edit_text = use_state(String::new);
        let mut prompt = use_state(|| None::<TagPrompt>);
        let mut alert_shown = use_state(|| false);
        let mut drag = use_state(|| None::<TagDrag>);
        let mut areas = use_state(TagAreas::default);
        let home = use_hook(window::home);
        // Finder lists every tag the items carry: a walk, once a launch as the table keeps what it adds, finds the others.
        let walked = home.clone();
        let found = use_published(Vec::<String>::new(), move |publisher| {
            if !TAGS_WALKED.swap(true, Ordering::Relaxed) {
                std::thread::spawn(move || publisher.send(tags::known(&walked)));
            }
        });
        use_side_effect(move || {
            let forgotten = lists.forgotten.peek().clone();
            let fresh: Vec<String> = found
                .read()
                .iter()
                .filter(|name| !forgotten.contains(name))
                .filter(|name| !entries.peek().iter().any(|tag| tag.name == **name))
                .cloned()
                .collect();
            if !fresh.is_empty() {
                entries.with_mut(|mut list| {
                    list.extend(fresh.into_iter().map(|name| TagEntry {
                        name,
                        color: None,
                        sidebar: TagSidebar::Recent,
                    }))
                });
            }
        });
        // "−" counts the items that carry the tags off the window's thread, then asks.
        let counter = use_hook(|| {
            Rc::new(RefCell::new(
                None::<Arc<Publisher<Option<(Vec<String>, usize)>>>>,
            ))
        });
        let slot = counter.clone();
        let mut counted = use_published(None, move |publisher| {
            *slot.borrow_mut() = Some(Arc::new(publisher))
        });
        use_side_effect(move || {
            let Some((names, count)) = counted.read().clone() else {
                return;
            };
            counted.set(None);
            prompt.set(Some(TagPrompt::Delete { names, count }));
            alert_shown.set(true);
        });
        let start_editing = move |row: usize| {
            let (mut text, mut edited) = (edit_text, editing);
            if let Some(tag) = entries.peek().get(row) {
                text.set(tag.name.clone());
                edited.set(Some(row));
            }
        };
        let renamed = home.clone();
        let commit = move |()| {
            let Some(index) = *editing.peek() else {
                return;
            };
            editing.set(None);
            let name = edit_text.peek().trim().to_owned();
            let Some(old) = entries.peek().get(index).map(|tag| tag.name.clone()) else {
                return;
            };
            if name.is_empty() || name == old {
                return;
            }
            if name.contains(',') {
                prompt.set(Some(TagPrompt::Unusable(name)));
                alert_shown.set(true);
                return;
            }
            if entries.peek().iter().any(|tag| tag.name == name) {
                prompt.set(Some(TagPrompt::Taken(name)));
                alert_shown.set(true);
                return;
            }
            lists.rename(index, &old, &name);
            let home = renamed.clone();
            // shortcut: the count of files retag could not rewrite is not shown; Finder shows PW34's progress window.
            std::thread::spawn(move || tags::retag(&home, &old, Some(&name)));
        };
        let cancel = move |()| editing.set(None);
        let add = move |()| {
            let (row, name) = lists.add();
            let mut selection = lists.selection;
            selection.set(vec![row]);
            edit_text.set(name);
            editing.set(Some(row));
        };
        let (counting, sender) = (home.clone(), counter.clone());
        let remove = move |()| {
            let names: Vec<String> = lists
                .selection
                .peek()
                .iter()
                .filter_map(|&row| entries.peek().get(row).map(|tag| tag.name.clone()))
                .collect();
            let (home, sender) = (counting.clone(), sender.borrow().clone());
            if names.is_empty() {
                return;
            }
            std::thread::spawn(move || {
                let count = names
                    .iter()
                    .map(|name| tags::tagged(&home, name).len())
                    .sum();
                if let Some(sender) = sender {
                    sender.send(Some((names, count)));
                }
            });
        };

        let list = entries.read().clone();
        let table = Table::new(tr!("show-tags-in-sidebar"), ["", ""])
            // Finder's dots sit 15 points into the table and the names 35; the checkboxes end 17 before its edge.
            .style(|_| {
                let list = TableStyle::bordered_list();
                TableStyle {
                    header_height: 0.0,
                    row_height: TAG_ROW,
                    row_separator: None,
                    padding_x: list.padding_x + 4.0,
                    icon_size: 16.0,
                    icon_spacing: list.icon_spacing + 5.0,
                    icon: StateValue::new(ShapeStyle::Role(Role::SecondaryLabel)),
                    alternate_row_background: TableStyle::tengen().alternate_row_background,
                    ..list
                }
            })
            .rows(
                list.iter()
                    .map(|tag| vec![tag.name.clone(), String::new()])
                    .collect(),
            )
            .icons({
                let colors: Vec<_> = list.iter().map(|tag| tag.color).collect();
                move |row| tag_dot(colors.get(row).copied().flatten(), 12.0)
            })
            .cell(1, move |row| {
                let name = entries
                    .peek()
                    .get(row)
                    .map(|tag| tag.name.clone())
                    .unwrap_or_default();
                rect().key(name.clone()).child(TagCheck { name, entries })
            })
            .column_width(1, 43.0)
            .selection(lists.selection)
            .primary_action(move |rows: Vec<usize>| {
                if let [row] = rows[..] {
                    start_editing(row)
                }
            })
            .rename_action(start_editing)
            .scroll_bar(false)
            .map(*editing.read(), |table, row| {
                table.editing(row, FieldEditor::new(edit_text, commit, cancel))
            })
            .width(Size::px(337.0))
            .height(Size::px(251.0));
        let dragged = drag.read().clone().filter(|drag| drag.moving);
        let insertion = dragged
            .as_ref()
            .filter(|drag| drag.row.is_some())
            .map(|drag| {
                let area = areas.read().table;
                row_boundary(drag.at.1 as f32 - area.min_y(), list.len())
            });
        // shortcut: a press maps to a row by height alone, so a table scrolled past twelve tags picks the wrong row.
        let table = rect()
            .on_sized(move |event: Event<SizedEventData>| {
                let mut known = *areas.peek();
                known.table = event.area;
                areas.set_if_modified(known);
            })
            .on_pointer_down(move |event: Event<PointerEventData>| {
                // The deepest listener gets the press, so a checkbox's own coordinates would always read row 0.
                let at = event.global_location();
                let row = ((at.y as f32 - areas.peek().table.min_y()) / TAG_ROW) as usize;
                let Some(name) = entries.peek().get(row).map(|tag| tag.name.clone()) else {
                    return;
                };
                drag.set(Some(TagDrag {
                    name,
                    row: Some(row),
                    favorite: None,
                    start: (at.x, at.y),
                    at: (at.x, at.y),
                    moving: false,
                }));
            })
            .child(table)
            .maybe_child(insertion.map(|before| {
                rect()
                    .position(
                        Position::new_absolute()
                            .left(0.0)
                            .top(before as f32 * TAG_ROW),
                    )
                    .width(Size::px(337.0))
                    .height(Size::px(2.0))
                    .background_style(ShapeStyle::Accent)
            }));

        let segment =
            |symbol: Symbol, label: &'static str, enabled: bool, action: Callback<(), ()>| {
                rect()
                    .width(Size::px(24.0))
                    .height(Size::px(24.0))
                    .center()
                    .a11y_role(AccessibilityRole::Button)
                    .a11y_alt(label)
                    .maybe(enabled, |segment| {
                        segment.on_press(move |_| action.call(()))
                    })
                    .child(
                        Image::system(symbol)
                            .size(16.25)
                            .style(move |style| ImageStyle {
                                foreground: StateValue::new(ShapeStyle::Role(match enabled {
                                    true => Role::Label,
                                    false => Role::TertiaryLabel,
                                })),
                                ..style
                            }),
                    )
            };
        // Finder's small momentary segmented control: + always, − with a tag selected.
        let add_remove = HStack::new()
            .spacing(0.0)
            .width(Size::px(48.0))
            .height(Size::px(24.0))
            .cross_align(Alignment::Center)
            .corner_radius(6.0)
            .background_style(ShapeStyle::Role(Role::ControlBackground))
            .child(segment(
                Symbol::Plus,
                tr!("tag-add"),
                true,
                Callback::new(add),
            ))
            .child(
                rect()
                    .width(Size::px(1.0))
                    .height(Size::px(14.0))
                    .background_style(ShapeStyle::Role(Role::SegmentDivider)),
            )
            .child(segment(
                Symbol::Minus,
                tr!("tag-remove"),
                !lists.selection.read().is_empty(),
                Callback::new(remove),
            ));

        let favorites = lists.favorites.read().clone();
        let dots = favorites.iter().enumerate().fold(
            HStack::new()
                .spacing(FAVORITE_PITCH - 16.0)
                .padding(Gaps::new(0.0, 0.0, 0.0, FAVORITE_X - 1.0)),
            |dots, (index, name)| {
                let color = list
                    .iter()
                    .find(|tag| &tag.name == name)
                    .and_then(|tag| tag.color);
                let name = name.clone();
                dots.child(
                    rect()
                        .a11y_role(AccessibilityRole::Image)
                        .a11y_alt(name.clone())
                        .on_pointer_down(move |event: Event<PointerEventData>| {
                            let at = event.global_location();
                            drag.set(Some(TagDrag {
                                name: name.clone(),
                                row: None,
                                favorite: Some(index),
                                start: (at.x, at.y),
                                at: (at.x, at.y),
                                moving: false,
                            }));
                        })
                        .child(tag_dot(color, 14.0).size(16.0)),
                )
            },
        );
        let secondary = |text: &'static str, font: Font| {
            Text::new(text).style(move |_| TextStyle {
                foreground: StateValue::new(ShapeStyle::Role(Role::SecondaryLabel)),
                font,
            })
        };
        // Finder's favorites box: a 1-point separator-colored frame around the window's background.
        let favorites_box = rect()
            .width(Size::px(255.0))
            .height(Size::px(70.0))
            .padding(Gaps::new_all(1.0))
            .corner_radius(6.0)
            // Finder's box rim reads white at a quarter over the window, as the tertiary label.
            .background_style(ShapeStyle::Role(Role::TertiaryLabel))
            .on_sized(move |event: Event<SizedEventData>| {
                let mut known = *areas.peek();
                known.favorites = event.area;
                areas.set_if_modified(known);
            })
            .child(
                VStack::new()
                    .width(Size::fill())
                    .height(Size::fill())
                    .padding(Gaps::new(5.0, 0.0, 0.0, 0.0))
                    .spacing(0.0)
                    .main_align(Alignment::Start)
                    .cross_align(Alignment::Start)
                    .corner_radius(5.0)
                    .background_style(ShapeStyle::Role(Role::WindowBackground))
                    .child(row(21.0, 20.0, secondary(tr!("edit-tags"), BODY)))
                    .child(rect().height(Size::px(21.0)).child(dots))
                    .child(
                        rect()
                            .width(Size::fill())
                            .cross_align(Alignment::Center)
                            .child(secondary(tr!("favorite-tags"), SUBHEADLINE)),
                    ),
            );
        let tint = HStack::new()
            .width(Size::px(336.0))
            .height(Size::px(36.0))
            .padding(Gaps::new(0.0, 16.0, 0.0, 7.0))
            .cross_align(Alignment::Center)
            .corner_radius(12.0)
            // Finder's card reads white at 3 % over the window; the faintest fill the kit has.
            .background_style(ShapeStyle::Role(Role::ControlBackgroundDisabled))
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .child(Text::new(tr!("tint-folders"))),
            )
            .child(
                Switch::new(
                    tr!("tint-folders"),
                    use_app_storage("tint_folders", defaults.tint_folders),
                )
                .style(|style| SwitchStyle {
                    label_position: None,
                    ..style
                }),
            );
        let pane_area = areas.read().pane;
        let ghost = dragged.map(|drag| {
            let color = list
                .iter()
                .find(|tag| tag.name == drag.name)
                .and_then(|tag| tag.color);
            HStack::new()
                .position(
                    Position::new_absolute()
                        .left(drag.at.0 as f32 - pane_area.min_x() + 8.0)
                        .top(drag.at.1 as f32 - pane_area.min_y() - 8.0),
                )
                .layer(Layer::Overlay)
                .opacity(0.8)
                .spacing(4.0)
                .cross_align(Alignment::Center)
                .child(tag_dot(color, 12.0).size(16.0))
                .child(Text::new(drag.name))
        });
        let alert = move || match prompt.read().clone() {
            Some(TagPrompt::Delete { names, count }) => {
                let (title, button) = match &names[..] {
                    [name] => (
                        tr!("delete-tag-question", name = name.clone(), count = count),
                        tr!("delete-tag-button").to_owned(),
                    ),
                    _ => (
                        tr!("delete-tags-question", tags = names.len(), count = count),
                        tr!("delete-tags-button").to_owned(),
                    ),
                };
                let home = home.clone();
                Alert::new(title, tr!("cannot-undo"))
                    .destructive()
                    .confirm(button, move |_| {
                        lists.delete(&names);
                        let (home, names) = (home.clone(), names.clone());
                        std::thread::spawn(move || {
                            names.iter().for_each(|name| {
                                tags::retag(&home, name, None);
                            })
                        });
                    })
            }
            Some(TagPrompt::Taken(name)) => Alert::new(tr!("name-taken", name = name), "")
                .confirm(tr!("ok"), |_| {})
                .single_button(),
            Some(TagPrompt::Unusable(name)) => {
                Alert::new(tr!("name-unusable", name = name), tr!("name-unusable-hint"))
                    .confirm(tr!("ok"), |_| {})
                    .single_button()
            }
            None => Alert::new("", ""),
        };
        pane(377.0, 20.0, 20.0)
            .on_sized(move |event: Event<SizedEventData>| {
                let mut known = *areas.peek();
                known.pane = event.area;
                areas.set_if_modified(known);
            })
            .on_global_pointer_move(move |event: Event<PointerEventData>| {
                let Some(mut held) = drag.peek().clone() else {
                    return;
                };
                let at = event.global_location();
                held.at = (at.x, at.y);
                let (dx, dy) = (at.x - held.start.0, at.y - held.start.1);
                held.moving |= (dx * dx + dy * dy).sqrt() as f32 > DRAG.threshold;
                if held.moving {
                    drag.set(Some(held));
                }
            })
            .on_global_pointer_up(move |_| {
                let held = drag.peek().clone();
                if let Some(held) = held {
                    drag.set(None);
                    if held.moving {
                        lists.drop(&held, *areas.peek());
                    }
                }
            })
            .child(row(18.0, 27.0, heading(tr!("show-tags-in-sidebar"))))
            .child(row(260.0, 20.0, table))
            .child(row(34.0, 20.0, add_remove))
            .child(row(
                49.0,
                27.0,
                Text::new(tr!("favorite-tags-hint"))
                    .font(SUBHEADLINE)
                    .width(Size::px(289.0)),
            ))
            .child(row(80.0, 61.0, favorites_box))
            .child(row(36.0, 20.0, tint))
            .maybe_child(ghost)
            .alert(alert_shown, alert)
    }
}

/// A tag's sidebar checkbox: checked always, unchecked never, the dash while the tag is recently used.
#[derive(PartialEq)]
struct TagCheck {
    name: String,
    entries: State<Vec<TagEntry>>,
}

impl Component for TagCheck {
    fn render(&self) -> impl IntoElement {
        let mut entries = self.entries;
        let sidebar = |list: &[TagEntry], name: &str| {
            list.iter()
                .find(|tag| tag.name == name)
                .map_or(TagSidebar::Recent, |tag| tag.sidebar)
        };
        let state = sidebar(&entries.read(), &self.name);
        let mut checked = use_state(|| state == TagSidebar::Always);
        let name = self.name.clone();
        // A click flips `checked`; the tag then steps through AppKit's mixed, on, off cycle.
        use_side_effect(move || {
            let now = *checked.read();
            let current = sidebar(&entries.peek(), &name);
            if now != (current == TagSidebar::Always) {
                let next = current.next();
                entries.with_mut(|mut list| {
                    list.iter_mut()
                        .filter(|tag| tag.name == name)
                        .for_each(|tag| tag.sidebar = next)
                });
                if now != (next == TagSidebar::Always) {
                    checked.set(next == TagSidebar::Always);
                }
            }
        });
        Checkbox::new(self.name.clone(), checked)
            .mixed(state == TagSidebar::Recent)
            .style(|style| CheckboxStyle {
                label_position: None,
                ..style
            })
    }
}

fn sidebar_pane() -> VStack {
    let d = Preferences::default();
    let computer = use_hook(platform::computer_name);
    let item = |label: Cow<'static, str>, symbol: Symbol, key, default| {
        checkbox(label, key, default).symbol(symbol).into_element()
    };
    let place = |kind: PlaceKind, default| {
        item(
            kind.title().into(),
            sidebar::place_symbol(kind),
            Preferences::sidebar_key(kind),
            default,
        )
    };
    let off = |label: Cow<'static, str>, symbol: Symbol, checked: bool| {
        unavailable(label, checked).symbol(symbol)
    };
    // Rows 28 apart, the last of a group 32 above the next header, which sits 23 above its first row.
    let group = |header: Option<&'static str>, rows: Vec<Element>, last: f32| {
        let count = rows.len();
        header
            .map(|title| row(23.0, SIDEBAR_X - 1.0, section_header(title)))
            .into_iter()
            .chain(rows.into_iter().enumerate().map(move |(index, control)| {
                row(
                    if index + 1 == count { last } else { 28.0 },
                    SIDEBAR_X,
                    control,
                )
            }))
            .collect::<Vec<_>>()
    };
    let rows = [
        group(
            None,
            vec![item(
                tr!("recents").into(),
                Symbol::Clock,
                "sidebar_recents",
                d.sidebar_recents,
            )],
            32.0,
        ),
        group(
            Some(tr!("favorites")),
            vec![
                place(PlaceKind::Applications, d.sidebar_applications),
                place(PlaceKind::Desktop, d.sidebar_desktop),
                place(PlaceKind::Documents, d.sidebar_documents),
                place(PlaceKind::Downloads, d.sidebar_downloads),
                place(PlaceKind::Movies, d.sidebar_movies),
                place(PlaceKind::Music, d.sidebar_music),
                place(PlaceKind::Pictures, d.sidebar_pictures),
            ],
            32.0,
        ),
        group(
            Some(tr!("locations")),
            vec![
                item(
                    platform::display_name(&window::home()).into(),
                    Symbol::House,
                    Preferences::sidebar_key(PlaceKind::Home),
                    d.sidebar_home,
                ),
                item(
                    computer.into(),
                    Symbol::DesktopComputer,
                    "sidebar_this_computer",
                    d.sidebar_this_computer,
                ),
                item(
                    tr!("hard-disks").into(),
                    Symbol::InternalDrive,
                    Preferences::sidebar_key(PlaceKind::Computer),
                    d.sidebar_computer,
                ),
                item(
                    tr!("external-disks").into(),
                    Symbol::ExternalDrive,
                    "sidebar_external_disks",
                    d.sidebar_external_disks,
                ),
                off(tr!("cds-dvds-ios").into(), Symbol::OpticalDisc, true).into_element(),
                off(tr!("bonjour-computers").into(), Symbol::Bonjour, true).into_element(),
                item(
                    tr!("connected-servers").into(),
                    Symbol::Pc,
                    "sidebar_connected_servers",
                    d.sidebar_connected_servers,
                ),
                item(
                    tr!("trash").into(),
                    Symbol::Trash,
                    Preferences::sidebar_key(PlaceKind::Trash),
                    d.sidebar_trash,
                ),
            ],
            32.0,
        ),
        group(
            Some(tr!("tags")),
            vec![item(
                tr!("recent-tags").into(),
                Symbol::CircleBadge2,
                "sidebar_recent_tags",
                d.sidebar_recent_tags,
            )],
            16.0,
        ),
    ];
    pane(391.0, 20.0, 31.0)
        .child(row(32.0, 27.0, heading(tr!("show-in-sidebar"))))
        .children(rows.into_iter().flatten().map(IntoElement::into_element))
}

const SIDEBAR_X: f32 = 41.0;

fn advanced_pane() -> VStack {
    let d = Preferences::default();
    let scope = use_app_storage("search_scope", d.search_scope);
    let search = PopUpButton::new(tr!("when-performing-search"), scope)
        .item(platform::this_computer_labels().1)
        .item(tr!("search-current-folder"))
        .item(tr!("search-previous-scope"))
        .width(Size::px(274.0));
    pane(394.0, 20.0, 18.0)
        .child(row(
            26.0,
            28.0,
            checkbox(
                tr!("show-all-extensions"),
                "show_all_extensions",
                d.show_all_extensions,
            )
            .disabled(!platform::EXTENSIONS_HIDE),
        ))
        .child(row(
            26.0,
            28.0,
            checkbox(
                tr!("warn-before-changing-extension"),
                "warn_before_changing_extension",
                d.warn_before_changing_extension,
            ),
        ))
        .child(row(
            26.0,
            28.0,
            checkbox(
                tr!("warn-before-emptying-trash"),
                "warn_before_emptying_trash",
                d.warn_before_emptying_trash,
            ),
        ))
        .child(row(
            26.0,
            28.0,
            checkbox(
                tr!("remove-old-trash-items"),
                "remove_old_trash_items",
                d.remove_old_trash_items,
            ),
        ))
        .child(row(26.0, 27.0, heading(tr!("keep-folders-on-top"))))
        .child(row(
            26.0,
            50.0,
            checkbox(
                tr!("in-windows-sorting-by-name"),
                "folders_on_top",
                d.folders_on_top,
            ),
        ))
        .child(row(
            34.0,
            50.0,
            desktop_checkbox(
                tr!("on-desktop"),
                "desktop_folders_on_top",
                d.desktop_folders_on_top,
            ),
        ))
        .child(row(24.0, 27.0, heading(tr!("when-performing-search"))))
        .child(row(26.0, 50.0, search))
}

/// The folders whose view is their own, as the main windows save them.
#[derive(Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
struct OwnViews {
    folder_views_v2: BTreeMap<Location, FolderView>,
}

const MODES: [ViewMode; 4] = [
    ViewMode::Icons,
    ViewMode::List,
    ViewMode::Columns,
    ViewMode::Gallery,
];
const VIEW_LABEL_WIDTH: f32 = 170.0;
const VIEW_POPUP_WIDTH: f32 = 180.0;
// Leaves room for «512 × 512» after the icon size slider.
const VIEW_SLIDER_WIDTH: f32 = 112.0;

fn mode_index(mode: ViewMode) -> usize {
    MODES.iter().position(|&each| each == mode).unwrap_or(0)
}

/// A pop-up of the four views, in Finder's View menu order.
fn mode_popup(label: &'static str, selection: State<usize>) -> PopUpButton {
    mode_titles()
        .iter()
        .fold(PopUpButton::new(label, selection), |popup, title| {
            popup.item(*title)
        })
        .width(Size::px(VIEW_POPUP_WIDTH))
}

fn mode_titles() -> [&'static str; 4] {
    [
        tr!("icons-view"),
        tr!("list-view"),
        tr!("columns-view"),
        tr!("gallery-view"),
    ]
}

/// A Visualización row: its label, then its control, as in Finder's View Options; a disabled row dims its label too.
fn labeled(label: &'static str, enabled: bool, control: impl IntoElement) -> Rect {
    row(
        30.0,
        20.0,
        HStack::new()
            .spacing(8.0)
            .cross_align(Alignment::Center)
            .child(
                rect()
                    .opacity(if enabled {
                        1.0
                    } else {
                        CheckboxStyle::tengen().disabled_opacity
                    })
                    .child(Text::new(label).width(Size::px(VIEW_LABEL_WIDTH))),
            )
            .child(control),
    )
}

/// «Tamaño del texto», which no view sets yet.
fn text_sizes(selection: State<usize>) -> PopUpButton {
    TEXT_SIZES
        .iter()
        .fold(
            PopUpButton::new(tr!("text-size"), selection),
            |popup, size| popup.item(*size),
        )
        .width(Size::px(VIEW_POPUP_WIDTH))
}

fn slider(label: &'static str, value: State<f32>, width: f32) -> Slider {
    Slider::new(label, value).style(move |style: SliderStyle| SliderStyle { width, ..style })
}

fn row_of(label: &'static str, checked: State<bool>) -> Rect {
    row(26.0, 20.0, Checkbox::new(label, checked))
}

/// A text size popup's index (10 pt first) bound to a size in points.
fn text_size_of<S: 'static>(
    source: State<S>,
    read: impl Fn(&S) -> f32 + Copy + 'static,
    write: impl Fn(&mut S, f32) + Copy + 'static,
) -> State<usize> {
    use_field(
        source,
        move |stored| (read(stored) as usize).saturating_sub(10),
        move |stored, index| write(stored, (index + 10) as f32),
    )
}

#[derive(PartialEq)]
struct ViewPane;

impl Component for ViewPane {
    fn render(&self) -> impl IntoElement {
        let defaults = use_app_storage("view_defaults", Preferences::default().view_defaults);
        let reset = use_app_storage("folder_views_reset", 0u64);
        let own = use_defaults::<OwnViews>(ID);
        let stored = *defaults.peek();
        let mode = use_state(|| mode_index(stored.mode));
        // «Ninguno» is icon view's free arrangement, with the list and column views sorted by name.
        let sort = use_state(|| {
            stored
                .arrangement()
                .and_then(|order| views::SORT_MENU.iter().position(|(_, item)| *item == order))
                .map_or(0, |index| index + 1)
        });
        let grouped = use_state(|| stored.grouped);
        let icon_size = use_state(|| stored.icon_size);
        let options = use_state(|| stored.options);
        let shown = use_state(|| 0usize);
        let asking = use_state(|| false);
        let d = Preferences::default();
        let split = use_app_storage("split_view", d.split_view);
        let pane_views = use_app_storage("split_pane_views", d.split_pane_views);
        let left_view = use_app_storage("split_left_view", d.split_left_view);
        let right_view = use_app_storage("split_right_view", d.split_right_view);
        let left = use_state(|| mode_index(*left_view.peek()));
        let right = use_state(|| mode_index(*right_view.peek()));
        use_side_effect(move || {
            let (mut left_view, mut right_view) = (left_view, right_view);
            left_view.set_if_modified(MODES[*left.read()]);
            right_view.set_if_modified(MODES[*right.read()]);
        });
        let each_pane = *split.read() && *pane_views.read();
        use_side_effect(move || {
            let arrangement = sort
                .read()
                .checked_sub(1)
                .map(|index| views::SORT_MENU[index].1);
            let mut view = FolderView::new(
                MODES[*mode.read()],
                (arrangement.or(Some(views::SORT_MENU[0].1)), arrangement),
                *icon_size.read(),
                *grouped.read(),
                defaults.peek().snaps_to_grid,
            );
            view.options = *options.read();
            let mut defaults = defaults;
            defaults.set_if_modified(view);
        });
        let count = own.read().folder_views_v2.len();
        let titles = mode_titles();
        let options = match *shown.read() {
            0 => IconOptions(icon_size, options).into_element(),
            1 => ListOptions(options).into_element(),
            2 => ColumnOptions.into_element(),
            _ => GalleryOptions(options).into_element(),
        };
        let open_as = mode_popup(tr!("open-folders-as"), mode);
        let sort_by = views::SORT_MENU
            .iter()
            .fold(
                PopUpButton::new(tr!("sort-by-label"), sort).item(SORT_BY_NONE.title()),
                |popup, (action, _)| popup.item(action.title()),
            )
            .width(Size::px(VIEW_POPUP_WIDTH));
        let pick = titles.iter().fold(
            SegmentedControl::new(tr!("view-options-for"), shown),
            |control, title| control.segment(*title),
        );
        let alert = move || {
            let mut reset = reset;
            Alert::new(
                tr!(
                    "reset-folders-question",
                    count = own.peek().folder_views_v2.len()
                ),
                tr!("cannot-undo"),
            )
            .destructive()
            .confirm(tr!("reset-button"), move |_| {
                let next = *reset.peek() + 1;
                reset.set(next);
            })
        };
        let mut ask = asking;
        pane(394.0, 20.0, 20.0)
            .child(labeled(tr!("open-folders-as"), true, open_as))
            .child(labeled(tr!("sort-by-label"), true, sort_by))
            .child(row(36.0, 20.0, Checkbox::new(tr!("use-groups"), grouped)))
            .child(row(40.0, 20.0, pick))
            .child(options)
            .child(row(30.0, 20.0, heading(tr!("linux-extras"))))
            .child(row(
                57.0,
                20.0,
                VStack::new()
                    .spacing(1.0)
                    .cross_align(Alignment::Start)
                    .child(Checkbox::new(tr!("enable-split-view"), split))
                    .child(row(39.0, 21.0, hint(tr!("enable-split-view-hint"), 333.0))),
            ))
            .child(row(
                28.0,
                38.0,
                Checkbox::new(tr!("use-pane-views"), pane_views).disabled(!*split.read()),
            ))
            .maybe_child(each_pane.then(|| {
                labeled(
                    tr!("left-pane-view"),
                    true,
                    mode_popup(tr!("left-pane-view"), left),
                )
            }))
            .maybe_child(each_pane.then(|| {
                labeled(
                    tr!("right-pane-view"),
                    true,
                    mode_popup(tr!("right-pane-view"), right),
                )
            }))
            .child(row(
                40.0,
                20.0,
                Text::new(tr!("own-views", count = count)).width(Size::px(354.0)),
            ))
            .child(row(
                24.0,
                20.0,
                Button::new(tr!("reset-all-folders"))
                    .disabled(count == 0)
                    .on_press(move |_| ask.set(true)),
            ))
            .alert(asking, alert)
    }
}

#[derive(PartialEq)]
struct IconOptions(State<f32>, State<Options>);

impl Component for IconOptions {
    fn render(&self) -> impl IntoElement {
        let (size, options) = (self.0, self.1);
        let spacing = use_field(
            options,
            |o| o.grid_spacing,
            |o, value| o.grid_spacing = value,
        );
        let text = text_size_of(
            options,
            |o| o.icon_text_size,
            |o, size| o.icon_text_size = size,
        );
        let label = use_field(
            options,
            |o| o.label_right as usize,
            |o, index| o.label_right = index == 1,
        );
        let info = use_field(options, |o| o.item_info, |o, on| o.item_info = on);
        let preview = use_field(options, |o| o.icon_preview, |o, on| o.icon_preview = on);
        VStack::new()
            .spacing(0.0)
            .cross_align(Alignment::Start)
            .child(labeled(
                tr!("icon-size-label"),
                true,
                HStack::new()
                    .spacing(8.0)
                    .cross_align(Alignment::Center)
                    .child(
                        slider(tr!("icon-size-label"), size, VIEW_SLIDER_WIDTH).range(ICON_SIZES),
                    )
                    .child(Text::new(tr!(
                        "icon-size-value",
                        size = (size.read().round() as u32)
                    ))),
            ))
            .child(labeled(
                tr!("grid-spacing"),
                true,
                slider(tr!("grid-spacing"), spacing, VIEW_POPUP_WIDTH).range(1.0..=100.0),
            ))
            .child(labeled(tr!("text-size"), true, text_sizes(text)))
            .child(labeled(
                tr!("label-position"),
                true,
                PopUpButton::new(tr!("label-position"), label)
                    .item(tr!("label-bottom"))
                    .item(tr!("label-right"))
                    .width(Size::px(VIEW_POPUP_WIDTH)),
            ))
            .child(row_of(tr!("show-item-info"), info))
            .child(row_of(tr!("show-icon-preview"), preview))
    }
}

#[derive(PartialEq)]
struct ListOptions(State<Options>);

impl Component for ListOptions {
    fn render(&self) -> impl IntoElement {
        let options = self.0;
        let icons = use_field(
            options,
            |o| o.list_large_icons as usize,
            |o, index| o.list_large_icons = index == 1,
        );
        let text = text_size_of(
            options,
            |o| o.list_text_size,
            |o, size| o.list_text_size = size,
        );
        let relative = use_field(options, |o| o.relative_dates, |o, on| o.relative_dates = on);
        let sizes = use_field(
            options,
            |o| o.calculate_sizes,
            |o, on| o.calculate_sizes = on,
        );
        let preview = use_field(
            options,
            |o| o.list_icon_preview,
            |o, on| o.list_icon_preview = on,
        );
        let column = move |label: &'static str, column: usize, height: f32| {
            let bit = 1u16 << column;
            let shown = use_field(
                options,
                move |o| o.list_columns & bit != 0,
                move |o, on| {
                    o.list_columns = if on {
                        o.list_columns | bit
                    } else {
                        o.list_columns & !bit
                    }
                },
            );
            row(height, 38.0, Checkbox::new(label, shown))
        };
        VStack::new()
            .spacing(0.0)
            .cross_align(Alignment::Start)
            .child(labeled(
                tr!("icon-size-label"),
                true,
                PopUpButton::new(tr!("icon-size-label"), icons)
                    .item(tr!("icon-size-small"))
                    .item(tr!("icon-size-large"))
                    .width(Size::px(VIEW_POPUP_WIDTH)),
            ))
            .child(labeled(tr!("text-size"), true, text_sizes(text)))
            .child(row(24.0, 20.0, heading(tr!("show-columns"))))
            .child(column(tr!("date-modified"), views::DATE_MODIFIED, 22.0))
            .child(column(tr!("date-created"), views::DATE_CREATED, 22.0))
            .child(column(tr!("size"), views::SIZE, 22.0))
            .child(column(tr!("kind"), views::KIND, 22.0))
            .child(column(tr!("tags"), views::TAGS, 26.0))
            .child(row_of(tr!("use-relative-dates"), relative))
            .child(row_of(tr!("calculate-all-sizes"), sizes))
            .child(row_of(tr!("show-icon-preview"), preview))
    }
}

#[derive(PartialEq)]
struct ColumnOptions;

impl Component for ColumnOptions {
    fn render(&self) -> impl IntoElement {
        // Column view's options are the app's, as the ⌘J panel's: one set under `column_view`.
        let stored = use_app_storage("column_view", ColumnView::default());
        let text = text_size_of(stored, |c| c.text_size, |c, size| c.text_size = size);
        let icons = use_field(stored, |c| c.icons, |c, on| c.icons = on);
        let icon_preview = use_field(stored, |c| c.icon_preview, |c, on| c.icon_preview = on);
        let preview = use_field(stored, |c| c.preview, |c, on| c.preview = on);
        let fits = use_field(stored, |c| c.fits_names, |c, on| c.fits_names = on);
        VStack::new()
            .spacing(0.0)
            .cross_align(Alignment::Start)
            .child(labeled(tr!("text-size"), true, text_sizes(text)))
            .child(row_of(tr!("show-icons"), icons))
            .child(row_of(tr!("show-icon-preview"), icon_preview))
            .child(row_of(tr!("show-preview-column"), preview))
            .child(row_of(tr!("resize-columns-to-fit"), fits))
    }
}

#[derive(PartialEq)]
struct GalleryOptions(State<Options>);

impl Component for GalleryOptions {
    fn render(&self) -> impl IntoElement {
        let options = self.0;
        // Finder's three thumbnail sizes, 32, 48 and 64 pt: the slider snaps to them.
        let thumbnails = use_field(
            options,
            |o| 32.0 + 16.0 * o.thumbnail_size as f32,
            |o, value| o.thumbnail_size = ((value - 32.0) / 16.0).round().clamp(0.0, 2.0) as usize,
        );
        let preview = use_field(
            options,
            |o| o.gallery_preview,
            |o, on| o.gallery_preview = on,
        );
        let icon_preview = use_field(
            options,
            |o| o.gallery_icon_preview,
            |o, on| o.gallery_icon_preview = on,
        );
        let names = use_field(
            options,
            |o| o.gallery_filenames,
            |o, on| o.gallery_filenames = on,
        );
        VStack::new()
            .spacing(0.0)
            .cross_align(Alignment::Start)
            .child(labeled(
                tr!("thumbnail-size"),
                true,
                slider(tr!("thumbnail-size"), thumbnails, VIEW_POPUP_WIDTH).range(32.0..=64.0),
            ))
            .child(row_of(tr!("show-preview-column"), preview))
            .child(row_of(tr!("show-icon-preview"), icon_preview))
            .child(row_of(tr!("show-filename"), names))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pane_opens_a_folder_without_its_own_view_in_its_mode_only_when_each_pane_has_one() {
        let mut preferences = Preferences::default();
        assert_eq!(
            preferences.default_view(Some(PaneId::B)).mode,
            ViewMode::Icons
        );
        preferences.split_pane_views = true;
        assert_eq!(
            preferences.default_view(Some(PaneId::A)).mode,
            ViewMode::Icons
        );
        assert_eq!(
            preferences.default_view(Some(PaneId::B)).mode,
            ViewMode::List
        );
        assert_eq!(preferences.default_view(None).mode, ViewMode::Icons);
    }

    fn volume(path: &str, ejectable: bool, id: &str) -> Volume {
        Volume {
            name: String::new(),
            path: Some(PathBuf::from(path)),
            ejectable,
            id: id.to_owned(),
        }
    }

    #[test]
    fn rows_and_favorites_move_as_dragged() {
        let mut rows = vec!['a', 'b', 'c', 'd'];
        assert_eq!(moved(&mut rows, 0, 3), Some(2));
        assert_eq!(rows, ['b', 'c', 'a', 'd']);
        assert_eq!(moved(&mut rows, 3, 0), Some(0));
        assert_eq!(rows, ['d', 'b', 'c', 'a']);
        assert_eq!(moved(&mut rows, 1, 2), None);
        let names = |list: &[&str]| list.iter().map(|name| name.to_string()).collect::<Vec<_>>();
        let favorites = names(&["Rojo", "Azul"]);
        assert_eq!(
            placed(&favorites, "Casa", 1, None),
            Some(names(&["Rojo", "Casa", "Azul"]))
        );
        assert_eq!(
            placed(&favorites, "Rojo", 2, Some(0)),
            Some(names(&["Azul", "Rojo"]))
        );
        assert_eq!(
            placed(&favorites, "Azul", 0, None),
            Some(names(&["Azul", "Rojo"]))
        );
        let full = names(&["1", "2", "3", "4", "5", "6", "7"]);
        assert_eq!(placed(&full, "8", 0, None), None);
    }

    #[test]
    fn the_sidebar_lists_checked_and_recently_used_dashed_tags() {
        let tag = |name: &str, sidebar| TagEntry {
            name: name.to_owned(),
            color: None,
            sidebar,
        };
        let mut preferences = Preferences {
            tags: vec![
                tag("Always", TagSidebar::Always),
                tag("Never", TagSidebar::Never),
                tag("Used", TagSidebar::Recent),
                tag("Unused", TagSidebar::Recent),
            ],
            recent_tags: vec!["Used".to_owned(), "Never".to_owned()],
            ..Preferences::default()
        };
        let names = |preferences: &Preferences| {
            preferences
                .sidebar_tags()
                .into_iter()
                .map(|tag| tag.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&preferences), ["Always", "Used"]);
        preferences.sidebar_recent_tags = false;
        assert_eq!(names(&preferences), ["Always"]);
        assert_eq!(preferences.recent_with("Never"), ["Never", "Used"]);
        assert_eq!(TagSidebar::Recent.next().next().next(), TagSidebar::Recent);
    }

    #[test]
    fn volumes_show_by_finder_kind() {
        let preferences = Preferences {
            sidebar_computer: true,
            sidebar_external_disks: false,
            ..Preferences::default()
        };
        assert!(!preferences.shows_volume(&volume("/", false, "/dev/sda2")));
        assert!(!preferences.shows_volume(&volume("/media/usb", true, "/dev/sdb1")));
        assert!(preferences.shows_volume(&volume("/mnt/data", false, "/dev/sda3")));
        assert!(preferences.shows_volume(&volume("/home/ana/remote", false, "")));
        assert!(preferences.shows_volume(&volume("/home/ana/sshfs", true, "")));
    }

    #[test]
    fn a_new_account_starts_with_finders_first_launch_defaults() {
        let d = Preferences::default();
        assert_eq!(d.new_window_folder(&[]), Some(Location::Recent));
        let shown = [
            d.sidebar_recents,
            d.sidebar_applications,
            d.sidebar_desktop,
            d.sidebar_documents,
            d.sidebar_downloads,
            d.sidebar_movies,
            d.sidebar_music,
            d.sidebar_pictures,
            d.sidebar_home,
            d.sidebar_this_computer,
            d.sidebar_computer,
            d.sidebar_external_disks,
            d.sidebar_connected_servers,
            d.sidebar_trash,
            d.sidebar_recent_tags,
        ];
        let expected = [
            true, true, true, true, true, false, false, false, false, false, false, true, true,
            true, true,
        ];
        assert_eq!(shown, expected);
        let advanced = [
            d.show_all_extensions,
            d.warn_before_changing_extension,
            d.warn_before_emptying_trash,
            d.remove_old_trash_items,
            d.folders_on_top,
            d.open_folders_in_tabs,
            d.tint_folders,
            d.split_view,
        ];
        assert_eq!(
            advanced,
            [false, true, true, false, false, true, true, false]
        );
        assert_eq!(d.search_scope, THIS_COMPUTER);
        assert_eq!(d.tags.len(), 10);
        let view = d.default_view(None);
        assert_eq!(view.mode, ViewMode::Icons);
        assert_eq!(
            (view.icon_size, view.grouped, view.snaps_to_grid),
            (64.0, false, false)
        );
        assert_eq!(view.options, Options::default());
        let o = view.options;
        assert_eq!(
            (o.grid_spacing, o.icon_text_size, o.list_text_size),
            (54.0, 12.0, 13.0)
        );
        assert_eq!(
            (o.label_right, o.item_info, o.icon_preview),
            (false, false, true)
        );
        assert_eq!(
            (o.relative_dates, o.calculate_sizes, o.list_large_icons),
            (true, false, false)
        );
        let columns = [views::DATE_MODIFIED, views::SIZE, views::KIND];
        assert_eq!(
            o.list_columns,
            columns.iter().fold(0, |mask, column| mask | (1 << column))
        );
        assert_eq!(
            (o.thumbnail_size, o.gallery_preview, o.gallery_filenames),
            (1, false, false)
        );
        let c = d.column_view;
        assert_eq!(
            [c.icons, c.icon_preview, c.preview, c.fits_names],
            [true, true, true, false]
        );
        assert_eq!(c.text_size, 13.0);
    }

    #[test]
    fn a_new_window_choice_saved_before_the_computer_led_the_list_keeps_its_place() {
        let places = [Place {
            kind: PlaceKind::Home,
            path: PathBuf::from("/home/ana"),
        }];
        let home = Preferences {
            new_windows_show: 1,
            ..Preferences::default()
        };
        assert_eq!(
            home.new_window_folder(&places),
            Some(Location::Local(PathBuf::from("/home/ana")))
        );
    }

    #[test]
    fn new_windows_fall_back_when_the_chosen_folder_is_gone() {
        let places = [Place {
            kind: PlaceKind::Home,
            path: PathBuf::from("/home/ana"),
        }];
        let at = |choice, folder: &str| {
            Preferences {
                new_windows_show_v2: Some(choice),
                new_window_folder: PathBuf::from(folder),
                ..Preferences::default()
            }
            .new_window_folder(&places)
        };
        assert_eq!(at(0, ""), Some(Location::Computer));
        assert_eq!(at(5, ""), Some(Location::Recent));
        assert_eq!(at(2, ""), Some(Location::Local(PathBuf::from("/home/ana"))));
        assert_eq!(at(3, ""), None);
        assert_eq!(at(CHOSEN_FOLDER, "/no/such/folder"), None);
        let temp = std::env::temp_dir();
        assert_eq!(
            at(CHOSEN_FOLDER, &temp.to_string_lossy()),
            Some(Location::Local(temp))
        );
    }
}
