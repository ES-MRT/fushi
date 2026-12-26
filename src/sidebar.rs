use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::{fs, io};

use bk::app::{Publisher, set_default, use_published};
use bk::drag::{DragEnd, DragOperation, DragPayload};
use bk::menu::MenuItem;
use bk::prelude::*;
use bk::sidebar::SidebarSection;
use torin::prelude::Gaps;

use crate::ID;
use crate::localize::tr;
use crate::location::Location;
use crate::menus::{
    EJECT, EMPTY_TRASH, GET_INFO, OPEN_IN_NEW_TAB, REMOVE_FROM_SIDEBAR, SHOW_IN_ENCLOSING_FOLDER,
    bare, labeled,
};
use crate::places::{Place, PlaceKind};
use crate::platform::{self, bookmarks};
use crate::settings::{Preferences, TagSidebar};

const FAVORITES: [PlaceKind; 7] = [
    PlaceKind::Applications,
    PlaceKind::Desktop,
    PlaceKind::Documents,
    PlaceKind::Downloads,
    PlaceKind::Movies,
    PlaceKind::Music,
    PlaceKind::Pictures,
];
const LOCATIONS: [PlaceKind; 3] = [PlaceKind::Home, PlaceKind::Computer, PlaceKind::Trash];

pub fn place_symbol(kind: PlaceKind) -> Symbol {
    match kind {
        PlaceKind::Applications => Symbol::AppStore,
        PlaceKind::Desktop => Symbol::MenubarDockRectangle,
        PlaceKind::Documents => Symbol::Document,
        PlaceKind::Downloads => Symbol::ArrowDownCircle,
        PlaceKind::Movies => Symbol::Film,
        PlaceKind::Music => Symbol::MusicNote,
        PlaceKind::Pictures => Symbol::Photo,
        PlaceKind::Home => Symbol::House,
        PlaceKind::Computer => Symbol::InternalDrive,
        PlaceKind::Trash => Symbol::Trash,
    }
}

// The Trash folder is named by its role: its path ends in "files" on Linux and ".Trash" on macOS.
pub fn place_name(places: &[Place], path: &Path) -> String {
    match places.iter().find(|place| place.path == path) {
        Some(place) if place.kind == PlaceKind::Trash => place.kind.title().to_owned(),
        _ => platform::display_name(path),
    }
}

pub fn place_of(places: &[Place], kind: PlaceKind) -> Option<PathBuf> {
    places
        .iter()
        .find(|place| place.kind == kind)
        .map(|place| place.path.clone())
}

/// The window title's name for `location`: a place's own name for a folder, Recents or the tag otherwise.
pub fn location_name(places: &[Place], location: &Location) -> String {
    match location.as_local() {
        Some(path) => place_name(places, path),
        None => location.display_name(),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn sidebar(
    places: &[Place],
    preferences: &Preferences,
    place: State<Location>,
    volumes: &[platform::Volume],
    user_favorites: &[PathBuf],
    phones: &[crate::idevice::Phone],
    on_eject: Callback<platform::Volume, ()>,
    on_eject_phone: Callback<String, ()>,
    on_drop: Callback<(Location, Vec<PathBuf>), ()>,
    // An open panel's rows have no menu and no Eject.
    on_menu: Option<Callback<(String, Location), ()>>,
) -> Sidebar {
    let shown = |kinds: &[PlaceKind]| -> Vec<Place> {
        kinds
            .iter()
            .filter(|&&kind| preferences.shows(kind))
            .filter_map(|&kind| places.iter().find(|place| place.kind == kind).cloned())
            .collect()
    };
    let trash_folder = place_of(places, PlaceKind::Trash);
    let menu_of = |row: SidebarItem, location: Location, removable: bool, kind: RowKind| {
        // A folder, a volume, the Trash or a tag takes a drop, as Finder's sidebar; Recents and the computer do not.
        let takes_drop = match &location {
            Location::Local(path) => !crate::live::on_silent_volume(path) && path.is_dir(),
            Location::Tag(_) => true,
            _ => false,
        };
        let row = match takes_drop {
            true => {
                let (target, on_drop) = (location.clone(), on_drop.clone());
                // A row dragged inside the sidebar only finds its place between the rows, as Finder's.
                row.drop_destination(move |paths: Vec<PathBuf>| {
                    if !SIDEBAR_DRAG.get() {
                        on_drop.call((target.clone(), paths))
                    }
                })
            }
            false => row,
        };
        let kind = match trash_folder.is_some() && location.as_local() == trash_folder.as_deref() {
            true => RowKind::Trash,
            false => kind,
        };
        match &on_menu {
            Some(on_menu) => with_menu(row, location, removable, kind, on_menu.clone()),
            None => row,
        }
    };
    let menu = |row: SidebarItem, location: Location, removable: bool| {
        menu_of(row, location, removable, RowKind::Place)
    };
    let applications = (platform::LISTS_APPLICATIONS && preferences.shows(PlaceKind::Applications))
        .then(|| {
            let row = SidebarItem::new(tr!("applications"))
                .symbol(place_symbol(PlaceKind::Applications))
                .tag(place, Location::Applications)
                .style(finder_glyph);
            menu(row, Location::Applications, true)
        });
    let own_favorites = usize::from(applications.is_some()) + shown(&FAVORITES).len();
    let movable = user_favorites.to_vec();
    let favorites = shown(&FAVORITES).into_iter().map(|entry| {
        let location = Location::Local(entry.path.clone());
        let row = SidebarItem::new(place_name(places, &entry.path))
            .symbol(place_symbol(entry.kind))
            .tag(place, location.clone())
            .style(finder_glyph);
        menu(dragged_out(row, &entry.path, |_| {}), location, true)
    });
    // The user's favorites follow Finder's own, as Add to Sidebar appends them.
    let added = user_favorites.iter().map(|path| {
        let location = Location::Local(path.clone());
        let row = SidebarItem::new(platform::display_name(path))
            .symbol(match path.is_dir() {
                true => Symbol::Folder,
                false => Symbol::Document,
            })
            .tag(place, location.clone())
            .style(finder_glyph);
        // A favorite dragged between the rows moves there (`place_favorites`); dropped where nothing takes it, it
        // leaves the sidebar, as Finder's.
        let left = path.clone();
        let row = dragged_out(row, path, move |end: DragEnd| {
            if end.operation == DragOperation::None {
                let _ = forget_favorite(&left);
            }
        });
        menu(row, location, true)
    });
    // Saved searches follow, as Finder's save sheet adds a Smart Folder to Favorites.
    let searches = preferences.saved_searches.iter().map(|path| {
        let location = Location::Local(path.clone());
        let name = path
            .file_stem()
            .map_or_else(String::new, |stem| stem.to_string_lossy().into_owned());
        let row = SidebarItem::new(name)
            .symbol(Symbol::GearShape)
            .tag(place, location.clone())
            .style(finder_glyph);
        menu(row, location, true)
    });
    let favorites = applications
        .into_iter()
        .chain(favorites)
        .chain(added)
        .chain(searches);
    let tags_expanded = use_state(|| preferences.sidebar_tags_open);
    // Finder keeps the Tags section open or folded across launches (`SidebarTagsSctionDisclosedState`): saved when it
    // changes, never when a window opens.
    let mut saved = use_state(|| preferences.sidebar_tags_open);
    use_side_effect(move || {
        let open = *tags_expanded.read();
        if *saved.peek() != open {
            saved.set(open);
            let _ = set_default(ID, "sidebar_tags_open", &open);
        }
    });
    let mounted: Vec<(platform::Volume, PathBuf)> = volumes
        .iter()
        .filter(|volume| preferences.shows_volume(volume))
        .filter_map(|volume| Some((volume.clone(), volume.path.clone()?)))
        .collect();
    let drives = mounted.into_iter().map(|(volume, path)| {
        let on_eject = on_eject.clone();
        let symbol = match (volume.id.is_empty(), volume.ejectable) {
            (true, _) if platform::cloud_storage(&path) => Symbol::ICloud,
            (true, _) => Symbol::Network,
            (false, true) => Symbol::ExternalDrive,
            (false, false) => Symbol::InternalDrive,
        };
        let silent = crate::live::on_silent_volume(&path);
        let location = Location::Local(path.clone());
        let row = SidebarItem::new(volume.name.clone())
            .symbol(symbol)
            .style(gray_symbol);
        // Opening a volume that does not answer would wait on it, so its row only shows it.
        let row = match silent {
            true => row.style(|style| SidebarItemStyle {
                label: StateValue::new(ShapeStyle::Role(Role::TertiaryLabel)),
                symbol: StateValue::new(ShapeStyle::Role(Role::TertiaryLabel)),
                ..style
            }),
            false => dragged_out(row.tag(place, location.clone()), &path, |_| {}),
        };
        // shortcut: Settings ▸ Sidebar hides volumes by kind, so one volume cannot be removed; enable it when the
        // settings keep hidden volumes by id.
        let eject = volume.ejectable.then(|| volume.name.clone());
        let row = menu_of(row, location, false, RowKind::Volume(eject));
        match volume.ejectable && on_menu.is_some() {
            true => row.on_eject(move |_| on_eject.call(volume.clone())),
            false => row,
        }
    });
    // Finder lists an iPhone, iPad or iPod under Locations with an Eject button, per «CDs, DVDs, and iOS Devices».
    let devices = phones
        .iter()
        .filter(|_| preferences.sidebar_ios_devices)
        .map(|phone| {
            let location = Location::Remote(crate::location::Remote::device(&phone.udid));
            let name = location.display_name();
            let (udid, on_eject) = (phone.udid.clone(), on_eject_phone.clone());
            SidebarItem::new(name)
                .symbol(Symbol::Iphone)
                .style(gray_symbol)
                .tag(place, location)
                .on_eject(move |_| on_eject.call(udid.clone()))
        })
        .collect::<Vec<_>>();
    let tags: Vec<SidebarItem> = preferences
        .sidebar_tags()
        .into_iter()
        .map(|tag| {
            let location = Location::Tag(tag.name.clone());
            let row = menu(
                SidebarItem::new(tag.name.clone()).tag(place, location.clone()),
                location,
                true,
            );
            // Finder's dot here is flat in the system color, not the views' paler fill.
            match tag.color {
                Some(color) => {
                    let rgba = color.rim();
                    row.symbol(Symbol::CircleFill)
                        .style(move |style| SidebarItemStyle {
                            symbol: StateValue::new(ShapeStyle::Color(rgba)),
                            symbol_size: TAG_DOT,
                            ..finder_glyph(style)
                        })
                }
                None => row.symbol(Symbol::Circle).style(|style| SidebarItemStyle {
                    symbol_size: TAG_DOT,
                    ..gray_symbol(style)
                }),
            }
        })
        .collect();
    let computer = preferences.sidebar_this_computer.then(|| {
        let row = SidebarItem::new(Location::Computer.display_name())
            .symbol(Symbol::DesktopComputer)
            .tag(place, Location::Computer)
            .style(gray_symbol);
        menu(row, Location::Computer, true)
    });
    let (before_trash, trash) = shown(&LOCATIONS)
        .into_iter()
        .partition::<Vec<_>, _>(|entry| entry.kind != PlaceKind::Trash);
    let row = |entry: Place| {
        let location = Location::Local(entry.path.clone());
        let row = gray_row(place_name(places, &entry.path), entry.clone(), place);
        let row = match entry.kind {
            PlaceKind::Trash => row,
            _ => dragged_out(row, &entry.path, |_| {}),
        };
        menu(row, location, true)
    };
    let (home, disks) = before_trash
        .into_iter()
        .partition::<Vec<_>, _>(|entry| entry.kind == PlaceKind::Home);
    let locations = home
        .into_iter()
        .map(row)
        .chain(computer)
        .chain(disks.into_iter().map(row))
        .chain(drives)
        .chain(devices)
        .chain(trash.into_iter().map(row));
    // Finder 27 puts Recents first, outside any section (docs/finder-window.md, "Rows in order").
    Sidebar::new()
        .traffic_lights(true)
        .maybe_child(preferences.sidebar_recents.then(|| {
            let row = SidebarItem::new(tr!("recents"))
                .symbol(Symbol::Clock)
                .style(finder_glyph)
                .tag(place, Location::Recent)
                .margin(Gaps::new(
                    0.0,
                    0.0,
                    SidebarSectionStyle::tengen().margin_bottom,
                    0.0,
                ));
            menu(row, Location::Recent, true)
        }))
        .child(
            SidebarSection::new(tr!("favorites"))
                // A folder dropped on Favorites joins them; dropping between rows to place it needs BK API.
                // Items dropped between the rows join the user's favorites there; Finder's own come first.
                .on_insert(move |(before, mut paths): (usize, Vec<PathBuf>)| {
                    // Finder's own places and the volumes keep their rows; only the user's favorites move.
                    if SIDEBAR_DRAG.get() {
                        paths.retain(|path| movable.contains(path));
                    }
                    let _ = place_favorites(before.saturating_sub(own_favorites), &paths);
                })
                .children(favorites),
        )
        .child(SidebarSection::new(tr!("locations")).children(locations))
        .maybe_child((!tags.is_empty()).then(|| {
            // Built from Finder's known behaviour, not measured on this Mac: it needs a click in Finder.
            let all_tags = SidebarItem::new(tr!("all-tags-row"))
                .symbol(Symbol::CircleBadge2)
                .tag(place, Location::AllTags)
                .style(gray_symbol);
            SidebarSection::new(tr!("tags"))
                .is_expanded(tags_expanded)
                .children(tags)
                .child(all_tags)
        }))
}

/// What a sidebar row's menu adds to Finder's measured one: a volume's Eject, the Trash's Empty Trash.
enum RowKind {
    Place,
    /// The volume's name when it ejects.
    Volume(Option<String>),
    Trash,
}

// Finder's menu of a sidebar row (docs/finder-behavior/context-menus.md, "Sidebar item"), without the Dock's item.
// A folder's Show in Enclosing Folder and Get Info, a volume's Eject and the Trash's Empty Trash are not measured.
fn with_menu(
    row: SidebarItem,
    location: Location,
    removable: bool,
    kind: RowKind,
    on_menu: Callback<(String, Location), ()>,
) -> SidebarItem {
    let path = location.as_local();
    let mut menu = vec![OPEN_IN_NEW_TAB.item(true)];
    match (&kind, path) {
        (RowKind::Place, Some(path)) => {
            menu.push(SHOW_IN_ENCLOSING_FOLDER.item(path.parent().is_some()))
        }
        (RowKind::Volume(Some(name)), _) => menu.push(labeled(
            EJECT.item(true),
            tr!("eject-volume", name = name.as_str()),
        )),
        _ => {}
    }
    menu.extend([MenuItem::Separator, REMOVE_FROM_SIDEBAR.item(removable)]);
    if let RowKind::Trash = kind {
        menu.extend([MenuItem::Separator, EMPTY_TRASH.item(true)]);
    }
    if path.is_some() {
        menu.extend([MenuItem::Separator, GET_INFO.item(true)]);
    }
    row.context_menu(bare(menu), move |id: String| {
        on_menu.call((id, location.clone()))
    })
}

/// Remove from Sidebar: unticks the row's box in Settings ▸ Sidebar, or never shows its tag there.
pub fn remove(places: &[Place], preferences: &Preferences, location: &Location) -> io::Result<()> {
    let favorites = read_favorites();
    if let Some(path) = location
        .as_local()
        .filter(|path| favorites.iter().any(|kept| kept == path))
    {
        return forget_favorite(path);
    }
    if let Some(path) = location
        .as_local()
        .filter(|path| preferences.saved_searches.iter().any(|kept| kept == path))
    {
        let kept: Vec<&PathBuf> = preferences
            .saved_searches
            .iter()
            .filter(|kept| *kept != path)
            .collect();
        return set_default(ID, "saved_searches", &kept);
    }
    match location {
        Location::Recent => set_default(ID, "sidebar_recents", &false),
        Location::Applications => set_default(ID, "sidebar_applications", &false),
        Location::Computer => set_default(ID, "sidebar_this_computer", &false),
        Location::Tag(name) => {
            let mut tags = preferences.tags.clone();
            tags.iter_mut()
                .filter(|tag| tag.name == *name)
                .for_each(|tag| tag.sidebar = TagSidebar::Never);
            set_default(ID, "tags", &tags)
        }
        _ => match places
            .iter()
            .find(|place| location.as_local() == Some(place.path.as_path()))
        {
            Some(place) => set_default(ID, Preferences::sidebar_key(place.kind), &false),
            None => Ok(()),
        },
    }
}

// Every window's sidebar watches the favorites, so an Add to Sidebar shows in all of them.
thread_local! {
    static SIDEBAR_DRAG: Cell<bool> = const { Cell::new(false) };
    static WATCHERS: RefCell<HashMap<u64, Publisher<Vec<PathBuf>>>> = RefCell::new(HashMap::new());
    static NEXT_WATCHER: Cell<u64> = const { Cell::new(0) };
}

/// The user's favorites, kept current in a window.
// shortcut: another app's change to the file shows at the next launch; watch the file's folder if that matters.
pub fn use_favorites() -> State<Vec<PathBuf>> {
    let key = use_hook(|| NEXT_WATCHER.replace(NEXT_WATCHER.get() + 1));
    // The file is read once per window: the initial value counts at the first render only.
    let favorites = use_published(use_hook(read_favorites), move |publisher| {
        WATCHERS.with(|watchers| watchers.borrow_mut().insert(key, publisher));
    });
    use_drop(move || {
        WATCHERS.with(|watchers| watchers.borrow_mut().remove(&key));
    });
    favorites
}

fn read_favorites() -> Vec<PathBuf> {
    read_bookmarks().map_or_else(|_| Vec::new(), |text| bookmarks::parse(&text))
}

/// The bookmarks file, lossily for a label in another encoding; only a missing file reads as empty, so a failed read
/// never lets `set_favorites` rewrite it without the user's other bookmarks.
fn read_bookmarks() -> io::Result<String> {
    match fs::read(platform::bookmarks_file()) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error),
    }
}

/// Add to Sidebar: appends the items the favorites do not hold yet.
pub fn add_favorites(paths: &[PathBuf]) -> io::Result<()> {
    let mut favorites = read_favorites();
    let new: Vec<PathBuf> = paths
        .iter()
        .filter(|path| !favorites.contains(path))
        .cloned()
        .collect();
    if new.is_empty() {
        return Ok(());
    }
    favorites.extend(new);
    set_favorites(favorites)
}

fn forget_favorite(path: &Path) -> io::Result<()> {
    set_favorites(
        read_favorites()
            .into_iter()
            .filter(|kept| kept != path)
            .collect(),
    )
}

/// Items dropped between the favorites: each takes its place before the `at`th one, a favorite moving from where it was.
pub fn place_favorites(at: usize, paths: &[PathBuf]) -> io::Result<()> {
    set_favorites(placed(read_favorites(), at, paths))
}

fn placed(favorites: Vec<PathBuf>, at: usize, paths: &[PathBuf]) -> Vec<PathBuf> {
    let at = favorites
        .iter()
        .take(at)
        .filter(|kept| !paths.contains(kept))
        .count();
    let mut rest: Vec<PathBuf> = favorites
        .into_iter()
        .filter(|kept| !paths.contains(kept))
        .collect();
    rest.splice(at..at, paths.iter().cloned());
    rest
}

fn set_favorites(favorites: Vec<PathBuf>) -> io::Result<()> {
    let file = platform::bookmarks_file();
    let contents = read_bookmarks()?;
    ctappearance::replace_file(
        &file,
        bookmarks::write(&contents, &favorites).as_bytes(),
        0o644,
    )?;
    WATCHERS.with(|watchers| {
        watchers
            .borrow()
            .values()
            .for_each(|publisher| publisher.send(favorites.clone()))
    });
    Ok(())
}

// Finder tints the Favorites symbols with the accent and leaves the Locations ones gray.
// A row carries its file out as the views' items do (`text/uri-list` on Linux), so the Dock keeps a dropped folder.
fn dragged_out(row: SidebarItem, path: &Path, on_end: impl Fn(DragEnd) + 'static) -> SidebarItem {
    let path = path.to_path_buf();
    row.draggable(
        move || {
            SIDEBAR_DRAG.set(true);
            DragPayload::Files(vec![path.clone()])
        },
        move |end: DragEnd| {
            SIDEBAR_DRAG.set(false);
            on_end(end)
        },
    )
}

fn gray_row(name: String, entry: Place, place: State<Location>) -> SidebarItem {
    SidebarItem::new(name)
        .symbol(place_symbol(entry.kind))
        .tag(place, Location::Local(entry.path))
        .style(gray_symbol)
}

fn gray_symbol(style: SidebarItemStyle) -> SidebarItemStyle {
    finder_glyph(SidebarItemStyle {
        symbol: StateValue::new(ShapeStyle::Role(Role::SecondaryLabel)),
        ..style
    })
}

// The circle at this size is Finder's 12 pt tag dot, 13 px with its edge (owner capture 16), centred where a glyph is.
const TAG_DOT: f32 = 16.0;

// Finder centers a row's symbol on x 29.5 and floors its origin, a point right of the kit's; the title stays put.
// Its outline rows are 32 pt, AppKit's; the kit's 28 pt rows are SwiftUI's List (docs/finder-window.md, «Sidebar»).
fn finder_glyph(style: SidebarItemStyle) -> SidebarItemStyle {
    SidebarItemStyle {
        height: 32.0,
        padding_x: style.padding_x + 1.0,
        spacing: style.spacing - 1.0,
        ..style
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names
            .iter()
            .map(|name| PathBuf::from(format!("/home/ana/{name}")))
            .collect()
    }

    #[test]
    fn a_dropped_item_takes_its_place_and_a_favorite_moves_there() {
        let favorites = paths(&["A", "B", "C"]);
        assert_eq!(
            placed(favorites.clone(), 1, &paths(&["N"])),
            paths(&["A", "N", "B", "C"])
        );
        assert_eq!(
            placed(favorites.clone(), 9, &paths(&["N"])),
            paths(&["A", "B", "C", "N"])
        );
        assert_eq!(
            placed(favorites.clone(), 0, &paths(&["C"])),
            paths(&["C", "A", "B"])
        );
        assert_eq!(
            placed(favorites, 3, &paths(&["A"])),
            paths(&["B", "C", "A"])
        );
    }
}
