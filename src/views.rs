use std::cmp::Ordering;
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime};

use bk::app::{Action, COPY, PASTE, use_published};
use bk::buttons::MenuButton;
use bk::controls::ScrollGeometry;
use bk::drag::{DragPayload, use_drag_source};
use bk::menu::{CheckState, MenuIcon, MenuItem};
use bk::platform::{WakeHandle, WindowControls};
use bk::prelude::*;
use bk::styles::{ShadowStyle, StateValue, TokenFieldStyle};
use bk::token_field::TokenField;
use bk::views::collection::{
    self as collection, COLLECTION, CollectionView, FieldEditor, select, type_select,
    type_select_prefix,
};
use bk::views::table::{DisclosureTableRow, SortOrder, Table, TruncationMode};
use bk::views::tree::{Browser, TreeNode};
use serde::{Deserialize, Serialize};
use torin::prelude::{Area, Content, Gaps, Position};

use bk::styles::Rgba;

use crate::desktop::{self, StackBy};
use crate::folder::{self, Item};
use crate::live::ShownDetails;
use crate::localize::tr;
use crate::menus::{
    AS_COLUMNS, AS_GALLERY, AS_ICONS, AS_LIST, CLEAN_UP, CLEAN_UP_BY_CREATED, CLEAN_UP_BY_KIND,
    CLEAN_UP_BY_MODIFIED, CLEAN_UP_BY_NAME, CLEAN_UP_BY_SIZE, CLEAN_UP_BY_TAGS, COMPRESS,
    COMPRESS_PASSWORD, COPY_PATHNAME, CUSTOMIZE_FOLDER, DELETE_IMMEDIATELY, DUPLICATE,
    DUPLICATE_EXACTLY, EDIT_TAGS, EMPTY_TRASH, GET_INFO, MAKE_ALIAS, MOVE_TO_TRASH, NEW_FOLDER,
    NEW_FOLDER_WITH_SELECTION, OPEN, OPEN_IN_NEW_TAB, OPEN_IN_NEW_WINDOW, OPEN_WITH, PASTE_EXACTLY,
    QUICK_LOOK, RENAME, RESUME_COPY, SHARE, SHOW_INSPECTOR, SHOW_ORIGINAL, SHOW_PACKAGE_CONTENTS,
    SHOW_PREVIEW_OPTIONS, SLIDESHOW, SNAP_TO_GRID, SORT_BY_ADDED, SORT_BY_CREATED, SORT_BY_KIND,
    SORT_BY_LAST_OPENED, SORT_BY_MODIFIED, SORT_BY_NAME, SORT_BY_NONE, SORT_BY_SIZE, SORT_BY_TAGS,
    USE_GROUPS, alternate, bare, labeled, sort_items, tag_dots, view_options_item,
};
use crate::ops::Rename;
use crate::platform::lock;
use crate::pool::{self, Priority};
use crate::rows::{Rows, paths_at, rows_of};
use crate::view_options::{self, ListColumns, Options};
use crate::{format, icons, info, location::Location, platform, preview_options, progress, tags};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ViewMode {
    Icons,
    List,
    Columns,
    Gallery,
}

// List view's columns in Finder's default order with every column shown (list-view.md "Available columns").
pub const NAME: usize = 0;
pub const DATE_MODIFIED: usize = 1;
pub const DATE_CREATED: usize = 2;
pub const SIZE: usize = 3;
pub const KIND: usize = 4;
pub const TAGS: usize = 5;
pub const VERSION: usize = 6;
pub const COMMENTS: usize = 7;
pub const DATE_LAST_OPENED: usize = 8;
pub const DATE_ADDED: usize = 9;
// A folder view saved before the columns took Finder's order named Size 2 and Kind 3.
const COLUMN_ORDER: u8 = 1;

// Finder's list view, measured at its 16 pt icons: 20 pt rows; Date Modified, Size and Kind start
// 181, 97 and 121 wide, and Name takes the rest (docs/finder-behavior/list-view.md).
const LIST_ROW_HEIGHT: f32 = 20.0;
pub const LIST_COLUMN_WIDTHS: [(usize, f32); 9] = [
    (DATE_MODIFIED, 181.0),
    (SIZE, 97.0),
    (KIND, 121.0),
    (DATE_CREATED, 181.0),
    (DATE_LAST_OPENED, 200.0),
    (DATE_ADDED, 181.0),
    (VERSION, 75.0),
    (COMMENTS, 300.0),
    (TAGS, 100.0),
];
// Finder's column view, measured: 245 pt columns and rows 24 pt apart with 18 pt icons at text 13, each 2 pt more
// for every 3 pt of text (column-view.md "Rows"); in a row's band the icon starts 6 pt in, its name 4 pt after it,
// and a 10 pt chevron's box ends 2 pt before the band's end. The preview column's content is 203 pt wide, its
// picture box 269 pt tall.
const BROWSER_COLUMN_WIDTH: f32 = 245.0;
const BROWSER_ROW_HEIGHT: f32 = 24.0;
const BROWSER_ICON: f32 = 18.0;
const BROWSER_LABEL_GAP: f32 = 4.0;
const BROWSER_BAND_PADDING: (f32, f32) = (6.0, 2.0);
const BROWSER_CHEVRON: f32 = 10.0;
const PREVIEW_SIZE: f32 = 203.0;
const COLUMN_PICTURE: f32 = 269.0;
// Finder's preview pane is 250 pt at every window width (measured at 920, 1100 and 1400 pt): its
// content 230 pt wide 10 pt in, the picture box at most 302 pt tall, the Quick Actions band 70 pt
// under the scroll area (docs/finder-behavior/preview-pane.md).
pub const PREVIEW_PANE_WIDTH: f32 = 250.0;
// Its divider drags it from 240 to 480 pt, read through the divider's AXValue (docs/finder-behavior/preview-pane.md "Resizing").
pub const PREVIEW_PANE_MIN: f32 = 240.0;
pub const PREVIEW_PANE_MAX: f32 = 480.0;
const PANE_PICTURE: f32 = 302.0;
const PREVIEW_INSET: f32 = 10.0;
// Finder ends the pane's content 4 pt above the Quick Actions band once it scrolls to its end.
const PREVIEW_FOOT: f32 = 4.0;
const QUICK_ACTIONS_HEIGHT: f32 = 70.0;
// Finder's Rotate Left button is 74 pt wide, its name on two lines.
const QUICK_ACTION_WIDTH: f32 = 74.0;
const INFO_ROW_HEIGHT: f32 = 22.0;
// Finder's row text is 16 pt tall in a 22 pt row, and a wrapped value keeps the 3 pt above and below.
const INFO_ROW_INSET: f32 = 3.0;
// Finder starts a date's field 6 pt after its title, and writes the medium date where it fits with the
// field's 2 pt on each side, the short one elsewhere (a 140 pt field holds «15 ene 2025, 12:00 pm»).
const INFO_GAP: f32 = 6.0;
const FIELD_INSET: f32 = 4.0;
// Finder's tag field is 33 pt tall; several items' pictures stack at 85 % of the box; a text file's box
// is round by 6 pt, its text's ink 4 pt under the top and 8 pt in.
const TAG_FIELD_HEIGHT: f32 = 33.0;
// Its placeholder starts 5 pt in, on a line as tall as a tag (measured on the 2026-12-10 captures).
const TAG_FIELD_LINE: f32 = 15.0;
const TAG_FIELD_INSET: f32 = 5.0;
const STACKED: f32 = 0.85;
// A text preview's box: a 2 pt frame in the outline's ink, radius 5, its text 6 pt in and at the frame's top
// (column-view.md "Preview column").
const TEXT_FRAME: f32 = 2.0;
const TEXT_INSET: (f32, f32) = (0.0, 6.0);
const TEXT_CORNER: f32 = 5.0;
// Finder's gallery view, measured with medium thumbnails: the preview fills the content 32 pt in;
// 48 pt thumbnails sit 11 pt apart, the selected one on a backing 3 pt larger on each side, 5 pt above the
// window's foot: its scroller overlays the strip and takes no room.
const GALLERY_INSET: f32 = 32.0;
const GALLERY_CORNER: f32 = 4.0;
/// Gallery view's thumbnail sizes, small, medium and large (docs/finder-behavior/gallery-view.md "Thumbnail sizes").
const THUMBNAILS: [f32; 3] = [32.0, 48.0, 64.0];
const THUMBNAIL_GAP: f32 = 11.0;
const THUMBNAIL_BACKING: f32 = 3.0;
// The strip: its top padding, the backing, then the 5 pt under the backing.
const GALLERY_FOOT: f32 = THUMBNAIL_BACKING + 5.0;
// With View Options' «Mostrar nombre de archivo» Finder's strip grows 34 pt for two lines of name and its pitch to 95
// (gallery-view.md "Filenames under thumbnails").
const FILENAME_BAND: f32 = 34.0;
const FILENAME_PITCH: f32 = 95.0;

#[allow(clippy::too_many_arguments)]
pub fn content(
    mode: ViewMode,
    (rows, shown_details): (Rows, &ShownDetails),
    selection: State<Vec<usize>>,
    open: impl Fn(Vec<usize>) + 'static,
    open_folder: Callback<PathBuf, ()>,
    on_action: Callback<String, ()>,
    rename: Option<Rename>,
    on_start_rename: Callback<usize, ()>,
    icon_size: f32,
    sort_order: State<Option<SortOrder>>,
    column_space: State<Option<Vec<usize>>>,
    columns: Browsing,
    show_hidden: bool,
    (current, expanded): (&Path, State<HashSet<PathBuf>>),
    grouping: Option<GroupBy>,
    open_with_menu: Callback<Vec<usize>, Vec<MenuItem>>,
    drop_into: Callback<(Vec<PathBuf>, PathBuf), ()>,
    free: Option<Arrangement>,
    place: MenuPlace,
    selection_frame: Callback<Area, ()>,
    options: Options,
    list_columns: ListColumns,
    folder_sizes: &HashMap<PathBuf, u64>,
) -> Element {
    let items = &rows.items.read().clone();
    let grouped = grouping.is_some();
    let menu = {
        let view = (
            mode,
            grouped,
            free.as_ref().is_some_and(|free| !free.arranged),
        );
        Rc::new(move |targets: Vec<usize>| {
            let listed = rows.items.peek().clone();
            context_menu(selection, targets, &listed, &open_with_menu, view, place)
        })
    };
    let editor = rename.map(|rename| {
        let editor = FieldEditor::new(rename.name, rename.commit, rename.cancel)
            .selection(0..rename.stem)
            .text_input_suggestions(rename.suggestions);
        (rename.index, editor)
    });
    match mode {
        ViewMode::Icons => {
            let menu = menu.clone();
            let view = icon_view(
                (items, shown_details),
                selection,
                open,
                icon_size,
                grouping,
                options,
                (place.desktop, on_action.clone()),
            )
            .on_selection_frame(selection_frame)
            .context_menu(move |targets| menu(targets), on_action)
            .rename_action(on_start_rename)
            .draggable(drag_payload(rows))
            .drag_preview(drag_preview(items, icon_size))
            .drop_destination(accepts_drops(items), drop_action(items, current, drop_into));
            let leading = free.as_ref().map_or(0.0, |free| free.leading);
            let view = match place.desktop {
                true => view.background_action(|()| WindowControls::get().click_wallpaper()),
                false => view,
            };
            let view = match free {
                Some(free) => {
                    let names: Vec<String> = items.iter().map(position_key).collect();
                    let positions = names
                        .iter()
                        .map(|name| free.positions.get(name).copied())
                        .collect();
                    view.free_positions(positions, move |cells: Vec<(f32, f32)>| {
                        free.on_move
                            .call(names.iter().cloned().zip(cells).collect())
                    })
                    .snaps_to_grid(free.snaps)
                }
                None => view,
            };
            let view = match editor {
                Some((index, editor)) => view.editing(index, editor),
                None => view,
            };
            // View Options' «Fondo: Color» paints behind the icons.
            match options.background {
                Some([r, g, b, a]) => rect()
                    .width(Size::fill())
                    .height(Size::fill())
                    .background_style(ShapeStyle::Color(Rgba::rgba8(r, g, b, a as f32 / 255.0)))
                    .padding(Gaps::new(0.0, 0.0, 0.0, leading))
                    .child(view)
                    .into_element(),
                None if leading > 0.0 => rect()
                    .width(Size::fill())
                    .height(Size::fill())
                    .padding(Gaps::new(0.0, 0.0, 0.0, leading))
                    .child(view)
                    .into_element(),
                None => view.into_element(),
            }
        }
        ViewMode::List => {
            let menu = menu.clone();
            let view = list_view(
                (items, shown_details),
                selection,
                open,
                sort_order,
                options,
                (list_columns, folder_sizes),
            )
            .on_selection_frame(selection_frame)
            .draggable(drag_payload(rows))
            .drag_preview(drag_preview(items, TableStyle::tengen().icon_size))
            .drop_destination(accepts_drops(items), drop_action(items, current, drop_into))
            .context_menu(move |targets| menu(targets), on_action)
            .disclosure_rows(disclosure_rows(items, current, &expanded.read()), {
                let items = items.clone();
                move |(row, nested): (usize, bool)| {
                    let mut expanded = expanded;
                    let Some(path) = items.get(row).map(|item| &item.path) else {
                        return;
                    };
                    let opens = !expanded.peek().contains(path);
                    let inside = match opens && nested {
                        true => nested_folders(path, show_hidden),
                        false => Vec::new(),
                    };
                    let mut open = expanded.write();
                    match opens {
                        true => open.extend(std::iter::once(path.clone()).chain(inside)),
                        false if nested => open.retain(|folder| !folder.starts_with(path)),
                        false => {
                            open.remove(path);
                        }
                    }
                }
            })
            .rename_action(on_start_rename);
            match editor {
                Some((index, editor)) => view.editing(index, editor),
                None => view,
            }
            .into_element()
        }
        ViewMode::Gallery => {
            // A drop anywhere on the gallery lands in its folder.
            let dropping = Rc::new(drop_action(items, current, drop_into));
            let (items, open) = (items.clone(), Rc::new(open));
            InSafeArea::new(move |insets| {
                let (open, dropping) = (open.clone(), dropping.clone());
                rect()
                    .expanded()
                    .padding(Gaps::new(insets.top, insets.trailing, insets.bottom, 0.0))
                    .child(gallery_view(
                        (rows, &items),
                        selection,
                        move |rows| open(rows),
                        (on_action.clone(), place, grouped),
                        selection_frame.clone(),
                        options,
                    ))
                    .drop_destination(move |paths: Vec<PathBuf>| dropping((paths, None)))
                    .into_element()
            })
            .into_element()
        }
        ViewMode::Columns => {
            let (_, _, chain, drawn) = columns;
            // The browser's paths start at the volume's column; the window's own folder is `prefix`.
            let prefix = chain_prefix(chain);
            let (opening, editing, renaming) = (prefix.clone(), prefix.clone(), prefix.clone());
            // Every column drags and takes drops: a node's path names the item drawn there.
            let (accepting, dropping) = (drawn.clone(), drawn.clone());
            let (opened, listed) = (drawn.clone(), drawn.clone());
            let top = column_root(chain).unwrap_or_else(|| current.to_path_buf());
            let view = column_view(columns, (options, place, on_action.clone()))
                .on_selection_frame(selection_frame)
                // shortcut: only the window's own column renames, as the window renames by its items' indexes.
                .rename_action(move |path: Vec<usize>| {
                    if let Some(&[index]) = path.strip_prefix(&renaming[..]) {
                        on_start_rename.call(index);
                    }
                })
                .draggable(move |paths: Vec<Vec<usize>>| {
                    let pressed = rows.pressed();
                    DragPayload::Files(
                        paths
                            .iter()
                            .filter_map(|path| pressed.item(path))
                            .map(|item| item.path.clone())
                            .collect(),
                    )
                })
                .drag_preview(move |path: Vec<usize>| {
                    let size = BROWSER_ICON + browser_growth(options);
                    icons::icon(&rows.pressed().item(&path)?.path, size)
                })
                .drop_destination(
                    move |path: Vec<usize>| accepting.item(&path).is_some_and(is_folder),
                    move |(sources, target): (Vec<PathBuf>, Vec<usize>)| {
                        let folder = match dropping.item(&target) {
                            _ if target.is_empty() => top.clone(),
                            Some(item) if item.is_dir => item.path.clone(),
                            _ => return,
                        };
                        drop_into.call((sources, folder));
                    },
                )
                .primary_action(
                    move |path: Vec<usize>| match path.strip_prefix(&opening[..]) {
                        Some(&[index]) => open(vec![index]),
                        Some(_) => match opened.item(&path) {
                            // A folder opened in a later column becomes the window's folder, with a History entry.
                            Some(item) if is_folder(item) => open_folder.call(item.path.clone()),
                            Some(item) => platform::open(&item.path),
                            None => {}
                        },
                        None => {}
                    },
                )
                // The first column is the window's own items; past it the window acts where the browser points
                // (`column_target`), and `column_space` keeps the column whose empty space was clicked.
                .context_menu(
                    move |at: Vec<usize>, row: Option<usize>| {
                        // shortcut: no menu in the columns above the window's folder; add one per item there.
                        let Some(column) = at.strip_prefix(&prefix[..]) else {
                            return Vec::new();
                        };
                        let mut space = column_space;
                        space.set(row.is_none().then(|| column.to_vec()));
                        match (column.is_empty(), row) {
                            (true, row) => menu(row.into_iter().collect()),
                            // shortcut: no Open With past the first column, whose apps the window looks up by index.
                            (false, Some(row)) => (listed.column(&at).get(row))
                                .map_or_else(Vec::new, |item| {
                                    item_menu(&[item], place, Vec::new())
                                }),
                            (false, None) => {
                                let has_items = !listed.column(&at).is_empty();
                                background_menu((mode, grouped, false), has_items, place)
                            }
                        }
                    },
                    on_action,
                );
            match editor {
                Some((index, editor)) => view.editing([editing, vec![index]].concat(), editor),
                None => view,
            }
            .into_element()
        }
    }
}

/// Keeps the width the preview pane covers of the window's views, for what the window measures around them.
#[derive(PartialEq)]
pub struct CoveredWidth(pub State<f32>);

impl Component for CoveredWidth {
    fn render(&self) -> impl IntoElement {
        let trailing = use_safe_area_insets().trailing;
        let mut covered = self.0;
        use_side_effect_with_deps(&trailing, move |&trailing| {
            covered.set_if_modified(trailing)
        });
        rect()
    }
}

struct InSafeArea(Rc<dyn Fn(SafeAreaInsets) -> Element>);

impl InSafeArea {
    fn new(view: impl Fn(SafeAreaInsets) -> Element + 'static) -> Self {
        Self(Rc::new(view))
    }
}

// The closure is rebuilt with each render of the window, as the view it replaces was.
impl PartialEq for InSafeArea {
    fn eq(&self, _: &Self) -> bool {
        false
    }
}

impl Component for InSafeArea {
    fn render(&self) -> impl IntoElement {
        (self.0)(use_safe_area_insets())
    }
}

/// View ▸ Show Preview's pane, the window's inspector, for the item selected last.
pub fn preview_pane(
    items: &[Item],
    selection: State<Vec<usize>>,
    place: MenuPlace,
    on_action: Callback<String, ()>,
) -> Element {
    // Finder stacks several items in the view's order, the last one in front.
    let mut indices = selection.read().clone();
    indices.sort_unstable();
    let chosen = indices
        .iter()
        .filter_map(|&index| items.get(index).cloned())
        .collect();
    PreviewPane {
        items: chosen,
        place,
        on_action,
    }
    .into_element()
}

#[derive(PartialEq)]
struct PreviewPane {
    items: Vec<Item>,
    place: MenuPlace,
    on_action: Callback<String, ()>,
}

impl Component for PreviewPane {
    fn render(&self) -> impl IntoElement {
        let mut viewport = use_state(|| f32::INFINITY);
        // The content follows the pane's width, 10 pt in on each side, as Finder's when its divider moves.
        let mut pane_width = use_state(|| PREVIEW_PANE_WIDTH);
        let mut under_band = use_state(|| false);
        let mut option_held = use_state(|| false);
        let choices = preview_options::use_choices();
        let shown = !self.items.is_empty();
        let band = shown
            && choices.read().shows(
                preview_options::kind_of(&self.items),
                preview_options::QUICK_ACTIONS,
            );
        VStack::new()
            .expanded()
            .spacing(0.0)
            .content(Content::flex())
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::flex(1.0))
                    .on_sized(move |event: Event<SizedEventData>| {
                        viewport.set_if_modified(event.area.height());
                        pane_width.set_if_modified(event.area.width());
                    })
                    .child(
                        ScrollView::new()
                            .expanded()
                            .on_scroll_geometry_change(move |geometry: ScrollGeometry| {
                                let below = geometry.content_size.1
                                    - geometry.content_offset.1
                                    - geometry.container_size.1;
                                under_band.set_if_modified(below >= 1.0);
                            })
                            .maybe_child(shown.then(|| {
                                preview(
                                    &self.items,
                                    (*pane_width.read() - 2.0 * PREVIEW_INSET, PANE_PICTURE),
                                    *viewport.read(),
                                    PANE_FONTS,
                                )
                            })),
                    )
                    // Finder draws a hairline over the band's top only while the pane's content runs under the band.
                    .maybe_child((band && *under_band.read()).then(|| {
                        rect()
                            .position(Position::new_absolute().left(0.0).bottom(0.0))
                            .width(Size::fill())
                            // Freya counts layers from the tree's depth; BK's scroll thumbs stand at 999 over the content.
                            .layer(Layer::Relative(999))
                            .child(Divider::new())
                    })),
            )
            .maybe_child(band.then(|| {
                // Holding Option turns Finder's Rotate Left into Rotate Right.
                rect()
                    .width(Size::fill())
                    .on_global_key_down(move |event: Event<KeyboardEventData>| {
                        option_held.set_if_modified(
                            event.modifiers.contains(Modifiers::ALT)
                                || event.key == Key::Named(NamedKey::Alt),
                        )
                    })
                    .on_global_key_up(move |event: Event<KeyboardEventData>| {
                        option_held.set_if_modified(
                            event.modifiers.contains(Modifiers::ALT)
                                && event.key != Key::Named(NamedKey::Alt),
                        )
                    })
                    .child(quick_actions(
                        &self.items,
                        self.place,
                        self.on_action.clone(),
                        *option_held.read(),
                    ))
            }))
    }
}

// Finder's Quick Actions band at the foot of the pane, opaque in the content's color; «Más…» opens the item's menu.
fn quick_actions(
    items: &[Item],
    place: MenuPlace,
    on_action: Callback<String, ()>,
    rotates_right: bool,
) -> Element {
    // The preview column shows its options here while the pane is off.
    let place = MenuPlace {
        preview: true,
        ..place
    };
    // Finder's band, left to right: Rotate Left (⌥ Rotate Right) for pictures it can turn, then More…
    // (column-view.md "Quick Actions by file type"); Markup and Create PDF are Apple's own.
    let rotates = !items.is_empty()
        && items
            .iter()
            .all(|item| crate::rotate::rotatable(&item.path));
    let rotation = on_action.clone();
    let more = VStack::new()
        .center()
        .spacing(SPACE_1)
        .child(
            MenuButton::system_image(
                tr!("preview-more"),
                Symbol::EllipsisCircle,
                item_menu(&items.iter().collect::<Vec<_>>(), place, Vec::new()),
            )
            // Finder's: the gray of Rotate beside it and of both captions (docs/reference/finder-behavior/gallery-view-preview-pane.png).
            .style(|style| MenuButtonStyle {
                chevron: StateValue::new(ShapeStyle::Role(Role::SecondaryLabel))
                    .disabled(ShapeStyle::Role(Role::TertiaryLabel)),
                ..style
            })
            .on_activate(on_action),
        )
        .child(
            Text::new(tr!("preview-more"))
                .font(CAPTION)
                .foreground_style(ShapeStyle::Role(Role::SecondaryLabel)),
        );
    VStack::new()
        .width(Size::fill())
        .height(Size::px(QUICK_ACTIONS_HEIGHT))
        .spacing(0.0)
        .background_style(ShapeStyle::Role(Role::ContentBackground))
        .child(
            HStack::new()
                .expanded()
                .main_align(Alignment::Center)
                .cross_align(Alignment::Center)
                .spacing(SPACE_2)
                .maybe_child(rotates.then(|| {
                    let (symbol, title, id) = match rotates_right {
                        true => (Symbol::RotateRight, tr!("rotate-right"), ROTATE_RIGHT),
                        false => (Symbol::RotateLeft, tr!("rotate-left"), ROTATE_LEFT),
                    };
                    quick_action(symbol, title.to_string(), move || {
                        rotation.call(id.to_string())
                    })
                }))
                .child(more),
        )
        .into_element()
}

// One of the band's actions: its glyph over its name, which Finder wraps on two lines within 74 pt.
fn quick_action(symbol: Symbol, title: String, press: impl Fn() + 'static) -> Element {
    VStack::new()
        .center()
        .spacing(SPACE_1)
        .child(
            rect()
                .center()
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(title.clone())
                .on_press(move |_| press())
                .child(Image::system(symbol).style(|style| ImageStyle {
                    foreground: StateValue::new(ShapeStyle::Role(Role::SecondaryLabel)),
                    ..style
                })),
        )
        .child(
            Text::new(title)
                .font(CAPTION)
                .foreground_style(ShapeStyle::Role(Role::SecondaryLabel))
                .text_align(TextAlign::Center)
                .width(Size::px(QUICK_ACTION_WIDTH))
                .line_limit(2),
        )
        .into_element()
}

/// Finder's groups for Group By Kind, in Finder's order: folders, applications, documents, images, movies, music, then
/// Spotlight's PDF documents, developer and other (`GroupNames.strings`), as measured after images (sweep V21).
// shortcut: extension lists stand in for the UTType tree, and movies and music before PDF documents is unmeasured;
// read the content type when an item falls in the wrong group.
pub fn kind_group(item: &Item) -> usize {
    let extension = item
        .path
        .extension()
        .map(|extension| extension.to_string_lossy().to_lowercase());
    match (item.is_dir, extension.as_deref()) {
        (true, Some("app")) | (false, Some("desktop")) => 1,
        (true, _) => 0,
        (
            _,
            Some(
                "png" | "jpg" | "jpeg" | "gif" | "heic" | "heif" | "webp" | "tif" | "tiff" | "bmp"
                | "svg",
            ),
        ) => 3,
        (_, Some("mp4" | "mov" | "m4v" | "avi" | "mkv" | "webm" | "mpg" | "mpeg")) => 4,
        (_, Some("mp3" | "m4a" | "aac" | "wav" | "flac" | "aiff" | "ogg" | "opus")) => 5,
        (_, Some("pdf")) => 6,
        (
            _,
            Some(
                "sh" | "bash" | "zsh" | "fish" | "py" | "rs" | "c" | "h" | "cc" | "cpp" | "hpp"
                | "m" | "swift" | "js" | "ts" | "java" | "go" | "rb" | "pl" | "php" | "lua",
            ),
        ) => 7,
        (_, Some("txt" | "text" | "md" | "csv" | "rtf" | "doc" | "docx" | "odt" | "pages")) => 2,
        // Spotlight's Other holds what is neither a known kind nor text: an archive, an unknown binary.
        _ if platform::content_types(&item.path)
            .iter()
            .any(|known| known == "text/plain") =>
        {
            2
        }
        _ => 8,
    }
}

/// Group By ▸ Tags' order: by the first tag's name, untagged items last.
pub fn tag_group(item: &Item) -> (bool, String) {
    let first = item.tags.first().map(|tag| tag.to_lowercase());
    (first.is_none(), first.unwrap_or_default())
}

// shortcut: an item with several tags shows in its first tag's group only, and the header has no tag dot; Finder shows
// the item in each of its tags' groups, behind the tag's dot. Upgrade when icon view maps tiles to items.
fn group_title(by: GroupBy, item: &Item) -> String {
    match by {
        GroupBy::Kind => kind_group_title(kind_group(item)),
        GroupBy::Tags => {
            (item.tags.first().cloned()).unwrap_or_else(|| tr!("group-no-tags").to_string())
        }
    }
}

pub fn kind_group_title(group: usize) -> String {
    match group {
        0 => tr!("group-folders"),
        1 => tr!("group-applications"),
        3 => tr!("group-images"),
        4 => tr!("group-movies"),
        5 => tr!("group-music"),
        6 => tr!("group-pdf"),
        7 => tr!("group-developer"),
        8 => tr!("group-other"),
        _ => tr!("group-documents"),
    }
    .to_string()
}

/// Whether a header's first click sorts its column newest or largest first, as Finder's dates and sizes.
pub fn descending_first(column: usize) -> bool {
    matches!(
        column,
        DATE_MODIFIED | DATE_CREATED | DATE_LAST_OPENED | DATE_ADDED | SIZE
    )
}

/// View ▸ Sort By's items with a list view column, in Finder's order, and the order each asks
/// for: names and kinds A to Z, the newest and the largest first.
pub const SORT_MENU: [(Action, SortOrder); 8] = [
    (
        SORT_BY_NAME,
        SortOrder {
            column: NAME,
            ascending: true,
        },
    ),
    (
        SORT_BY_KIND,
        SortOrder {
            column: KIND,
            ascending: true,
        },
    ),
    (
        SORT_BY_LAST_OPENED,
        SortOrder {
            column: DATE_LAST_OPENED,
            ascending: false,
        },
    ),
    (
        SORT_BY_ADDED,
        SortOrder {
            column: DATE_ADDED,
            ascending: false,
        },
    ),
    (
        SORT_BY_MODIFIED,
        SortOrder {
            column: DATE_MODIFIED,
            ascending: false,
        },
    ),
    (
        SORT_BY_CREATED,
        SortOrder {
            column: DATE_CREATED,
            ascending: false,
        },
    ),
    (
        SORT_BY_SIZE,
        SortOrder {
            column: SIZE,
            ascending: false,
        },
    ),
    (
        SORT_BY_TAGS,
        SortOrder {
            column: TAGS,
            ascending: true,
        },
    ),
];

pub fn sort_for(id: &str) -> Option<SortOrder> {
    SORT_MENU
        .iter()
        .find(|(action, _)| action.id == id)
        .map(|&(_, order)| order)
}

/// Sorts `items`, listed in name order, by a list view column; ties keep the name order.
pub fn sort(items: &mut [Item], order: Option<SortOrder>) {
    let Some(SortOrder { column, ascending }) = order else {
        return;
    };
    let ordered = |order: Ordering| if ascending { order } else { order.reverse() };
    match column {
        DATE_MODIFIED => items.sort_by(|a, b| ordered(a.modified.cmp(&b.modified))),
        SIZE => items.sort_by(|a, b| ordered(size_key(a).cmp(&size_key(b)))),
        KIND => {
            let kinds: Vec<String> = items.iter().map(|item| item.kind.to_lowercase()).collect();
            sort_by_keys(items, &kinds, |a, b| ordered(a.cmp(b)));
        }
        DATE_CREATED | DATE_LAST_OPENED | DATE_ADDED => {
            let dates: Vec<Option<SystemTime>> =
                items.iter().map(|item| column_date(item, column)).collect();
            // Finder puts an unknown date («--») last whichever way the column sorts.
            sort_by_keys(items, &dates, |a, b| match (a, b) {
                (Some(a), Some(b)) => ordered(a.cmp(b)),
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
            });
        }
        // Finder sorts by the first tag's name, then the rest, and puts untagged items last.
        TAGS => {
            let keys: Vec<(bool, String)> = items
                .iter()
                .map(|item| (item.tags.is_empty(), column_text(item, TAGS).to_lowercase()))
                .collect();
            sort_by_keys(items, &keys, |a, b| ordered(a.cmp(b)));
        }
        VERSION | COMMENTS => {
            let texts: Vec<String> = items
                .iter()
                .map(|item| column_text(item, column).to_lowercase())
                .collect();
            sort_by_keys(items, &texts, |a, b| ordered(a.cmp(b)));
        }
        _ if !ascending => items.reverse(),
        _ => {}
    }
}

/// Sorts `items` again by size once «Calcular todos los tamaños» knows folders' totals, so a folder stops sorting as
/// «--», as Finder's.
pub fn sort_by_folder_sizes(
    items: &mut [Item],
    order: Option<SortOrder>,
    folder_sizes: &HashMap<PathBuf, u64>,
) {
    if let Some(SortOrder {
        column: SIZE,
        ascending,
    }) = order
        && !folder_sizes.is_empty()
    {
        let sized = |item: &Item| match item.is_dir {
            true => folder_sizes.get(&item.path).copied(),
            false => Some(item.size),
        };
        items.sort_by(|a, b| {
            let order = sized(a).cmp(&sized(b));
            if ascending { order } else { order.reverse() }
        });
    }
}

fn sort_by_keys<K>(items: &mut [Item], keys: &[K], cmp: impl Fn(&K, &K) -> Ordering) {
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by(|&a, &b| cmp(&keys[a], &keys[b]));
    let sorted: Vec<Item> = order.iter().map(|&index| items[index].clone()).collect();
    items.clone_from_slice(&sorted);
}

/// A date column's value for `item`: when it was made, last opened or added to its folder. Date Created reads
/// what the listing already fetched; an item found without metadata (a search hit) is stat'ed.
pub fn column_date(item: &Item, column: usize) -> Option<SystemTime> {
    match column {
        DATE_MODIFIED => item.modified,
        DATE_CREATED => item.created.or_else(|| {
            fs::metadata(&item.path)
                .and_then(|metadata| metadata.created())
                .ok()
        }),
        DATE_LAST_OPENED => platform::last_opened(&item.path),
        DATE_ADDED => platform::date_added(&item.path),
        _ => None,
    }
}

/// A text column's value for `item`: its version, Finder comment or tag names.
fn column_text(item: &Item, column: usize) -> String {
    match column {
        VERSION => platform::version(&item.path).unwrap_or_default(),
        COMMENTS => tags::comment(&item.path),
        TAGS => item.tags.join(", "),
        _ => String::new(),
    }
}

// Folders have no size in the list view ("--"), so they sort before the smallest file.
fn size_key(item: &Item) -> Option<u64> {
    (!item.is_dir).then_some(item.size)
}

/// An item's thumbnail, or with `previews` off its kind's icon, as View Options' «Mostrar ícono de vista previa».
fn view_image(item: &Item, size: f32, previews: bool) -> Image {
    view_bytes(&item.path, size, previews)
        .map_or_else(|| Image::system(fallback_symbol(item)), Image::data)
        .size(size)
}

// An item's picture in a view that lists a folder: loaded only once drawn, so a folder of thousands of items builds
// one for each and loads only those its view shows.
fn listed_image(item: &Item, size: f32, previews: bool) -> Image {
    // A launcher's icon is an app icon: its Icon Composer document, else its theme icon, in the icon style (BK).
    let launcher = item
        .path
        .extension()
        .is_some_and(|extension| extension == "desktop");
    if let Some(document) = launcher
        .then(|| platform::app_icon_document(&item.path))
        .flatten()
    {
        return Image::contents_of_file(document).size(size).app_icon();
    }
    let path = item.path.clone();
    let shown = (size.to_bits(), previews, icons::generation(&path));
    let key = (
        &item.path,
        shown,
        progress::incoming(&item.path).map(f32::to_bits),
    );
    let image = Image::deferred(key, fallback_symbol(item), move || {
        view_bytes(&path, size, previews)
    })
    .size(size);
    match launcher {
        true => image.app_icon(),
        false => image,
    }
}

// Finder's page arrows over a multi-page document's icon, measured against the icon's square
// (docs/finder-behavior/icon-view.md "Page arrows"): discs a third of it wide, centered 30 % in from its sides and
// 80 % down, in an all but opaque grey; white arrows 0.13 of it long (a symbol box of 0.20), at half strength on the
// first or last page.
const PAGE_DISC: f32 = 0.33;
const PAGE_DISC_X: f32 = 0.30;
const PAGE_DISC_Y: f32 = 0.80;
const PAGE_ARROW: f32 = 0.20;
const PAGE_DISC_FILL: Rgba = Rgba {
    r: 0.33,
    g: 0.33,
    b: 0.33,
    a: 0.93,
};
const PAGE_ARROW_INK: Rgba = Rgba {
    r: 1.0,
    g: 1.0,
    b: 1.0,
    a: 1.0,
};
const PAGE_ARROW_DIMMED: Rgba = Rgba {
    a: 0.5,
    ..PAGE_ARROW_INK
};

/// A document's icon in icon view and on the desktop: under the pointer a document of several pages shows Finder's
/// page arrows, which turn the page the icon shows in place, without opening or selecting it; the page stays when
/// the pointer leaves.
#[derive(PartialEq)]
struct PageArrows {
    path: PathBuf,
    size: f32,
    image: Element,
    // Draws again when a page arrives.
    shown: (u64, u64),
}

impl Component for PageArrows {
    fn render(&self) -> impl IntoElement {
        let mut hovered = use_state(|| false);
        let turned = use_state(|| 0u32);
        turned.read();
        let size = self.size;
        let page = icons::shown_page(&self.path);
        let image = (page > 0)
            .then(|| icons::page(&self.path, page, size))
            .flatten()
            .map_or_else(
                || self.image.clone(),
                |(png, _)| Image::data(png).size(size).into_element(),
            );
        let pages = match *hovered.read() {
            true => platform::page_count(&self.path)
                .or_else(|| icons::page(&self.path, 0, size).map(|(_, pages)| pages)),
            false => None,
        };
        let disc = size * PAGE_DISC;
        let arrow = |symbol: Symbol, label, to: Option<u32>, center: f32| {
            let path = self.path.clone();
            let mut turned = turned;
            rect()
                .position(
                    Position::new_absolute()
                        .left(center - disc / 2.0)
                        .top(size * PAGE_DISC_Y - disc / 2.0),
                )
                // The press turns the page only: the icon under it is not selected, dragged or opened, and the view
                // keeps the keyboard and its accented selection.
                .on_mouse_down(|event: Event<MouseEventData>| event.stop_propagation())
                .child(
                    IconButton::new(symbol, label)
                        .disabled(to.is_none())
                        .refuses_first_responder(true)
                        .style(move |style| IconButtonStyle {
                            size: (disc, disc),
                            icon_size: size * PAGE_ARROW,
                            stroke: style.stroke * size * PAGE_ARROW / style.icon_size,
                            shape: Shape::Capsule,
                            background: StateValue::new(ShapeStyle::Color(PAGE_DISC_FILL)),
                            icon: StateValue::new(ShapeStyle::Color(PAGE_ARROW_INK))
                                .disabled(ShapeStyle::Color(PAGE_ARROW_DIMMED)),
                            ..style
                        })
                        .on_press(move |_| {
                            if let Some(to) = to {
                                icons::show_page(&path, to);
                                turned.set(to);
                            }
                        }),
                )
        };
        rect()
            .width(Size::px(size))
            .height(Size::px(size))
            .center()
            .on_pointer_over(move |_| hovered.set_if_modified(true))
            .on_pointer_out(move |_| hovered.set_if_modified(false))
            .child(image)
            .maybe(pages.is_some_and(|pages| pages > 1), |icon| {
                let last = pages.unwrap_or(1) - 1;
                icon.child(arrow(
                    Symbol::ArrowLeft,
                    tr!("previous-page"),
                    page.checked_sub(1),
                    size * PAGE_DISC_X,
                ))
                .child(arrow(
                    Symbol::ArrowRight,
                    tr!("next-page"),
                    (page < last).then_some(page + 1),
                    size * (1.0 - PAGE_DISC_X),
                ))
            })
    }
}

fn view_bytes(path: &Path, size: f32, previews: bool) -> Option<Bytes> {
    match previews {
        true => item_bytes(path, size),
        false => icons::kind_icon(path, size).or_else(|| item_bytes(path, size)),
    }
}

// Finder's gallery shows a file's own picture, with no icon plate, filling the strip's squares; a file without
// one, and a folder, keep their icons.
fn gallery_image(item: &Item, size: f32, previews: bool) -> Image {
    match previews
        .then(|| icons::picture(&item.path, size, true))
        .flatten()
    {
        Some(picture) => Image::data(picture).size(size),
        None => view_image(item, size, previews),
    }
}

// The big preview: the picture as large as `area` lets it at its own proportions, its corners GALLERY_CORNER round;
// a file without one, and a folder, show their icons in the area's square (gallery-view.md).
fn gallery_preview(item: &Item, (width, height): (f32, f32), previews: bool) -> Element {
    let picture = previews
        .then(|| icons::picture(&item.path, width.max(height), false))
        .flatten();
    match picture.and_then(|png| Some((bk::symbol::pixel_size(&png)?, png))) {
        Some(((across, down), png)) => {
            let scale = (width / across as f32).min(height / down as f32);
            rect()
                .corner_radius(GALLERY_CORNER)
                .overflow(Overflow::Clip)
                .child(Image::data(png).frame(across as f32 * scale, down as f32 * scale))
                .into_element()
        }
        None => view_image(item, width.min(height), previews).into_element(),
    }
}

fn fallback_symbol(item: &Item) -> Symbol {
    match item.is_dir {
        true => Symbol::Folder,
        false => Symbol::Document,
    }
}

// Finder draws a pie over an item while it is copied in.
fn item_bytes(path: &Path, size: f32) -> Option<Bytes> {
    let png = icons::icon(path, size)?;
    let pie = progress::incoming(path).and_then(|done| {
        let side = (size * 2.0) as u32;
        let ink = Rgba {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.55,
        };
        bk::symbol::overlay_image(
            &png,
            side,
            progress::pie(done).as_bytes(),
            (0.5, 0.5),
            (0.5, 0.5),
            ink,
        )
    });
    Some(pie.map_or(png, Bytes::from))
}

/// Finder's Group By, for the keys icon view groups by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupBy {
    Kind,
    Tags,
}

/// What Fushi keeps of a folder's view, so the folder opens as it was left: Finder keeps it in the
/// folder's `.DS_Store`, Nautilus in GVfs metadata (`metadata::nautilus-*`, nautilus-metadata.h);
/// Fushi, without GIO, in its own storage.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FolderView {
    pub mode: ViewMode,
    sort: Option<(usize, bool)>,
    /// Icon view's own Sort By; `None` is the free arrangement a new folder starts with.
    #[serde(default)]
    arrangement: Option<(usize, bool)>,
    pub icon_size: f32,
    pub grouped: bool,
    /// Group By ▸ Tags rather than Kind, while `grouped`.
    #[serde(default)]
    pub group_by_tags: bool,
    /// Sort By ▸ Snap to Grid, which only a free arrangement (Sort By None) uses.
    #[serde(default)]
    pub snaps_to_grid: bool,
    /// The ⌘J panel's options for each view (view_options.rs).
    #[serde(default)]
    pub options: Options,
    /// The column order its sorts were saved in: 0 before Finder's order, then `COLUMN_ORDER`.
    #[serde(default)]
    columns: u8,
    /// View Options' «Abrir siempre en…», which only the user checks; a folder keeps its view without it.
    #[serde(default)]
    pub always_open: bool,
}

/// The view `folder` opens in: its own, or else that of the nearest folder above it that keeps one, when that
/// folder's «Explorar con…» is on.
pub fn stored_view(
    folder_views: &BTreeMap<Location, FolderView>,
    folder: &Location,
) -> Option<FolderView> {
    if let Some(view) = folder_views.get(folder) {
        return Some(*view);
    }
    folder
        .as_local()?
        .ancestors()
        .skip(1)
        .find_map(|above| folder_views.get(&Location::Local(above.to_path_buf())))
        .filter(|view| view.options.browses_in)
        .copied()
}

impl FolderView {
    /// `sorts` holds the list and column views' sort and icon view's arrangement.
    pub fn new(
        mode: ViewMode,
        sorts: (Option<SortOrder>, Option<SortOrder>),
        icon_size: f32,
        grouped: bool,
        snaps_to_grid: bool,
    ) -> Self {
        let stored = |order: Option<SortOrder>| order.map(|order| (order.column, order.ascending));
        Self {
            mode,
            sort: stored(sorts.0),
            arrangement: stored(sorts.1),
            icon_size,
            grouped,
            group_by_tags: false,
            snaps_to_grid,
            options: Options::default(),
            columns: COLUMN_ORDER,
            always_open: false,
        }
    }

    /// Icon view arranged by `arrangement`, the list and column views sorted the same way or else by name.
    pub fn arranged(self, arrangement: Option<SortOrder>) -> Self {
        let sorts = (arrangement.or(Some(SORT_MENU[0].1)), arrangement);
        let sorted = Self::new(
            self.mode,
            sorts,
            self.icon_size,
            self.grouped,
            self.snaps_to_grid,
        );
        Self {
            sort: sorted.sort,
            arrangement: sorted.arrangement,
            columns: sorted.columns,
            ..self
        }
    }

    pub fn grouping(&self) -> Option<GroupBy> {
        self.grouped.then_some(match self.group_by_tags {
            true => GroupBy::Tags,
            false => GroupBy::Kind,
        })
    }

    pub fn sort_order(&self) -> Option<SortOrder> {
        self.sort.map(|(column, ascending)| SortOrder {
            column: self.column(column),
            ascending,
        })
    }

    pub fn arrangement(&self) -> Option<SortOrder> {
        self.arrangement.map(|(column, ascending)| SortOrder {
            column: self.column(column),
            ascending,
        })
    }

    // A column of an older save in today's order: Size and Kind moved from 2 and 3.
    fn column(&self, saved: usize) -> usize {
        match (self.columns, saved) {
            (0, 2) => SIZE,
            (0, 3) => KIND,
            (_, column) => column,
        }
    }
}

/// A folder's free icon positions (Sort By None) by file name, in grid cells: Finder keeps them in
/// the folder's `.DS_Store`, Nautilus in `metadata::nautilus-icon-position`; Fushi in its storage.
pub type Positions = BTreeMap<String, (f32, f32)>;

/// The icon view's free arrangement: the folder's positions, Snap to Grid, and where moves go.
pub struct Arrangement {
    pub positions: Positions,
    pub snaps: bool,
    pub on_move: Callback<Positions, ()>,
    /// Sort By or Use Stacks gives the desktop's cells: no icon moves by hand.
    pub arranged: bool,
    /// The width left of the first column: the desktop's grid hangs from the right edge, as Finder's.
    pub leading: f32,
}

// shortcut: a rename or a non-UTF-8 name loses the item's position (it takes the next free cell); Finder keeps it.
pub fn position_key(item: &Item) -> String {
    item.path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// View ▸ Clean Up, or Clean Up Selection: each `cleaned` item to its nearest free cell, the rest
/// staying; `None` when the folder was never arranged by hand, which already lies on the grid.
pub fn clean_up(
    items: &[Item],
    positions: &Positions,
    cleaned: &[usize],
    pitch: (f32, f32),
) -> Option<Positions> {
    let names: Vec<String> = items.iter().map(position_key).collect();
    let cells: Vec<(f32, f32)> = names
        .iter()
        .map(|name| positions.get(name).copied())
        .collect::<Option<_>>()?;
    let cells = collection::clean_up(&cells, cleaned, pitch);
    Some(names.into_iter().zip(cells).collect())
}

/// View ▸ Clean Up By's items and the Sort By order each lays the icons out in.
pub const CLEAN_UP_ORDERS: [(Action, Action); 6] = [
    (CLEAN_UP_BY_NAME, SORT_BY_NAME),
    (CLEAN_UP_BY_KIND, SORT_BY_KIND),
    (CLEAN_UP_BY_MODIFIED, SORT_BY_MODIFIED),
    (CLEAN_UP_BY_CREATED, SORT_BY_CREATED),
    (CLEAN_UP_BY_SIZE, SORT_BY_SIZE),
    (CLEAN_UP_BY_TAGS, SORT_BY_TAGS),
];

pub fn is_clean_up_by(id: &str) -> bool {
    CLEAN_UP_ORDERS.iter().any(|(action, _)| action.id == id)
}

/// View ▸ Clean Up By: the items laid out once in that order, `columns` to a row, and left free,
/// as Finder's.
pub fn clean_up_by(id: &str, items: &[Item], columns: usize) -> Positions {
    let columns = columns.max(1);
    sorted_names(id, items)
        .into_iter()
        .enumerate()
        .map(|(index, name)| {
            let cell = ((index % columns) as f32, (index / columns) as f32);
            (name, cell)
        })
        .collect()
}

/// The position names of `items` in Clean Up By `id`'s order.
pub fn sorted_names(id: &str, items: &[Item]) -> Vec<String> {
    let order = CLEAN_UP_ORDERS
        .iter()
        .find(|(action, _)| action.id == id)
        .and_then(|(_, by)| sort_for(by.id));
    let mut sorted = items.to_vec();
    sort(&mut sorted, order);
    sorted.iter().map(position_key).collect()
}

/// The icon view's grid pitch at `icon_size` and the columns that fit `width`, as it lays them out.
pub fn icon_grid(icon_size: f32, options: Options, width: f32) -> ((f32, f32), usize) {
    let pitch = grid_pitch(icon_size, options);
    (
        pitch,
        ((width - 2.0 * COLLECTION.inset) / pitch.0).floor() as usize,
    )
}

/// What a drop of items does (docs/finder-behavior/item-flows.md, "Drag and drop").
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DropOperation {
    Move,
    Copy,
    Alias,
}

/// Finder moves within a volume and copies across volumes; ⌥ copies, ⌘ moves and ⌥⌘ makes aliases.
pub fn drop_operation(held: Modifiers, same_volume: bool) -> DropOperation {
    let command = held.intersects(Modifiers::META | Modifiers::CONTROL);
    match (held.contains(Modifiers::ALT), command) {
        (true, true) => DropOperation::Alias,
        (true, false) => DropOperation::Copy,
        (false, true) => DropOperation::Move,
        (false, false) if same_volume => DropOperation::Move,
        (false, false) => DropOperation::Copy,
    }
}

// Items drag out as their files.
fn files_at(items: &[Item], rows: &[usize]) -> DragPayload {
    DragPayload::Files(
        folder::chosen(items, rows)
            .iter()
            .map(|item| item.path.clone())
            .collect(),
    )
}

// The kit's views hand a drag the rows of its press.
fn drag_payload(rows: Rows) -> impl Fn(Vec<usize>) -> DragPayload + 'static {
    move |pressed: Vec<usize>| files_at(rows.pressed().column(&[]), &pressed)
}

// A drag shows the icon each item shows, as Finder drags what it draws.
fn drag_preview(items: &Rc<Vec<Item>>, size: f32) -> impl Fn(usize) -> Option<Bytes> + 'static {
    let items = items.clone();
    move |index| {
        items
            .get(index)
            .map(|item| item.stack.first().unwrap_or(item))
            .and_then(|item| icons::icon(&item.path, size))
    }
}

// Folders take drops; packages, which open as one item, do not.
fn accepts_drops(items: &Rc<Vec<Item>>) -> impl Fn(usize) -> bool + 'static {
    let items = items.clone();
    move |index| items.get(index).is_some_and(is_folder)
}

// A drop lands in the folder under the pointer, or in the folder shown.
fn drop_action(
    items: &Rc<Vec<Item>>,
    current: &Path,
    drop_into: Callback<(Vec<PathBuf>, PathBuf), ()>,
) -> impl Fn((Vec<PathBuf>, Option<usize>)) + 'static {
    let items = items.clone();
    let here = current.to_path_buf();
    move |(dropped, target)| {
        let folder = target
            .and_then(|index| items.get(index).map(|item| item.path.clone()))
            .unwrap_or_else(|| here.clone());
        drop_into.call((dropped, folder));
    }
}

// Finder's context menus for items and for the folder's background (docs/finder-behavior/context-menus.md),
// enabled from what the place lets its items do.
fn context_menu(
    mut selection: State<Vec<usize>>,
    targets: Vec<usize>,
    items: &[Item],
    open_with: &Callback<Vec<usize>, Vec<MenuItem>>,
    view: (ViewMode, bool, bool),
    place: MenuPlace,
) -> Vec<MenuItem> {
    if targets.is_empty() {
        return background_menu(view, !items.is_empty(), place);
    }
    let chosen = folder::chosen(items, &targets);
    let menu = item_menu(
        &chosen.iter().collect::<Vec<_>>(),
        place,
        open_with.call(targets.clone()),
    );
    selection.set_if_modified(targets);
    menu
}

/// What a place lets its items do, the rules the context menus enable their entries by (the owner's
/// mockup, screen 5): a folder does everything, the Trash reads, puts back and deletes for good; an
/// archive or a share without a Trash will bring its own set.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Abilities {
    /// Items are changed here, and created and pasted where `folder` holds.
    pub write: bool,
    /// The place is a folder, where a new item lands; Recents or a tag lists the items of other folders.
    pub folder: bool,
    /// Items go to the Trash; where they cannot, Delete Immediately stands in when `write` holds.
    pub trash: bool,
    /// Items go back where they were deleted from.
    pub restore: bool,
    /// Items carry tags.
    pub tags: bool,
}

impl Abilities {
    pub const FOLDER: Self = Self {
        write: true,
        folder: true,
        trash: true,
        restore: false,
        tags: true,
    };
    pub const TRASH: Self = Self {
        write: false,
        folder: false,
        trash: false,
        restore: true,
        tags: false,
    };
    /// An iOS device's media folder: Fushi reads and copies from it only.
    pub const READ_ONLY: Self = Self {
        write: false,
        folder: false,
        trash: false,
        restore: false,
        tags: false,
    };
}

/// What the context menus read from the window: the place's abilities, how many items the clipboard
/// holds to paste, the shown view's Sort By and Snap to Grid, and whether the preview shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuPlace {
    pub abilities: Abilities,
    pub pasteable: usize,
    pub sort: Option<SortOrder>,
    pub snaps: bool,
    pub preview: bool,
    /// The desktop's grid: its own menus and Finder's desktop names (docs/desktop.md).
    pub desktop: bool,
    pub stacks: Option<StackBy>,
}

/// The id prefix of a Quick Action's menu row; the rest is the action's `platform::QuickAction::id`.
pub const QUICK_ACTION: &str = "quick-action:";
pub const SET_DESKTOP_PICTURE: &str = "set-desktop-picture";
pub const CHANGE_WALLPAPER: &str = "change-wallpaper";
/// The background menu's Get Info, about the folder though an item is chosen.
pub const FOLDER_INFO: &str = "folder-info";
pub const EDIT_WIDGETS: &str = "edit-widgets";
pub const ROTATE_LEFT: &str = "rotate-left";
pub const ROTATE_RIGHT: &str = "rotate-right";

/// Quick Actions: the desktop's service-menu actions for the items (Linux), then «Personalizar…», off: Fushi has no
/// editor for them.
fn quick_action_items(chosen: &[&Item], customize: MenuItem) -> Vec<MenuItem> {
    let paths: Vec<PathBuf> = chosen.iter().map(|item| item.path.clone()).collect();
    let actions = platform::quick_actions(&paths);
    // Fushi's own: Rotate Left, ⌥ Rotate Right, for pictures it can turn (Finder's N271, N272).
    let rotations = paths
        .iter()
        .all(|path| crate::rotate::rotatable(path))
        .then(|| {
            [
                MenuItem::action(ROTATE_LEFT, tr!("rotate-left")),
                MenuItem::action(ROTATE_RIGHT, tr!("rotate-right")).with_alternate(true),
            ]
        });
    let separated = (rotations.is_some() || !actions.is_empty()).then_some(MenuItem::Separator);
    rotations
        .into_iter()
        .flatten()
        .chain(
            actions.into_iter().map(|action| {
                MenuItem::action(format!("{QUICK_ACTION}{}", action.id), action.name)
            }),
        )
        .chain(separated)
        .chain([customize.with_enabled(false)])
        .collect()
}

/// The one picture Services ▸ Set Desktop Picture would set, as Finder offers it for a single image.
// shortcut: a picture is known by its extension; ask the MIME type if a desktop takes formats beyond these.
fn desktop_picture(paths: &[&Path]) -> Option<PathBuf> {
    let [path] = paths else { return None };
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    [
        "jpg", "jpeg", "png", "heic", "webp", "avif", "tif", "tiff", "bmp", "gif",
    ]
    .contains(&extension.as_str())
    .then(|| path.to_path_buf())
}

// Finder's item menu for `chosen`, with Open With when apps are known.
fn item_menu(chosen: &[&Item], place: MenuPlace, open_with: Vec<MenuItem>) -> Vec<MenuItem> {
    let Abilities {
        write,
        folder: lands,
        trash,
        restore,
        tags,
    } = place.abilities;
    let lands = write && lands;
    let (count, one) = (chosen.len(), chosen.len() == 1);
    let name = chosen
        .first()
        .map_or_else(String::new, |item| item.display.clone());
    let only = chosen.first().filter(|_| one);
    let package = only.is_some_and(|item| platform::is_package(&item.path));
    let folder = only.is_some_and(|item| item.is_dir) && !package;
    let alias = only.is_some_and(|item| item.path.is_symlink());
    let extension_is = |wanted: &str| {
        only.is_some_and(|item| {
            item.path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case(wanted))
        })
    };
    let zipped = extension_is("zip");
    // A launcher is Linux's app; Finder offers no Open With for an app.
    let launcher = extension_is("desktop");
    let mut menu = Vec::new();
    if only.is_some_and(|item| crate::resume::is_kept(&item.path)) {
        menu.extend([RESUME_COPY.item(true), MenuItem::Separator]);
    }
    if !one {
        let title = tr!("new-folder-with", count = count, name = name.as_str());
        menu.push(labeled(NEW_FOLDER_WITH_SELECTION.item(lands), title));
    }
    match () {
        _ if folder => menu.extend([
            OPEN_IN_NEW_TAB.item(true),
            alternate(OPEN_IN_NEW_WINDOW, true),
        ]),
        _ if package => menu.extend([OPEN.item(true), SHOW_PACKAGE_CONTENTS.item(true)]),
        _ if alias => menu.extend([OPEN.item(true), SHOW_ORIGINAL.item(true)]),
        _ if launcher => menu.push(OPEN.item(true)),
        _ => {
            menu.push(OPEN.item(true));
            if !open_with.is_empty() {
                let apps = MenuItem::submenu(tr!("open-with"), open_with).with_id(OPEN_WITH);
                menu.push(apps.with_enabled(!restore));
            }
        }
    }
    menu.push(MenuItem::Separator);
    let trash_icon = MenuIcon::System(Symbol::Trash);
    match () {
        _ if restore => menu.extend([
            labeled(MOVE_TO_TRASH.item(true), tr!("put-back")),
            DELETE_IMMEDIATELY.item(true),
            EMPTY_TRASH.item(true),
        ]),
        _ if trash => menu.push(MOVE_TO_TRASH.item(true).with_icon(trash_icon)),
        _ if write => menu.push(DELETE_IMMEDIATELY.item(true).with_icon(trash_icon)),
        _ => menu.push(MOVE_TO_TRASH.item(false).with_icon(trash_icon)),
    }
    menu.extend([
        MenuItem::Separator,
        GET_INFO.item(true),
        alternate(SHOW_INSPECTOR, true),
        match one {
            true => RENAME.item(write),
            false => labeled(RENAME.item(write), tr!("rename-items")),
        },
    ]);
    if !zipped {
        let generic = if one { count } else { 0 };
        let title = tr!("compress-items", count = generic, name = name.as_str());
        menu.push(labeled(COMPRESS.item(lands), title));
        let title = tr!("compress-password", count = generic, name = name.as_str());
        menu.push(labeled(alternate(COMPRESS_PASSWORD, false), title));
    }
    menu.extend([
        DUPLICATE.item(write),
        alternate(DUPLICATE_EXACTLY, write),
        MAKE_ALIAS.item(write),
        // Finder names the item in Quick Look only for an archive (context-menus.md "Dynamic titles").
        match zipped {
            true => labeled(
                QUICK_LOOK.item(true),
                tr!("quick-look-item", name = name.as_str()),
            ),
            false => QUICK_LOOK.item(true),
        },
    ]);
    if one {
        let title = tr!("slideshow", name = name.as_str());
        menu.push(labeled(alternate(SLIDESHOW, true), title));
    }
    let pathname = tr!("copy-pathname", count = count, name = name.as_str());
    let customize = MenuItem::action("customize-quick-actions", tr!("customize-quick-actions"));
    menu.extend([
        COPY.item(true),
        labeled(alternate(COPY_PATHNAME, true), pathname),
        MenuItem::Separator,
        // Share… opens the toolbar's share menu, as File ▸ Share… does.
        SHARE
            .item(!restore)
            .with_icon(MenuIcon::System(Symbol::SquareAndArrowUp)),
        MenuItem::Separator,
        tag_dots(tags),
        match folder {
            true => CUSTOMIZE_FOLDER.item(tags),
            false => EDIT_TAGS
                .item(tags)
                .with_icon(MenuIcon::System(Symbol::Tag)),
        },
        MenuItem::Separator,
    ]);
    if place.preview {
        menu.extend([SHOW_PREVIEW_OPTIONS.item(true), MenuItem::Separator]);
    }
    menu.extend([
        MenuItem::submenu(tr!("quick-actions"), quick_action_items(chosen, customize))
            .with_icon(MenuIcon::System(Symbol::Gear))
            .with_enabled(write),
    ]);
    let paths: Vec<&Path> = chosen.iter().map(|item| item.path.as_path()).collect();
    if desktop_picture(&paths).is_some() {
        menu.push(MenuItem::submenu(
            tr!("services"),
            vec![MenuItem::action(
                SET_DESKTOP_PICTURE,
                tr!("set-desktop-picture"),
            )],
        ));
    }
    bare(menu)
}

// Finder's menu for the folder's background: new items, paste, view and arrangement.
fn background_menu(
    (mode, grouped, free): (ViewMode, bool, bool),
    has_items: bool,
    place: MenuPlace,
) -> Vec<MenuItem> {
    let (icons, write) = (mode == ViewMode::Icons, place.abilities.write);
    let checked = |action: Action, on: bool| action.item_with(true, CheckState::Checkbox(on));
    // Finder's gallery shows no groups, so its Use Groups is off.
    let groups = USE_GROUPS.item_with(mode != ViewMode::Gallery, CheckState::Checkbox(grouped));
    let mut menu = vec![NEW_FOLDER.item(write && place.abilities.folder)];
    if write && place.pasteable > 0 {
        let count = place.pasteable;
        menu.extend([
            labeled(PASTE.item(true), tr!("paste-items", count = count)),
            labeled(
                alternate(PASTE_EXACTLY, true),
                tr!("paste-items-exactly", count = count),
            ),
        ]);
    }
    if place.abilities.restore && has_items {
        menu.push(EMPTY_TRASH.item(true));
    }
    let views = vec![
        checked(AS_ICONS, icons),
        checked(AS_LIST, mode == ViewMode::List),
        checked(AS_COLUMNS, mode == ViewMode::Columns),
        checked(AS_GALLERY, mode == ViewMode::Gallery),
    ];
    menu.extend([
        MenuItem::Separator,
        MenuItem::action(FOLDER_INFO, GET_INFO.title()),
        alternate(SHOW_INSPECTOR, true),
    ]);
    // The desktop is always icons, and stacks where a window groups.
    match place.desktop {
        true => {
            if platform::has_wallpaper_settings() {
                menu.push(MenuItem::action(CHANGE_WALLPAPER, tr!("change-wallpaper")));
            }
            if platform::has_widgets() {
                menu.push(MenuItem::action(EDIT_WIDGETS, tr!("edit-widgets")));
            }
            let stacked = CheckState::Checkbox(place.stacks.is_some());
            menu.extend([
                MenuItem::Separator,
                labeled(USE_GROUPS.item_with(true, stacked), tr!("use-stacks")),
            ]);
            if place.stacks.is_some() {
                let keys = desktop::stack_items(place.stacks);
                menu.push(MenuItem::submenu(tr!("group-stacks-by"), keys));
            }
        }
        false => menu.extend([
            MenuItem::Separator,
            MenuItem::submenu(tr!("view"), views),
            groups,
        ]),
    }
    menu.push(MenuItem::submenu(
        tr!("sort-by"),
        sort_checked(icons, free, place),
    ));
    // Finder's desktop has neither item while its files stack (docs/desktop.md §2.3).
    if icons && has_items && place.stacks.is_none() {
        let orders = CLEAN_UP_ORDERS
            .iter()
            .map(|(action, _)| action.item(free))
            .collect();
        menu.extend([
            CLEAN_UP.item(free),
            MenuItem::submenu(tr!("clean-up-by"), orders).with_enabled(free),
        ]);
    }
    menu.push(view_options_item());
    if place.preview {
        menu.push(SHOW_PREVIEW_OPTIONS.item(true));
    }
    bare(menu)
}

// Sort By with the shown view's order checked: None or Snap to Grid in a free arrangement.
fn sort_checked(icons: bool, free: bool, place: MenuPlace) -> Vec<MenuItem> {
    sort_items(icons)
        .into_iter()
        .map(|item| {
            let on = match &item {
                MenuItem::Action { id, .. } if id == SORT_BY_NONE.id => free && !place.snaps,
                MenuItem::Action { id, .. } if id == SNAP_TO_GRID.id => free && place.snaps,
                MenuItem::Action { id, .. } => sort_for(id)
                    .zip(place.sort)
                    .is_some_and(|(item, shown)| item.column == shown.column),
                _ => false,
            };
            item.with_check(CheckState::Checkbox(on))
        })
        .collect()
}

// Finder's grid, measured with its icon size slider: columns stay 112 pt apart up to 80 pt icons,
// then grow with the icon; rows are 112 pt apart at the default 64 pt icon and grow with it too.
// View Options' grid spacing (1–100, Finder's 54 draws the plain pitch) widens the columns above 65 and shortens the
// rows below 27, as measured at 104 pt icons (docs/finder-behavior/icon-view.md "Grid spacing").
// With the label at the right Finder's cell is the icon, its 12-point gap and a 100-point label wide and the icon 20
// points taller: 230 × 124 at 104-point icons (icon-view.md "Label position").
fn grid_pitch(icon_size: f32, options: Options) -> (f32, f32) {
    let spacing = options.grid_spacing;
    if options.label_right {
        return (icon_size + 126.0, icon_size + 20.0);
    }
    let grown = icon_size * 1.125;
    (
        COLLECTION.tile.max(grown + 9.0) + (spacing - 65.0).max(0.0) * 1.2,
        grown + COLLECTION.tile - COLLECTION.icon * 1.125 - (27.0 - spacing).max(0.0) * 0.6,
    )
}

// Finder's desktop names: white over a soft dark shadow (measured on macOS 27.2.1, docs/desktop.md §7).
// shortcut: blur and alpha are fitted by eye to one capture; they become ctdesign tokens with step 4's measurement.
const DESKTOP_LABEL: Rgba = Rgba {
    r: 1.0,
    g: 1.0,
    b: 1.0,
    a: 1.0,
};
const DESKTOP_LABEL_SHADOW: ShadowStyle = ShadowStyle {
    color: Rgba {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 0.5,
    },
    x: 0.0,
    y: 1.0,
    blur: 3.0,
    spread: 0.0,
    inner: false,
};

pub fn icon_view(
    (items, shown_details): (&Rc<Vec<Item>>, &ShownDetails),
    selection: State<Vec<usize>>,
    open: impl Fn(Vec<usize>) + 'static,
    icon_size: f32,
    grouping: Option<GroupBy>,
    options: Options,
    (desktop, on_action): (bool, Callback<String, ()>),
) -> CollectionView {
    let (tile_width, tile_height) = grid_pitch(icon_size, options);
    let mut group = None;
    items
        .iter()
        .fold(
            CollectionView::new(tr!("contents")).style(move |style| CollectionViewStyle {
                icon_size,
                tile_width,
                tile_height,
                font: Font {
                    size: options.icon_text_size as u32,
                    ..style.font
                },
                label_position: match options.label_right {
                    true => Edge::Trailing,
                    false => Edge::Bottom,
                },
                label: match options.background {
                    _ if desktop => StateValue::new(ShapeStyle::Color(DESKTOP_LABEL)),
                    Some(background) => {
                        StateValue::new(ShapeStyle::Color(view_options::ink_on(background)))
                    }
                    None => style.label,
                },
                label_shadow: desktop.then_some(DESKTOP_LABEL_SHADOW),
                background: match desktop || options.background.is_some() {
                    true => StateValue::new(ShapeStyle::Clear),
                    false => style.background,
                },
                ..style
            }),
            |view, item| {
                let view = match grouping.map(|by| group_title(by, item)) {
                    Some(title) if group.as_ref() != Some(&title) => {
                        group = Some(title.clone());
                        view.section(title)
                    }
                    _ => view,
                };
                view.items([item.display.clone()])
            },
        )
        // A tile keeps only its name: the view asks the rest of the tiles it mounts.
        .icons({
            let items = items.clone();
            move |index| {
                let item = &items[index];
                if let Some(top) = item.stack.first() {
                    let open = items
                        .get(index + 1)
                        .is_some_and(|next| next.path == top.path);
                    return stack_icon(item, open, icon_size, options.icon_preview, &on_action);
                }
                let image = listed_image(item, icon_size, options.icon_preview);
                match options.icon_preview && !item.is_dir {
                    true => PageArrows {
                        path: item.path.clone(),
                        size: icon_size,
                        image: image.into_element(),
                        shown: icons::generation(&item.path),
                    }
                    .into_element(),
                    false => image.into_element(),
                }
            }
        })
        .tag_dots({
            let (items, shown_details) = (items.clone(), shown_details.clone());
            move |index| tags::dots(&shown_details.tags(index, &items[index]))
        })
        .item_info({
            let items = items.clone();
            move |index| {
                let item = &items[index];
                options
                    .item_info
                    .then(|| match item.stack.len() {
                        0 => view_options::item_info(item),
                        count => Some(tr!("items-count", count = count).to_string()),
                    })
                    .flatten()
            }
        })
        .selection(selection)
        .tab_selects(true)
        .primary_action(open)
        .on_scroll_target_visibility_change({
            let mut rows = shown_details.rows;
            move |shown| rows.set_if_modified(shown)
        })
}

/// List view's icon size and row height: 16 pt icons in rows that grow with text past 13 pt, or 32 pt icons in 36 pt
/// rows (docs/finder-behavior/list-view.md "Row height by option").
pub fn list_metrics(options: Options) -> (f32, f32) {
    match options.list_large_icons {
        true => (32.0, 36.0),
        false => (
            16.0,
            LIST_ROW_HEIGHT + (options.list_text_size - 13.0).max(0.0),
        ),
    }
}

pub fn list_view(
    (items, shown_details): (&Rc<Vec<Item>>, &ShownDetails),
    selection: State<Vec<usize>>,
    open: impl Fn(Vec<usize>) + 'static,
    sort_order: State<Option<SortOrder>>,
    options: Options,
    (columns, folder_sizes): (ListColumns, &HashMap<PathBuf, u64>),
) -> Table {
    let (icon_size, row_height) = list_metrics(options);
    // A row keeps only its name: the table asks the other cells of the rows it draws.
    let text = {
        let (items, shown_details) = (items.clone(), shown_details.clone());
        let folder_sizes = folder_sizes.clone();
        Rc::new(move |row: usize, column: usize| {
            items.get(row).map_or_else(String::new, |item| {
                list_cell(
                    (item, row, &shown_details),
                    column,
                    options.relative_dates,
                    &folder_sizes,
                )
            })
        })
    };
    // Finder draws every column but Name in the secondary label color, and shortens a kind in the middle
    // (list-view.md "Kind strings") within the column less its insets, as the table does a Name.
    let table = TableStyle::tengen();
    let (widths, text_size) = (columns.widths, options.list_text_size);
    let secondary = |column: usize| {
        let text = text.clone();
        move |row: usize| {
            let value = text(row, column);
            Text::new(match column {
                KIND => {
                    let width = widths.read().get(KIND).copied().flatten();
                    let room =
                        width.unwrap_or_default() - 2.0 * table.padding_x - table.column_shift;
                    bk::menu::truncate_middle(&value, room, |text| {
                        bk::menu::measure_text(text, text_size)
                    })
                }
                _ => value,
            })
            .foreground_style(ShapeStyle::Role(Role::SecondaryLabel))
            .line_limit(1)
            .text_overflow(TextOverflow::Ellipsis)
        }
    };
    let valued = |view: Table| {
        [
            DATE_MODIFIED,
            DATE_CREATED,
            SIZE,
            KIND,
            TAGS,
            VERSION,
            COMMENTS,
            DATE_LAST_OPENED,
            DATE_ADDED,
        ]
        .into_iter()
        .fold(view, |view, column| {
            let text = text.clone();
            view.value(column, move |row| text(row, column))
        })
    };
    // The widths come with the folder's options (LIST_COLUMN_WIDTHS at first), which the header's dividers change.
    valued(
        Table::new(
            tr!("contents"),
            [
                tr!("name"),
                tr!("date-modified"),
                tr!("date-created"),
                tr!("size"),
                tr!("kind"),
                tr!("tags"),
                tr!("version"),
                tr!("comments"),
                tr!("date-last-opened"),
                tr!("date-added"),
            ],
        )
        .tab_selects(true)
        .style(move |style| TableStyle {
            row_height,
            icon_size,
            font: Font {
                size: options.list_text_size as u32,
                ..style.font
            },
            header_label: StateValue::new(ShapeStyle::Role(Role::SecondaryLabel)),
            ..style
        })
        .rows(
            items
                .iter()
                .map(|item| vec![item.display.clone()])
                .collect(),
        ),
    )
    .cell(DATE_MODIFIED, secondary(DATE_MODIFIED))
    .cell(KIND, secondary(KIND))
    .cell(DATE_CREATED, secondary(DATE_CREATED))
    .cell(DATE_LAST_OPENED, secondary(DATE_LAST_OPENED))
    .cell(DATE_ADDED, secondary(DATE_ADDED))
    .cell(VERSION, secondary(VERSION))
    .cell(COMMENTS, secondary(COMMENTS))
    .cell(TAGS, secondary(TAGS))
    // View Options' «Mostrar columnas» and the header's menu edit the same hidden columns; Name always shows.
    .column_customization(columns.hidden)
    .column_order(columns.order)
    .column_widths(columns.widths)
    .disabled_customization(NAME)
    .icons({
        let items = items.clone();
        move |row| {
            items.get(row).map_or_else(
                || Image::system(Symbol::Document),
                |item| listed_image(item, icon_size, options.list_icon_preview),
            )
        }
    })
    .tag_dots(
        items
            .iter()
            .enumerate()
            .map(|(row, item)| tags::dots(&shown_details.tags(row, item)))
            .collect(),
    )
    .cell(SIZE, {
        let text = text.clone();
        move |row| {
            HStack::new()
                .width(Size::fill())
                .child(Spacer::new())
                .child(
                    Text::new(text(row, SIZE))
                        .foreground_style(ShapeStyle::Role(Role::SecondaryLabel)),
                )
        }
    })
    .truncation_mode(NAME, TruncationMode::Middle)
    // Finder's Name column narrows with the window down to 192 pt, then the list scrolls sideways.
    .column_min_width(NAME, 192.0)
    .prefers_default_focus(true)
    .sort_order(sort_order)
    .selection(selection)
    .primary_action(open)
    .on_scroll_target_visibility_change({
        let mut rows = shown_details.rows;
        move |shown| rows.set_if_modified(shown)
    })
}

// A list view cell's text: a date in the view's style, a size («--» for a folder not measured), a kind or a text
// column.
fn list_cell(
    (item, row, shown): (&Item, usize, &ShownDetails),
    column: usize,
    relative_dates: bool,
    folder_sizes: &HashMap<PathBuf, u64>,
) -> String {
    let date = match relative_dates {
        true => format::date_modified,
        false => format::date_absolute,
    };
    match column {
        NAME => item.display.clone(),
        DATE_MODIFIED => item.modified.map(date).unwrap_or_default(),
        DATE_CREATED | DATE_LAST_OPENED | DATE_ADDED => {
            column_date(item, column).map_or_else(|| tr!("no-size").to_string(), date)
        }
        // «Calcular todos los tamaños» writes a folder's total once measured; until then, and off, «--».
        SIZE => match (item.is_dir, folder_sizes.get(&item.path)) {
            (true, Some(&bytes)) => format::byte_count(bytes),
            (true, None) => tr!("no-size").to_string(),
            (false, _) => format::byte_count(item.size),
        },
        KIND => shown.kind(row, item),
        TAGS => shown.tags(row, item).join(", "),
        _ => column_text(item, column),
    }
}

// How much a column's rows and icons grow past text 13: Finder's 22, 24 and 26 pt rows at text 10, 13 and 16.
fn browser_growth(options: Options) -> f32 {
    (options.column_text_size - 13.0) * 2.0 / 3.0
}

// Only the folders on the selected path are read, so a column fills when it opens.
fn column_node(item: &Item, options: Options) -> TreeNode {
    let node = TreeNode::new(item.display.clone());
    let icon_size = BROWSER_ICON + browser_growth(options);
    // View Options' «Mostrar íconos» off: the names move to where the icons were.
    match options.column_icons {
        true => node.icon(listed_image(item, icon_size, options.column_icon_preview)),
        false => node,
    }
    .expandable(is_folder(item))
    .tag_dots(tags::dots(&item.tags))
}

// Each column holds one folder open, the one whose items are the next column.
fn column_nodes(columns: &[(Vec<usize>, Rc<Vec<Item>>)], options: Options) -> Vec<TreeNode> {
    let Some(((_, items), deeper)) = columns.split_first() else {
        return Vec::new();
    };
    let open = deeper.first().and_then(|(at, _)| at.last());
    items
        .iter()
        .enumerate()
        .map(|(row, item)| match open == Some(&row) {
            true => column_nodes(deeper, options)
                .into_iter()
                .fold(column_node(item, options), TreeNode::child),
            false => column_node(item, options),
        })
        .collect()
}

/// The columns a view draws, from the first, each under the browser path of its folder; the other views draw one. A
/// row number names an item only here: a newer listing may hold another one in that row.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drawn(Vec<(Vec<usize>, Rc<Vec<Item>>)>);

impl Drawn {
    /// The columns that `path` opens from `items` on: the ones in `kept` as they are, the others as they list now.
    pub fn along(
        items: &Rc<Vec<Item>>,
        path: &[usize],
        listing: Listing,
        Drawn(kept): &Drawn,
    ) -> Self {
        let mut drawn = Self(vec![(Vec::new(), items.clone())]);
        for at in (1..=path.len()).map(|depth| &path[..depth]) {
            let Some(folder) = drawn.item(at).filter(|item| is_folder(item)) else {
                break;
            };
            let column = match kept.iter().find(|(kept, _)| kept == at) {
                Some((_, column)) => column.clone(),
                None => Rc::new(listed(&folder.path, listing)),
            };
            drawn.0.push((at.to_vec(), column));
        }
        drawn
    }

    /// The same columns after those of the folders above the window's.
    fn under(self, chain: &[ChainLevel]) -> Self {
        let prefix = chain_prefix(chain);
        let above = chain.iter().enumerate();
        Self(
            above
                .map(|(depth, (items, _))| (prefix[..depth].to_vec(), items.clone()))
                .chain((self.0.into_iter()).map(|(at, items)| ([&prefix[..], &at].concat(), items)))
                .collect(),
        )
    }

    /// The items of the column under `path`.
    pub fn column(&self, path: &[usize]) -> &[Item] {
        let mut columns = self.0.iter();
        columns
            .find(|(at, _)| at == path)
            .map_or(&[], |(_, items)| items)
    }

    pub fn item(&self, path: &[usize]) -> Option<&Item> {
        let (&row, column) = path.split_last()?;
        self.column(column).get(row)
    }
}

/// What a view draws of `rows`: in column view, with the folders above (`chain`) and the ones open on its browser path.
pub fn drawn(rows: Rows, chain: &[ChainLevel], browser_path: &[usize], listing: Listing) -> Drawn {
    let prefix = chain_prefix(chain);
    let inside = browser_path.strip_prefix(&prefix[..]).unwrap_or_default();
    Drawn::along(&rows.items.read(), inside, listing, &rows.drawn.read()).under(chain)
}

/// The folder column view's first column lists: the volume root above the chain, or none without a chain.
fn column_root(chain: &[ChainLevel]) -> Option<PathBuf> {
    let ((level, _), _) = chain.split_first()?;
    level.first()?.path.parent().map(Path::to_path_buf)
}

/// A folder's items in a column above the window's folder, and which of them leads down to it.
pub type ChainLevel = (Rc<Vec<Item>>, usize);

/// Column view's browser path, the rows chosen in its last column, the folders above the window's and what is drawn.
pub type Browsing<'a> = (
    State<Vec<usize>>,
    State<Vec<usize>>,
    &'a [ChainLevel],
    &'a Drawn,
);

/// The folders from `folder`'s volume root down to its parent, each listed as the window lists, with the index
/// of the folder below it: Finder's column view has a column for each (docs/finder-behavior/column-view.md).
pub fn column_chain(folder: &Path, listing: Listing) -> Vec<ChainLevel> {
    if crate::live::on_silent_volume(folder) {
        return Vec::new();
    }
    let Ok(device) = fs::metadata(folder).map(|metadata| metadata.dev()) else {
        return Vec::new();
    };
    let mut chain: Vec<_> = folder
        .ancestors()
        .zip(folder.ancestors().skip(1))
        .take_while(|(child, parent)| {
            // GVfs's folder of shares is no folder of the share.
            !platform::is_share(child)
                && fs::metadata(parent).is_ok_and(|metadata| metadata.dev() == device)
        })
        .map_while(|(child, parent)| {
            let items = listed(parent, listing);
            let index = items.iter().position(|item| item.path == child)?;
            Some((Rc::new(items), index))
        })
        .collect();
    chain.reverse();
    chain
}

/// The browser path of the window's own folder in `column_chain`'s columns.
pub fn chain_prefix(chain: &[ChainLevel]) -> Vec<usize> {
    chain.iter().map(|(_, index)| *index).collect()
}

/// Where a browser `path` that is not inside the window's folder leaves its chain (`prefix`): the depth, the row it
/// takes there and the path it goes on with inside that row's folder; None while it stays on the chain.
pub fn chain_exit<'a>(path: &'a [usize], prefix: &[usize]) -> Option<(usize, usize, &'a [usize])> {
    let common = path.iter().zip(prefix).take_while(|(a, b)| a == b).count();
    let depth = common.min(path.len().checked_sub(1)?);
    (depth < prefix.len()).then(|| (depth, path[depth], &path[depth + 1..]))
}

// How the window lists a folder: its sort order and whether hidden items show.
pub type Listing = (Option<SortOrder>, bool);

/// List view's open folders: each one's items follow it, listed as the window lists, as Finder
/// discloses a folder in place.
pub fn disclose(items: Vec<Item>, expanded: &HashSet<PathBuf>, listing: Listing) -> Vec<Item> {
    if expanded.is_empty() {
        return items;
    }
    items
        .into_iter()
        .flat_map(|item| {
            let children = if is_folder(&item) && expanded.contains(&item.path) {
                disclose(listed(&item.path, listing), expanded, listing)
            } else {
                Vec::new()
            };
            std::iter::once(item).chain(children)
        })
        .collect()
}

// Every folder inside `folder`, at any depth: what an Option-click on its triangle opens. A link is not
// followed, as `z -> /` would walk the whole disk, or a loop forever.
// It is one user action that needs the whole tree, so it lists as it goes rather than through `listed`.
// It runs on the UI thread, so it reads names and entry types only, not each item's metadata.
fn nested_folders(folder: &Path, show_hidden: bool) -> Vec<PathBuf> {
    folder::names(folder, show_hidden)
        .unwrap_or_default()
        .into_iter()
        .map(|(item, _)| item)
        .filter(is_folder)
        .flat_map(|item| {
            let deeper = nested_folders(&item.path, show_hidden);
            std::iter::once(item.path.clone()).chain(deeper)
        })
        .collect()
}

// Each row's depth below the window's folder, and whether its folder is open.
fn disclosure_rows(
    items: &[Item],
    current: &Path,
    expanded: &HashSet<PathBuf>,
) -> Vec<DisclosureTableRow> {
    items
        .iter()
        .map(|item| DisclosureTableRow {
            // A virtual place (Recents, Applications, a tag) has no folder: its items are all at the top.
            level: item
                .path
                .strip_prefix(current)
                .ok()
                .filter(|_| !current.as_os_str().is_empty())
                .map_or(0, |inside| inside.components().count().saturating_sub(1)),
            expanded: is_folder(item).then(|| expanded.contains(&item.path)),
        })
        .collect()
}

/// A folder that opens as one: not a package, which opens as a document.
pub fn is_folder(item: &Item) -> bool {
    item.is_dir && !platform::is_package(&item.path)
}

// The folders the list view discloses and the column view opens, listed on the pool: one not listed yet shows empty
// and fills when its listing lands; one that changed (`forget_listings`) shows its old items meanwhile.
struct Cached {
    items: Vec<Item>,
    fresh: bool,
    sorted: Option<(SortOrder, Vec<Item>)>,
    used: Instant,
}

impl Cached {
    // The views ask on every render: the items are sorted once per order, not per call.
    fn in_order(&mut self, order: Option<SortOrder>) -> Vec<Item> {
        let Some(order) = order else {
            return self.items.clone();
        };
        if self.sorted.as_ref().is_none_or(|(by, _)| *by != order) {
            let mut sorted = self.items.clone();
            sort(&mut sorted, Some(order));
            self.sorted = Some((order, sorted));
        }
        self.sorted
            .as_ref()
            .map_or_else(Vec::new, |(_, sorted)| sorted.clone())
    }
}
type ListingKey = (PathBuf, bool);
static LISTINGS: LazyLock<Mutex<HashMap<ListingKey, Cached>>> = LazyLock::new(Mutex::default);
// The listings on their way, and whether their folder changed meanwhile: such a one lands stale, so it is asked again.
static LISTING_ASKED: LazyLock<Mutex<HashMap<ListingKey, bool>>> = LazyLock::new(Mutex::default);
static LISTING_WAKERS: Mutex<Vec<Weak<WakeHandle>>> = Mutex::new(Vec::new());
// Past this many folders, those no view asked for lately go. One still on screen stays, as each landing wakes every view
// and so marks it used: dropping it would list it again, and that landing would drop another, for ever.
const LISTINGS_KEPT: usize = 256;
const LISTING_IDLE: Duration = Duration::from_secs(60);

fn listed(folder: &Path, (order, show_hidden): Listing) -> Vec<Item> {
    // A silent volume's folder is not asked for: a dead server would hold a pool thread.
    if crate::live::on_silent_volume(folder) {
        return Vec::new();
    }
    let key = (folder.to_path_buf(), show_hidden);
    let other = (folder.to_path_buf(), !show_hidden);
    let mut listings = lock(&LISTINGS);
    let fresh = listings.get(&key).is_some_and(|cached| cached.fresh);
    // ⇧⌘. keeps the rows shown until the folder lists again with its dot files, or without them.
    let shown = match listings.contains_key(&key) {
        true => listings.get_mut(&key),
        false => listings.get_mut(&other),
    };
    let items = shown.map_or_else(Vec::new, |cached| {
        cached.used = Instant::now();
        cached.in_order(order)
    });
    drop(listings);
    if !fresh && let Entry::Vacant(asked) = lock(&LISTING_ASKED).entry(key.clone()) {
        asked.insert(false);
        pool::run(Priority::Visible, move || {
            let items = folder::list(&key.0, key.1).unwrap_or_default();
            let mut listings = lock(&LISTINGS);
            if listings.len() >= LISTINGS_KEPT {
                listings.retain(|_, cached| cached.used.elapsed() < LISTING_IDLE);
            }
            let fresh = lock(&LISTING_ASKED).remove(&key) == Some(false);
            let cached = Cached {
                items,
                fresh,
                sorted: None,
                used: Instant::now(),
            };
            listings.insert(key, cached);
            drop(listings);
            platform::wake_all(&LISTING_WAKERS);
        });
    }
    items
}

/// How many items a disclosed or column folder holds, once its listing landed.
pub fn listed_len(folder: &Path, show_hidden: bool) -> Option<usize> {
    lock(&LISTINGS)
        .get(&(folder.to_path_buf(), show_hidden))
        .map(|cached| cached.items.len())
}

/// After a change: the disclosed or column folders that are `stale` list again, their old items shown meanwhile.
pub fn forget_listings(stale: impl Fn(&Path) -> bool) {
    // A listing on its way lands stale and wakes the views itself: a change no shown folder saw redraws no window.
    if outdate_listings(stale) {
        platform::wake_all(&LISTING_WAKERS);
    }
}

/// Folders nothing watches any more are read anew when they next show, as what changes in them meanwhile goes unseen.
/// Whether one was up to date.
pub fn outdate_listings(stale: impl Fn(&Path) -> bool) -> bool {
    let mut listings = lock(&LISTINGS);
    for ((folder, _), changed) in lock(&LISTING_ASKED).iter_mut() {
        *changed |= stale(folder);
    }
    mark_stale(&mut listings, stale)
}

fn mark_stale(listings: &mut HashMap<ListingKey, Cached>, stale: impl Fn(&Path) -> bool) -> bool {
    let mut forgot = false;
    for ((folder, _), cached) in listings.iter_mut() {
        if cached.fresh && stale(folder) {
            (cached.fresh, forgot) = (false, true);
        }
    }
    forgot
}

/// Goes up each time a disclosed or column folder's listing lands: the memos that read those folders read it too.
pub fn use_listings() -> State<u64> {
    let landed = use_state(|| 0u64);
    let waker = use_hook(move || {
        let waker = Arc::new(bk::platform::Timers::get().wakeup(move || {
            let mut landed = landed;
            *landed.write() += 1;
        }));
        lock(&LISTING_WAKERS).push(Arc::downgrade(&waker));
        waker
    });
    use_drop(move || waker.invalidate());
    landed
}

/// What column view chose, by path: the items its browser path goes through, and the rows chosen in the last column.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ColumnChoice {
    pub chain: Vec<PathBuf>,
    pub rows: Vec<PathBuf>,
}

/// What `path` and `rows` choose; a chain shorter than `path` waits for a folder that is not listed yet.
pub fn column_choice(drawn: &Drawn, path: &[usize], rows: &[usize]) -> ColumnChoice {
    let chain = (1..=path.len())
        .filter_map(|depth| drawn.item(&path[..depth]))
        .map(|item| item.path.clone())
        .collect();
    let rows = path.split_last().map_or_else(Vec::new, |(lead, column)| {
        let rows = match rows.contains(lead) {
            true => rows,
            false => std::slice::from_ref(lead),
        };
        paths_at(drawn.column(column), rows)
    });
    ColumnChoice { chain, rows }
}

/// `paths` as column view chooses them from `items` on: through the folders between, down to the last one.
pub fn choice_of(items: &[Item], paths: Vec<PathBuf>) -> ColumnChoice {
    let inside = |folder: &Path, path: &Path| path.starts_with(folder);
    let through = paths.last().and_then(|lead| {
        let top = items.iter().find(|item| inside(&item.path, lead))?;
        let folders = lead.ancestors().take_while(|at| inside(&top.path, at));
        Some(folders.map(Path::to_path_buf).collect())
    });
    let mut chain: Vec<PathBuf> = through.unwrap_or_default();
    chain.reverse();
    ColumnChoice { chain, rows: paths }
}

/// The columns that show `choice` again in a new listing, its browser path and the rows of the last column, as deep as
/// it is still there; the last column's other rows stay chosen without the one that led them.
pub fn column_rows(
    items: &Rc<Vec<Item>>,
    choice: &ColumnChoice,
    listing: Listing,
) -> (Drawn, (Vec<usize>, Vec<usize>)) {
    let mut drawn = Drawn::along(items, &[], listing, &Drawn::default());
    let mut path = Vec::new();
    let Some((lead, folders)) = choice.chain.split_last() else {
        return (drawn, Default::default());
    };
    let row_of = |column: &[Item], path: &Path| column.iter().position(|item| item.path == *path);
    for folder in folders {
        let Some(row) = row_of(drawn.column(&path), folder) else {
            return (drawn, (path, Vec::new()));
        };
        path.push(row);
        drawn = Drawn::along(items, &path, listing, &drawn);
    }
    let column = drawn.column(&path);
    let rows = rows_of(column, &choice.rows);
    let lead = row_of(column, lead).or(rows.last().copied());
    path.extend(lead);
    (Drawn::along(items, &path, listing, &drawn), (path, rows))
}

/// Where column view acts past its first column, as Finder's: the folder of the column that holds the
/// chosen items and those items, or, when `inside` (the chosen folder's empty space was clicked), that
/// folder with nothing chosen. None where the window's own folder and selection stand.
pub fn column_target(choice: &ColumnChoice, inside: bool) -> Option<(PathBuf, Vec<PathBuf>)> {
    let lead = choice.chain.last()?;
    match inside {
        true => Some((lead.clone(), Vec::new())),
        false if choice.chain.len() > 1 => {
            Some((lead.parent()?.to_path_buf(), choice.rows.clone()))
        }
        false => None,
    }
}

pub fn column_folders(items: &Rc<Vec<Item>>, path: &[usize], listing: Listing) -> Vec<PathBuf> {
    let drawn = Drawn::along(items, path, listing, &Drawn::default());
    (1..=path.len())
        .filter_map(|depth| drawn.item(&path[..depth]))
        .filter(|item| item.is_dir)
        .map(|item| item.path.clone())
        .collect()
}

/// The preview of `items` in `width`, its picture box at most `tallest` and smaller in a short
/// `viewport`, as Finder's pane and preview column; keyed by the items, so each choice counts afresh.
fn preview(
    items: &[Item],
    (width, tallest): (f32, f32),
    viewport: f32,
    fonts: (Font, Font),
) -> Element {
    let paths: Vec<&PathBuf> = items.iter().map(|item| &item.path).collect();
    rect()
        .key(paths)
        .child(Preview {
            items: items.to_vec(),
            width,
            tallest,
            viewport,
            fonts,
        })
        .into_element()
}

// The kind line's and the section titles' faces: the pane's 11 pt and 12 pt bold (preview-pane.md "Fonts"), the
// preview column's 13 pt for both (measured on the 2026-12-10 captures, cap heights 10 and 10 px).
const PANE_FONTS: (Font, Font) = (SUBHEADLINE, CALLOUT);
const COLUMN_FONTS: (Font, Font) = (BODY, BODY);

// Finder's preview (docs/finder-behavior/preview-pane.md): the picture, the name and kind left-aligned
// under it, Information and Tags; several items show a stack, their count, kinds and total size, and
// the span of their dates.
#[derive(PartialEq)]
struct Preview {
    items: Vec<Item>,
    width: f32,
    tallest: f32,
    viewport: f32,
    fonts: (Font, Font),
}

impl Component for Preview {
    fn render(&self) -> impl IntoElement {
        let (items, width) = (&self.items, self.width);
        let paths: Vec<PathBuf> = items.iter().map(|item| item.path.clone()).collect();
        let fields_kind = use_hook({
            let items = items.clone();
            move || {
                let kind = preview_options::kind_of(&items);
                preview_options::show(kind);
                kind
            }
        });
        // Finder counts folders and reads Last Opened without holding up the pane: «--» until they land.
        let closed = info::use_closed();
        let found = use_published(None, {
            let shown = paths.clone();
            move |publisher| {
                std::thread::spawn(move || {
                    let sizes =
                        (shown.iter()).map(|path| view_options::folder_bytes(path, &closed));
                    let Some(bytes) = sizes.sum::<Option<u64>>() else {
                        return;
                    };
                    // Finder leaves Last Opened out for an item Spotlight has no last-used date for.
                    let opened = shown
                        .iter()
                        .filter_map(|path| platform::last_opened(path))
                        .collect::<Vec<_>>();
                    let more = match &shown[..] {
                        [path] => (
                            platform::metadata_date(path, preview_options::CONTENT_CREATED),
                            preview_options::texts(path, fields_kind),
                        ),
                        _ => (None, BTreeMap::new()),
                    };
                    publisher.send(Some((bytes, opened, more)));
                });
            }
        });
        let picture_file = use_hook({
            let item = items.first().filter(|_| items.len() == 1).cloned();
            // Shared with each render's image, not copied: a photo takes many megabytes.
            move || item.as_ref().and_then(picture_bytes).map(Bytes::from)
        });
        let dimensions = use_hook({
            let picture = picture_file.clone();
            move || picture.and_then(|bytes| bk::symbol::pixel_size(&bytes))
        });
        let expanded = use_app_storage("preview_info_expanded", false);
        let choices = preview_options::use_choices();
        let tokens = use_state({
            let paths = paths.clone();
            move || tags::common(&paths)
        });
        use_side_effect({
            let paths = paths.clone();
            // What the field showed, not what the items carry now: a tag added elsewhere meanwhile stays.
            let mut shown = tokens.peek().clone();
            move || {
                let chosen = tokens.read().clone();
                let before = std::mem::replace(&mut shown, chosen.clone());
                if chosen != before {
                    let saved: Vec<PathBuf> = paths
                        .iter()
                        .filter(|path| {
                            let own = tags::merged(&tags::tags(path), &before, &chosen);
                            tags::set_tags(path, &own).is_ok()
                        })
                        .cloned()
                        .collect();
                    icons::restyle(&saved);
                }
            }
        });
        let (counted, opened, (content, more)) = match found.read().clone() {
            Some((bytes, opened, more)) => (Some(bytes), opened, more),
            None => (None, Vec::new(), (None, BTreeMap::new())),
        };
        let size = match counted {
            Some(bytes) => format::byte_count(bytes),
            None if items.iter().any(|item| item.is_dir) => tr!("no-size").to_string(),
            None => format::byte_count(items.iter().map(|item| item.size).sum()),
        };
        let kind = match &items[..] {
            // One kind per file, as the list and Get Info show it (L41).
            [item] => item.kind.clone(),
            _ => {
                let folders = items.iter().filter(|item| item.is_dir).count();
                let documents = items.len() - folders;
                [
                    (documents > 0).then(|| tr!("documents-count", count = documents)),
                    (folders > 0).then(|| tr!("folders-count", count = folders)),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(", ")
            }
        };
        // Finder writes «Calculando tamaño» under several items until their folders are counted.
        let second_line = match (&items[..], counted) {
            ([_, _, ..], None) if items.iter().any(|item| item.is_dir) => {
                tr!("calculating-size").to_string()
            }
            _ => tr!("kind-and-size", kind = kind, size = size).to_string(),
        };
        let name = match &items[..] {
            [item] => item.display.clone(),
            _ => tr!("items-count", count = items.len()).to_string(),
        };
        // Finder's picture box gives up 19 pt of every 40 pt the pane loses, down to 192 pt (measured at panes of
        // 298, 378, 438, 478, 518 and 578 pt).
        let picture = (self.viewport * 19.0 / 40.0 + 51.0).clamp(192.0, self.tallest);
        let image = match &items[..] {
            [item] => match &picture_file {
                // shortcut: a square frame centres square pictures only; size it from the picture's own
                // ratio when wide or tall pictures show it.
                Some(bytes) => Image::data(bytes.clone())
                    .frame(width.min(picture), width.min(picture))
                    .into_element(),
                None => text_preview(item, (width, picture))
                    .unwrap_or_else(|| view_image(item, width.min(picture), true).into_element()),
            },
            _ => stack(items, width.min(picture), true),
        };
        let created: Vec<SystemTime> = items
            .iter()
            .filter_map(|item| column_date(item, DATE_CREATED))
            .collect();
        let modified: Vec<SystemTime> = items.iter().filter_map(|item| item.modified).collect();
        let measure = |text: &str| bk::menu::measure_text(text, SUBHEADLINE.size as f32);
        let dates = |title: &'static str, times: Vec<SystemTime>| {
            let span = times.iter().min().zip(times.iter().max());
            let text = span.map(|(&first, &last)| match items.len() {
                1 => {
                    let room = width - measure(title) - INFO_GAP;
                    let medium = format::date_modified(first);
                    match measure(&medium) + FIELD_INSET <= room {
                        true => medium,
                        false => format::date_short(first),
                    }
                }
                _ => format::date_range(first, last),
            });
            (title, text)
        };
        // Finder shows the rows Show Preview Options leaves on; Show More adds the others that have a value.
        let choices = choices.read();
        let row = |field: &preview_options::Field| {
            let title = (field.title)();
            let row = match field.key {
                preview_options::CREATED => dates(title, created.clone()),
                preview_options::MODIFIED => dates(title, modified.clone()),
                preview_options::LAST_OPENED => dates(title, opened.clone()),
                preview_options::CONTENT_CREATED => dates(title, content.into_iter().collect()),
                preview_options::DIMENSIONS => (
                    title,
                    dimensions.map(|(across, down)| format!("{across} × {down}")),
                ),
                key => (title, more.get(key).cloned()),
            };
            (choices.shows(fields_kind, field.key), row)
        };
        let all: Vec<_> = preview_options::fields(fields_kind)
            .filter(|field| field.key != preview_options::TAGS)
            .map(row)
            .collect();
        let expandable = all.iter().any(|(on, (_, value))| !on && value.is_some());
        let open = expandable && *expanded.read();
        let rows = all
            .into_iter()
            .filter(|(on, _)| *on || open)
            .map(|(_, row)| row)
            .collect();
        let tags_shown = choices.shows(fields_kind, preview_options::TAGS);
        let toggle = expandable.then(|| {
            let mut expanded = expanded;
            Button::new(match open {
                true => tr!("preview-show-less"),
                false => tr!("preview-show-more"),
            })
            .style(|style| ButtonStyle {
                font: SUBHEADLINE,
                ..style.link()
            })
            .on_press(move |_| expanded.set(!open))
            .into_element()
        });
        let below = |top: f32, bottom: f32| Gaps::new(top, 0.0, bottom, 0.0);
        VStack::new()
            .width(Size::px(width + 2.0 * PREVIEW_INSET))
            .padding(Gaps::new(
                PREVIEW_INSET,
                PREVIEW_INSET,
                PREVIEW_FOOT,
                PREVIEW_INSET,
            ))
            .spacing(0.0)
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::px(picture))
                    .center()
                    .child(image),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::px(48.0))
                    .main_align(Alignment::End)
                    .padding(below(0.0, 2.0))
                    .child(
                        Text::new(name)
                            .font(TITLE_3)
                            .line_limit(2)
                            .text_overflow(TextOverflow::Ellipsis),
                    ),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::px(24.0))
                    .padding(below(2.0, 0.0))
                    .child(
                        Text::new(second_line)
                            .font(self.fonts.0)
                            .line_limit(1)
                            .foreground_style(ShapeStyle::Role(Role::SecondaryLabel)),
                    ),
            )
            .child(information(rows, toggle, self.fonts.1))
            .maybe_child(tags_shown.then(|| {
                rect()
                    .width(Size::fill())
                    .height(Size::px(32.0))
                    .main_align(Alignment::End)
                    .padding(below(0.0, 5.0))
                    .child(Text::new(tr!("tags")).font(self.fonts.1).bold(true))
            }))
            .maybe_child(tags_shown.then(|| {
                // Finder's tag field is a borderless strip in the content's colour,
                // its placeholder faint, at the strip's top and TAG_FIELD_INSET in.
                rect()
                    .width(Size::fill())
                    .height(Size::px(TAG_FIELD_HEIGHT))
                    .background_style(ShapeStyle::Role(Role::ContentBackground))
                    .child(
                        TokenField::new(tokens, tr!("info-add-tags"))
                            .width(Size::fill())
                            .style(|style| TokenFieldStyle {
                                height: TAG_FIELD_LINE,
                                padding_x: TAG_FIELD_INSET,
                                background: StateValue::new(ShapeStyle::Clear),
                                placeholder: StateValue::new(ShapeStyle::Role(Role::TertiaryLabel)),
                                border: None,
                                shadows: Vec::new(),
                                ..style
                            }),
                    )
            }))
    }
}

// A stack on the desktop: its first files fanned with the first in front or, once open, a plate with a down arrow. A
// click opens or closes it, ⌥ every stack; ⇧ and ⌘ only choose it, as any icon.
// shortcut: the fan is the preview pane's and the plate is drawn from Finder's description; measure both on a Mac.
fn stack_icon(
    item: &Item,
    open: bool,
    size: f32,
    previews: bool,
    on_action: &Callback<String, ()>,
) -> Element {
    let picture = match open {
        true => rect()
            .width(Size::px(size))
            .height(Size::px(size))
            .center()
            .corner_radius(size * 0.2)
            .background_style(ShapeStyle::Color(OPEN_STACK))
            .child(
                Image::system(Symbol::ChevronDown)
                    .size(size * 0.4)
                    .style(|style| ImageStyle {
                        foreground: StateValue::new(ShapeStyle::Color(DESKTOP_LABEL)),
                        ..style
                    }),
            )
            .into_element(),
        false => {
            let top: Vec<Item> = item.stack.iter().take(3).rev().cloned().collect();
            stack(&top, size, previews)
        }
    };
    let (on_action, path) = (on_action.clone(), item.path.to_string_lossy().into_owned());
    rect()
        .on_press(move |_| {
            let held = bk::platform::modifier_flags();
            if !held.intersects(Modifiers::SHIFT | Modifiers::CONTROL | Modifiers::META) {
                on_action.call(path.clone());
            }
        })
        .child(picture)
        .into_element()
}

const OPEN_STACK: Rgba = Rgba {
    r: 0.5,
    g: 0.5,
    b: 0.5,
    a: 0.6,
};

// Finder's picture of several items: the last three fanned, the newest upright in front (measured
// with three; the tilts are read from the capture).
fn stack(items: &[Item], side: f32, previews: bool) -> Element {
    const TILTS: [f32; 3] = [-6.0, 5.0, 0.0];
    let shown = &items[items.len().saturating_sub(TILTS.len())..];
    let tilts = &TILTS[TILTS.len() - shown.len()..];
    rect()
        .width(Size::px(side))
        .height(Size::px(side))
        .children(
            shown
                .iter()
                .zip(tilts)
                .enumerate()
                .map(|(depth, (item, &tilt))| {
                    rect()
                        .position(Position::new_absolute())
                        // A tilted picture would paint over the upright one; each takes its place in the stack.
                        .layer(Layer::Relative(depth as i16))
                        .width(Size::px(side))
                        .height(Size::px(side))
                        .center()
                        .rotate(tilt)
                        .child(view_image(item, side * STACKED, previews))
                        .into_element()
                }),
        )
        .into_element()
}

/// The extensions of the pictures Fushi reads itself (Skia's decoders).
pub const PICTURES: [&str; 6] = ["png", "jpg", "jpeg", "gif", "webp", "bmp"];

// Finder previews a picture itself, fitted to the box, not its thumbnail.
// shortcut: pictures are told by their extension; read the MIME type when one without it must preview.
// One on a share shows its thumbnail, made off the UI thread: the whole file is a download.
fn picture_bytes(item: &Item) -> Option<Vec<u8>> {
    if platform::on_share(&item.path) {
        return None;
    }
    let extension = item.path.extension()?.to_str()?.to_ascii_lowercase();
    PICTURES
        .contains(&extension.as_str())
        .then(|| crate::quick_look::picture_bytes(&item.path))
        .flatten()
        .filter(|bytes| {
            bk::symbol::pixel_size(bytes).is_some_and(|size| crate::quick_look::decodes(&size))
        })
}

// Finder previews a plain text file as its text in a framed dark box, in an 11 pt monospaced face.
// shortcut: plain text is guessed from the first 2 KB, and only that much shows, unscrolled; read the MIME type and
// add a scroller when longer files matter.
fn text_preview(item: &Item, (width, height): (f32, f32)) -> Option<Element> {
    if platform::on_share(&item.path) {
        return None;
    }
    let head = folder::head(&item.path, 2048).filter(|head| !head.is_empty())?;
    let text = match std::str::from_utf8(&head) {
        Ok(text) => text,
        Err(error) if error.error_len().is_none() => {
            std::str::from_utf8(&head[..error.valid_up_to()]).ok()?
        }
        Err(_) => return None,
    };
    // Markup, RTF and PDF start so; Finder renders those, so they keep their picture.
    if text.contains('\0') || text.starts_with(['<', '{', '%']) {
        return None;
    }
    let font = Font {
        size: 11,
        line_height: 14,
        line_pitch: 14,
        ..MONO
    };
    Some(
        rect()
            .width(Size::px(width))
            .height(Size::px(height))
            .padding(TEXT_FRAME)
            .corner_radius(TEXT_CORNER)
            .background_style(ShapeStyle::Role(Role::Outline))
            .child(
                rect()
                    .expanded()
                    .padding(Gaps::new(
                        TEXT_INSET.0,
                        TEXT_INSET.1,
                        TEXT_INSET.1,
                        TEXT_INSET.1,
                    ))
                    .corner_radius(TEXT_CORNER - TEXT_FRAME)
                    .overflow(Overflow::Clip)
                    .background_style(ShapeStyle::Role(Role::ContentBackground))
                    .child(Text::new(text.to_owned()).font(font)),
            )
            .into_element(),
    )
}

// «Información» with Show More at its right, then the rows with a value: each title on the left and its
// value on the right, wrapping as Finder's long color profile does, a hairline between rows.
fn information(
    rows: Vec<(&'static str, Option<String>)>,
    toggle: Option<Element>,
    title: Font,
) -> Element {
    let row = |title: &'static str, value: String| {
        HStack::new()
            .width(Size::fill())
            .min_height(Size::px(INFO_ROW_HEIGHT))
            .padding(Gaps::new(INFO_ROW_INSET, 0.0, INFO_ROW_INSET, 0.0))
            .spacing(INFO_GAP)
            .cross_align(Alignment::Center)
            .child(
                Text::new(title)
                    .font(SUBHEADLINE)
                    .line_limit(1)
                    .foreground_style(ShapeStyle::Role(Role::SecondaryLabel)),
            )
            .child(
                rect().width(Size::flex(1.0)).child(
                    Text::new(value)
                        .font(SUBHEADLINE)
                        .text_align(TextAlign::End)
                        .width(Size::fill()),
                ),
            )
            .into_element()
    };
    let shown = rows
        .into_iter()
        .filter_map(|(title, value)| value.map(|value| row(title, value)));
    let mut list = VStack::new()
        .width(Size::fill())
        .spacing(0.0)
        .cross_align(Alignment::Start)
        .child(
            HStack::new()
                .width(Size::fill())
                .height(Size::px(INFO_ROW_HEIGHT))
                .cross_align(Alignment::Center)
                .child(
                    rect()
                        .width(Size::flex(1.0))
                        .child(Text::new(tr!("preview-information")).font(title).bold(true)),
                )
                .maybe_child(toggle),
        );
    for (index, row) in shown.enumerate() {
        list = list.maybe_child((index > 0).then(Divider::new)).child(row);
    }
    list.into_element()
}

fn column_view(
    (browser_path, rows, chain, drawn): Browsing,
    (options, place, on_action): (Options, MenuPlace, Callback<String, ()>),
) -> Browser {
    let (prefix, drawn) = (chain_prefix(chain), drawn.clone());
    let browser = Browser::new(tr!("contents"), column_nodes(&drawn.0, options))
        .sizes_columns_to_fit(options.column_fits_names)
        .tab_selects(true)
        .style(move |style| OutlineViewStyle {
            column_width: BROWSER_COLUMN_WIDTH,
            row_height: BROWSER_ROW_HEIGHT + browser_growth(options),
            icon_size: BROWSER_ICON + browser_growth(options),
            spacing: BROWSER_LABEL_GAP,
            column_padding: BROWSER_BAND_PADDING,
            chevron_size: BROWSER_CHEVRON,
            font: Font {
                size: options.column_text_size as u32,
                ..style.font
            },
            ..style
        })
        .selection(browser_path)
        .multiple_selection(rows)
        .prefers_default_focus(true);
    if !options.column_preview {
        return browser;
    }
    // Several chosen items show the pane's summary of them, as Finder's preview column.
    browser.preview(move |paths: Vec<Vec<usize>>| {
        let chosen: Vec<Item> = paths
            .iter()
            .filter(|path| path.starts_with(&prefix))
            .filter_map(|path| drawn.item(path))
            .cloned()
            .collect();
        match chosen.is_empty() {
            true => rect().into_element(),
            false => ColumnPreview {
                items: chosen,
                place,
                on_action: on_action.clone(),
            }
            .into_element(),
        }
    })
}

// Finder's preview column: the preview, then the Quick Actions band at its foot, as the preview pane's. Between the
// window's bars the preview scrolls and its picture shrinks with the column, the band stays (VL6: at a 436 pt window
// the scroll area is 297 pt, the picture 191 pt, the band the column's last 70 pt).
// shortcut: Option does not turn Rotate Left into Rotate Right here, as it does in the pane.
#[derive(PartialEq)]
struct ColumnPreview {
    items: Vec<Item>,
    place: MenuPlace,
    on_action: Callback<String, ()>,
}

impl Component for ColumnPreview {
    fn render(&self) -> impl IntoElement {
        let choices = preview_options::use_choices();
        let band = choices.read().shows(
            preview_options::kind_of(&self.items),
            preview_options::QUICK_ACTIONS,
        );
        let insets = use_safe_area_insets();
        let mut viewport = use_state(|| f32::INFINITY);
        VStack::new()
            .expanded()
            .spacing(0.0)
            .content(Content::flex())
            // The scroll view pads its content below the toolbar itself; the band stands above the path bar.
            // shortcut: the scroll view also pads the content's end by the path bar, so it ends that much above the
            // band once scrolled down; give ScrollView a way to drop the bottom inset if that shows.
            .padding(Gaps::new(0.0, 0.0, insets.bottom, 0.0))
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::flex(1.0))
                    .on_sized(move |event: Event<SizedEventData>| {
                        viewport.set_if_modified(event.area.height() - insets.top);
                    })
                    .child(ScrollView::new().expanded().child(preview(
                        &self.items,
                        (PREVIEW_SIZE, COLUMN_PICTURE),
                        *viewport.read(),
                        COLUMN_FONTS,
                    ))),
            )
            .maybe_child(
                band.then(|| quick_actions(&self.items, self.place, self.on_action.clone(), false)),
            )
    }
}

/// Gallery's selection after `key`, as Finder's strip: ← and → step, ⇧ extends from the first chosen item, ⌥ and
/// Home/End go to the ends, and Tab/⇧Tab pick the next or previous item by name whatever the order shown.
fn gallery_step(
    key: NamedKey,
    held: Modifiers,
    chosen: &[usize],
    names: &[String],
) -> Option<Vec<usize>> {
    let last = names.len().checked_sub(1)?;
    let at = chosen.last().map(|&at| at.min(last));
    let to = match key {
        NamedKey::Home => 0,
        NamedKey::End => last,
        NamedKey::ArrowLeft if held.contains(Modifiers::ALT) => 0,
        NamedKey::ArrowRight if held.contains(Modifiers::ALT) => last,
        NamedKey::ArrowLeft => at.map_or(last, |at| at.saturating_sub(1)),
        NamedKey::ArrowRight => at.map_or(0, |at| (at + 1).min(last)),
        NamedKey::Tab => {
            let mut by_name: Vec<usize> = (0..names.len()).collect();
            by_name.sort_by(|a, b| folder::natural_order(&names[*a], &names[*b]));
            let place = at.and_then(|at| by_name.iter().position(|&index| index == at));
            let step = match (place, held.contains(Modifiers::SHIFT)) {
                (None, false) => 0,
                (None, true) => last,
                (Some(place), false) => (place + 1).min(last),
                (Some(place), true) => place.saturating_sub(1),
            };
            return Some(vec![by_name[step]]);
        }
        _ => return None,
    };
    let arrow = matches!(key, NamedKey::ArrowLeft | NamedKey::ArrowRight);
    match (chosen.first(), arrow && held.contains(Modifiers::SHIFT)) {
        (Some(&anchor), true) => Some(match anchor <= to {
            true => (anchor..=to).collect(),
            false => (to..=anchor).rev().collect(),
        }),
        _ => Some(vec![to]),
    }
}

// Thumbnails in sight before the strip has measured itself: wider than any screen.
const STRIP_FIRST_SIGHT: usize = 60;

/// The thumbnails of a strip of `count` to build when `(first, seen)` are in sight: a screen's worth either side.
/// shortcut: a chosen thumbnail out of that range is not built, so Quick Look zooms from no frame; the strip does not
/// scroll to the selection either, build it when it does.
fn strip_window(count: usize, (first, seen): (usize, usize)) -> std::ops::Range<usize> {
    first.saturating_sub(seen).min(count)..(first + 2 * seen).min(count)
}

fn gallery_view(
    (rows, items): (Rows, &Rc<Vec<Item>>),
    mut selection: State<Vec<usize>>,
    open: impl Fn(Vec<usize>) + 'static,
    (on_action, place, grouped): (Callback<String, ()>, MenuPlace, bool),
    selection_frame: Callback<Area, ()>,
    options: Options,
) -> impl IntoElement {
    let thumbnail = THUMBNAILS[options.thumbnail_size.min(THUMBNAILS.len() - 1)];
    let strip = thumbnail
        + 2.0 * THUMBNAIL_BACKING
        + GALLERY_FOOT
        + if options.gallery_filenames {
            FILENAME_BAND
        } else {
            0.0
        };
    let room = move |width: f32, height: f32| {
        let side = |length: f32| (length - 2.0 * GALLERY_INSET).max(thumbnail);
        (side(width), side(height))
    };
    // Drawn before its first layout, the preview's picture load was dropped by the redraw at the real size and never ended.
    let area = use_state(|| None::<(f32, f32)>);
    let preview = *area.read();
    let open = Rc::new(open);
    let selected = selection.read().clone();
    let chosen = selected.last().copied();
    // Finder's gallery, measured: the preview and a selected thumbnail open the selection's menu, another
    // thumbnail selects itself and opens its own, the empty area the folder's.
    // shortcut: no Open With here, which would ask for the apps on each render.
    let background = background_menu(
        (ViewMode::Gallery, grouped, false),
        !items.is_empty(),
        place,
    );
    let chosen_items: Vec<&Item> = selected
        .iter()
        .filter_map(|&index| items.get(index))
        .collect();
    let selection_menu = item_menu(&chosen_items, place, Vec::new());
    let gallery = use_a11y();
    // Only the thumbnails near sight are built; spacers of their width stand for the rest. A strip
    // of 5,000 laid out on every frame held the UI thread for a minute while its thumbnails arrived.
    let pitch = match options.gallery_filenames {
        true => FILENAME_PITCH,
        false => thumbnail + THUMBNAIL_GAP,
    };
    let mut sight = use_state(|| (0, STRIP_FIRST_SIGHT));
    let shown = strip_window(items.len(), *sight.read());
    let spacer = |count: usize| {
        (count > 0).then(|| {
            rect()
                .width(Size::px(
                    count as f32 * pitch - (THUMBNAIL_GAP - 2.0 * THUMBNAIL_BACKING),
                ))
                .into_element()
        })
    };
    let (leading, trailing) = (spacer(shown.start), spacer(items.len() - shown.end));
    let thumbnails = items
        .iter()
        .enumerate()
        .skip(shown.start)
        .take(shown.len())
        .map(|(index, item)| {
            let open = open.clone();
            let menu = match selected.contains(&index) {
                true => selection_menu.clone(),
                false => item_menu(&[item], place, Vec::new()),
            };
            let cell = rect()
                .width(Size::px(thumbnail + 2.0 * THUMBNAIL_BACKING))
                .height(Size::px(thumbnail + 2.0 * THUMBNAIL_BACKING))
                .center()
                .corner_radius(THUMBNAIL_BACKING * 2.0)
                // Finder's backing is the tertiary label's ink: 565656 over the dark content, bdbdbd over the light.
                .maybe(chosen == Some(index), |thumbnail| {
                    thumbnail.background_style(ShapeStyle::Role(Role::TertiaryLabel))
                })
                .map(
                    (chosen == Some(index)).then(|| selection_frame.clone()),
                    |thumbnail, frame| {
                        thumbnail
                            .on_sized(move |event: Event<SizedEventData>| frame.call(event.area))
                    },
                )
                // A list item, as Finder's thumbnails: a screen reader's press or AXSelected selects it alone.
                .a11y_role(AccessibilityRole::ListItem)
                .a11y_alt(item.display.clone())
                .a11y_builder({
                    let shown = selected.contains(&index);
                    move |node| {
                        node.set_selected(shown);
                        node.add_action(AccessibilityAction::Click);
                    }
                })
                .on_accessibility_action(move |event: Event<AccessibilityActionEventData>| {
                    if event.action == AccessibilityAction::Click {
                        selection.set(vec![index]);
                    }
                })
                .on_mouse_down(move |event: Event<MouseEventData>| {
                    // A press on a thumbnail gives the gallery the keyboard back, as a tile press does in the other views.
                    gallery.request_focus();
                    let keeps = event.button == Some(MouseButton::Right)
                        && selection.peek().contains(&index);
                    if !keeps {
                        let chosen =
                            select(&selection.peek(), index, bk::platform::modifier_flags());
                        selection.set(chosen);
                    }
                    if EventsCombos::<()>::pressed(event.global_location).is_double() {
                        open(vec![index]);
                    }
                })
                .context_menu(menu, on_action.clone())
                .child(gallery_image(item, thumbnail, options.gallery_icon_preview));
            match options.gallery_filenames {
                true => VStack::new()
                    .spacing(2.0)
                    .width(Size::px(
                        FILENAME_PITCH - (THUMBNAIL_GAP - 2.0 * THUMBNAIL_BACKING),
                    ))
                    .cross_align(Alignment::Center)
                    .child(cell)
                    .child(
                        Text::new(item.display.clone())
                            .font(SUBHEADLINE)
                            .line_limit(2)
                            .text_overflow(TextOverflow::Ellipsis),
                    )
                    .into_element(),
                false => cell.into_element(),
            }
        });
    let step_open = open.clone();
    let (drag, strip_drag) = (use_drag_source(), use_drag_source());
    let names: Vec<String> = items.iter().map(|item| item.display.clone()).collect();
    let mut typed = use_state(|| (String::new(), std::time::Instant::now()));
    VStack::new()
        .expanded()
        .context_menu(background, on_action.clone())
        .a11y_id(gallery)
        .a11y_focusable(true)
        .a11y_auto_focus(true)
        // ← and → step through the strip; ⌘↓ opens, as Finder's gallery.
        .on_key_down(move |event: Event<KeyboardEventData>| {
            let command = event
                .modifiers
                .intersects(Modifiers::META | Modifiers::CONTROL);
            let at = selection.peek().last().copied();
            match (&event.key, at) {
                (Key::Named(NamedKey::ArrowDown), Some(at)) if command => step_open(vec![at]),
                (Key::Named(key), _) if !command => {
                    // Tab picks the next name and the focus stays, as in the kit's views.
                    if *key == NamedKey::Tab {
                        event.prevent_default();
                    }
                    let chosen = selection.peek().clone();
                    if let Some(next) = gallery_step(*key, event.modifiers, &chosen, &names) {
                        selection.set(next);
                    }
                }
                // Typed letters pick an item, as in the other views.
                (Key::Character(letters), _)
                    if !event
                        .modifiers
                        .intersects(Modifiers::META | Modifiers::CONTROL | Modifiers::ALT) =>
                {
                    let mut state = typed.peek().clone();
                    if let Some(found) = type_select_prefix(&mut state, letters)
                        .and_then(|prefix| type_select(names.iter().map(String::as_str), &prefix))
                    {
                        selection.set(vec![found]);
                    }
                    typed.set(state);
                }
                _ => {}
            }
        })
        .child(
            rect()
                .width(Size::fill())
                .height(Size::flex(1.0))
                .padding(GALLERY_INSET)
                .center()
                .on_sized(move |event: Event<SizedEventData>| {
                    let mut area = area;
                    area.set_if_modified(Some(room(event.area.width(), event.area.height())));
                })
                .maybe_child(preview.zip(chosen.and_then(|index| items.get(index))).map(
                    |(preview, item)| {
                        // The big preview drags the selection, as a tile does in the other views.
                        // Freya keeps one pointer-down handler per element, and the menu's is one: it sits on the image
                        // inside, so it does not replace the drag's (L56).
                        drag.attach(
                            rect().child(
                                rect()
                                    .context_menu(selection_menu.clone(), on_action.clone())
                                    .child(gallery_preview(
                                        item,
                                        preview,
                                        options.gallery_icon_preview,
                                    )),
                            ),
                            move || files_at(&rows.items.peek(), &selection.peek()),
                        )
                    },
                )),
        )
        .child({
            // A thumbnail drags the selection its press made, as a tile does in the other views; the strip holds the
            // drag's own source, so a thumbnail's menu and its press keep theirs (L56).
            ScrollView::new()
                .direction(Direction::Horizontal)
                .width(Size::fill())
                .height(Size::px(strip))
                .on_scroll_geometry_change(move |geometry: ScrollGeometry| {
                    let first = (geometry.content_offset.0.abs() / pitch) as usize;
                    let count = (geometry.container_size.0 / pitch).ceil() as usize + 1;
                    sight.set_if_modified((first, count));
                })
                .child(
                    strip_drag.attach(
                        rect().child(
                            HStack::new()
                                .spacing(THUMBNAIL_GAP - 2.0 * THUMBNAIL_BACKING)
                                .padding(THUMBNAIL_BACKING)
                                .children(leading.into_iter().chain(thumbnails).chain(trailing)),
                        ),
                        move || files_at(&rows.items.peek(), &selection.peek()),
                    ),
                )
        })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_gallery_strip_builds_what_is_near_sight() {
        assert_eq!(strip_window(5000, (100, 10)), 90..120);
        assert_eq!(strip_window(5000, (0, 60)), 0..120);
        assert_eq!(strip_window(20, (0, 60)), 0..20);
        assert_eq!(strip_window(0, (0, 60)), 0..0);
    }

    #[test]
    fn set_desktop_picture_takes_one_picture_only() {
        let (photo, note) = (Path::new("/p/Foto.JPG"), Path::new("/p/nota.txt"));
        assert_eq!(desktop_picture(&[photo]), Some(photo.to_path_buf()));
        assert_eq!(desktop_picture(&[note]), None);
        assert_eq!(desktop_picture(&[photo, photo]), None);
        assert_eq!(desktop_picture(&[Path::new("/p/sin-extension")]), None);
    }

    use super::*;
    use crate::folder::ItemData;
    use std::path::PathBuf;
    use std::time::{Duration, SystemTime};

    #[test]
    fn a_path_leaves_the_chain_at_its_first_other_row_and_goes_on_inside_it() {
        let prefix = [1, 2, 3];
        assert_eq!(chain_exit(&[1, 2], &prefix), Some((1, 2, &[][..])));
        assert_eq!(chain_exit(&[1, 2, 5], &prefix), Some((2, 5, &[][..])));
        assert_eq!(
            chain_exit(&[1, 2, 5, 4, 0], &prefix),
            Some((2, 5, &[4, 0][..]))
        );
        assert_eq!(chain_exit(&[1, 2, 3, 4], &prefix), None);
        assert_eq!(chain_exit(&[], &prefix), None);
    }

    #[test]
    fn only_a_fresh_listing_that_changed_wakes_the_views() {
        let cached = || Cached {
            items: Vec::new(),
            fresh: true,
            sorted: None,
            used: Instant::now(),
        };
        let mut listings = HashMap::from([
            ((PathBuf::from("/a"), false), cached()),
            ((PathBuf::from("/b"), false), cached()),
        ]);
        assert!(!mark_stale(&mut listings, |folder| folder == Path::new("/c")));
        assert!(mark_stale(&mut listings, |folder| folder == Path::new("/a")));
        assert!(!listings[&(PathBuf::from("/a"), false)].fresh);
        assert!(listings[&(PathBuf::from("/b"), false)].fresh);
        assert!(!mark_stale(&mut listings, |folder| folder == Path::new("/a")));
    }

    fn item(name: &str, is_dir: bool, size: u64, age: u64) -> Item {
        Item::from(ItemData {
            name: name.to_owned(),
            display: name.to_owned(),
            path: PathBuf::from(name),
            is_dir,
            size,
            modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000 - age)),
            created: None,
            tags: Vec::new(),
            kind: String::new(),
            stack: Vec::new(),
        })
    }

    fn names(items: &[Item]) -> Vec<&str> {
        items.iter().map(|item| item.name.as_str()).collect()
    }

    #[test]
    fn a_folder_saved_before_finders_column_order_keeps_its_size_sort() {
        let old: FolderView = serde_json::from_str(
            r#"{"mode":"List","sort":[2,false],"icon_size":64.0,"grouped":false}"#,
        )
        .unwrap();
        assert_eq!(old.sort_order().map(|order| order.column), Some(SIZE));
        let by_created = SortOrder {
            column: DATE_CREATED,
            ascending: true,
        };
        let new = FolderView::new(ViewMode::List, (Some(by_created), None), 64.0, false, false);
        let saved: FolderView =
            serde_json::from_str(&serde_json::to_string(&new).unwrap()).unwrap();
        assert_eq!(saved.sort_order(), Some(by_created));
    }

    #[test]
    fn clean_up_by_lays_the_items_out_once_in_that_order() {
        let items = [
            item("a", false, 1, 1),
            item("b", false, 3, 1),
            item("c", false, 2, 1),
        ];
        let arranged = clean_up_by(CLEAN_UP_BY_SIZE.id, &items, 2);
        let cell = |name: &str| arranged[name];
        assert_eq!(
            (cell("b"), cell("c"), cell("a")),
            ((0.0, 0.0), (1.0, 0.0), (0.0, 1.0))
        );
        assert!(is_clean_up_by(CLEAN_UP_BY_NAME.id) && !is_clean_up_by(SORT_BY_NAME.id));
    }

    #[test]
    fn clean_up_needs_every_items_position() {
        let items = [item("a", false, 1, 1), item("b", false, 1, 1)];
        let overlapping = Positions::from([("a".into(), (1.0, 0.0)), ("b".into(), (1.2, 0.1))]);
        let pitch = (112.0, 112.0);
        let cleaned = clean_up(&items, &overlapping, &[0, 1], pitch).unwrap();
        assert_eq!((cleaned["a"], cleaned["b"]), ((1.0, 0.0), (2.0, 0.0)));
        // Clean Up Selection moves only the selected item.
        let selected = clean_up(&items, &overlapping, &[0], pitch).unwrap();
        assert_eq!((selected["a"], selected["b"]), ((0.0, 0.0), (1.2, 0.1)));
        let missing = Positions::from([("a".into(), (1.0, 0.0))]);
        assert_eq!(clean_up(&items, &missing, &[0, 1], pitch), None);
    }

    #[test]
    fn column_chain_lists_each_folder_above_with_the_one_below_chosen() {
        let root = std::env::temp_dir().join(format!("fushi-chain-{}", std::process::id()));
        let folder = root.join("b").join("c");
        fs::create_dir_all(&folder).unwrap();
        fs::create_dir(root.join("a")).unwrap();
        let listing = (None, false);
        prime(&folder.ancestors().skip(1).collect::<Vec<_>>());
        let chain = column_chain(&folder, listing);
        let [.., (above_b, b), (above_c, c)] = &chain[..] else {
            panic!("no folders above");
        };
        assert_eq!(above_b[*b].path, root.join("b"));
        assert_eq!(
            (above_c.len(), above_c[*c].path.clone()),
            (1, folder.clone())
        );
        // The chain ends at the volume's root: its first folder's own parent is on another volume, or none.
        assert_eq!(chain_prefix(&chain).len(), chain.len());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn gallery_keys_step_extend_jump_and_tab_by_name() {
        let names: Vec<String> = ["c", "a", "b"].map(String::from).to_vec();
        let none = Modifiers::empty();
        assert_eq!(
            gallery_step(NamedKey::ArrowRight, none, &[0], &names),
            Some(vec![1])
        );
        assert_eq!(
            gallery_step(NamedKey::ArrowLeft, none, &[0], &names),
            Some(vec![0])
        );
        assert_eq!(
            gallery_step(NamedKey::ArrowRight, Modifiers::SHIFT, &[0, 1], &names),
            Some(vec![0, 1, 2])
        );
        assert_eq!(
            gallery_step(NamedKey::ArrowRight, Modifiers::ALT, &[0], &names),
            Some(vec![2])
        );
        assert_eq!(
            gallery_step(NamedKey::Home, none, &[2], &names),
            Some(vec![0])
        );
        assert_eq!(
            gallery_step(NamedKey::End, none, &[0], &names),
            Some(vec![2])
        );
        // By name: a (1), b (2), c (0).
        assert_eq!(
            gallery_step(NamedKey::Tab, none, &[1], &names),
            Some(vec![2])
        );
        assert_eq!(
            gallery_step(NamedKey::Tab, Modifiers::SHIFT, &[1], &names),
            Some(vec![1])
        );
        assert_eq!(
            gallery_step(NamedKey::Tab, none, &[0], &names),
            Some(vec![0])
        );
        assert_eq!(gallery_step(NamedKey::Enter, none, &[0], &names), None);
    }

    #[test]
    fn a_node_path_resolves_through_the_folders_above_the_window() {
        let root = std::env::temp_dir().join(format!("fushi-node-path-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a/inner")).unwrap();
        std::fs::create_dir_all(root.join("b/deep")).unwrap();
        std::fs::write(root.join("a/file.txt"), "x").unwrap();
        std::fs::write(root.join("a/inner/deep.txt"), "x").unwrap();
        let listing: Listing = (None, false);
        prime(&[
            &root,
            &root.join("a"),
            &root.join("a/inner"),
            &root.join("b"),
        ]);
        let level = listed(&root, listing);
        let at =
            |items: &[Item], name: &str| items.iter().position(|item| item.name == name).unwrap();
        let (a, b) = (at(&level, "a"), at(&level, "b"));
        let chain = vec![(Rc::new(level), a)];
        let items = Rc::new(listed(&root.join("a"), listing));
        let (file, inner) = (at(&items, "file.txt"), at(&items, "inner"));
        let drawn = Drawn::along(&items, &[inner], listing, &Drawn::default());
        // A file that lands before the others leaves each row drawn with its own item until the columns are drawn anew.
        std::fs::write(root.join("a/inner/a"), "x").unwrap();
        prime(&[&root.join("a/inner")]);
        let again = Drawn::along(&items, &[inner], listing, &drawn);
        assert_eq!(again, drawn);
        let drawn = drawn.under(&chain);
        let name = |path: &[usize]| drawn.item(path).map(|item| item.name.clone());
        assert_eq!(name(&[a]).as_deref(), Some("a"));
        assert_eq!(name(&[a, file]).as_deref(), Some("file.txt"));
        assert_eq!(name(&[a, inner, 0]).as_deref(), Some("deep.txt"));
        assert_eq!(name(&[b]).as_deref(), Some("b"));
        // No column shows what is in it.
        assert_eq!(name(&[b, 0]), None);
        assert_eq!(column_root(&chain), Some(root.clone()));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_option_click_opens_nested_folders_but_not_through_links() {
        let root = std::env::temp_dir().join(format!("fushi-nested-{}", std::process::id()));
        fs::create_dir_all(root.join("a/b")).unwrap();
        std::os::unix::fs::symlink(&root, root.join("a/loop")).unwrap();
        let nested = nested_folders(&root, false);
        assert_eq!(nested, vec![root.join("a"), root.join("a/b")]);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn column_view_acts_in_the_column_its_menu_opened_in() {
        let root = std::env::temp_dir().join(format!("fushi-columns-{}", std::process::id()));
        let (folder, file) = (root.join("a"), root.join("a").join("f.txt"));
        fs::create_dir_all(folder.join("b")).unwrap();
        fs::write(&file, "x").unwrap();
        let listing = (None, false);
        prime(&[&root, &folder]);
        let list = || Rc::new(listed(&root, listing));
        let items = list();
        let row = listed(&folder, listing)
            .iter()
            .position(|item| item.path == file)
            .unwrap();
        // The first column is the window's own; a folder's empty space acts in it; deeper items beside them.
        let choice = |path: &[usize], rows: &[usize]| {
            let drawn = Drawn::along(&items, path, listing, &Drawn::default());
            column_choice(&drawn, path, rows)
        };
        assert_eq!(column_target(&choice(&[0], &[]), false), None);
        assert_eq!(
            column_target(&choice(&[0], &[]), true),
            Some((folder.clone(), Vec::new()))
        );
        assert_eq!(
            column_target(&choice(&[0, row], &[]), false),
            Some((folder.clone(), vec![file.clone()]))
        );
        let both = choice(&[0, row], &[1 - row, row]);
        assert_eq!(
            column_target(&both, false),
            Some((folder.clone(), vec![folder.join("b"), file]))
        );
        // A new item listed before them, in the window's column or in theirs, keeps the same items chosen.
        fs::create_dir(root.join("0")).unwrap();
        fs::create_dir(folder.join("0")).unwrap();
        prime(&[&root, &folder]);
        let (_, again) = column_rows(&list(), &both, listing);
        assert_eq!(again, (vec![1, row + 1], vec![2 - row, row + 1]));
        // Without the row that led them the others stay chosen; without their folder, nothing.
        fs::remove_file(folder.join("f.txt")).unwrap();
        prime(&[&folder]);
        let (_, again) = column_rows(&list(), &both, listing);
        assert_eq!(again, (vec![1, 1], vec![1]));
        let (_, gone) = column_rows(&Rc::default(), &both, listing);
        assert_eq!(gone, (Vec::new(), Vec::new()));
        fs::remove_dir_all(&root).unwrap();
    }

    // Lists `folders` into the pool's cache now, as their listings would land.
    fn prime(folders: &[&Path]) {
        for folder in folders {
            let items = folder::list(folder, false).unwrap();
            let cached = Cached {
                items,
                fresh: true,
                sorted: None,
                used: Instant::now(),
            };
            lock(&LISTINGS).insert((folder.to_path_buf(), false), cached);
        }
    }

    fn place(abilities: Abilities) -> MenuPlace {
        MenuPlace {
            abilities,
            pasteable: 0,
            sort: None,
            snaps: false,
            preview: false,
            desktop: false,
            stacks: None,
        }
    }

    // Whether the action `id` in `menu`, submenus and palettes included, is enabled; None when absent.
    fn enabled(menu: &[MenuItem], id: &str) -> Option<bool> {
        menu.iter().find_map(|item| match item {
            MenuItem::Action {
                id: found, enabled, ..
            } if found == id => Some(*enabled),
            MenuItem::Submenu { items, .. } | MenuItem::Palette { items } => enabled(items, id),
            _ => None,
        })
    }

    #[test]
    fn the_trash_puts_back_and_deletes_for_good_and_changes_nothing() {
        let file = item("nota.txt", false, 1, 1);
        let menu = item_menu(&[&file], place(Abilities::TRASH), Vec::new());
        for id in [
            MOVE_TO_TRASH.id,
            DELETE_IMMEDIATELY.id,
            EMPTY_TRASH.id,
            GET_INFO.id,
        ] {
            assert_eq!(enabled(&menu, id), Some(true), "{id}");
        }
        let edits = [
            RENAME.id,
            COMPRESS.id,
            DUPLICATE.id,
            MAKE_ALIAS.id,
            EDIT_TAGS.id,
        ];
        for id in edits.into_iter().chain([crate::menus::TAG_DOTS[0]]) {
            assert_eq!(enabled(&menu, id), Some(false), "{id}");
        }
    }

    #[test]
    fn the_preview_adds_its_options_and_share_is_off_in_the_trash() {
        let file = item("nota.txt", false, 1, 1);
        let shown = MenuPlace {
            preview: true,
            ..place(Abilities::FOLDER)
        };
        let menu = item_menu(&[&file], shown, Vec::new());
        assert_eq!(enabled(&menu, SHOW_PREVIEW_OPTIONS.id), Some(true));
        assert_eq!(enabled(&menu, SHARE.id), Some(true));
        let background = background_menu((ViewMode::List, false, false), true, shown);
        assert_eq!(enabled(&background, SHOW_PREVIEW_OPTIONS.id), Some(true));
        let hidden = item_menu(&[&file], place(Abilities::FOLDER), Vec::new());
        assert_eq!(enabled(&hidden, SHOW_PREVIEW_OPTIONS.id), None);
        let trashed = item_menu(&[&file], place(Abilities::TRASH), Vec::new());
        assert_eq!(enabled(&trashed, SHARE.id), Some(false));
    }

    #[test]
    fn a_folder_moves_to_the_trash_and_a_place_without_one_deletes_for_good() {
        let file = item("nota.txt", false, 1, 1);
        let folder = item_menu(&[&file], place(Abilities::FOLDER), Vec::new());
        assert_eq!(enabled(&folder, MOVE_TO_TRASH.id), Some(true));
        assert_eq!(enabled(&folder, DELETE_IMMEDIATELY.id), None);
        assert_eq!(enabled(&folder, RENAME.id), Some(true));
        let no_trash = Abilities {
            trash: false,
            ..Abilities::FOLDER
        };
        let shared = item_menu(&[&file], place(no_trash), Vec::new());
        assert_eq!(enabled(&shared, MOVE_TO_TRASH.id), None);
        assert_eq!(enabled(&shared, DELETE_IMMEDIATELY.id), Some(true));
        // Several items start with New Folder with Selection.
        let other = item("otra.txt", false, 1, 1);
        let several = item_menu(&[&file, &other], place(Abilities::FOLDER), Vec::new());
        assert_eq!(enabled(&several, NEW_FOLDER_WITH_SELECTION.id), Some(true));
        // Recents and a tag are no folder: nothing new lands there, and their items still change.
        let listed = Abilities {
            folder: false,
            ..Abilities::FOLDER
        };
        let recents = item_menu(&[&file, &other], place(listed), Vec::new());
        assert_eq!(enabled(&recents, NEW_FOLDER_WITH_SELECTION.id), Some(false));
        assert_eq!(enabled(&recents, COMPRESS.id), Some(false));
        assert_eq!(enabled(&recents, RENAME.id), Some(true));
        let background = background_menu((ViewMode::List, false, false), true, place(listed));
        assert_eq!(enabled(&background, NEW_FOLDER.id), Some(false));
    }

    #[test]
    fn the_background_pastes_where_it_can_write_and_empties_the_trash() {
        let pasting = MenuPlace {
            pasteable: 2,
            ..place(Abilities::FOLDER)
        };
        let folder = background_menu((ViewMode::Icons, false, true), true, pasting);
        assert_eq!(enabled(&folder, PASTE.id), Some(true));
        assert_eq!(enabled(&folder, CLEAN_UP.id), Some(true));
        let in_trash = MenuPlace {
            pasteable: 2,
            ..place(Abilities::TRASH)
        };
        let trash = background_menu((ViewMode::List, false, false), true, in_trash);
        assert_eq!(enabled(&trash, PASTE.id), None);
        assert_eq!(enabled(&trash, NEW_FOLDER.id), Some(false));
        assert_eq!(enabled(&trash, EMPTY_TRASH.id), Some(true));
        assert_eq!(enabled(&trash, CLEAN_UP.id), None);
        let shortcut = |item: &MenuItem| {
            matches!(
                item,
                MenuItem::Action {
                    shortcut: Some(_),
                    ..
                }
            )
        };
        assert!(
            !folder.iter().any(shortcut),
            "context menus show no shortcuts"
        );
    }

    #[test]
    fn tags_sort_and_group_by_the_first_tag_with_untagged_items_last() {
        let tagged = |name: &str, tags: &[&str]| {
            Item::from(ItemData {
                tags: tags.iter().map(|tag| tag.to_string()).collect(),
                ..(*item(name, false, 1, 1)).clone()
            })
        };
        // Finder's order for these tags and files, measured on macOS 27.2 (preview-pane.md's lab, icon-view.md).
        let listed = vec![
            tagged("a.txt", &["Rojo"]),
            tagged("b.txt", &["Azul"]),
            tagged("c.txt", &["Verde"]),
            tagged("d.txt", &["Amarillo"]),
            tagged("e.txt", &[]),
            tagged("f.txt", &["Azul", "Rojo"]),
            tagged("g.txt", &["Rojo", "Azul"]),
            tagged("h.txt", &[]),
        ];
        let finders = [
            "d.txt", "b.txt", "f.txt", "a.txt", "g.txt", "c.txt", "e.txt", "h.txt",
        ];
        let mut sorted = listed.clone();
        sort(&mut sorted, sort_for(SORT_BY_TAGS.id));
        assert_eq!(names(&sorted), finders);
        let mut grouped = listed;
        grouped.sort_by_key(tag_group);
        assert_eq!(names(&grouped), finders);
        assert_eq!(group_title(GroupBy::Tags, &grouped[0]), "Amarillo");
        assert_eq!(
            group_title(GroupBy::Tags, &grouped[7]),
            tr!("group-no-tags").to_string()
        );
    }

    #[test]
    fn kind_group_follows_finders_groups() {
        assert_eq!(kind_group(&item("Fotos", true, 0, 1)), 0);
        assert_eq!(kind_group(&item("Safari.app", true, 0, 1)), 1);
        assert_eq!(kind_group(&item("nota.txt", false, 1, 1)), 2);
        assert_eq!(kind_group(&item("foto.PNG", false, 1, 1)), 3);
        assert_eq!(kind_group(&item("clip.mov", false, 1, 1)), 4);
        assert_eq!(kind_group(&item("tema.mp3", false, 1, 1)), 5);
        assert_eq!(kind_group(&item("documento.pdf", false, 1, 1)), 6);
        assert_eq!(kind_group(&item("script.sh", false, 1, 1)), 7);
        assert_eq!(kind_group(&item("archivo.zip", false, 1, 1)), 8);
        let folder = std::env::temp_dir().join(format!("fushi-kind-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        // An extensionless text file is text only where its content is read: Linux, in `platform::linux`'s tests.
        let path = folder.join("grande.bin");
        fs::write(&path, [0u8, 1, 2, 255]).unwrap();
        let file = Item::from(ItemData {
            path,
            ..(*item("grande.bin", false, 1, 1)).clone()
        });
        assert_eq!(kind_group(&file), 8);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn disclosure_rows_give_each_item_its_depth_and_folder_state() {
        let at = |item: Item, path: &str| {
            Item::from(ItemData {
                path: PathBuf::from(path),
                ..(*item).clone()
            })
        };
        let nested = at(item("a/b", true, 0, 1), "/top/a/b");
        let top = at(item("a", true, 0, 1), "/top/a");
        let file = at(item("c", false, 1, 1), "/top/c");
        let open = HashSet::from([PathBuf::from("/top/a")]);
        let rows = disclosure_rows(&[top, nested, file], Path::new("/top"), &open);
        let shape: Vec<(usize, Option<bool>)> =
            rows.iter().map(|row| (row.level, row.expanded)).collect();
        assert_eq!(shape, [(0, Some(true)), (1, Some(false)), (0, None)]);
        let scattered = at(item("x", false, 0, 1), "/nix/store/app/share/x.desktop");
        let virtual_place = disclosure_rows(&[scattered], Path::new(""), &open);
        assert_eq!(virtual_place[0].level, 0);
    }

    #[test]
    fn a_folder_without_a_view_opens_in_the_nearest_one_above_that_browses_in() {
        let local = |path: &str| Location::Local(PathBuf::from(path));
        let mut browsing = FolderView::new(ViewMode::List, (None, None), 64.0, false, false);
        browsing.options.browses_in = true;
        let own = FolderView::new(ViewMode::Gallery, (None, None), 64.0, false, false);
        let plain = FolderView::new(ViewMode::Columns, (None, None), 64.0, false, false);
        let views = BTreeMap::from([
            (local("/a"), browsing),
            (local("/a/own"), own),
            (local("/b"), plain),
        ]);
        assert_eq!(stored_view(&views, &local("/a/x/y")), Some(browsing));
        assert_eq!(stored_view(&views, &local("/a/own/z")), None);
        assert_eq!(stored_view(&views, &local("/a/own")), Some(own));
        assert_eq!(stored_view(&views, &local("/b/c")), None);
    }

    #[test]
    fn folders_sort_by_their_totals_once_known_and_as_dashes_until_then() {
        let mut items = vec![
            item("big", true, 0, 1),
            item("file", false, 50, 1),
            item("unknown", true, 0, 1),
        ];
        let by_size = Some(SortOrder {
            column: SIZE,
            ascending: true,
        });
        let sizes = HashMap::from([(PathBuf::from("big"), 900)]);
        sort_by_folder_sizes(&mut items, by_size, &sizes);
        assert_eq!(names(&items), ["unknown", "file", "big"]);
    }

    #[test]
    fn sort_orders_by_date_and_size_and_reverses_when_descending() {
        let mut items = vec![
            item("a", false, 30, 1),
            item("b", true, 0, 3),
            item("c", false, 10, 2),
        ];
        sort(
            &mut items,
            Some(SortOrder {
                column: DATE_MODIFIED,
                ascending: true,
            }),
        );
        assert_eq!(names(&items), ["b", "c", "a"]);
        sort(
            &mut items,
            Some(SortOrder {
                column: SIZE,
                ascending: false,
            }),
        );
        assert_eq!(names(&items), ["a", "c", "b"]);
        let mut folders = vec![
            item("x", true, 0, 1),
            item("y", true, 0, 2),
            item("z", false, 5, 3),
        ];
        sort(
            &mut folders,
            Some(SortOrder {
                column: SIZE,
                ascending: false,
            }),
        );
        assert_eq!(names(&folders), ["z", "x", "y"]);
    }

    #[test]
    fn every_sort_menu_action_sorts_and_the_dates_descend() {
        for action in crate::menus::SORT_ATTRIBUTES {
            assert!(sort_for(action.id).is_some());
        }
        for (action, order) in SORT_MENU {
            assert_eq!(sort_for(action.id), Some(order));
            if matches!(
                order.column,
                DATE_MODIFIED | DATE_CREATED | DATE_LAST_OPENED | DATE_ADDED
            ) {
                assert!(!order.ascending && descending_first(order.column));
            }
        }
    }

    #[test]
    fn date_sorts_put_the_newest_first_and_unknown_dates_last() {
        let made = |name: &str, created: Option<SystemTime>| {
            Item::from(ItemData {
                name: name.to_owned(),
                display: name.to_owned(),
                path: PathBuf::from(format!("/fushi-does-not-exist/{name}")),
                is_dir: false,
                size: 0,
                modified: Some(SystemTime::UNIX_EPOCH),
                created,
                tags: Vec::new(),
                kind: String::new(),
                stack: Vec::new(),
            })
        };
        let day = |days: u64| SystemTime::UNIX_EPOCH + Duration::from_secs(days * 86_400);
        let mut items = vec![
            made("old", Some(day(1))),
            made("unknown", None),
            made("new", Some(day(3))),
        ];
        for ascending in [true, false] {
            sort(
                &mut items,
                Some(SortOrder {
                    column: DATE_CREATED,
                    ascending,
                }),
            );
            assert_eq!(names(&items)[2], "unknown");
            let expected: &[&str] = if ascending {
                &["old", "new", "unknown"]
            } else {
                &["new", "old", "unknown"]
            };
            assert_eq!(names(&items), expected);
        }
    }

    #[test]
    fn drop_operation_moves_within_a_volume_copies_across_and_follows_the_modifiers() {
        use DropOperation::*;
        let none = Modifiers::empty();
        assert_eq!(drop_operation(none, true), Move);
        assert_eq!(drop_operation(none, false), Copy);
        assert_eq!(drop_operation(Modifiers::ALT, true), Copy);
        assert_eq!(drop_operation(Modifiers::META, false), Move);
        assert_eq!(
            drop_operation(Modifiers::ALT | Modifiers::META, true),
            Alias
        );
    }
}
