use std::path::{Path, PathBuf};

use bk::drag::DragPayload;
use bk::menu::{CheckState, MenuIcon, MenuItem};
use bk::path_control::PathControl;
use bk::prelude::*;
use bk::views::navigation::History;
use torin::prelude::{Gaps, Position};

use crate::folder::is_folder;
use crate::localize::tr;
use crate::location::Location;
use crate::platform::Volume;
use crate::search::{ATTRIBUTES, Attribute, DATE_OPERATORS, DateOperator, Row};
use crate::view_options::use_field;
use crate::{format, icons, menus, platform};

// Finder's path bar starts at the folder's disk and ends with the one selected item, or column view's chosen items.
pub fn path_bar(
    current: &Location,
    trail: Vec<PathBuf>,
    volumes: &[Volume],
    mut history: State<History<Location>>,
    on_menu: Callback<(String, Location), ()>,
    on_drop: Callback<(Location, Vec<PathBuf>), ()>,
    home: Option<&Path>,
) -> Element {
    let mut ancestors: Vec<Location> = match current.as_local() {
        Some(path) => from_disk(path, volumes, home)
            .into_iter()
            .map(Location::Local)
            .collect(),
        // A device folder's path starts at the device, as Finder's.
        None if current.on_device().is_some() => {
            let mut chain: Vec<Location> =
                std::iter::successors(Some(current.clone()), Location::parent).collect();
            chain.reverse();
            chain
        }
        None => vec![current.clone()],
    };
    ancestors.extend(trail.into_iter().map(Location::Local));
    let targets = ancestors.clone();
    let (parts, menu_targets, drop_targets, drag_targets) = (
        ancestors.clone(),
        ancestors.clone(),
        ancestors.clone(),
        ancestors.clone(),
    );
    let style = finder_path_style(PathControlStyle::tengen());
    let control = ancestors
        .iter()
        .fold(PathControl::new(tr!("path")), |control, location| {
            let Some(path) = location.as_local() else {
                return match location {
                    Location::Recent => control.item(Symbol::Clock, tr!("recents")),
                    Location::Computer => {
                        control.item(Symbol::DesktopComputer, location.display_name())
                    }
                    Location::Network => control.item(Symbol::Network, tr!("network")),
                    Location::Applications => control.item(Symbol::AppStore, tr!("applications")),
                    _ if location.on_device().is_some_and(|(_, path)| path == "/") => {
                        control.item(Symbol::Iphone, location.display_name())
                    }
                    _ => control.item(Symbol::Folder, location.display_name()),
                };
            };
            let name = platform::display_name(path);
            match icons::icon(path, style.icon_size) {
                Some(icon) => control.image_item(icon, name),
                None => control.item(Symbol::Folder, name),
            }
        });
    // Finder draws a separator along the path bar's top edge (docs/reference/finder-window-dark.png); with it the bar is
    // 29 pt (docs/finder-window.md).
    rect()
        .width(Size::fill())
        .height(Size::px(29.0))
        .child(Divider::new())
        .child(
            rect()
                .width(Size::fill())
                .height(Size::fill())
                // Finder's last item ends 10 pt before the window's edge (measured on a deep folder).
                .padding((0.0, 10.0, 0.0, 0.0))
                .main_align(Alignment::Center)
                // Finder opens a path bar folder on a double click; a single click does nothing.
                .child(
                    control
                        .style(finder_path_style)
                        .primary_action(move |index: usize| match targets.get(index) {
                            Some(Location::Local(path)) if !is_folder(path) => platform::open(path),
                            Some(location) => history.write().push(location.clone()),
                            None => {}
                        })
                        .context_menu(
                            move |index: usize| {
                                parts
                                    .get(index)
                                    .map(menus::path_item_menu)
                                    .unwrap_or_default()
                            },
                            move |(index, id): (usize, String)| {
                                if let Some(location) = menu_targets.get(index) {
                                    on_menu.call((id, location.clone()));
                                }
                            },
                        )
                        // A folder of the path takes a drop, as Finder's path bar; the selected file at its end does not.
                        .drop_destination(move |(index, paths): (usize, Vec<PathBuf>)| {
                            if let Some(location @ Location::Local(folder)) =
                                drop_targets.get(index)
                                && is_folder(folder)
                            {
                                on_drop.call((location.clone(), paths));
                            }
                        })
                        // A part drags out its folder or file, as Finder's; a place that is no file drags nothing.
                        .draggable(move |index: usize| {
                            DragPayload::Files(
                                drag_targets
                                    .get(index)
                                    .and_then(Location::as_local)
                                    .map(Path::to_path_buf)
                                    .into_iter()
                                    .collect(),
                            )
                        }),
                ),
        )
        .into_element()
}

// The folders from the disk `path` lies on down to `path`: the root of the startup disk, or another volume's own folder;
// from `home` when given and `path` lies in it, as Finder's hidden `PathBarRootAtHome`.
fn from_disk(path: &Path, volumes: &[Volume], home: Option<&Path>) -> Vec<PathBuf> {
    let disk = home.filter(|home| path.starts_with(home)).or_else(|| {
        volumes
            .iter()
            .filter_map(|volume| volume.path.as_deref())
            .filter(|root| path.starts_with(root))
            .max_by_key(|root| root.components().count())
    });
    let mut folders: Vec<PathBuf> = path
        .ancestors()
        .filter(|folder| !folder.as_os_str().is_empty())
        .take_while(|folder| disk.is_none_or(|root| folder.starts_with(root)))
        .map(Path::to_path_buf)
        .collect();
    folders.reverse();
    folders
}

// Finder's path bar is small and gray (docs/reference/finder-window-dark.png): 11 pt secondary text and smaller icons.
fn finder_path_style(style: PathControlStyle) -> PathControlStyle {
    PathControlStyle {
        // Finder draws a segment's icon at 14 pt, AppKit's small control size (fitted pixel for pixel).
        icon_size: 14.0,
        label: StateValue::new(ShapeStyle::Role(Role::SecondaryLabel)),
        chevron: StateValue::new(ShapeStyle::Role(Role::SecondaryLabel)),
        font: SUBHEADLINE,
        ..style
    }
}

// Finder's icon size slider (docs/finder-window.md, "Status bar").
const ICON_SLIDER_WIDTH: f32 = 82.0;
pub const ICON_SIZES: std::ops::RangeInclusive<f32> = 16.0..=512.0;

// Finder's search scope bar (micro-animations.md §1): "Search:", then This Mac and the window's folder; the chosen one (`scope`: 0 This Mac, 1 the folder) is toggled.
// When it narrows, Finder's NSStackView detaches views by visibility priority (SearchScopeSlice.nib, toolbar-buttons.md §7): the scope buttons give way to a pop-up of at most 85 pt, then Save goes, then "Search:"; + stays.
pub fn scope_bar(
    folder: &Path,
    scope: State<usize>,
    save: Callback<(), ()>,
    add: Callback<(), ()>,
) -> Element {
    let (button, popup) = (ButtonStyle::tengen(), PopUpButtonStyle::tengen());
    let measure = |text: &str, font: Font| bk::menu::measure_text(text, font.size as f32);
    let button_width = |text: &str| measure(text, button.font) + 2.0 * button.padding_x;
    let popup_chrome =
        popup.leading_padding + popup.gap + popup.indicator_size + popup.trailing_padding;
    let (search, this, here) = (
        tr!("search-scope"),
        platform::this_computer_labels().0.to_string(),
        tr!("quoted", name = platform::display_name(folder)),
    );
    let popup_width = (popup_chrome + measure(&this, popup.font).max(measure(&here, popup.font)))
        .min(POPUP_MAX_WIDTH);
    let (search_width, save_width, plus_width) = (
        measure(search, FOOTNOTE) + SPACE_2,
        button_width(tr!("search-save")) + SPACE_2,
        button_width("+") + 2.0 * SPACE_2,
    );
    let toggle = |label: String, index: usize| {
        Button::new(label)
            .toggled(*scope.read() == index)
            .on_press(move |_| {
                let mut scope = scope;
                scope.set(index);
            })
            .into_element()
    };
    let row = |with_label: bool, buttons: bool, with_save: bool| {
        let save = save.clone();
        let add = add.clone();
        HStack::new()
            .spacing(SPACE_2)
            .width(Size::fill())
            .cross_align(Alignment::Center)
            .maybe_child(with_label.then(|| Text::new(search).font(FOOTNOTE)))
            .children(match buttons {
                true => vec![toggle(this.clone(), 0), toggle(here.clone(), 1)],
                false => vec![
                    PopUpButton::new(search, scope)
                        .item(this.clone())
                        .item(here.clone())
                        .width(Size::px(popup_width))
                        .into_element(),
                ],
            })
            .child(rect().width(Size::flex(1.0)))
            .maybe_child(
                with_save.then(|| Button::new(tr!("search-save")).on_press(move |_| save.call(()))),
            )
            .child(symbol_button(tr!("criteria-add"), Symbol::Plus).on_press(move |_| add.call(())))
            .into_element()
    };
    let full = search_width + button_width(&this) + button_width(&here) + 2.0 * SPACE_2;
    let compact = search_width + popup_width + SPACE_2;
    rect()
        .padding(Gaps::new(0.0, SPACE_4, 0.0, SPACE_4))
        .width(Size::fill())
        .height(Size::px(32.0))
        .center()
        .child(
            ViewThatFits::new(Axis::Horizontal)
                .candidate(full + save_width + plus_width, row(true, true, true))
                .candidate(compact + save_width + plus_width, row(true, false, true))
                .candidate(compact + plus_width, row(true, false, false))
                .candidate(0.0, row(false, false, false)),
        )
        .into_element()
}

// The most room Finder gives its narrow scope pop-up (the max-width constraint in SearchScopeSlice.nib).
const POPUP_MAX_WIDTH: f32 = 85.0;

// Finder's round − and + of the scope bar and the rows: the symbol alone, the label for accessibility.
fn symbol_button(label: &'static str, symbol: Symbol) -> Button {
    Button::new(label).label(move || Image::system(symbol))
}

/// Adds a criteria row after the row `after`, or at the end.
pub fn add_criterion(mut rows: State<Vec<Row>>, after: Option<u64>) {
    let id = rows.peek().iter().map(|row| row.id + 1).max().unwrap_or(0);
    let mut rows = rows.write();
    let at = after
        .and_then(|after| rows.iter().position(|row| row.id == after))
        .map_or(rows.len(), |index| index + 1);
    rows.insert(at, Row::new(id));
}

/// Finder's criteria rows under the scope bar (search.md): each row's pop-ups and value, then − and +.
pub fn criteria_bar(rows: State<Vec<Row>>) -> Element {
    let ids: Vec<u64> = rows.read().iter().map(|row| row.id).collect();
    VStack::new()
        .spacing(0.0)
        .width(Size::fill())
        .children(ids.into_iter().map(|id| {
            rect()
                .key(id)
                .width(Size::fill())
                .child(CriteriaRow { rows, id })
                .into_element()
        }))
        .into_element()
}

#[derive(PartialEq)]
struct CriteriaRow {
    rows: State<Vec<Row>>,
    id: u64,
}

// A field of the row `id` as a control's state; the row may be gone while a removal renders.
fn row_field<T: Clone + Default + PartialEq + 'static>(
    rows: State<Vec<Row>>,
    id: u64,
    read: fn(&Row) -> T,
    write: fn(&mut Row, T),
) -> State<T> {
    use_field(
        rows,
        move |rows| {
            rows.iter()
                .find(|row| row.id == id)
                .map(read)
                .unwrap_or_default()
        },
        move |rows, value| {
            if let Some(row) = rows.iter_mut().find(|row| row.id == id) {
                write(row, value);
            }
        },
    )
}

impl Component for CriteriaRow {
    fn render(&self) -> impl IntoElement {
        let (rows, id) = (self.rows, self.id);
        let attribute = row_field(
            rows,
            id,
            |row| {
                ATTRIBUTES
                    .iter()
                    .position(|attribute| *attribute == row.attribute)
                    .unwrap_or(0)
            },
            |row, index| {
                row.attribute = ATTRIBUTES[index];
                row.operator = 0;
                row.value.clear();
            },
        );
        let operator = row_field(
            rows,
            id,
            |row| row.operator,
            |row, index| row.operator = index,
        );
        let value = row_field(
            rows,
            id,
            |row| row.value.clone(),
            |row, value| row.value = value,
        );
        let unit = row_field(rows, id, |row| row.unit, |row, index| row.unit = index);
        let popup = |label: &'static str, selection: State<usize>, items: Vec<&'static str>| {
            items
                .into_iter()
                .fold(PopUpButton::new(label, selection), |popup, item| {
                    popup.item(item)
                })
                .size(ControlSize::Small)
                .into_element()
        };
        let text = |text: &'static str| Text::new(text).font(FOOTNOTE).into_element();
        let field = |width: f32, placeholder: &'static str| {
            TextField::new(value, placeholder)
                .size(ControlSize::Small)
                .width(Size::px(width))
                .into_element()
        };
        let attributes = vec![
            tr!("criteria-kind"),
            tr!("criteria-modified"),
            tr!("criteria-created"),
            tr!("criteria-name"),
            tr!("criteria-contents"),
        ];
        let rest: Vec<Element> = match ATTRIBUTES[*attribute.read()] {
            Attribute::Kind => vec![
                text(tr!("criteria-is")),
                popup(
                    tr!("criteria-kind"),
                    operator,
                    vec![
                        tr!("criteria-kind-any"),
                        tr!("criteria-kind-application"),
                        tr!("criteria-kind-archive"),
                        tr!("criteria-kind-document"),
                        tr!("criteria-kind-folder"),
                        tr!("criteria-kind-image"),
                        tr!("criteria-kind-movie"),
                        tr!("criteria-kind-music"),
                        tr!("criteria-kind-pdf"),
                        tr!("criteria-kind-presentation"),
                        tr!("criteria-kind-text"),
                    ],
                ),
            ],
            Attribute::Modified | Attribute::Created => {
                let operators = popup(
                    tr!("criteria-is"),
                    operator,
                    vec![
                        tr!("criteria-within-last"),
                        tr!("criteria-exactly"),
                        tr!("criteria-before"),
                        tr!("criteria-after"),
                        tr!("criteria-today"),
                        tr!("criteria-yesterday"),
                        tr!("criteria-this-week"),
                        tr!("criteria-this-month"),
                        tr!("criteria-this-year"),
                    ],
                );
                let mut parts = vec![text(tr!("criteria-is")), operators];
                // The operator still holds the Kind row's index until the attribute's reset reaches it.
                match DATE_OPERATORS.get(*operator.read()) {
                    Some(DateOperator::WithinLast) => parts.extend([
                        field(44.0, ""),
                        popup(
                            tr!("criteria-days"),
                            unit,
                            vec![
                                tr!("criteria-days"),
                                tr!("criteria-weeks"),
                                tr!("criteria-months"),
                                tr!("criteria-years"),
                            ],
                        ),
                    ]),
                    Some(DateOperator::Exactly | DateOperator::Before | DateOperator::After) => {
                        parts.push(field(96.0, tr!("criteria-date-format")))
                    }
                    _ => {}
                }
                parts
            }
            Attribute::Name | Attribute::Contents => {
                vec![text(tr!("criteria-contains")), field(180.0, "")]
            }
        };
        HStack::new()
            .spacing(SPACE_2)
            .padding(Gaps::new(0.0, SPACE_4, 0.0, SPACE_4))
            .width(Size::fill())
            .height(Size::px(32.0))
            .cross_align(Alignment::Center)
            .child(popup(tr!("criteria-kind"), attribute, attributes))
            .children(rest)
            .child(rect().width(Size::flex(1.0)))
            .child(
                symbol_button(tr!("criteria-remove"), Symbol::Minus).on_press(move |_| {
                    let mut rows = rows;
                    rows.write().retain(|row| row.id != id);
                }),
            )
            .child(
                symbol_button(tr!("criteria-add"), Symbol::Plus)
                    .on_press(move |_| add_criterion(rows, Some(id))),
            )
    }
}

/// Finder's title path menu (macOS 27.2): the folder, checked, then each folder holding it up to the disk, with icons.
/// A row's id is its folder's URI, as a name need not be UTF-8.
pub fn path_menu(current: &Location) -> Vec<MenuItem> {
    let Some(path) = current.as_local() else {
        return Vec::new();
    };
    path.ancestors()
        .filter(|path| !path.as_os_str().is_empty())
        .enumerate()
        .map(|(depth, path)| {
            let row = MenuItem::action(bk::portal::file_uri(path), platform::display_name(path))
                .with_check(CheckState::Checkbox(depth == 0));
            match icons::icon(path, 16.0) {
                Some(icon) => row.with_icon(MenuIcon::Image(icon)),
                None => row.with_icon(MenuIcon::System(Symbol::Folder)),
            }
        })
        .collect()
}

/// Finder's status bar, in points: the window grows by it when the bar shows.
pub const STATUS_BAR_HEIGHT: f32 = 28.0;

pub fn status_bar(
    space: Option<u64>,
    count: usize,
    selected: usize,
    icon_size: Option<State<f32>>,
) -> Element {
    let space = space.map(format::byte_count);
    let items = match selected {
        0 => tr!("status-items", count = count),
        _ => tr!("status-selected", selected = selected, count = count),
    };
    // A virtual place lies on no single volume, and a volume that does not answer gives no free space: items alone.
    let full = match space {
        Some(space) => tr!("status", items = items.clone(), space = space),
        None => items.clone(),
    };
    let line = |text: String| {
        rect()
            .width(Size::fill())
            .center()
            .child(Text::new(text).font(FOOTNOTE))
    };
    // Finder keeps the line centered and drops the free space once it would run under the slider (bench narrow pair).
    let inset = match icon_size {
        Some(_) => SPACE_4 + ICON_SLIDER_WIDTH + SPACE_2,
        None => SPACE_4,
    };
    rect()
        .width(Size::fill())
        .height(Size::px(STATUS_BAR_HEIGHT))
        .center()
        .child(
            rect()
                .width(Size::fill())
                .padding(Gaps::new(0.0, inset, 0.0, inset))
                .child(
                    ViewThatFits::new(Axis::Horizontal)
                        .candidate(
                            bk::menu::measure_text(&full, FOOTNOTE.size as f32),
                            line(full),
                        )
                        .candidate(0.0, line(items)),
                ),
        )
        .maybe_child(icon_size.map(|size| {
            rect()
                .position(Position::new_absolute().top(0.0).right(SPACE_4))
                .height(Size::px(STATUS_BAR_HEIGHT))
                .center()
                .child(
                    Slider::new(tr!("icon-size"), size)
                        .range(ICON_SIZES)
                        .size(ControlSize::Small)
                        .style(|style: SliderStyle| SliderStyle {
                            width: ICON_SLIDER_WIDTH,
                            ..style
                        }),
                )
        }))
        .into_element()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    #[test]
    fn a_path_menu_row_opens_its_folder_whatever_bytes_its_name_has() {
        use std::os::unix::ffi::OsStrExt;
        let folder = Path::new("/srv").join(std::ffi::OsStr::from_bytes(b"caf\xe9 #1"));
        let current = Location::Local(folder.join("fotos"));
        let shown = Rc::new(RefCell::new(Vec::new()));
        // The rows' icons are drawn at a window's scale.
        let app = Application::new("com.example.bars").window("Path", {
            let (current, shown) = (current.clone(), shown.clone());
            move || {
                shown.replace(path_menu(&current));
                rect()
            }
        });
        bk::testing::TestWindow::new(app, torin::prelude::Size2D::new(100.0, 100.0));
        let opened: Vec<Option<Location>> = shown
            .take()
            .iter()
            .map(|row| match row {
                MenuItem::Action { id, .. } => Location::parse(id),
                _ => None,
            })
            .collect();
        let folders = current.as_local().unwrap().ancestors();
        assert_eq!(
            opened,
            folders
                .map(|folder| Some(Location::Local(folder.to_path_buf())))
                .collect::<Vec<_>>()
        );
    }

    fn volume(path: &str) -> Volume {
        Volume {
            name: String::new(),
            path: Some(PathBuf::from(path)),
            ejectable: path != "/",
            id: String::new(),
        }
    }

    #[test]
    fn the_path_starts_at_the_disk_the_folder_lies_on() {
        let volumes = [volume("/"), volume("/Volumes/Ext-SSD")];
        let start = |path: &str| from_disk(Path::new(path), &volumes, None)[0].clone();
        assert_eq!(
            start("/Volumes/Ext-SSD/Dev/src"),
            PathBuf::from("/Volumes/Ext-SSD")
        );
        assert_eq!(start("/Users/humbe"), PathBuf::from("/"));
        assert_eq!(
            from_disk(Path::new("/Volumes/Ext-SSD"), &volumes, None).len(),
            1
        );
        assert_eq!(from_disk(Path::new("/a/b"), &[], None).len(), 3);
        let home = Some(Path::new("/home/ana"));
        assert_eq!(
            from_disk(Path::new("/home/ana/Fotos"), &[], home),
            vec![PathBuf::from("/home/ana"), PathBuf::from("/home/ana/Fotos")]
        );
        assert_eq!(from_disk(Path::new("/srv/x"), &[], home).len(), 3);
    }
}
