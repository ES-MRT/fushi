//! View ▸ Show View Options (⌘J): Finder's View Options panel (docs/finder-behavior/view-options.md). One panel
//! follows the browser window that was active last; each control Fushi's views do not draw yet is disabled.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::SystemTime;

use bk::app::{Publisher, use_defaults, use_dismiss_window, use_menu_action, use_published};
use bk::choices::RadioGroup;
use bk::color_picker::ColorPicker;
use bk::main_menu::{use_menu_enabled, use_menu_label};
use bk::platform::WindowControls;
use bk::prelude::*;
use bk::views::table::SortOrder;
use serde::{Deserialize, Serialize};
use torin::prelude::Position;

use crate::ID as APP;
use crate::bars::ICON_SIZES;
use crate::desktop::{STACK_KEYS, StackBy};
use crate::folder::Item;
use crate::format;
use crate::localize::tr;
use crate::menus::{SHOW_VIEW_OPTIONS, SNAP_TO_GRID, SORT_ATTRIBUTES, SORT_BY_NONE};
use crate::panels;
use crate::settings::Preferences;
use crate::views::{self, FolderView, GroupBy, ViewMode};

pub const ID: &str = "view-options";

/// The View Options a folder keeps beside its view, each view's own, as Finder keeps them in the folder's
/// `.DS_Store`; the defaults are Finder's (docs/finder-behavior/view-options.md).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    /// «Explorar con visualización como …»: folders below this one that keep no view open in this one.
    pub browses_in: bool,
    /// Icon view's «Espaciado de la cuadrícula», Finder's slider 1–100.
    pub grid_spacing: f32,
    pub icon_text_size: f32,
    pub icon_preview: bool,
    /// Icon view's «Posición de la etiqueta: Derecha».
    pub label_right: bool,
    /// Icon view's «Mostrar información».
    pub item_info: bool,
    /// Icon view's «Fondo»: `None` is «Predeterminado», else «Color» with this RGBA.
    pub background: Option<[u8; 4]>,
    pub list_large_icons: bool,
    pub list_text_size: f32,
    pub relative_dates: bool,
    /// List view's «Calcular todos los tamaños».
    pub calculate_sizes: bool,
    pub list_icon_preview: bool,
    /// List view's «Mostrar columnas»: bit `n` shows column `n` (`views::DATE_MODIFIED` …); Name always shows.
    pub list_columns: u16,
    /// List view's column order, left to right, by column index: the header's drag writes it.
    pub list_order: [u8; LIST_COLUMNS],
    /// List view's column widths by column index; 0 lets the column take the room left, as Name does.
    pub list_widths: [f32; LIST_COLUMNS],
    /// Column view's five are the app's, as Finder's `StandardViewOptions > ColumnViewOptions`: never kept per
    /// folder; the window takes them from `ColumnView` before drawing (`with_columns`).
    #[serde(skip)]
    pub column_text_size: f32,
    #[serde(skip)]
    pub column_icons: bool,
    #[serde(skip)]
    pub column_icon_preview: bool,
    #[serde(skip)]
    pub column_preview: bool,
    #[serde(skip)]
    pub column_fits_names: bool,
    /// Gallery view's «Tamaño de miniatura»: small, medium or large.
    pub thumbnail_size: usize,
    /// Gallery view's «Mostrar columna de vista previa», which View ▸ Show Preview also toggles there.
    pub gallery_preview: bool,
    /// Gallery view's «Mostrar nombre de archivo».
    pub gallery_filenames: bool,
    pub gallery_icon_preview: bool,
    /// The desktop's Use Stacks and what it stacks by; `None` is off.
    pub stacks: Option<StackBy>,
}

/// Column view's options, one set for every folder, under the key `column_view`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColumnView {
    pub text_size: f32,
    pub icons: bool,
    pub icon_preview: bool,
    pub preview: bool,
    /// «Ajustar tamaño de columnas al nombre de los archivos», Finder's `_FXEnableColumnAutoSizing`.
    pub fits_names: bool,
}

thread_local! {
    // Each folder's item count, kept while the folder's modification time stays: tiles draw often.
    static COUNTS: RefCell<HashMap<PathBuf, (SystemTime, usize)>> = RefCell::new(HashMap::new());
    static PIXEL_SIZES: RefCell<HashMap<PathBuf, KnownSize>> = RefCell::new(HashMap::new());
}

/// A picture's pixel size as read at its modification time.
type KnownSize = (SystemTime, Option<(u32, u32)>);

/// Icon view's «Mostrar información» line, as Finder writes it (icon-view.md "Show item info"): a folder's item count,
/// a picture's pixel size (Apple's Mac User Guide), an archive's or a disk image's size; nothing for documents and apps.
pub fn item_info(item: &Item) -> Option<String> {
    if views::is_folder(item) {
        let modified = std::fs::metadata(&item.path)
            .and_then(|metadata| metadata.modified())
            .ok()?;
        let count = COUNTS.with(|counts| {
            let mut counts = counts.borrow_mut();
            match counts.get(&item.path) {
                Some(&(when, count)) if when == modified => count,
                _ => {
                    let count = std::fs::read_dir(&item.path).map_or(0, |entries| {
                        entries
                            .flatten()
                            .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
                            .count()
                    });
                    counts.insert(item.path.clone(), (modified, count));
                    count
                }
            }
        });
        return Some(tr!("item-info-count", count = count).to_string());
    }
    let extension = item.path.extension()?.to_string_lossy().to_lowercase();
    if views::PICTURES.contains(&extension.as_str()) {
        // As Get Info's More Info writes dimensions.
        return pixel_size(item).map(|(width, height)| format!("{width} × {height}"));
    }
    SIZED
        .contains(&extension.as_str())
        .then(|| format::byte_count(item.size))
}

/// A picture's pixel size from its header, kept while its modification time stays: tiles draw often.
fn pixel_size(item: &Item) -> Option<(u32, u32)> {
    let modified = item.modified?;
    let known = PIXEL_SIZES.with(|sizes| sizes.borrow().get(&item.path).copied());
    if let Some((_, size)) = known.filter(|(when, _)| *when == modified) {
        return size;
    }
    let size = crate::quick_look::pixel_size(&item.path);
    PIXEL_SIZES.with(|sizes| {
        sizes
            .borrow_mut()
            .insert(item.path.clone(), (modified, size))
    });
    size
}

// The file types whose Finder info line is their size, as the lab's zip and binaries showed.
const SIZED: [&str; 11] = [
    "zip", "gz", "tgz", "bz2", "xz", "7z", "rar", "tar", "dmg", "iso", "bin",
];

/// «Calcular todos los tamaños»: the bytes of `item` and all it holds, a symlink as itself; None once `stop` is set.
pub fn folder_bytes(item: &Path, stop: &AtomicBool) -> Option<u64> {
    let (bytes, _, _) = crate::info::measure_until(item, stop);
    (!stop.load(Ordering::Relaxed)).then_some(bytes)
}

type SizeRequest = (Vec<PathBuf>, Arc<AtomicBool>);

/// «Calcular todos los tamaños» in a window: the sizes of the folders `wanted` returns (None while the option is
/// off), measured one after another on a thread and shown as each is known; a new listing stops the last walk.
pub fn use_folder_sizes(
    wanted: impl Fn() -> Option<Vec<PathBuf>> + 'static,
) -> State<HashMap<PathBuf, u64>> {
    let (sender, receiver) = use_hook(|| {
        let (sender, receiver) = mpsc::channel::<SizeRequest>();
        (sender, Rc::new(RefCell::new(Some(receiver))))
    });
    let sizes = use_published(HashMap::new(), move |publisher| {
        if let Some(requests) = receiver.borrow_mut().take() {
            std::thread::spawn(move || {
                while let Ok(request) = requests.recv() {
                    let (folders, stop) = requests.try_iter().last().unwrap_or(request);
                    let mut sizes = HashMap::new();
                    publisher.send(sizes.clone());
                    for folder in folders {
                        let Some(bytes) = folder_bytes(&folder, &stop) else {
                            break;
                        };
                        sizes.insert(folder, bytes);
                        publisher.send(sizes.clone());
                    }
                }
            });
        }
    });
    let last_stop = use_hook(|| Rc::new(RefCell::new(Arc::new(AtomicBool::new(false)))));
    // A closed window's walk stops too.
    use_drop({
        let last_stop = last_stop.clone();
        move || last_stop.borrow().store(true, Ordering::Relaxed)
    });
    use_side_effect(move || {
        let stop = Arc::new(AtomicBool::new(false));
        last_stop
            .replace(stop.clone())
            .store(true, Ordering::Relaxed);
        let _ = sender.send((wanted().unwrap_or_default(), stop));
    });
    sizes
}

const WHITE: [u8; 4] = [255; 4];

/// The label ink that reads on a «Fondo: Color» background: black on a light one, white on a dark one.
pub fn ink_on(background: [u8; 4]) -> Rgba {
    let [r, g, b, _] = background.map(f32::from);
    match 0.299 * r + 0.587 * g + 0.114 * b > 127.5 {
        true => Rgba::rgb8(0, 0, 0),
        false => Rgba::rgb8(255, 255, 255),
    }
}

fn rgba(background: Option<[u8; 4]>) -> Rgba {
    let [r, g, b, a] = background.unwrap_or(WHITE);
    Rgba::rgba8(r, g, b, a as f32 / 255.0)
}

fn components(color: Rgba) -> [u8; 4] {
    [color.r, color.g, color.b, color.a].map(|channel| (channel * 255.0).round() as u8)
}

/// List view's columns, Name included.
const LIST_COLUMNS: usize = 10;

/// List view's columns as BK's Table keeps them: the hidden ones, their order and their widths.
#[derive(Clone, Copy, PartialEq)]
pub struct ListColumns {
    pub hidden: State<Vec<usize>>,
    pub order: State<Vec<usize>>,
    pub widths: State<Vec<Option<f32>>>,
}

/// A window's State that follows one field of the folder's `Options` and writes it back when its control changes it.
/// A control's state bound both ways to one field of a stored `source`, such as a folder's or the defaults' options.
pub fn use_field<S: 'static, T: Clone + PartialEq + 'static>(
    source: State<S>,
    read: impl Fn(&S) -> T + Copy + 'static,
    write: impl Fn(&mut S, T) + Copy + 'static,
) -> State<T> {
    let field = use_state(|| read(&source.peek()));
    use_side_effect(move || {
        let mut field = field;
        field.set_if_modified(read(&source.read()));
    });
    use_side_effect(move || {
        let value = field.read().clone();
        if read(&source.peek()) != value {
            let mut source = source;
            write(&mut source.write(), value);
        }
    });
    field
}

fn hidden_of(options: &Options) -> Vec<usize> {
    hidden_columns(options.list_columns)
}

fn order_of(options: &Options) -> Vec<usize> {
    options
        .list_order
        .iter()
        .map(|&column| usize::from(column))
        .collect()
}

fn widths_of(options: &Options) -> Vec<Option<f32>> {
    options
        .list_widths
        .iter()
        .map(|&width| (width > 0.0).then_some(width))
        .collect()
}

/// The list columns of the window's folder, which the panel, the header's menu, its drags and its dividers edit.
pub fn use_list_columns(options: State<Options>) -> ListColumns {
    ListColumns {
        hidden: use_field(options, hidden_of, |options, hidden| {
            options.list_columns = shown_mask(&hidden)
        }),
        order: use_field(options, order_of, |options, order| {
            options
                .list_order
                .iter_mut()
                .zip(order)
                .for_each(|(slot, column)| *slot = column as u8)
        }),
        widths: use_field(options, widths_of, |options, widths| {
            options
                .list_widths
                .iter_mut()
                .zip(widths)
                .for_each(|(slot, width)| *slot = width.unwrap_or(0.0))
        }),
    }
}

/// The other Split View pane's list columns, which only show its folder's.
pub fn use_shown_list_columns(options: impl Fn() -> Options + 'static) -> ListColumns {
    let columns = ListColumns {
        hidden: use_state(Vec::new),
        order: use_state(Vec::new),
        widths: use_state(Vec::new),
    };
    use_side_effect(move || {
        let shown = options();
        let ListColumns {
            mut hidden,
            mut order,
            mut widths,
        } = columns;
        hidden.set_if_modified(hidden_of(&shown));
        order.set_if_modified(order_of(&shown));
        widths.set_if_modified(widths_of(&shown));
    });
    columns
}

/// The list columns `shown` hides, as BK's `Table::column_customization` keeps them.
fn hidden_columns(shown: u16) -> Vec<usize> {
    (1..LIST_COLUMNS)
        .filter(|column| shown & (1 << column) == 0)
        .collect()
}

/// The mask of the list columns shown when `hidden` are hidden.
fn shown_mask(hidden: &[usize]) -> u16 {
    (1..LIST_COLUMNS)
        .filter(|column| !hidden.contains(column))
        .fold(0, |shown, column| shown | (1 << column))
}

impl Default for ColumnView {
    fn default() -> Self {
        Self {
            text_size: 13.0,
            icons: true,
            icon_preview: true,
            preview: true,
            fits_names: false,
        }
    }
}

impl Options {
    /// These options with the app's column view options.
    pub fn with_columns(self, columns: ColumnView) -> Self {
        Self {
            column_text_size: columns.text_size,
            column_icons: columns.icons,
            column_icon_preview: columns.icon_preview,
            column_preview: columns.preview,
            column_fits_names: columns.fits_names,
            ..self
        }
    }
}

impl Default for Options {
    fn default() -> Self {
        Self {
            grid_spacing: 54.0,
            icon_text_size: 12.0,
            icon_preview: true,
            label_right: false,
            item_info: false,
            background: None,
            list_large_icons: false,
            list_text_size: 13.0,
            relative_dates: true,
            calculate_sizes: false,
            list_icon_preview: true,
            list_order: std::array::from_fn(|column| column as u8),
            list_widths: std::array::from_fn(|column| {
                views::LIST_COLUMN_WIDTHS
                    .iter()
                    .find(|(listed, _)| *listed == column)
                    .map_or(0.0, |(_, width)| *width)
            }),
            list_columns: shown_mask(&[
                views::DATE_CREATED,
                views::DATE_LAST_OPENED,
                views::DATE_ADDED,
                views::VERSION,
                views::COMMENTS,
                views::TAGS,
            ]),
            column_text_size: 13.0,
            column_icons: true,
            column_icon_preview: true,
            column_preview: true,
            column_fits_names: false,
            thumbnail_size: 1,
            gallery_preview: false,
            gallery_filenames: false,
            gallery_icon_preview: true,
            stacks: None,
            browses_in: false,
        }
    }
}

/// The value of the panel's scene.
#[derive(Clone, PartialEq)]
pub struct ViewOptions;

/// What the active window shows the panel: its folder's name (the panel's title), view, and whether the folder keeps
/// a view of its own.
#[derive(Clone, PartialEq)]
pub struct Shown {
    pub folder: String,
    /// The desktop, whose files stack where a window's group.
    pub desktop: bool,
    pub view: FolderView,
    pub own: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Change {
    View(FolderView),
    Own(bool),
}

/// The last change the panel asked, numbered so that the same change asked twice reaches the window twice.
pub type Asked = (u64, Option<Change>);

type Front = Rc<RefCell<Option<Publisher<Asked>>>>;

thread_local! {
    static SHOWN: RefCell<Option<Shown>> = const { RefCell::new(None) };
    static PANEL: RefCell<Option<Publisher<Option<Shown>>>> = const { RefCell::new(None) };
    static FRONT: RefCell<Option<Front>> = const { RefCell::new(None) };
    static ASKED: Cell<u64> = const { Cell::new(0) };
}

/// The browser window's half: from the moment the window is active until another is, the panel shows what `shown`
/// returns and asks this window for its changes.
pub fn use_front(shown: impl Fn() -> Shown + 'static) -> State<Asked> {
    let front: Front = use_hook(|| Rc::new(RefCell::new(None)));
    let asked = use_published((0, None), {
        let front = front.clone();
        move |publisher| *front.borrow_mut() = Some(publisher)
    });
    let status = WindowControls::get().status;
    let mine = front.clone();
    // The panel keeps following this window while the panel itself holds the keyboard.
    use_side_effect(move || {
        let activated = status.read().activated;
        let followed = FRONT.with(|current| {
            let mut current = current.borrow_mut();
            if activated {
                *current = Some(mine.clone());
            }
            current.as_ref().is_some_and(|it| Rc::ptr_eq(it, &mine))
        });
        if followed {
            let shown = shown();
            SHOWN.with(|current| *current.borrow_mut() = Some(shown.clone()));
            PANEL.with(|panel| {
                if let Some(panel) = panel.borrow().as_ref() {
                    panel.send(Some(shown));
                }
            });
        }
    });
    use_drop(move || {
        FRONT.with(|current| {
            let mut current = current.borrow_mut();
            if current.as_ref().is_some_and(|it| Rc::ptr_eq(it, &front)) {
                *current = None;
            }
        })
    });
    asked
}

fn ask(change: Change) {
    let number = ASKED.with(|asked| {
        asked.set(asked.get() + 1);
        asked.get()
    });
    FRONT.with(|front| {
        if let Some(front) = front.borrow().as_ref()
            && let Some(publisher) = front.borrow().as_ref()
        {
            publisher.send((number, Some(change)));
        }
    });
}

/// The defaults after «Usar como predeterminado» in `view`: that view's options, the default mode unchanged.
fn adopted(defaults: FolderView, view: FolderView) -> FolderView {
    let icons = view.mode == ViewMode::Icons;
    let mut adopted = FolderView::new(
        defaults.mode,
        match icons {
            true => (defaults.sort_order(), view.arrangement()),
            false => (view.sort_order(), defaults.arrangement()),
        },
        if icons {
            view.icon_size
        } else {
            defaults.icon_size
        },
        view.grouped,
        if icons {
            view.snaps_to_grid
        } else {
            defaults.snaps_to_grid
        },
    );
    adopted.group_by_tags = view.group_by_tags;
    adopted.options = view.options;
    adopted
}

fn with_sorts(
    view: FolderView,
    sort: Option<SortOrder>,
    arrangement: Option<SortOrder>,
) -> FolderView {
    let mut sorted = FolderView::new(
        view.mode,
        (sort, arrangement),
        view.icon_size,
        view.grouped,
        view.snaps_to_grid,
    );
    sorted.group_by_tags = view.group_by_tags;
    sorted.options = view.options;
    sorted
}

/// The place of `order`'s key among Finder's sort keys.
fn sort_index(order: Option<SortOrder>) -> Option<usize> {
    let column = order?.column;
    SORT_ATTRIBUTES
        .iter()
        .position(|action| views::sort_for(action.id).is_some_and(|key| key.column == column))
}

/// A control's value: it follows the active window, and each change made here is asked of that window.
fn use_mirror<T: Clone + PartialEq + Default + 'static>(
    shown: State<Option<Shown>>,
    read: fn(&Shown) -> T,
    change: fn(&Shown, T) -> Change,
) -> State<T> {
    let value = use_state(|| shown.peek().as_ref().map(read).unwrap_or_default());
    use_side_effect(move || {
        if let Some(shown) = &*shown.read() {
            let mut value = value;
            value.set_if_modified(read(shown));
        }
    });
    use_side_effect(move || {
        let wanted = value.read().clone();
        if let Some(shown) = &*shown.peek()
            && read(shown) != wanted
        {
            ask(change(shown, wanted));
        }
    });
    value
}

const MARGIN: f32 = 19.0;
// Finder's pictures of a small and a large icon and grid, sized to the glyphs it draws: 12 × 14 and 22 × 28 pt pages,
// 12 and 24 pt grids.
const DOC_SMALL: (Symbol, f32) = (Symbol::DocumentFill, 17.0);
const DOC_LARGE: (Symbol, f32) = (Symbol::DocumentFill, 33.0);
const GRID_SMALL: (Symbol, f32) = (Symbol::SquareGrid, 16.0);
const GRID_LARGE: (Symbol, f32) = (Symbol::SquareGrid3x3, 30.0);
const POPUP_WIDTH: f32 = 173.0;
pub const TEXT_SIZES: [&str; 7] = ["10", "11", "12", "13", "14", "15", "16"];

/// The panel's content starts under AppKit's 24-point utility title bar, whose line covers the content's first row.
const TITLE_BAR: f32 = 24.0;

/// `child` at Finder's frame origin, read through Accessibility from the panel's top-left corner, title bar included.
fn at(x: f32, y: f32, child: impl IntoElement) -> Rect {
    rect()
        .position(Position::new_absolute().left(x).top(y - TITLE_BAR))
        .child(child)
}

/// AppKit's Accessibility frame of a label, checkbox, radio button or pop-up is 1 pt larger than what it draws.
const AX_INSET: f32 = 1.0;

/// A label, checkbox or radio button at Finder's Accessibility frame origin.
fn control_at(x: f32, y: f32, child: impl IntoElement) -> Rect {
    at(x + AX_INSET, y + AX_INSET, child)
}

/// A pop-up at Finder's Accessibility frame origin: its bezel is as wide as the frame, 2 pt shorter.
fn popup_at(x: f32, y: f32, child: impl IntoElement) -> Rect {
    at(x, y + AX_INSET, child)
}

/// Finder's picture at its Accessibility frame: `symbol` at `glyph` points, centred in a square of `side`.
fn picture(x: f32, y: f32, side: f32, symbol: Symbol, glyph: f32) -> Rect {
    at(
        x,
        y,
        rect()
            .width(Size::px(side))
            .height(Size::px(side))
            .center()
            .child(Image::system(symbol).size(glyph)),
    )
}

fn line(y: f32, width: f32) -> Rect {
    at(0.0, y, rect().width(Size::px(width)).child(Divider::new()))
}

fn label(text: &'static str, enabled: bool) -> Rect {
    rect()
        .opacity(if enabled {
            1.0
        } else {
            CheckboxStyle::tengen().disabled_opacity
        })
        .child(Text::new(text).font(SUBHEADLINE))
}

fn check(text: impl Into<Cow<'static, str>>, checked: State<bool>) -> Checkbox {
    Checkbox::new(text, checked).size(ControlSize::Small)
}

fn popup(text: &'static str, selection: State<usize>, width: f32) -> PopUpButton {
    PopUpButton::new(text, selection)
        .size(ControlSize::Small)
        .width(Size::px(width))
}

/// A control bound to one field of the folder's `Options`, asked of the window as the rest of its view.
macro_rules! option_mirror {
    ($shown:expr, $field:ident) => {
        use_mirror(
            $shown,
            |shown| shown.view.options.$field,
            |shown, value| {
                let mut view = shown.view;
                view.options.$field = value;
                Change::View(view)
            },
        )
    };
}

/// «Tamaño del texto:» bound to a text size field of `Options`: its pop-up lists 10 to 16 points.
macro_rules! text_size_mirror {
    ($shown:expr, $field:ident) => {
        use_mirror(
            $shown,
            |shown| (shown.view.options.$field as usize).saturating_sub(10),
            |shown, index| {
                let mut view = shown.view;
                view.options.$field = (index + 10) as f32;
                Change::View(view)
            },
        )
    };
}

fn text_size(selection: State<usize>) -> PopUpButton {
    TEXT_SIZES
        .iter()
        .fold(popup(tr!("text-size"), selection, 66.0), |popup, size| {
            popup.item(*size)
        })
}

/// Checkboxes 20 apart from `y`.
fn check_rows(rows: Vec<Checkbox>, y: f32) -> impl Iterator<Item = Element> {
    rows.into_iter()
        .enumerate()
        .map(move |(index, row)| control_at(MARGIN, y + 20.0 * index as f32, row).into_element())
}

/// «Abrir siempre en…» and «Explorar con…», and the line under them.
fn opens_in(shown: State<Option<Shown>>, mode: ViewMode, width: f32) -> [Element; 3] {
    let own = use_mirror(shown, |shown| shown.own, |_, own| Change::Own(own));
    let browses_in = option_mirror!(shown, browses_in);
    let name = match mode {
        ViewMode::Icons => "icons",
        ViewMode::List => "list",
        ViewMode::Columns => "columns",
        ViewMode::Gallery => "gallery",
    };
    [
        control_at(MARGIN, 35.0, check(tr!("always-open-in", view = name), own)).into_element(),
        control_at(
            29.0,
            57.0,
            check(tr!("browse-in", view = name), browses_in).disabled(!*own.read()),
        )
        .into_element(),
        line(79.0, width).into_element(),
    ]
}

/// «Agrupar por:»'s items after «Ninguno» that Fushi's views group by.
const GROUP_KIND: usize = 2;
const GROUP_TAGS: usize = 9;

/// The desktop's «Apilar por:» (Finder's VO27), Group Stacks By's keys in its order.
fn stack_by(shown: State<Option<Shown>>, width: f32) -> [Element; 2] {
    let stacked = use_mirror(
        shown,
        |shown| {
            let by = shown.view.options.stacks;
            let place = |by| {
                STACK_KEYS
                    .iter()
                    .position(|key| key.is_some_and(|key| key.1 == by))
            };
            by.and_then(place).map_or(0, |place| place + 1)
        },
        |shown, index| {
            let mut view = shown.view;
            let key = index.checked_sub(1).and_then(|index| STACK_KEYS[index]);
            view.options.stacks = key.map(|key| key.1);
            Change::View(view)
        },
    );
    let start = popup(tr!("stack-by-label"), stacked, POPUP_WIDTH)
        .item(SORT_BY_NONE.title())
        .separator();
    let items = STACK_KEYS.iter().fold(start, |popup, key| match key {
        Some((action, _)) => popup.item(action.title()),
        None => popup.disabled_item(tr!("date-added")),
    });
    [
        control_at(MARGIN, 91.0, label(tr!("stack-by-label"), true)).into_element(),
        popup_at(width - MARGIN - POPUP_WIDTH, 88.0, items).into_element(),
    ]
}

/// «Agrupar por:» with Finder's keys in its order; Fushi groups by kind and by tags, so the others are dimmed.
fn group_by(shown: State<Option<Shown>>, width: f32) -> [Element; 2] {
    let grouped = use_mirror(
        shown,
        |shown| match shown.view.grouping() {
            None => 0,
            Some(GroupBy::Kind) => GROUP_KIND,
            Some(GroupBy::Tags) => GROUP_TAGS,
        },
        |shown, index| {
            let mut view = shown.view;
            view.grouped = index == GROUP_KIND || index == GROUP_TAGS;
            view.group_by_tags = index == GROUP_TAGS;
            Change::View(view)
        },
    );
    let keys = [
        tr!("name"),
        tr!("kind"),
        tr!("application"),
        tr!("date-last-opened"),
        tr!("date-added"),
        tr!("date-modified"),
        tr!("date-created"),
        tr!("size"),
        tr!("tags"),
    ];
    let start = popup(tr!("group-by-label"), grouped, POPUP_WIDTH)
        .item(SORT_BY_NONE.title())
        .separator();
    let items = keys
        .into_iter()
        .zip(1..)
        .fold(start, |popup, (key, index)| match index {
            GROUP_KIND | GROUP_TAGS => popup.item(key),
            _ => popup.disabled_item(key),
        });
    [
        control_at(MARGIN, 91.0, label(tr!("group-by-label"), true)).into_element(),
        popup_at(width - MARGIN - POPUP_WIDTH, 88.0, items).into_element(),
    ]
}

/// «Ordenar por:» at `y` with Finder's keys, those Fushi cannot sort by dimmed: icon view's arrangement, after
/// «Ninguno» and «Alinear con cuadrícula»; the other views' sort.
fn sort_by(shown: State<Option<Shown>>, icons: bool, y: f32, width: f32) -> [Element; 2] {
    let sort = match icons {
        true => use_mirror(
            shown,
            |shown| match shown.view.arrangement() {
                None => usize::from(shown.view.snaps_to_grid),
                order => sort_index(order).map_or(0, |index| index + 2),
            },
            |shown, index| {
                let arrangement = index
                    .checked_sub(2)
                    .and_then(|index| views::sort_for(SORT_ATTRIBUTES[index].id));
                let mut view = with_sorts(shown.view, shown.view.sort_order(), arrangement);
                if index < 2 {
                    view.snaps_to_grid = index == 1;
                }
                Change::View(view)
            },
        ),
        false => use_mirror(
            shown,
            |shown| sort_index(shown.view.sort_order()).unwrap_or(0),
            |shown, index| {
                let sort = views::sort_for(SORT_ATTRIBUTES[index].id);
                Change::View(with_sorts(shown.view, sort, shown.view.arrangement()))
            },
        ),
    };
    let start = match icons {
        true => popup(tr!("sort-by-label"), sort, POPUP_WIDTH)
            .item(SORT_BY_NONE.title())
            .separator()
            .item(SNAP_TO_GRID.title())
            .separator(),
        false => popup(tr!("sort-by-label"), sort, POPUP_WIDTH),
    };
    let items =
        SORT_ATTRIBUTES
            .iter()
            .fold(start, |popup, action| match views::sort_for(action.id) {
                Some(_) => popup.item(action.title()),
                None => popup.disabled_item(action.title()),
            });
    [
        control_at(MARGIN, y + 3.0, label(tr!("sort-by-label"), true)).into_element(),
        popup_at(width - MARGIN - POPUP_WIDTH, y, items).into_element(),
    ]
}

/// «Usar como predeterminado», centered `bottom` above the panel's edge; enabled while it would change the defaults.
fn use_as_defaults(shown: State<Option<Shown>>, size: (f32, f32)) -> Rect {
    let preferences = use_defaults::<Preferences>(APP);
    let stored = use_app_storage("view_defaults", Preferences::default().view_defaults);
    let defaults = preferences.read().view_defaults;
    let adopted = shown
        .read()
        .as_ref()
        .map(|shown| adopted(defaults, shown.view));
    let width = 166.0;
    at(
        (size.0 - width) / 2.0,
        size.1 - 41.0,
        Button::new(tr!("use-as-defaults"))
            .size(ControlSize::Small)
            .width(Size::px(width))
            .disabled(adopted.is_none_or(|adopted| adopted == defaults))
            .on_press(move |_| {
                if let Some(adopted) = adopted {
                    let mut stored = stored;
                    stored.set(adopted);
                }
            }),
    )
}

#[derive(PartialEq)]
struct IconOptions {
    shown: State<Option<Shown>>,
    size: (f32, f32),
}

impl Component for IconOptions {
    fn render(&self) -> impl IntoElement {
        let (shown, size) = (self.shown, self.size);
        let width = size.0;
        let opens = opens_in(shown, ViewMode::Icons, width);
        // Both run on every render, as hooks do.
        let (groups, stacks) = (group_by(shown, width), stack_by(shown, width));
        let groups = match shown.read().as_ref().is_some_and(|shown| shown.desktop) {
            true => stacks,
            false => groups,
        };
        let sorts = sort_by(shown, true, 116.0, width);
        let icon_size = use_mirror(
            shown,
            |shown| shown.view.icon_size,
            |shown, icon_size| {
                let mut view = shown.view;
                view.icon_size = icon_size;
                Change::View(view)
            },
        );
        let spacing = option_mirror!(shown, grid_spacing);
        let text = text_size_mirror!(shown, icon_text_size);
        let preview = option_mirror!(shown, icon_preview);
        // Finder's ticked slider: a 4 pt track 1 pt inside its frame, a 10 × 18 knob, 2 pt ticks 3 pt below, and the
        // fill of a panel that never takes the keyboard.
        let slider = |text: &'static str, value: State<f32>| {
            Slider::new(text, value).style(move |style: SliderStyle| SliderStyle {
                width: width - 104.0,
                track_height: 4.0,
                knob_size: (10.0, 18.0),
                tick_size: 2.0,
                tick_gap: 3.0,
                fill: StateValue::new(ShapeStyle::Role(Role::AccentInactive)),
                tick: StateValue::new(ShapeStyle::Role(Role::TertiaryLabel)),
                ..style
            })
        };
        // The small and the large picture at each end of a slider whose frame is at `y`; Finder's small glyphs sit
        // 1 pt above the centre of their frame.
        let ends =
            |y: f32, (small, small_size): (Symbol, f32), (large, large_size): (Symbol, f32)| {
                [
                    picture(MARGIN, y, 18.0, small, small_size).into_element(),
                    picture(width - 53.0, y - 7.0, 34.0, large, large_size).into_element(),
                ]
            };
        let position = use_mirror(
            shown,
            |shown| shown.view.options.label_right as usize,
            |shown, index| {
                let mut view = shown.view;
                view.options.label_right = index == 1;
                Change::View(view)
            },
        );
        let info = option_mirror!(shown, item_info);
        let background = use_mirror(
            shown,
            |shown| shown.view.options.background.is_some() as usize,
            |shown, index| {
                let mut view = shown.view;
                view.options.background =
                    (index == 1).then(|| shown.view.options.background.unwrap_or(WHITE));
                Change::View(view)
            },
        );
        // «Color»'s well: Finder starts it white; a change paints the folder's background.
        let color = use_state(|| {
            rgba(
                shown
                    .peek()
                    .as_ref()
                    .and_then(|s| s.view.options.background),
            )
        });
        use_side_effect(move || {
            let mut color = color;
            color.set_if_modified(rgba(
                shown
                    .read()
                    .as_ref()
                    .and_then(|s| s.view.options.background),
            ));
        });
        use_side_effect(move || {
            let chosen = components(*color.read());
            if let Some(current) = &*shown.peek()
                && current
                    .view
                    .options
                    .background
                    .is_some_and(|stored| stored != chosen)
            {
                let mut view = current.view;
                view.options.background = Some(chosen);
                ask(Change::View(view));
            }
        });
        let picture = use_state(|| 1usize);
        rect()
            .width(Size::px(width))
            .height(Size::px(size.1 - TITLE_BAR))
            .children(opens)
            .children(groups)
            .children(sorts)
            .child(line(144.0, width))
            .child(control_at(
                MARGIN,
                153.0,
                label(tr!("icon-size-label"), true),
            ))
            .child(control_at(
                126.0,
                153.0,
                Text::new(tr!(
                    "icon-size-value",
                    size = (icon_size.read().round() as u32)
                ))
                .font(SUBHEADLINE),
            ))
            .children(ends(170.0, DOC_SMALL, DOC_LARGE))
            .child(at(
                44.0,
                171.0,
                slider(tr!("icon-size-label"), icon_size)
                    .range(ICON_SIZES)
                    .number_of_tick_marks(9),
            ))
            .child(control_at(MARGIN, 198.0, label(tr!("grid-spacing"), true)))
            .children(ends(215.0, GRID_SMALL, GRID_LARGE))
            .child(at(
                44.0,
                216.0,
                slider(tr!("grid-spacing"), spacing)
                    .range(1.0..=100.0)
                    .number_of_tick_marks(8),
            ))
            .child(line(248.0, width))
            .child(control_at(MARGIN, 260.0, label(tr!("text-size"), true)))
            .child(popup_at(121.0, 257.0, text_size(text)))
            .child(control_at(
                MARGIN,
                285.0,
                label(tr!("label-position"), true),
            ))
            .child(control_at(
                MARGIN,
                306.0,
                RadioGroup::new(tr!("label-position"), position)
                    .size(ControlSize::Small)
                    .style(|style: RadioGroupStyle| RadioGroupStyle {
                        axis: Axis::Horizontal,
                        spacing: 8.0,
                        ..style
                    })
                    .option(tr!("label-bottom"))
                    .option(tr!("label-right")),
            ))
            .child(line(328.0, width))
            .children(check_rows(
                vec![
                    check(tr!("show-item-info"), info),
                    check(tr!("show-icon-preview"), preview),
                ],
                337.0,
            ))
            .child(line(399.0, width))
            .child(control_at(MARGIN, 408.0, label(tr!("background"), true)))
            .child(control_at(
                MARGIN,
                425.0,
                RadioGroup::new(tr!("background"), background)
                    .size(ControlSize::Small)
                    .style(|style: RadioGroupStyle| RadioGroupStyle {
                        spacing: 4.0,
                        ..style
                    })
                    .option(tr!("background-default"))
                    .option(tr!("background-color")),
            ))
            // Finder shows «Color»'s well only while «Color» is chosen.
            .maybe_child((*background.read() == 1).then(|| {
                at(
                    90.0,
                    441.0,
                    ColorPicker::new(tr!("background-color"), color),
                )
            }))
            // A picture behind the icons is not drawn yet.
            .child(control_at(
                MARGIN,
                461.0,
                RadioGroup::new(tr!("background-picture"), picture)
                    .size(ControlSize::Small)
                    .option(tr!("background-picture"))
                    .disabled(true),
            ))
            .child(line(483.0, width))
            .child(use_as_defaults(shown, size))
    }
}

#[derive(PartialEq)]
struct ListOptions {
    shown: State<Option<Shown>>,
    size: (f32, f32),
}

impl Component for ListOptions {
    fn render(&self) -> impl IntoElement {
        let (shown, size) = (self.shown, self.size);
        let width = size.0;
        let opens = opens_in(shown, ViewMode::List, width);
        let groups = group_by(shown, width);
        let sorts = sort_by(shown, false, 116.0, width);
        let icons = use_mirror(
            shown,
            |shown| shown.view.options.list_large_icons as usize,
            |shown, index| {
                let mut view = shown.view;
                view.options.list_large_icons = index == 1;
                Change::View(view)
            },
        );
        // Finder's small and large icon over their radios: pressing one chooses its size; the small glyph sits 1 pt
        // above its frame's centre, as icon view's.
        let pictures = [
            (142.0, 168.0, 18.0, DOC_SMALL),
            (179.0, 153.0, 34.0, DOC_LARGE),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (x, y, side, (symbol, glyph)))| {
            picture(x, y, side, symbol, glyph)
                .on_press(move |_| {
                    let mut icons = icons;
                    icons.set_if_modified(index);
                })
                .into_element()
        });
        let text = text_size_mirror!(shown, list_text_size);
        let relative = option_mirror!(shown, relative_dates);
        let preview = option_mirror!(shown, list_icon_preview);
        let sizes = option_mirror!(shown, calculate_sizes);
        // Finder's iCloud Status, Last Modified By and Shared By columns are left out (Apple services).
        let shown_columns = option_mirror!(shown, list_columns);
        // Finder's «Mostrar columnas», in its order: one checkbox per column bit of the folder's options.
        let columns = [
            (views::DATE_MODIFIED, tr!("date-modified")),
            (views::DATE_CREATED, tr!("date-created")),
            (views::DATE_LAST_OPENED, tr!("date-last-opened")),
            (views::DATE_ADDED, tr!("date-added")),
            (views::SIZE, tr!("size")),
            (views::KIND, tr!("kind")),
            (views::VERSION, tr!("version")),
            (views::COMMENTS, tr!("comments")),
            (views::TAGS, tr!("tags")),
        ]
        .map(|(column, title)| {
            let bit = 1u16 << column;
            let checked = use_state(|| *shown_columns.peek() & bit != 0);
            use_side_effect(move || {
                let mut checked = checked;
                checked.set_if_modified(*shown_columns.read() & bit != 0);
            });
            use_side_effect(move || {
                let mask = *shown_columns.peek();
                let next = match *checked.read() {
                    true => mask | bit,
                    false => mask & !bit,
                };
                if next != mask {
                    let mut shown_columns = shown_columns;
                    shown_columns.set(next);
                }
            });
            check(title, checked)
        });
        rect()
            .width(Size::px(width))
            .height(Size::px(size.1 - TITLE_BAR))
            .children(opens)
            .children(groups)
            .children(sorts)
            .child(line(144.0, width))
            .child(control_at(
                MARGIN,
                171.0,
                label(tr!("icon-size-label"), true),
            ))
            .children(pictures)
            .child(control_at(
                143.0,
                193.0,
                RadioGroup::new(tr!("icon-size-label"), icons)
                    .size(ControlSize::Small)
                    .style(|style: RadioGroupStyle| RadioGroupStyle {
                        axis: Axis::Horizontal,
                        spacing: 31.0,
                        label_position: None,
                        ..style
                    })
                    .option(tr!("icon-size-small"))
                    .option(tr!("icon-size-large")),
            ))
            .child(control_at(MARGIN, 220.0, label(tr!("text-size"), true)))
            .child(popup_at(121.0, 217.0, text_size(text)))
            .child(control_at(MARGIN, 245.0, label(tr!("show-columns"), true)))
            .children(check_rows(columns.into(), 263.0))
            .child(line(445.0, width))
            .children(check_rows(
                vec![
                    check(tr!("use-relative-dates"), relative),
                    check(tr!("calculate-all-sizes"), sizes),
                    check(tr!("show-icon-preview"), preview),
                ],
                454.0,
            ))
            .child(line(size.1 - 50.0, width))
            .child(use_as_defaults(shown, size))
    }
}

#[derive(PartialEq)]
struct ColumnOptions {
    shown: State<Option<Shown>>,
    size: (f32, f32),
}

impl Component for ColumnOptions {
    fn render(&self) -> impl IntoElement {
        let (shown, size) = (self.shown, self.size);
        let width = size.0;
        let opens = opens_in(shown, ViewMode::Columns, width);
        let groups = group_by(shown, width);
        let sorts = sort_by(shown, false, 116.0, width);
        // Finder's column view options are the app's: they are saved under `column_view`, which every window reads.
        let stored = use_app_storage("column_view", ColumnView::default());
        let start = *stored.peek();
        let text = use_state(|| (start.text_size as usize).saturating_sub(10));
        let icons = use_state(|| start.icons);
        let preview = use_state(|| start.icon_preview);
        let preview_column = use_state(|| start.preview);
        let fits_names = use_state(|| start.fits_names);
        use_side_effect(move || {
            let chosen = ColumnView {
                text_size: (*text.read() + 10) as f32,
                icons: *icons.read(),
                icon_preview: *preview.read(),
                preview: *preview_column.read(),
                fits_names: *fits_names.read(),
            };
            let mut stored = stored;
            stored.set_if_modified(chosen);
        });
        rect()
            .width(Size::px(width))
            .height(Size::px(size.1 - TITLE_BAR))
            .children(opens)
            .children(groups)
            .children(sorts)
            .child(line(144.0, width))
            .child(control_at(MARGIN, 156.0, label(tr!("text-size"), true)))
            .child(popup_at(121.0, 153.0, text_size(text)))
            .children(check_rows(
                vec![
                    check(tr!("show-icons"), icons),
                    check(tr!("show-icon-preview"), preview),
                    check(tr!("show-preview-column"), preview_column),
                    check(tr!("resize-columns-to-fit"), fits_names),
                ],
                181.0,
            ))
    }
}

/// Gallery view's thumbnail sizes, as Finder draws them over their radio buttons.
const THUMBNAILS: [(f32, f32); 3] = [(34.0, 28.0), (50.0, 41.0), (66.0, 54.0)];

#[derive(PartialEq)]
struct GalleryOptions {
    shown: State<Option<Shown>>,
    size: (f32, f32),
}

impl Component for GalleryOptions {
    fn render(&self) -> impl IntoElement {
        let (shown, size) = (self.shown, self.size);
        let width = size.0;
        let opens = opens_in(shown, ViewMode::Gallery, width);
        let sorts = sort_by(shown, false, 88.0, width);
        let gap = (width - 2.0 * MARGIN - THUMBNAILS.iter().map(|(w, _)| w).sum::<f32>()) / 2.0;
        let lefts = THUMBNAILS.iter().scan(MARGIN, |left, (w, _)| {
            let at = *left;
            *left += w + gap;
            Some(at)
        });
        let titles = [
            tr!("thumbnail-small"),
            tr!("thumbnail-medium"),
            tr!("thumbnail-large"),
        ];
        let chosen = option_mirror!(shown, thumbnail_size);
        // One radio under each picture: each is a group of one, and choosing it sets the size.
        let picks = [0, 1, 2].map(|index| {
            let pick = use_state(move || usize::from(*chosen.peek() != index));
            use_side_effect(move || {
                let mut pick = pick;
                pick.set_if_modified(usize::from(*chosen.read() != index));
            });
            use_side_effect(move || {
                if *pick.read() == 0 && *chosen.peek() != index {
                    let mut chosen = chosen;
                    chosen.set(index);
                }
            });
            pick
        });
        let preview = option_mirror!(shown, gallery_icon_preview);
        let gallery_preview = option_mirror!(shown, gallery_preview);
        let filenames = option_mirror!(shown, gallery_filenames);
        let thumbnails = lefts
            .zip(THUMBNAILS)
            .zip(titles)
            .enumerate()
            .flat_map(|(index, ((left, (w, h)), title))| {
                [
                    at(
                        left,
                        201.0 - h,
                        rect()
                            .width(Size::px(w))
                            .height(Size::px(h))
                            .center()
                            .child(Image::system(Symbol::Photo).size(w * 1.04)),
                    )
                    .into_element(),
                    control_at(
                        left + w / 2.0 - 8.0,
                        207.0,
                        RadioGroup::new(title, picks[index])
                            .size(ControlSize::Small)
                            .style(|style: RadioGroupStyle| RadioGroupStyle {
                                label_position: None,
                                ..style
                            })
                            .option(title),
                    )
                    .into_element(),
                ]
            })
            .collect::<Vec<_>>();
        rect()
            .width(Size::px(width))
            .height(Size::px(size.1 - TITLE_BAR))
            .children(opens)
            .children(sorts)
            .child(line(116.0, width))
            .child(control_at(
                MARGIN,
                125.0,
                label(tr!("thumbnail-size"), true),
            ))
            .children(thumbnails)
            .child(line(229.0, width))
            .children(check_rows(
                vec![
                    check(tr!("show-preview-column"), gallery_preview),
                    check(tr!("show-icon-preview"), preview),
                    check(tr!("show-filename"), filenames),
                ],
                238.0,
            ))
            .child(use_as_defaults(shown, size))
    }
}

/// The panel's frame for `mode`, title bar included. Finder's opens 632 tall in every view but list, whose three iCloud
/// rows make it 646 (Fushi leaves them out); column view's longest checkbox widens it from 286 to 344.
fn natural_size(mode: ViewMode) -> (f32, f32) {
    match mode {
        ViewMode::Columns => (344.0, 632.0),
        _ => (286.0, 632.0),
    }
}

#[derive(PartialEq)]
pub struct ViewOptionsPanel;

impl Component for ViewOptionsPanel {
    fn render(&self) -> impl IntoElement {
        panels::use_panel(ID);
        let first = SHOWN.with(|shown| shown.borrow().clone());
        let shown = use_published(first, |publisher| {
            PANEL.with(|panel| *panel.borrow_mut() = Some(publisher));
        });
        use_drop(|| PANEL.with(|panel| *panel.borrow_mut() = None));
        let dismiss = use_dismiss_window();
        use_menu_enabled(SHOW_VIEW_OPTIONS.id, true);
        use_menu_label(SHOW_VIEW_OPTIONS.id, tr!("hide-view-options"));
        use_menu_action(move |id| {
            if id == SHOW_VIEW_OPTIONS.id {
                dismiss.dismiss();
            }
        });
        let controls = WindowControls::get();
        use_side_effect(move || {
            if let Some(shown) = &*shown.read() {
                controls.set_title(shown.folder.clone());
            }
        });
        let mode = shown
            .read()
            .as_ref()
            .map_or(ViewMode::Icons, |shown| shown.view.mode);
        // Finder's panel grows to fit each view it shows and never shrinks while it is open.
        let largest = use_state(move || natural_size(mode));
        use_side_effect(move || {
            let mode = shown
                .read()
                .as_ref()
                .map_or(ViewMode::Icons, |shown| shown.view.mode);
            let (natural, mut largest) = (natural_size(mode), largest);
            let grown = *largest.peek();
            largest.set_if_modified((grown.0.max(natural.0), grown.1.max(natural.1)));
        });
        let size = *largest.read();
        match mode {
            ViewMode::Icons => IconOptions { shown, size }.into_element(),
            ViewMode::List => ListOptions { shown, size }.into_element(),
            ViewMode::Columns => ColumnOptions { shown, size }.into_element(),
            ViewMode::Gallery => GalleryOptions { shown, size }.into_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_bytes_sums_what_a_folder_holds_and_stops_when_asked() {
        let dir = std::env::temp_dir().join(format!("fushi-sizes-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("inner")).unwrap();
        std::fs::write(dir.join("a"), b"12").unwrap();
        std::fs::write(dir.join("inner/b"), b"345").unwrap();
        let running = AtomicBool::new(false);
        assert_eq!(folder_bytes(&dir, &running), Some(5));
        assert_eq!(folder_bytes(&dir.join("a"), &running), Some(2));
        assert_eq!(folder_bytes(&dir, &AtomicBool::new(true)), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_pictures_info_line_is_its_pixel_size() {
        const PNG_3_BY_2: [u8; 73] = [
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 3, 0, 0, 0, 2,
            8, 2, 0, 0, 0, 18, 22, 241, 77, 0, 0, 0, 16, 73, 68, 65, 84, 120, 156, 99, 248, 207,
            192, 0, 65, 12, 112, 22, 0, 65, 210, 5, 251, 135, 240, 185, 72, 0, 0, 0, 0, 73, 69, 78,
            68, 174, 66, 96, 130,
        ];
        let path = std::env::temp_dir().join(format!("fushi-picture-{}.png", std::process::id()));
        std::fs::write(&path, PNG_3_BY_2).unwrap();
        let picture = Item::from(crate::folder::ItemData {
            name: "picture.png".into(),
            display: "picture.png".into(),
            modified: std::fs::metadata(&path).unwrap().modified().ok(),
            created: None,
            path: path.clone(),
            is_dir: false,
            size: 73,
            tags: Vec::new(),
            kind: String::new(),
            stack: Vec::new(),
        });
        assert_eq!(item_info(&picture).as_deref(), Some("3 × 2"));
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn list_columns_round_trip_and_start_as_finders() {
        let shown = Options::default().list_columns;
        assert_eq!(
            hidden_columns(shown),
            vec![
                views::DATE_CREATED,
                views::TAGS,
                views::VERSION,
                views::COMMENTS,
                views::DATE_LAST_OPENED,
                views::DATE_ADDED,
            ]
        );
        assert_eq!(shown_mask(&hidden_columns(shown)), shown);
        assert_eq!(hidden_columns(shown_mask(&[])), Vec::<usize>::new());
    }

    #[test]
    fn grid_spacing_and_list_rows_follow_finders_measurements() {
        let pitch = |grid_spacing| {
            let options = Options {
                grid_spacing,
                ..Options::default()
            };
            views::icon_grid(104.0, options, 1000.0).0
        };
        let plain = pitch(54.0);
        assert_eq!(pitch(30.0), plain);
        assert!((pitch(100.0).0 - plain.0 - 44.0).abs() <= 2.0);
        assert!((plain.1 - pitch(1.0).1 - 16.0).abs() <= 1.0);
        let small = |size| {
            views::list_metrics(Options {
                list_text_size: size,
                ..Options::default()
            })
        };
        assert_eq!(small(10.0), (16.0, 20.0));
        assert_eq!(small(16.0), (16.0, 23.0));
        let large = Options {
            list_large_icons: true,
            ..Options::default()
        };
        assert_eq!(views::list_metrics(large), (32.0, 36.0));
    }

    #[test]
    fn use_as_defaults_takes_the_views_own_options_and_keeps_the_default_mode() {
        let defaults = Preferences::default().view_defaults;
        let by_size = Some(SortOrder {
            column: views::SIZE,
            ascending: false,
        });
        let list = FolderView::new(ViewMode::List, (by_size, None), 200.0, true, true);
        let from_list = adopted(defaults, list);
        assert_eq!(from_list.mode, defaults.mode);
        assert_eq!(from_list.sort_order(), by_size);
        assert_eq!(from_list.icon_size, defaults.icon_size);
        assert!(from_list.grouped && !from_list.snaps_to_grid);
        let icons = FolderView::new(ViewMode::Icons, (None, by_size), 200.0, false, true);
        let from_icons = adopted(defaults, icons);
        assert_eq!(from_icons.arrangement(), by_size);
        assert_eq!(from_icons.sort_order(), defaults.sort_order());
        assert_eq!(from_icons.icon_size, 200.0);
        assert_eq!(adopted(from_icons, icons), from_icons);
    }
}
