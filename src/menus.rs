use std::borrow::Cow;
use std::path::Path;

use bk::app::{
    Action, CLOSE_WINDOW, COPY, CUT, CYCLE_THROUGH_WINDOWS, CommandGroup, CommandGroupPlacement,
    Commands, MERGE_ALL_WINDOWS, MOVE_TAB_TO_NEW_WINDOW, NEW_TAB, NEW_WINDOW, PASTE, SELECT_ALL,
    SETTINGS, SHOW_ALL_TABS, SHOW_NEXT_TAB, SHOW_PREVIOUS_TAB, Shortcut, ShortcutKey,
    TOGGLE_TAB_BAR,
};
use bk::main_menu::Menu;
use bk::menu::MenuIcon::System;
use bk::menu::MenuItem;
use bk::prelude::{Modifiers, NamedKey, Symbol};

use crate::localize::tr;
use crate::location::Location;
use crate::platform;

const COMMAND: Modifiers = Modifiers::CONTROL;
const SHIFT_COMMAND: Modifiers = Modifiers::CONTROL.union(Modifiers::SHIFT);
const OPTION_COMMAND: Modifiers = Modifiers::CONTROL.union(Modifiers::ALT);
// The kit's Super is the Mac's Control key (bk platform/macos/menu.rs).
const CONTROL_COMMAND: Modifiers = Modifiers::CONTROL.union(Modifiers::META);
const CONTROL_OPTION_COMMAND: Modifiers = CONTROL_COMMAND.union(Modifiers::ALT);

const fn keys(modifiers: Modifiers, key: char) -> Shortcut {
    Shortcut::new(modifiers, ShortcutKey::Char(key))
}

const fn named(modifiers: Modifiers, key: NamedKey) -> Shortcut {
    Shortcut::new(modifiers, ShortcutKey::Named(key))
}

pub const EMPTY_TRASH: Action = Action::new("empty-trash", || tr!("empty-trash"))
    .shortcut(named(SHIFT_COMMAND, NamedKey::Backspace));

pub const NEW_FOLDER: Action =
    Action::new("new-folder", || tr!("new-folder")).shortcut(keys(SHIFT_COMMAND, 'n'));
pub const NEW_FOLDER_WITH_SELECTION: Action = Action::new("new-folder-with-selection", || {
    tr!("new-folder-with-selection")
})
.shortcut(keys(CONTROL_COMMAND, 'n'));
pub const NEW_SMART_FOLDER: Action = Action::new("new-smart-folder", || tr!("new-smart-folder"));
pub const OPEN: Action = Action::new("open", || tr!("open")).shortcut(keys(COMMAND, 'o'));
pub const OPEN_WITH: &str = "open-with";
pub const GET_INFO: Action =
    Action::new("get-info", || tr!("get-info")).shortcut(keys(COMMAND, 'i'));
pub const RENAME: Action = Action::new("rename", || tr!("rename"));
pub const COMPRESS: Action = Action::new("compress", || tr!("compress"));
pub const DUPLICATE: Action =
    Action::new("duplicate", || tr!("duplicate")).shortcut(keys(COMMAND, 'd'));
pub const MAKE_ALIAS: Action =
    Action::new("make-alias", || tr!("make-alias")).shortcut(keys(CONTROL_COMMAND, 'a'));
pub const QUICK_LOOK: Action =
    Action::new("quick-look", || tr!("quick-look")).shortcut(keys(COMMAND, 'y'));
pub const SHOW_ORIGINAL: Action =
    Action::new("show-original", || tr!("show-original")).shortcut(keys(COMMAND, 'r'));
pub const ADD_TO_SIDEBAR: Action =
    Action::new("add-to-sidebar", || tr!("add-to-sidebar")).shortcut(keys(CONTROL_COMMAND, 't'));
pub const ADD_TO_DOCK: Action =
    Action::new("add-to-dock", || tr!("add-to-dock")).shortcut(keys(CONTROL_SHIFT_COMMAND, 't'));
pub const MOVE_TO_TRASH: Action = Action::new("move-to-trash", || tr!("move-to-trash"))
    .shortcut(named(COMMAND, NamedKey::Backspace));
pub const EJECT: Action = Action::new("eject", || tr!("eject")).shortcut(keys(COMMAND, 'e'));
/// File ▸ Share…: the toolbar's share menu, under its button (docs/finder-behavior/toolbar-buttons.md §4).
pub const SHARE: Action = Action::new("share-file", || tr!("share-item"));
pub const EDIT_TAGS: Action = Action::new("edit-tags", || tr!("edit-tags"));
/// Finder's button under the tag dots for one folder, where other selections get Tags… (folder-customization.md §1).
pub const CUSTOMIZE_FOLDER: Action = Action::new("customize-folder", || tr!("customize-folder"));
pub const PRINT: Action = Action::new("print", || tr!("print")).shortcut(keys(COMMAND, 'p'));

pub const SHOW_CLIPBOARD: Action = Action::new("show-clipboard", || tr!("show-clipboard"));
pub const SEARCH: Action = Action::new("search", || tr!("search")).shortcut(keys(COMMAND, 'f'));

pub const AS_ICONS: Action =
    Action::new("as-icons", || tr!("as-icons")).shortcut(keys(COMMAND, '1'));
pub const AS_LIST: Action = Action::new("as-list", || tr!("as-list")).shortcut(keys(COMMAND, '2'));
pub const AS_COLUMNS: Action =
    Action::new("as-columns", || tr!("as-columns")).shortcut(keys(COMMAND, '3'));
pub const AS_GALLERY: Action =
    Action::new("as-gallery", || tr!("as-gallery")).shortcut(keys(COMMAND, '4'));
pub const USE_GROUPS: Action =
    Action::new("use-groups", || tr!("use-groups")).shortcut(keys(CONTROL_COMMAND, '0'));
pub const SORT_BY: &str = "sort-by";
/// View ▸ Group By, whose Kind and Tags are the toolbar Group menu's ids with Finder's ⌃⌘2 and ⌃⌘7.
pub const GROUP_BY: &str = "group-by-menu";
pub const GROUP_BY_KIND: Action =
    Action::new("group-kind", || tr!("kind")).shortcut(keys(CONTROL_COMMAND, '2'));
pub const GROUP_BY_TAGS: Action =
    Action::new("group-tags", || tr!("tags")).shortcut(keys(CONTROL_COMMAND, '7'));
/// The desktop's Group Stacks By adds the dates, with ⌃⌘3 and ⌃⌘5.
pub const GROUP_BY_LAST_OPENED: Action =
    Action::new("group-last-opened", || tr!("date-last-opened"))
        .shortcut(keys(CONTROL_COMMAND, '3'));
pub const GROUP_BY_MODIFIED: Action =
    Action::new("group-modified", || tr!("date-modified")).shortcut(keys(CONTROL_COMMAND, '5'));
pub const GROUP_BY_CREATED: Action = Action::new("group-created", || tr!("date-created"));
pub const SORT_BY_NONE: Action =
    Action::new("sort-none", || tr!("none")).shortcut(keys(CONTROL_OPTION_COMMAND, '0'));
pub const SNAP_TO_GRID: Action = Action::new("snap-to-grid", || tr!("snap-to-grid"));
pub const SORT_BY_NAME: Action =
    Action::new("sort-name", || tr!("name")).shortcut(keys(CONTROL_OPTION_COMMAND, '1'));
pub const SORT_BY_KIND: Action =
    Action::new("sort-kind", || tr!("kind")).shortcut(keys(CONTROL_OPTION_COMMAND, '2'));
pub const SORT_BY_LAST_OPENED: Action = Action::new("sort-last-opened", || tr!("date-last-opened"))
    .shortcut(keys(CONTROL_OPTION_COMMAND, '3'));
pub const SORT_BY_ADDED: Action =
    Action::new("sort-added", || tr!("date-added")).shortcut(keys(CONTROL_OPTION_COMMAND, '4'));
pub const SORT_BY_MODIFIED: Action = Action::new("sort-modified", || tr!("date-modified"))
    .shortcut(keys(CONTROL_OPTION_COMMAND, '5'));
pub const SORT_BY_CREATED: Action = Action::new("sort-created", || tr!("date-created"));
pub const SORT_BY_SIZE: Action =
    Action::new("sort-size", || tr!("size")).shortcut(keys(CONTROL_OPTION_COMMAND, '6'));
pub const SORT_BY_TAGS: Action =
    Action::new("sort-tags", || tr!("tags")).shortcut(keys(CONTROL_OPTION_COMMAND, '7'));
pub const CLEAN_UP: Action = Action::new("clean-up", || tr!("clean-up"));
pub const CLEAN_UP_BY: &str = "clean-up-by";
// Clean Up and Clean Up By rearrange a free icon grid (Sort By None) once; they are off while the view is arranged.
pub const CLEAN_UP_BY_NAME: Action =
    Action::new("clean-up-name", || tr!("name")).shortcut(keys(OPTION_COMMAND, '1'));
pub const CLEAN_UP_BY_KIND: Action =
    Action::new("clean-up-kind", || tr!("kind")).shortcut(keys(OPTION_COMMAND, '2'));
pub const CLEAN_UP_BY_MODIFIED: Action =
    Action::new("clean-up-modified", || tr!("date-modified")).shortcut(keys(OPTION_COMMAND, '5'));
pub const CLEAN_UP_BY_CREATED: Action = Action::new("clean-up-created", || tr!("date-created"));
pub const CLEAN_UP_BY_SIZE: Action =
    Action::new("clean-up-size", || tr!("size")).shortcut(keys(OPTION_COMMAND, '6'));
pub const CLEAN_UP_BY_TAGS: Action =
    Action::new("clean-up-tags", || tr!("tags")).shortcut(keys(OPTION_COMMAND, '7'));
pub const TOGGLE_SIDEBAR: Action =
    Action::new("toggle-sidebar", || tr!("hide-sidebar")).shortcut(keys(CONTROL_COMMAND, 's'));
pub const TOGGLE_PREVIEW: Action =
    Action::new("toggle-preview", || tr!("show-preview")).shortcut(keys(SHIFT_COMMAND, 'p'));
pub const TOGGLE_TOOLBAR: Action =
    Action::new("toggle-toolbar", || tr!("hide-toolbar")).shortcut(keys(OPTION_COMMAND, 't'));
pub const TOGGLE_PATH_BAR: Action =
    Action::new("toggle-path-bar", || tr!("show-path-bar")).shortcut(keys(OPTION_COMMAND, 'p'));
pub const TOGGLE_STATUS_BAR: Action =
    Action::new("toggle-status-bar", || tr!("show-status-bar")).shortcut(keys(COMMAND, '/'));
// Split View, a Linux extra off by default (docs/split-view.md); its keys are the mockup's Control ones, the kit's Super.
const CONTROL: Modifiers = Modifiers::META;
const CONTROL_SHIFT: Modifiers = Modifiers::META.union(Modifiers::SHIFT);
pub const SPLIT_VIEW: Action = Action::new("split-view", || tr!("show-split-view"))
    .shortcut(named(Modifiers::empty(), NamedKey::F3));
pub const PANEL: &str = "panel";
pub const PANEL_COPY: Action =
    Action::new("panel-copy", || tr!("panel-copy")).shortcut(keys(CONTROL_SHIFT, 'c'));
pub const PANEL_MOVE: Action =
    Action::new("panel-move", || tr!("panel-move")).shortcut(keys(CONTROL_SHIFT, 'm'));
pub const PANEL_OPEN: Action = Action::new("panel-open", || tr!("panel-open"));
pub const PANEL_FOCUS_LEFT: Action =
    Action::new("panel-focus-left", || tr!("panel-focus-left")).shortcut(keys(CONTROL, '1'));
pub const PANEL_FOCUS_RIGHT: Action =
    Action::new("panel-focus-right", || tr!("panel-focus-right")).shortcut(keys(CONTROL, '2'));
pub const PANEL_SYNC: Action =
    Action::new("panel-sync", || tr!("panel-sync")).shortcut(keys(CONTROL_SHIFT, 's'));
pub const CUSTOMIZE_TOOLBAR: Action = Action::new("customize-toolbar", || tr!("customize-toolbar"));
pub const SHOW_VIEW_OPTIONS: Action =
    Action::new("show-view-options", || tr!("show-view-options")).shortcut(keys(COMMAND, 'j'));
pub const SHOW_PREVIEW_OPTIONS: Action =
    Action::new("show-preview-options", || tr!("show-preview-options"));

pub const BACK: Action = Action::new("back", || tr!("back")).shortcut(keys(COMMAND, '['));
pub const FORWARD: Action = Action::new("forward", || tr!("forward")).shortcut(keys(COMMAND, ']'));
pub const ENCLOSING_FOLDER: Action = Action::new("enclosing-folder", || tr!("enclosing-folder"))
    .shortcut(named(COMMAND, NamedKey::ArrowUp));
pub const RECENTS: Action =
    Action::new("go-recents", || tr!("recents")).shortcut(keys(SHIFT_COMMAND, 'f'));
pub const DOCUMENTS: Action =
    Action::new("go-documents", || tr!("documents")).shortcut(keys(SHIFT_COMMAND, 'o'));
pub const DESKTOP: Action =
    Action::new("go-desktop", || tr!("desktop")).shortcut(keys(SHIFT_COMMAND, 'd'));
pub const DOWNLOADS: Action =
    Action::new("go-downloads", || tr!("downloads")).shortcut(keys(OPTION_COMMAND, 'l'));
pub const HOME: Action = Action::new("go-home", || tr!("home")).shortcut(keys(SHIFT_COMMAND, 'h'));
pub const COMPUTER: Action =
    Action::new("go-computer", || tr!("computer")).shortcut(keys(SHIFT_COMMAND, 'c'));
pub const NETWORK: Action =
    Action::new("go-network", || tr!("network")).shortcut(keys(SHIFT_COMMAND, 'k'));
pub const APPLICATIONS: Action =
    Action::new("go-applications", || tr!("applications")).shortcut(keys(SHIFT_COMMAND, 'a'));
pub const UTILITIES: Action =
    Action::new("go-utilities", || tr!("utilities")).shortcut(keys(SHIFT_COMMAND, 'u'));
pub const RECENT_FOLDERS: &str = "recent-folders";
pub const GO_TO_FOLDER: Action =
    Action::new("go-to-folder", || tr!("go-to-folder")).shortcut(keys(SHIFT_COMMAND, 'g'));
pub const CONNECT_TO_SERVER: Action =
    Action::new("connect-to-server", || tr!("connect-to-server")).shortcut(keys(COMMAND, 'k'));

pub const SHOW_PROGRESS_WINDOW: Action =
    Action::new("show-progress-window", || tr!("show-progress-window"));

// Finder's context menus show no shortcuts. shortcut: the kit's popover menus draw ⌥ alternates as plain
// items, so they stay out until BK shows them only while ⌥ is held.
pub fn bare(menu: Vec<MenuItem>) -> Vec<MenuItem> {
    menu.into_iter()
        .filter(|item| {
            !matches!(
                item,
                MenuItem::Action {
                    alternate: true,
                    ..
                }
            )
        })
        .map(|mut item| {
            match &mut item {
                MenuItem::Action { shortcut, .. } => *shortcut = None,
                MenuItem::Submenu { items, .. } => *items = bare(std::mem::take(items)),
                _ => {}
            }
            item
        })
        .collect()
}

pub fn labeled(mut item: MenuItem, title: impl Into<Cow<'static, str>>) -> MenuItem {
    if let MenuItem::Action { label, .. } = &mut item {
        *label = title.into();
    }
    item
}

/// View Options' item of the Action and context menus, titled Hide while the panel is open, as Finder's.
pub fn view_options_item() -> MenuItem {
    let title = match crate::panels::is_open(crate::view_options::ID) {
        true => tr!("hide-view-options"),
        false => tr!("show-view-options"),
    };
    labeled(SHOW_VIEW_OPTIONS.item(true), title)
}

/// View ▸ Sort By: None and Snap to Grid only in icon view, as Finder's (docs/finder-behavior/context-menus.md).
pub fn sort_items(icons: bool) -> Vec<MenuItem> {
    let mut items = match icons {
        true => vec![
            SORT_BY_NONE.item(true),
            MenuItem::Separator,
            SNAP_TO_GRID.item(true),
            MenuItem::Separator,
        ],
        false => Vec::new(),
    };
    items.extend(sort_attributes());
    items
}

/// Finder's sort keys in its order, as View ▸ Sort By and View Options' «Ordenar por» list them.
pub const SORT_ATTRIBUTES: [Action; 8] = [
    SORT_BY_NAME,
    SORT_BY_KIND,
    SORT_BY_LAST_OPENED,
    SORT_BY_ADDED,
    SORT_BY_MODIFIED,
    SORT_BY_CREATED,
    SORT_BY_SIZE,
    SORT_BY_TAGS,
];

fn sort_attributes() -> Vec<MenuItem> {
    SORT_ATTRIBUTES
        .iter()
        .map(|action| action.item(false))
        .collect()
}

// Finder's Option, Control and Shift alternates (docs/finder-menus.md); each replaces the item above it while held.
const OPTION_SHIFT_COMMAND: Modifiers = OPTION_COMMAND.union(Modifiers::SHIFT);
const CONTROL_SHIFT_COMMAND: Modifiers = CONTROL_COMMAND.union(Modifiers::SHIFT);
pub const EMPTY_TRASH_NOW: Action = Action::new("empty-trash-now", || tr!("empty-trash-now"))
    .shortcut(named(OPTION_SHIFT_COMMAND, NamedKey::Backspace));
pub const OPEN_IN_NEW_TAB: Action =
    Action::new("open-in-new-tab", || tr!("open-in-new-tab")).shortcut(keys(CONTROL_COMMAND, 'o'));
pub const OPEN_AND_CLOSE: Action =
    Action::new("open-and-close", || tr!("open-and-close")).shortcut(keys(OPTION_COMMAND, 'o'));
pub const CLOSE_ALL: Action =
    Action::new("close-all", || tr!("close-all")).shortcut(keys(OPTION_COMMAND, 'w'));
pub const SHOW_INSPECTOR: Action =
    Action::new("show-inspector", || tr!("show-inspector")).shortcut(keys(OPTION_COMMAND, 'i'));
pub const GET_SUMMARY_INFO: Action = Action::new("get-summary-info", || tr!("get-summary-info"))
    .shortcut(keys(CONTROL_COMMAND, 'i'));
pub const DUPLICATE_EXACTLY: Action = Action::new("duplicate-exactly", || tr!("duplicate-exactly"))
    .shortcut(keys(OPTION_SHIFT_COMMAND, 'd'));
pub const SLIDESHOW: Action =
    Action::new("slideshow", || tr!("slideshow-plain")).shortcut(keys(OPTION_COMMAND, 'y'));
pub const DELETE_IMMEDIATELY: Action =
    Action::new("delete-immediately", || tr!("delete-immediately"))
        .shortcut(platform::DELETE_IMMEDIATELY_SHORTCUT);
pub const EJECT_CONTROL: Action =
    Action::new("eject-control", || tr!("eject")).shortcut(keys(CONTROL_COMMAND, 'e'));
pub const EJECT_OPTION: Action =
    Action::new("eject-option", || tr!("eject")).shortcut(keys(OPTION_COMMAND, 'e'));
pub const COPY_PATHNAME: Action =
    Action::new("copy-pathname", || tr!("copy-pathname")).shortcut(keys(OPTION_COMMAND, 'c'));
pub const COPY_AS_LINK: Action =
    Action::new("copy-as-link", || tr!("copy-as-link")).shortcut(keys(CONTROL_OPTION_COMMAND, 'c'));
pub const MOVE_ITEM_HERE: Action =
    Action::new("move-item-here", || tr!("move-item-here")).shortcut(keys(OPTION_COMMAND, 'v'));
pub const PASTE_EXACTLY: Action =
    Action::new("paste-exactly", || tr!("paste-exactly")).shortcut(keys(OPTION_SHIFT_COMMAND, 'v'));
pub const DESELECT_ALL: Action =
    Action::new("deselect-all", || tr!("deselect-all")).shortcut(keys(OPTION_COMMAND, 'a'));
pub const SEARCH_BY_NAME: Action = Action::new("search-by-name", || tr!("search-by-name"))
    .shortcut(keys(CONTROL_SHIFT_COMMAND, 'f'));
// shortcut: Compress with Password stays disabled until Fushi writes AES ZIPs (a crypto crate or the system's 7z).
pub const COMPRESS_PASSWORD: Action =
    Action::new("compress-password", || tr!("compress-with-password"));
pub const CLEAN_UP_SELECTION: Action =
    Action::new("clean-up-selection", || tr!("clean-up-selection"));
pub const ENCLOSING_FOLDER_ALONE: Action =
    Action::new("enclosing-folder-alone", || tr!("enclosing-folder"))
        .shortcut(named(OPTION_COMMAND, NamedKey::ArrowUp));
pub const ENCLOSING_FOLDER_NEW_WINDOW: Action = Action::new("enclosing-folder-new-window", || {
    tr!("enclosing-folder-new-window")
})
.shortcut(named(CONTROL_COMMAND, NamedKey::ArrowUp));

/// Finder's Open in New Window, the Option alternate of the folder menu's first item (docs/finder-behavior/context-menus.md).
pub const OPEN_IN_NEW_WINDOW: Action =
    Action::new("open-in-new-window", || tr!("open-in-new-window"));

/// Finder's Remove from Sidebar, in a sidebar row's menu (docs/finder-behavior/context-menus.md).
pub const REMOVE_FROM_SIDEBAR: Action =
    Action::new("remove-from-sidebar", || tr!("remove-from-sidebar"));

/// Finder's Show in Enclosing Folder, in a path bar item's menu (docs/finder-behavior/context-menus.md).
pub const SHOW_IN_ENCLOSING_FOLDER: Action = Action::new("show-in-enclosing-folder", || {
    tr!("show-in-enclosing-folder")
});

/// Finder's Open in Terminal, in a path bar folder's menu (docs/finder-behavior/context-menus.md, N67).
pub const OPEN_IN_TERMINAL: Action = Action::new("open-in-terminal", || tr!("open-in-terminal"));

/// Finder's menu of a path bar item (docs/finder-behavior/context-menus.md, "Path bar item"); a place off disk,
/// as Recents, keeps only Open in New Tab. Continuity Camera and Services are Apple's.
pub fn path_item_menu(location: &Location) -> Vec<MenuItem> {
    let path = location.as_local();
    let name = path.map(platform::display_name).unwrap_or_default();
    let pathname = tr!("copy-pathname", count = 1, name = name.as_str());
    bare(vec![
        OPEN_IN_NEW_TAB.item(true),
        SHOW_IN_ENCLOSING_FOLDER.item(path.and_then(Path::parent).is_some()),
        MenuItem::Separator,
        GET_INFO.item(path.is_some()),
        labeled(COPY_PATHNAME.item(path.is_some()), pathname),
        MenuItem::Separator,
        OPEN_IN_TERMINAL.item(path.is_some_and(Path::is_dir) && platform::has_terminal()),
    ])
}

/// Finder's Show Package Contents, in the item menu of a bundle (docs/finder-behavior/context-menus.md).
pub const SHOW_PACKAGE_CONTENTS: Action =
    Action::new("show-package-contents", || tr!("show-package-contents"));

/// Finder's «Reanudar copia» (N158.1), in the item menu of a kept resumable copy.
pub const RESUME_COPY: Action = Action::new("resume-copy", || tr!("resume-copy"));

pub fn alternate(action: Action, enabled: bool) -> MenuItem {
    action.item(enabled).with_alternate(true)
}

/// Finder's menu bar (docs/finder-menus.md); Apple-only items (AirDrop, iCloud, Share) are left out.
pub fn commands() -> Commands {
    use CommandGroupPlacement::*;
    let separator = || MenuItem::Separator;
    Commands::new()
        .group(CommandGroup::replacing(
            AppSettings,
            vec![
                labeled(SETTINGS.item(true), tr!("settings-item")).with_icon(System(Symbol::Gear)),
                separator(),
                EMPTY_TRASH.item(true).with_icon(System(Symbol::Trash)),
                alternate(EMPTY_TRASH_NOW, true).with_icon(System(Symbol::Trash)),
            ],
        ))
        .group(CommandGroup::replacing(AppTermination, Vec::new()))
        .group(CommandGroup::replacing(
            NewItem,
            vec![
                labeled(NEW_WINDOW.item(true), tr!("new-finder-window")),
                NEW_FOLDER.item(true),
                NEW_FOLDER_WITH_SELECTION.item(false),
                NEW_SMART_FOLDER.item(false),
                NEW_TAB.item(true),
                OPEN.item(false),
                alternate(OPEN_IN_NEW_TAB, false),
                alternate(OPEN_AND_CLOSE, false),
                MenuItem::submenu(tr!("open-with"), Vec::new())
                    .with_id(OPEN_WITH)
                    .with_enabled(false),
                labeled(CLOSE_WINDOW.item(true), tr!("close-window")),
                alternate(CLOSE_ALL, true),
            ],
        ))
        .group(CommandGroup::replacing(
            SaveItem,
            vec![
                GET_INFO.item(false),
                alternate(SHOW_INSPECTOR, false),
                alternate(GET_SUMMARY_INFO, false),
                RENAME.item(false),
                COMPRESS.item(false),
                alternate(COMPRESS_PASSWORD, false),
                DUPLICATE.item(false),
                alternate(DUPLICATE_EXACTLY, false),
                MAKE_ALIAS.item(false),
                QUICK_LOOK.item(false),
                alternate(SLIDESHOW, false),
                separator(),
                // Finder's Manage Shared File… after it shares through iCloud, which Linux lacks.
                SHARE
                    .item(false)
                    .with_icon(System(Symbol::SquareAndArrowUp)),
                separator(),
                SHOW_ORIGINAL.item(false),
                ADD_TO_SIDEBAR.item(false),
                alternate(ADD_TO_DOCK, false),
                separator(),
                MOVE_TO_TRASH.item(false).with_icon(System(Symbol::Trash)),
                alternate(DELETE_IMMEDIATELY, false).with_icon(System(Symbol::Trash)),
                EJECT.item(false).with_icon(System(Symbol::Eject)),
                alternate(EJECT_CONTROL, false).with_icon(System(Symbol::Eject)),
                alternate(EJECT_OPTION, false).with_icon(System(Symbol::Eject)),
                separator(),
                tag_dots(false),
                EDIT_TAGS.item(false).with_icon(System(Symbol::Tag)),
                CUSTOMIZE_FOLDER.item(false).with_icon(System(Symbol::Tag)),
                separator(),
                PRINT.item(false).with_icon(System(Symbol::Printer)),
            ],
        ))
        .group(CommandGroup::replacing(
            Pasteboard,
            vec![
                CUT.item(false),
                COPY.item(false),
                alternate(COPY_PATHNAME, true),
                alternate(COPY_AS_LINK, false),
                PASTE.item(false),
                alternate(MOVE_ITEM_HERE, false),
                alternate(PASTE_EXACTLY, false),
                SELECT_ALL.item(false),
                alternate(DESELECT_ALL, false),
            ],
        ))
        .group(CommandGroup::replacing(
            TextEditing,
            vec![
                SHOW_CLIPBOARD.item(false),
                separator(),
                SEARCH
                    .item(false)
                    .with_icon(System(Symbol::MagnifyingGlass)),
                alternate(SEARCH_BY_NAME, false).with_icon(System(Symbol::MagnifyingGlass)),
            ],
        ))
        .group(CommandGroup::replacing(
            Toolbar,
            vec![
                AS_ICONS.item(true).with_icon(System(Symbol::SquareGrid)),
                AS_LIST.item(true).with_icon(System(Symbol::ListBullet)),
                AS_COLUMNS
                    .item(false)
                    .with_icon(System(Symbol::RectangleSplit3x1)),
                AS_GALLERY
                    .item(false)
                    .with_icon(System(Symbol::SquaresBelowRectangle)),
                separator(),
                USE_GROUPS.item(false),
                MenuItem::submenu(tr!("group-by"), crate::toolbar::group_items(None, true))
                    .with_id(GROUP_BY),
                MenuItem::submenu(tr!("sort-by"), sort_items(true)).with_id(SORT_BY),
                CLEAN_UP.item(false),
                alternate(CLEAN_UP_SELECTION, false),
                MenuItem::submenu(
                    tr!("clean-up-by"),
                    [
                        CLEAN_UP_BY_NAME,
                        CLEAN_UP_BY_KIND,
                        CLEAN_UP_BY_MODIFIED,
                        CLEAN_UP_BY_CREATED,
                        CLEAN_UP_BY_SIZE,
                        CLEAN_UP_BY_TAGS,
                    ]
                    .iter()
                    .map(|action| action.item(false))
                    .collect(),
                )
                .with_id(CLEAN_UP_BY)
                .with_enabled(false),
                separator(),
                TOGGLE_TAB_BAR.item(false),
                SHOW_ALL_TABS.item(false),
                separator(),
                TOGGLE_SIDEBAR.item(true),
                TOGGLE_PREVIEW.item(false),
                separator(),
                TOGGLE_TOOLBAR.item(true),
                TOGGLE_PATH_BAR.item(true),
                TOGGLE_STATUS_BAR.item(true),
                separator(),
                SPLIT_VIEW.item(true),
                MenuItem::submenu(
                    tr!("panel"),
                    vec![
                        PANEL_COPY.item(false),
                        PANEL_MOVE.item(false),
                        PANEL_OPEN.item(false),
                        separator(),
                        PANEL_FOCUS_LEFT.item(true),
                        PANEL_FOCUS_RIGHT.item(true),
                        separator(),
                        PANEL_SYNC.item(true),
                    ],
                )
                .with_id(PANEL),
                separator(),
                CUSTOMIZE_TOOLBAR.item(true),
                separator(),
                SHOW_VIEW_OPTIONS.item(false),
                SHOW_PREVIEW_OPTIONS.item(false),
            ],
        ))
        .menu(Menu::new(
            tr!("menu-go"),
            vec![
                BACK.item(false),
                FORWARD.item(false),
                ENCLOSING_FOLDER.item(true),
                alternate(ENCLOSING_FOLDER_ALONE, true),
                alternate(ENCLOSING_FOLDER_NEW_WINDOW, false),
                separator(),
                RECENTS.item(true).with_icon(System(Symbol::Clock)),
                DOCUMENTS.item(true).with_icon(System(Symbol::Document)),
                DESKTOP
                    .item(true)
                    .with_icon(System(Symbol::MenubarDockRectangle)),
                DOWNLOADS
                    .item(true)
                    .with_icon(System(Symbol::ArrowDownCircle)),
                HOME.item(true).with_icon(System(Symbol::House)),
                COMPUTER
                    .item(true)
                    .with_icon(System(Symbol::DesktopComputer)),
                NETWORK
                    .item(platform::BROWSES_NETWORK)
                    .with_icon(System(Symbol::Network)),
                APPLICATIONS.item(true).with_icon(System(Symbol::AppStore)),
                UTILITIES
                    .item(true)
                    .with_icon(System(Symbol::WrenchAndScrewdriver)),
                separator(),
                MenuItem::submenu(tr!("recent-folders"), Vec::new()).with_id(RECENT_FOLDERS),
                separator(),
                GO_TO_FOLDER.item(false),
                CONNECT_TO_SERVER.item(false),
            ],
        ))
        .group(CommandGroup::after(
            WindowArrangement,
            vec![
                CYCLE_THROUGH_WINDOWS.item(true),
                separator(),
                SHOW_PREVIOUS_TAB.item(false),
                SHOW_NEXT_TAB.item(false),
                MOVE_TAB_TO_NEW_WINDOW.item(false),
                MERGE_ALL_WINDOWS.item(false),
                separator(),
                SHOW_PROGRESS_WINDOW.item(false),
            ],
        ))
}

/// The ids of the tag dots, one per color of `tags::COLORS`, in its order.
pub const TAG_DOTS: [&str; 7] = [
    "tag-dot:0",
    "tag-dot:1",
    "tag-dot:2",
    "tag-dot:3",
    "tag-dot:4",
    "tag-dot:5",
    "tag-dot:6",
];

/// Finder's row of tag dots, in the File menu and in an item's context menu: Settings ▸ Tags' favorites.
pub fn tag_dots(enabled: bool) -> MenuItem {
    MenuItem::palette(
        TAG_DOTS
            .iter()
            .enumerate()
            .map(|(index, id)| {
                let (name, color) = crate::tags::favorite(index);
                MenuItem::action(*id, name)
                    .with_icon(dot_icon(color))
                    .with_enabled(enabled)
            })
            .collect(),
    )
}

/// A tag dot's swatch; a tag without a color draws Finder's empty circle.
pub fn dot_icon(color: Option<crate::tags::TagColor>) -> bk::menu::MenuIcon {
    match color {
        Some(color) => bk::menu::MenuIcon::Swatch(color.rgba()),
        None => System(Symbol::Circle),
    }
}
