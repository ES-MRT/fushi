use std::path::PathBuf;

use bk::app::{Action, COPY, PASTE};
use bk::buttons::MenuButton;
use bk::compact::SuggestionSection;
use bk::drag::DragPayload;
use bk::menu::{CheckState, MenuIcon, MenuItem};
use bk::prelude::*;
use bk::views::navigation::History;
use bk::views::table::Visibility;
use torin::prelude::Area;

use crate::folder::Item;
use crate::localize::tr;
use crate::location::Location;
use crate::menus::*;
use crate::views::{GroupBy, ViewMode};

// Finder's view pop-up capsule, glass included (docs/finder-window.md, toolbar item 2).
const VIEW_POPUP_WIDTH: f32 = 47.0;
// Finder's Group pull-down capsule (docs/finder-window.md, toolbar item 3).
const GROUP_MENU_WIDTH: f32 = 49.0;
// Finder's Back/Forward capsule (docs/finder-window.md, toolbar item 1).
const BACK_FORWARD_WIDTH: f32 = 75.0;
// Finder's shared Share/Edit Tags/Action capsule (docs/finder-window.md, toolbar items 4–6).
const SHARED_CAPSULE_WIDTH: f32 = 113.0;

// A history menu's rows: the offset `History::go` takes, after this prefix.
const HISTORY: &str = "history:";
/// Share ▸ Mail: Finder's entry through the Email portal (linux-integration.md §12).
pub const SHARE_MAIL: &str = "share-mail";

/// What the toolbar's menus read from the window.
pub struct Chosen {
    pub items: Vec<Item>,
    /// Open With's apps for the selection.
    pub open_with: Vec<MenuItem>,
    /// New items and pastes go into the shown folder.
    pub writable: bool,
    pub pasteable: usize,
    /// The shown folder's name, which Quick Look names while nothing is selected.
    pub folder: String,
    /// Where Edit Tags sits, which its popover points at.
    pub tags_anchor: State<Area>,
    /// Where Share sits, which File ▸ Share… opens its menu under.
    pub share_anchor: State<Area>,
    /// A device's page fills the window: View, Group and Action have nothing to act on, as in Finder.
    pub page: bool,
}

// The slot that makes a group of `count` items `width` wide, separators included.
pub fn slot_width(style: &ToolGroupStyle, width: f32, count: usize) -> f32 {
    let count = count as f32;
    let separators = if style.separator.is_some() {
        count - 1.0
    } else {
        0.0
    };
    (width - 2.0 * style.padding - separators * style.separator_size.0) / count
}

// Even slots fit Finder's capsule with three members, 78 with two and its 38 circle with one (micro-animations.md §5).
fn shared_capsule(style: ToolGroupStyle) -> ToolGroupStyle {
    let slot = slot_width(&style, SHARED_CAPSULE_WIDTH, 3);
    ToolGroupStyle {
        item_size: (slot, style.item_size.1),
        padding_alone: (style.item_size.1 - slot) / 2.0,
        ..style
    }
}

#[allow(clippy::too_many_arguments)]
pub fn toolbar(
    title: String,
    mut history: State<History<Location>>,
    mode: ViewMode,
    chosen: Chosen,
    on_action: Callback<String, ()>,
    shown: bool,
    search: State<String>,
    grouping: Option<GroupBy>,
    search_presented: State<bool>,
    (tokens, suggestions, choose): (
        State<Vec<String>>,
        Vec<SuggestionSection>,
        Callback<String, ()>,
    ),
    on_drop: Callback<(Location, Vec<PathBuf>), ()>,
) -> Titlebar {
    // Finder's Hide Toolbar leaves a plain title bar and hides the sidebar with it.
    if !shown {
        let current = history.read().current().clone();
        return folder_title(Titlebar::new().title(title), &current, on_drop)
            .title_menu(crate::bars::path_menu(&current), move |path: String| {
                history.write().push(Location::Local(PathBuf::from(path)))
            });
    }
    let current = history.read().current().clone();
    let has_selection = !chosen.items.is_empty();
    let mut tags_anchor = chosen.tags_anchor;
    let mut share_anchor = chosen.share_anchor;
    let path_items = crate::bars::path_menu(&current);
    let back_pages = history_menu(history.read().back_list().iter().rev(), -1);
    let forward_pages = history_menu(history.read().forward_list().iter(), 1);
    let go = move |id: String| {
        if let Some(offset) = id.strip_prefix(HISTORY).and_then(|n| n.parse().ok()) {
            history.write().go(offset);
        }
    };
    let bar = Titlebar::new()
        .title(title)
        .with_sidebar(true)
        .toolbar_removing(ToolbarDefaultItemKind::SidebarToggle)
        // Finder's browser toolbar: its context menu changes the display mode, kept across launches.
        .toolbar_id("browser")
        // Finder's palette order (docs/finder-behavior/feature-catalogue.md B3), without Burn, AirDrop, iCloud and Keka.
        .toolbar_allowed_items(&[
            "back-forward",
            "path",
            "group",
            "view",
            "action",
            EJECT.id,
            ToolbarSpacer::SPACE,
            ToolbarSpacer::FLEXIBLE_SPACE,
            NEW_FOLDER.id,
            MOVE_TO_TRASH.id,
            CONNECT_TO_SERVER.id,
            GET_INFO.id,
            "search",
            QUICK_LOOK.id,
            "share",
            "edit-tags",
            TOGGLE_PREVIEW.id,
        ])
        // Finder's Back/Forward leaves last for the «»» menu, as a disabled "Back/Forward" row.
        .toolbar(
            ToolbarItem::new(
                ToolbarItemPlacement::Navigation,
                ToolGroup::new()
                    .navigation()
                    .style(|style: ToolGroupStyle| ToolGroupStyle {
                        item_size: (slot_width(&style, BACK_FORWARD_WIDTH, 2), style.item_size.1),
                        ..style
                    })
                    .child(
                        IconButton::new(Symbol::ChevronLeft, BACK.title())
                            .disabled(!history.read().can_go_back())
                            .on_press(move |_| history.write().back())
                            .menu(back_pages, go),
                    )
                    .child(
                        IconButton::new(Symbol::ChevronRight, FORWARD.title())
                            .disabled(!history.read().can_go_forward())
                            .on_press(move |_| history.write().forward())
                            .menu(forward_pages, go),
                    ),
            )
            .id("back-forward")
            .help(tr!("toolbar-help-back"))
            .menu_form(
                vec![MenuItem::action("back-forward", tr!("back-forward")).with_enabled(false)],
                on_action.clone(),
            ),
        )
        // Finder's View control: four segments while the bar has room, its pop-up when it does not.
        .toolbar(
            ToolbarItem::new(
                ToolbarItemPlacement::PrimaryAction,
                ViewControl {
                    mode,
                    on_action: on_action.clone(),
                    disabled: chosen.page,
                },
            )
            .collapsed(
                ToolGroup::new()
                    .style(|style: ToolGroupStyle| ToolGroupStyle {
                        item_size: (
                            VIEW_POPUP_WIDTH - 2.0 * style.padding_alone,
                            style.item_size.1,
                        ),
                        ..style
                    })
                    .child(view_menu(mode, on_action.clone()).disabled(chosen.page)),
            )
            .id("view")
            .help(tr!("toolbar-help-view"))
            .menu_form(
                vec![MenuItem::submenu(tr!("view"), view_items(mode))],
                on_action.clone(),
            ),
        )
        .toolbar(ToolbarSpacer::fixed())
        .toolbar(
            ToolbarItem::new(
                ToolbarItemPlacement::PrimaryAction,
                ToolGroup::new()
                    .style(|style: ToolGroupStyle| ToolGroupStyle {
                        item_size: (
                            GROUP_MENU_WIDTH - 2.0 * style.padding_alone,
                            style.item_size.1,
                        ),
                        ..style
                    })
                    .child(group_menu(grouping, mode, on_action.clone()).disabled(chosen.page)),
            )
            .label(tr!("group"))
            .id("group")
            .help(tr!("toolbar-help-group"))
            .menu_form(
                vec![MenuItem::submenu(
                    tr!("group-by"),
                    group_items(grouping, false),
                )],
                on_action.clone(),
            ),
        )
        .toolbar(ToolbarSpacer::fixed())
        // Finder's Share, Edit Tags and Action are three items in one capsule, and overflow one at a time.
        .toolbar(
            ToolbarItem::new(
                ToolbarItemPlacement::PrimaryAction,
                MenuButton::system_image(
                    tr!("share"),
                    Symbol::SquareAndArrowUp,
                    share_items(&chosen.items),
                )
                .on_activate(on_action.clone())
                .disabled(!has_selection)
                .centered(true)
                .on_sized(move |event: Event<SizedEventData>| {
                    share_anchor.set_if_modified(event.area)
                }),
            )
            .id("share")
            .group_style(shared_capsule)
            .help(tr!("toolbar-help-share"))
            .menu_form(
                vec![
                    MenuItem::submenu(tr!("share"), share_items(&chosen.items))
                        .with_enabled(has_selection),
                ],
                on_action.clone(),
            ),
        )
        .toolbar(
            ToolbarItem::new(
                ToolbarItemPlacement::PrimaryAction,
                IconButton::new(Symbol::Tag, tr!("toolbar-edit-tags"))
                    .disabled(!has_selection)
                    .on_sized(move |event: Event<SizedEventData>| {
                        tags_anchor.set_if_modified(event.area)
                    })
                    .on_press({
                        let on_action = on_action.clone();
                        move |_| on_action.call(EDIT_TAGS.id.to_string())
                    }),
            )
            .id("edit-tags")
            .group_style(shared_capsule)
            .help(tr!("toolbar-help-tags"))
            .menu_form(
                vec![
                    MenuItem::action(EDIT_TAGS.id, tr!("toolbar-edit-tags"))
                        .with_enabled(has_selection),
                ],
                on_action.clone(),
            ),
        )
        .toolbar(
            ToolbarItem::new(
                ToolbarItemPlacement::PrimaryAction,
                MenuButton::system_image(
                    tr!("action"),
                    Symbol::Ellipsis,
                    action_items(&chosen, mode, grouping.is_some()),
                )
                .disabled(chosen.page)
                .on_activate(on_action.clone()),
            )
            .id("action")
            .group_style(shared_capsule)
            .help(tr!("toolbar-help-action"))
            .menu_form(
                vec![MenuItem::submenu(
                    tr!("action"),
                    action_items(&chosen, mode, grouping.is_some()),
                )],
                on_action.clone(),
            ),
        )
        .toolbar(palette_item(
            NEW_FOLDER,
            tr!("toolbar-help-new-folder"),
            Symbol::FolderBadgePlus,
            tr!("new-folder"),
            true,
            &on_action,
        ))
        .toolbar(palette_item(
            MOVE_TO_TRASH,
            tr!("toolbar-help-delete"),
            Symbol::Trash,
            tr!("toolbar-delete"),
            has_selection,
            &on_action,
        ))
        // Linux connects through GIO and GVfs (linux-integration.md §11), as the Go menu's item does.
        .toolbar(palette_item(
            CONNECT_TO_SERVER,
            tr!("toolbar-help-connect"),
            Symbol::Display,
            tr!("toolbar-connect"),
            crate::platform::can_connect(),
            &on_action,
        ))
        .toolbar(palette_item(
            GET_INFO,
            tr!("toolbar-help-info"),
            Symbol::Info,
            tr!("get-info"),
            has_selection,
            &on_action,
        ))
        .toolbar(palette_item(
            EJECT,
            tr!("toolbar-help-eject"),
            Symbol::Eject,
            tr!("eject"),
            true,
            &on_action,
        ))
        .toolbar(
            ToolbarItem::new(
                ToolbarItemPlacement::PrimaryAction,
                MenuButton::system_image(
                    tr!("toolbar-path"),
                    Symbol::ListBulletIndent,
                    path_items.clone(),
                )
                .menu_indicator(Visibility::Visible)
                .on_activate(move |path: String| {
                    history.write().push(Location::Local(PathBuf::from(path)))
                }),
            )
            .id("path")
            .help(tr!("toolbar-help-path"))
            .label(tr!("toolbar-path"))
            .shows_by_default(false)
            .menu_form(
                vec![MenuItem::submenu(tr!("toolbar-path"), path_items)],
                Callback::new(move |path: String| {
                    history.write().push(Location::Local(PathBuf::from(path)))
                }),
            ),
        )
        .toolbar(palette_item(
            QUICK_LOOK,
            tr!("toolbar-help-quick-look"),
            Symbol::Eye,
            tr!("quick-look"),
            true,
            &on_action,
        ))
        .toolbar(palette_item(
            TOGGLE_PREVIEW,
            tr!("toolbar-help-preview"),
            Symbol::SidebarRight,
            tr!("toolbar-preview"),
            true,
            &on_action,
        ))
        .toolbar(ToolbarSpacer::fixed())
        .toolbar(
            ToolbarItem::new(
                ToolbarItemPlacement::PrimaryAction,
                ToolbarSearch::new(search, tr!("search"))
                    .collapsed(true)
                    .is_presented(search_presented)
                    .tokens(tokens)
                    .search_suggestions(suggestions, choose),
            )
            .id("search")
            .label(tr!("search")),
        );
    // Finder's title opens the folder's path, up to the disk, on a secondary click.
    folder_title(bar, &current, on_drop)
        .title_menu(crate::bars::path_menu(&current), move |path: String| {
            history.write().push(Location::Local(PathBuf::from(path)))
        })
}

// Finder's folder icon before the title, shown while the pointer is over it: it drags the window's folder, and the
// title takes a drop into that folder, as Finder's proxy icon.
fn folder_title(
    bar: Titlebar,
    current: &Location,
    on_drop: Callback<(Location, Vec<PathBuf>), ()>,
) -> Titlebar {
    let Some(path) = current.as_local() else {
        return bar;
    };
    let icon = crate::icons::icon(path, 16.0);
    let (dragged, target) = (path.to_path_buf(), current.clone());
    bar.title_icon(
        icon.map_or(Image::system(Symbol::Folder), Image::data)
            .size(16.0),
    )
    .title_draggable(move || DragPayload::Files(vec![dragged.clone()]))
    .title_drop_destination(move |paths: Vec<PathBuf>| on_drop.call((target.clone(), paths)))
}

// An item of Finder's Customize Toolbar palette that runs one action; it shows once the user adds it.
fn palette_item(
    action: Action,
    help: &'static str,
    symbol: Symbol,
    label: &'static str,
    enabled: bool,
    on_action: &Callback<String, ()>,
) -> ToolbarItem {
    let run = on_action.clone();
    ToolbarItem::new(
        ToolbarItemPlacement::PrimaryAction,
        IconButton::new(symbol, label)
            .disabled(!enabled)
            .on_press(move |_| run.call(action.id.to_string())),
    )
    .id(action.id)
    .help(help)
    .label(label)
    .shows_by_default(false)
    .menu_form(
        vec![MenuItem::action(action.id, label).with_enabled(enabled)],
        on_action.clone(),
    )
}

fn view_items(mode: ViewMode) -> Vec<MenuItem> {
    let item = |action: Action, shown: Option<ViewMode>| {
        action
            .item_with(shown.is_some(), CheckState::Checkbox(shown == Some(mode)))
            .with_shortcut("")
    };
    vec![
        item(AS_ICONS, Some(ViewMode::Icons)),
        item(AS_LIST, Some(ViewMode::List)),
        item(AS_COLUMNS, Some(ViewMode::Columns)),
        item(AS_GALLERY, Some(ViewMode::Gallery)),
    ]
}

const VIEWS: [(ViewMode, Action, Symbol); 4] = [
    (ViewMode::Icons, AS_ICONS, Symbol::SquareGrid),
    (ViewMode::List, AS_LIST, Symbol::ListBullet),
    (ViewMode::Columns, AS_COLUMNS, Symbol::RectangleSplit3x1),
    (ViewMode::Gallery, AS_GALLERY, Symbol::SquaresBelowRectangle),
];

fn view_index(mode: ViewMode) -> usize {
    VIEWS
        .iter()
        .position(|(shown, ..)| *shown == mode)
        .unwrap_or_default()
}

#[derive(PartialEq)]
struct ViewControl {
    mode: ViewMode,
    on_action: Callback<String, ()>,
    disabled: bool,
}

impl Component for ViewControl {
    fn render(&self) -> impl IntoElement {
        let shown = use_reactive(&view_index(self.mode));
        let mut selection = use_state(|| *shown.peek());
        // The segment the mode last set, so only the user's pick differs: against the mode itself, a stale pick undoes a menu command that lands before these effects run.
        let mut synced = use_state(|| *shown.peek());
        let on_action = self.on_action.clone();
        use_side_effect(move || {
            let chosen = *selection.read();
            if chosen != *synced.peek() {
                synced.set(chosen);
                on_action.call(VIEWS[chosen].1.id.to_string());
            }
        });
        use_side_effect(move || {
            synced.set_if_modified(*shown.read());
            selection.set_if_modified(*shown.read());
        });
        VIEWS
            .iter()
            .fold(
                SegmentedControl::new(tr!("view"), selection),
                |control, (_, action, symbol)| control.segment_image(*symbol, action.title()),
            )
            .disabled(self.disabled)
    }
}

fn view_menu(mode: ViewMode, on_action: Callback<String, ()>) -> MenuButton {
    MenuButton::system_image(tr!("view"), VIEWS[view_index(mode)].2, view_items(mode))
        .menu_indicator(Visibility::Visible)
        .pulls_down(false)
        .on_activate(on_action)
}

// Finder's Group menu (docs/finder-behavior/toolbar-buttons.md §3).
pub const GROUP_NONE: &str = "group-none";

/// The Group By items; `keyed` (the menu bar's View ▸ Group By) shows Finder's shortcuts.
pub fn group_items(grouping: Option<GroupBy>, keyed: bool) -> Vec<MenuItem> {
    let by = |id: &str, label: &'static str| MenuItem::action(id, label).with_enabled(false);
    let group = |action: Action, by: GroupBy| {
        let check = CheckState::Checkbox(grouping == Some(by));
        match keyed {
            true => action.item_with(true, check),
            false => MenuItem::action(action.id, action.title()).with_check(check),
        }
    };
    vec![
        MenuItem::action(GROUP_NONE, tr!("none"))
            .with_check(CheckState::Checkbox(grouping.is_none())),
        MenuItem::Separator,
        by("group-name", tr!("name")),
        group(GROUP_BY_KIND, GroupBy::Kind),
        by("group-application", tr!("application")),
        by("group-last-opened", tr!("date-last-opened")),
        by("group-added", tr!("date-added")),
        by("group-modified", tr!("date-modified")),
        by("group-created", tr!("date-created")),
        by("group-size", tr!("size")),
        group(GROUP_BY_TAGS, GroupBy::Tags),
    ]
}

// Holding Option turns Finder's Group menu into Sort By (TL_HELP_ARNG).
pub fn group_menu(
    grouping: Option<GroupBy>,
    mode: ViewMode,
    on_action: Callback<String, ()>,
) -> MenuButton {
    MenuButton::system_image(
        tr!("group"),
        Symbol::SquareGrid3x1BelowLineGrid1x2,
        group_items(grouping, false),
    )
    .menu_indicator(Visibility::Visible)
    .alternate_items(bare(sort_items(mode == ViewMode::Icons)))
    .on_activate(on_action)
}

// A Back or Forward menu: the pages `step` leads to, nearest first, as Finder lists the folders visited.
fn history_menu<'a>(pages: impl Iterator<Item = &'a Location>, step: isize) -> Vec<MenuItem> {
    pages
        .zip(1..)
        .map(|(page, distance)| {
            let row =
                MenuItem::action(format!("{HISTORY}{}", step * distance), page.display_name());
            let icon = page
                .as_local()
                .and_then(|path| crate::icons::icon(path, 16.0));
            row.with_icon(icon.map_or(MenuIcon::System(Symbol::Folder), MenuIcon::Image))
        })
        .collect()
}

// Finder's share menu (toolbar-buttons.md §4) without its Apple services: Mail through the Email portal, and Copy.
pub fn share_items(items: &[Item]) -> Vec<MenuItem> {
    let files = !items.is_empty() && items.iter().all(|item| !item.is_dir);
    share_header(items)
        .into_iter()
        .chain([MenuItem::Separator])
        .chain(share_actions(files))
        .collect()
}

// shortcut: Finder's header for several items is not in its AX tree and was not seen; a count and the total size
// stand in until a capture shows it.
/// Finder's Share header: the item's picture, its name without the extension and «kind · size»; for several items,
/// their count and total size.
fn share_header(items: &[Item]) -> Option<MenuItem> {
    let header = match items {
        [] => return None,
        [item] => {
            // A launcher shows its app's name, as Finder shows an app's.
            let launcher = item
                .path
                .extension()
                .is_some_and(|extension| extension == "desktop");
            let name = match item.is_dir || launcher {
                true => item.display.clone(),
                false => item.path.file_stem().map_or_else(
                    || item.display.clone(),
                    |stem| stem.to_string_lossy().into_owned(),
                ),
            };
            let kind = item.kind_text();
            let detail = match item.is_dir {
                true => kind,
                false => format!("{kind} · {}", crate::format::byte_count(item.size)),
            };
            MenuItem::header(name)
                .with_icon(crate::icons::icon(&item.path, SHARE_PICTURE).map(MenuIcon::Image))
                .with_detail(detail)
        }
        several => {
            let total = several.iter().map(|item| item.size).sum();
            MenuItem::header(tr!("share-items-header", count = several.len()))
                .with_detail(crate::format::byte_count(total))
        }
    };
    Some(header)
}

/// The picture Finder's Share header draws, in points (`MENU.summary_icon`).
const SHARE_PICTURE: f32 = 40.0;

fn share_actions(files: bool) -> Vec<MenuItem> {
    vec![
        MenuItem::action(SHARE_MAIL, tr!("share-mail"))
            .with_enabled(files)
            .with_icon(MenuIcon::System(Symbol::Envelope)),
        MenuItem::Separator,
        COPY.item(true)
            .with_shortcut("")
            .with_icon(MenuIcon::System(Symbol::DocOnDoc)),
    ]
}

// Finder's Action menu for the selection (toolbar-buttons.md §6), without Import from iPhone and Services.
fn action_items(chosen: &Chosen, mode: ViewMode, grouped: bool) -> Vec<MenuItem> {
    let (items, write) = (&chosen.items, chosen.writable);
    let count = items.len();
    let name = items
        .first()
        .map_or(chosen.folder.clone(), |item| item.display.clone());
    let folder = matches!(&items[..], [item] if item.is_dir);
    let mut menu = Vec::new();
    if count > 1 {
        let title = tr!("new-folder-with", count = count, name = name.as_str());
        menu.push(labeled(NEW_FOLDER_WITH_SELECTION.item(write), title));
    }
    menu.push(NEW_FOLDER.item(write));
    match () {
        _ if items.is_empty() || folder => menu.extend([
            OPEN_IN_NEW_TAB.item(true),
            alternate(OPEN_IN_NEW_WINDOW, true),
        ]),
        _ => {
            menu.push(OPEN.item(true));
            if !chosen.open_with.is_empty() {
                let apps = MenuItem::submenu(tr!("open-with"), chosen.open_with.clone());
                menu.push(apps.with_id(OPEN_WITH));
            }
        }
    }
    if write && chosen.pasteable > 0 {
        let pasteable = chosen.pasteable;
        menu.extend([
            labeled(PASTE.item(true), tr!("paste-items", count = pasteable)),
            labeled(
                alternate(PASTE_EXACTLY, true),
                tr!("paste-items-exactly", count = pasteable),
            ),
        ]);
    }
    menu.push(MenuItem::Separator);
    if count > 0 {
        menu.extend([
            MOVE_TO_TRASH
                .item(write)
                .with_icon(MenuIcon::System(Symbol::Trash)),
            MenuItem::Separator,
        ]);
    }
    menu.extend([GET_INFO.item(true), alternate(SHOW_INSPECTOR, true)]);
    if count == 0 {
        let quick_look = tr!("quick-look-item", name = name.as_str());
        let pathname = tr!("copy-pathname", count = 1, name = name.as_str());
        menu.extend([
            labeled(QUICK_LOOK.item(true), quick_look),
            labeled(alternate(COPY_PATHNAME, true), pathname),
        ]);
    } else {
        let rename = match count {
            1 => RENAME.item(write),
            _ => labeled(RENAME.item(write), tr!("rename-items")),
        };
        let compress = tr!(
            "compress-items",
            count = if count == 1 { 1 } else { 0 },
            name = name.as_str()
        );
        let pathname = tr!("copy-pathname", count = count, name = name.as_str());
        menu.extend([
            rename,
            labeled(COMPRESS.item(write), compress),
            DUPLICATE.item(write),
            alternate(DUPLICATE_EXACTLY, write),
            MAKE_ALIAS.item(write),
            QUICK_LOOK.item(true),
            COPY.item(true),
            labeled(alternate(COPY_PATHNAME, true), pathname),
            MenuItem::Separator,
            tag_dots(write),
            EDIT_TAGS
                .item(write)
                .with_icon(MenuIcon::System(Symbol::Tag)),
        ]);
        if folder {
            menu.push(CUSTOMIZE_FOLDER.item(write));
        }
    }
    menu.extend([
        MenuItem::Separator,
        // Finder's gallery shows no groups, so its Use Groups is off.
        USE_GROUPS.item_with(mode != ViewMode::Gallery, CheckState::Checkbox(grouped)),
        MenuItem::submenu(tr!("sort-by"), sort_items(false)),
        view_options_item(),
    ]);
    if count > 0 {
        menu.push(SHOW_PREVIEW_OPTIONS.item(true));
    }
    bare(menu)
}
