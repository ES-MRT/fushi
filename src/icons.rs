use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::Metadata;
use std::hash::Hash;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, Weak, mpsc};

use bk::app::use_watched;
use bk::platform::{Timers, WakeHandle};
use bk::prelude::{Bytes, Platform, State, WritableUtils, use_drop, use_hook, use_state};
use bk::styles::Rgba;
use ctappearance::{appearance_path, load_appearance};

use crate::folder_style::{
    self, Adornment, EMOJI_CENTER, EMOJI_SIZE, SYMBOL_BOX, SYMBOL_CENTER, Style,
};
use crate::platform::{self, lock};
use crate::tags::{self, TagColor};

type Key = (PathBuf, u32);

// Drawn icons by item; past ICON_BYTES, or once the icon theme changes (`icon_revision`), they start again, as a folder
// of 100,000 items would otherwise keep every icon it drew.
struct Drawn<K> {
    icons: HashMap<K, Option<Bytes>>,
    bytes: usize,
    revision: u64,
}
const ICON_BYTES: usize = 128 << 20;

impl<K: Hash + Eq> Drawn<K> {
    fn new() -> Self {
        Self {
            icons: HashMap::new(),
            bytes: 0,
            revision: platform::icon_revision(),
        }
    }

    fn get(&mut self, key: K, draw: impl FnOnce() -> Option<Bytes>) -> Option<Bytes> {
        if self.revision != platform::icon_revision() || self.bytes > ICON_BYTES {
            *self = Self::new();
        }
        let bytes = &mut self.bytes;
        self.icons
            .entry(key)
            .or_insert_with(|| {
                let drawn = draw();
                *bytes += drawn.as_ref().map_or(0, Bytes::len);
                drawn
            })
            .clone()
    }
}

thread_local! {
    static CACHE: RefCell<Drawn<Key>> = RefCell::new(Drawn::new());
    static KINDS: RefCell<Drawn<Key>> = RefCell::new(Drawn::new());
    static PICTURES: RefCell<Drawn<(Key, bool)>> = RefCell::new(Drawn::new());
    // Customize Folder's symbols by name, as the platform draws them.
    static SYMBOLS: RefCell<HashMap<String, Option<Bytes>>> = RefCell::new(HashMap::new());
    static THUMBNAILS_ARRIVED: Cell<u64> = const { Cell::new(0) };
    // Where that count stood when each item's icon last changed, and when all of them did.
    static CHANGED: RefCell<HashMap<PathBuf, u64>> = RefCell::new(HashMap::new());
    static ALL_CHANGED: Cell<u64> = const { Cell::new(0) };
    static RESTYLES: Cell<u64> = const { Cell::new(0) };
    // The tags that tint a folder, by name; none while Settings ▸ Tags turns folder tints off.
    static TINTS: RefCell<Vec<(String, TagColor)>> = const { RefCell::new(Vec::new()) };
    // The page each document's icon shows after its page arrows turned it, while Fushi runs.
    static SHOWN_PAGES: RefCell<HashMap<PathBuf, u32>> = RefCell::new(HashMap::new());
}

// Each listed item's last status-change time: writing its tags, records or image changes it. A folder lists on a
// thread of its own.
// shortcut: emptied whole at STATUS_KEPT, so a change in that moment draws no new icon; age entries if that shows.
static STATUS: Mutex<BTreeMap<PathBuf, (i64, i64)>> = Mutex::new(BTreeMap::new());
const STATUS_KEPT: usize = 200_000;

// The items whose icons Fushi changed (tags, Customize Folder, an image), and how to wake each view still open.
static RESTYLED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static WAKERS: Mutex<Vec<Weak<WakeHandle>>> = Mutex::new(Vec::new());

// Icons are drawn at the window's scale and their own size, as Finder draws its 14 pt path bar and 16 pt list icons
// from the artwork for that size; past 64 pixels the next power of two keeps the icon size slider from caching a
// picture per pixel.
fn pixels(size: f32) -> u32 {
    let backing = *Platform::get().current_window().scale_factor.read() as f32;
    let exact = (size * backing).round().max(1.0) as u32;
    if exact <= 64 {
        exact
    } else {
        exact.next_power_of_two()
    }
}

pub fn icon(path: &Path, size: f32) -> Option<Bytes> {
    if let Ok(name) = path.strip_prefix(tags::TAG_ROWS) {
        return Some(tag_row_icon(&name.to_string_lossy()));
    }
    if crate::live::on_silent_volume(path) {
        return None;
    }
    let stand_in = device_stand_in(path);
    let path = stand_in.as_deref().unwrap_or(path);
    let pixels = pixels(size);
    CACHE.with(|cache| {
        cache.borrow_mut().get((path.to_path_buf(), pixels), || {
            style(path)
                .filter(|_| !platform::is_package(path))
                .and_then(|style| styled(&style, pixels))
                .or_else(|| platform::icon(path, pixels, true))
                .map(Bytes::from)
        })
    })
}

// An item on an iOS device has no local file to draw: a folder takes a plain folder's icon, a file the icon of a
// missing file of its name.
fn device_stand_in(path: &Path) -> Option<PathBuf> {
    let item = crate::location::device_item(path)?;
    let (udid, on_device) = item.on_device()?;
    Some(match crate::idevice::is_folder(udid, &on_device) {
        true => std::env::temp_dir(),
        false => Path::new("/").join(item.file_name().unwrap_or_default()),
    })
}

// The dot's radius in the item's 16-point box; Finder's was not measured, as reaching it needs a click.
const TAG_ROW_DOT: f32 = 5.5;

// A tag's item in «Todas las etiquetas», as Finder's: its dot, flat in the system color, or a ring for a tag without one.
fn tag_row_icon(name: &str) -> Bytes {
    let color = tags::with_colored(|colored| {
        colored
            .iter()
            .find(|(kept, _)| kept == name)
            .map(|(_, color)| *color)
    });
    let (fill, stroke) = match color {
        Some(color) => (color.rim().to_hex(), "none".to_owned()),
        None => ("none".to_owned(), TagColor::Gray.rim().to_hex()),
    };
    Bytes::from(format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><circle cx="8" cy="8" r="{TAG_ROW_DOT}" fill="{fill}" stroke="{stroke}"/></svg>"#
    ))
}

/// A file's kind icon, never its thumbnail: View Options' «Mostrar ícono de vista previa» off. A folder is drawn as
/// `icon` draws it.
pub fn kind_icon(path: &Path, size: f32) -> Option<Bytes> {
    if crate::live::on_silent_volume(path) {
        return None;
    }
    if crate::folder::is_folder(path)
        || path.starts_with(tags::TAG_ROWS)
        || device_stand_in(path).is_some()
    {
        return icon(path, size);
    }
    let pixels = pixels(size);
    KINDS.with(|kinds| {
        kinds.borrow_mut().get((path.to_path_buf(), pixels), || {
            platform::icon(path, pixels, false).map(Bytes::from)
        })
    })
}

/// A file's own picture, not its icon, at its own proportions within `size`, or `filled` and cropped to it, as
/// Finder's gallery shows it; None for a folder, or until the platform made it.
pub fn picture(path: &Path, size: f32, filled: bool) -> Option<Bytes> {
    let pixels = pixels(size);
    PICTURES.with(|pictures| {
        pictures
            .borrow_mut()
            .get(((path.to_path_buf(), pixels), filled), || {
                platform::picture(path, pixels, filled).map(Bytes::from)
            })
    })
}

type PageKey = (PathBuf, u32, u32);
// A page's picture and its document's page count.
type Page = (Bytes, u32);

// Documents' pages by file, page and pixels, with their page counts: None while one renders or for a file without
// pages. Memory only, as Finder keeps none on disk.
// shortcut: emptied whole at PAGE_CACHE entries and blind to a file's changes; key it by mtime if that matters.
static PAGES: LazyLock<Mutex<HashMap<PageKey, Option<Page>>>> = LazyLock::new(Mutex::default);
const PAGE_CACHE: usize = 64;
static PAGES_MADE: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
// One worker renders pages apart from the thumbnails' queue, the newest asked first: the pointer crossing 200 PDFs
// renders the last; the skipped ones are forgotten, so a view still drawing one asks again.
static PAGER: LazyLock<mpsc::Sender<PageKey>> = LazyLock::new(|| {
    let (sender, asked) = mpsc::channel::<PageKey>();
    std::thread::spawn(move || {
        for first in &asked {
            let mut skipped: Vec<PageKey> =
                std::iter::once(first).chain(asked.try_iter()).collect();
            let Some(key) = skipped.pop() else {
                continue;
            };
            let mut pages = lock(&PAGES);
            for key in &skipped {
                pages.remove(key);
            }
            drop(pages);
            let page =
                platform::page(&key.0, key.1, key.2).map(|(png, count)| (Bytes::from(png), count));
            let path = key.0.clone();
            lock(&PAGES).insert(key, page);
            lock(&PAGES_MADE).push(path);
            platform::wake_all(&WAKERS);
        }
    });
    sender
});

/// Page `index` (from 0) of the document at `path` drawn at `size`, and its page count, once the platform rendered
/// it; the first call asks for it. None for a file without pages.
pub fn page(path: &Path, index: u32, size: f32) -> Option<Page> {
    let key = (path.to_path_buf(), index, pixels(size));
    let mut pages = lock(&PAGES);
    if let Some(found) = pages.get(&key) {
        return found.clone();
    }
    if pages.len() >= PAGE_CACHE {
        pages.clear();
    }
    pages.insert(key.clone(), None);
    let _ = PAGER.send(key);
    None
}

/// The page the icon of `path` shows: 0, its first, until its page arrows turn it.
pub fn shown_page(path: &Path) -> u32 {
    SHOWN_PAGES.with(|shown| shown.borrow().get(path).copied().unwrap_or(0))
}

pub fn show_page(path: &Path, index: u32) {
    SHOWN_PAGES.with(|shown| shown.borrow_mut().insert(path.to_path_buf(), index));
}

/// The platform's symbol `name`, black for a template, as Customize Folder's grid shows it; None when the platform
/// has no artwork for it.
pub fn symbol(name: &str) -> Option<Bytes> {
    SYMBOLS.with(|symbols| {
        symbols
            .borrow_mut()
            .entry(name.to_owned())
            .or_insert_with(|| platform::symbol_image(name).map(Bytes::from))
            .clone()
    })
}

/// A folder's color, from its last tag that tints, and its figure or emoji; None for an item that is not a folder
/// or shows an image of its own.
pub fn style(path: &Path) -> Option<Style> {
    // A share keeps no tags or records, and asking it would hold the window.
    if platform::on_share(path) || !path.is_dir() || platform::has_custom_icon(path) {
        return None;
    }
    let tint = TINTS.with(|tints| {
        let tints = tints.borrow();
        tags::tags(path).iter().rev().find_map(|tag| {
            tints
                .iter()
                .find(|(name, _)| name == tag)
                .map(|(_, color)| *color)
        })
    });
    let adornment = platform::folder_adornment(path);
    (tint.is_some() || adornment.is_some()).then_some(Style { tint, adornment })
}

// The theme's folder recolored from the light file, else the theme's own `folder-<color>`; without a color the
// icon theme's own figure folder, else the light file's. An emoji goes over the picture: the SVG renderer has no fonts.
fn styled(style: &Style, pixels: u32) -> Option<Vec<u8>> {
    let figure = match &style.adornment {
        Some(Adornment::Figure(name)) => name.as_str(),
        _ => "folder",
    };
    let tint = style
        .tint
        .map(TagColor::folder_tint)
        .or_else(folder_style::color);
    let base = tint
        .and_then(|tint| folder_style::compose(figure, Some(tint)))
        .or_else(|| {
            let colored = style
                .tint
                .map(|tint| format!("folder-{}", tint.theme_name()));
            let names: Vec<&str> = colored.as_deref().into_iter().chain([figure]).collect();
            platform::named_icon(&names, pixels)
        })
        .or_else(|| folder_style::compose(figure, None))?;
    match &style.adornment {
        Some(Adornment::Emoji(emoji)) => {
            bk::symbol::overlay_text(&base, pixels, emoji, EMOJI_CENTER, EMOJI_SIZE)
        }
        // Finder presses a symbol into the folder in the face's own color, a little darker.
        Some(Adornment::Symbol(name)) => {
            let ink = folder_style::symbol_ink(tint)?;
            let mark = symbol(name)?;
            bk::symbol::overlay_image(&base, pixels, &mark, SYMBOL_CENTER, SYMBOL_BOX, ink)
        }
        _ => Some(base),
    }
}

/// Follows the tags that tint folders (Settings ▸ Tags, `tints`: none when tinting is off) and the desktop's Folder
/// color; a change of either draws every icon again.
pub fn use_folder_colors(tints: Vec<(String, TagColor)>) {
    let color = use_watched(|| vec![appearance_path()], || load_appearance().icon_color);
    let color = (*color.read()).map(|[r, g, b]| Rgba { r, g, b, a: 1.0 });
    let recolored = folder_style::set_color(color);
    if recolored || TINTS.with(|current| *current.borrow() != tints) {
        TINTS.set(tints);
        CACHE.set(Drawn::new());
        change_all();
        platform::wake_all(&WAKERS);
    }
}

/// Drops the icons of an item whose status changed since it was last listed, as when another app writes its tags or
/// Customize Folder records.
pub fn listed(path: &Path, metadata: &Metadata) {
    let status = (metadata.ctime(), metadata.ctime_nsec());
    let mut statuses = lock(&STATUS);
    if statuses.len() >= STATUS_KEPT {
        statuses.clear();
    }
    let before = statuses.insert(path.to_path_buf(), status);
    drop(statuses);
    if before.is_some_and(|before| before != status) {
        lock(&RESTYLED).push(path.to_path_buf());
        platform::wake_all(&WAKERS);
    }
}

/// Differs each time the cached icon of `path` may have changed, so a picture that loads its icon when drawn knows to
/// load it again, and one thumbnail that arrives loads one icon.
pub fn generation(path: &Path) -> (u64, u64) {
    let changed = match path.is_absolute() {
        true => CHANGED.with_borrow(|changed| changed.get(path).copied().unwrap_or(0)),
        // An iOS device's item is drawn from a stand-in's icon (`device_stand_in`).
        false => THUMBNAILS_ARRIVED.get(),
    };
    (changed.max(ALL_CHANGED.get()), platform::icon_revision())
}

const CHANGED_KEPT: usize = 10_000;

fn change(paths: impl IntoIterator<Item = PathBuf>) {
    if CHANGED.with_borrow(HashMap::len) >= CHANGED_KEPT {
        return change_all();
    }
    let count = THUMBNAILS_ARRIVED.get() + 1;
    THUMBNAILS_ARRIVED.set(count);
    CHANGED.with_borrow_mut(|changed| changed.extend(paths.into_iter().map(|path| (path, count))));
}

fn change_all() {
    THUMBNAILS_ARRIVED.set(THUMBNAILS_ARRIVED.get() + 1);
    ALL_CHANGED.set(THUMBNAILS_ARRIVED.get());
    CHANGED.set(HashMap::new());
}

/// After Fushi changes what items show (tags, Customize Folder, an image): names each folder's look for other file
/// managers and draws the icons again.
pub fn restyle(paths: &[PathBuf]) {
    // Writing a name can wait for a `gio` child, so one thread writes them in order, off the UI thread.
    static NAMES: LazyLock<mpsc::Sender<(PathBuf, Option<String>)>> = LazyLock::new(|| {
        let (names, named) = mpsc::channel::<(PathBuf, Option<String>)>();
        std::thread::spawn(move || {
            for (path, name) in named {
                // Only other file managers read the name: a folder that cannot take it still shows its look here.
                let _ = platform::set_folder_icon_name(&path, name.as_deref());
            }
        });
        names
    });
    for path in paths.iter().filter(|path| path.is_dir()) {
        let name = style(path).and_then(|style| style.interop_name());
        let _ = NAMES.send((path.clone(), name));
    }
    lock(&RESTYLED).extend(paths.iter().cloned());
    RESTYLES.set(RESTYLES.get() + 1);
    platform::wake_all(&WAKERS);
}

/// Draws the caller again when an icon changes off the UI thread, as a thumbnail QuickLook made, or when Fushi
/// restyles one. The count it returns goes up with each restyle, for a window to list its folder again: macOS reports
/// no attribute change of a folder's items.
pub fn use_icon_updates() -> State<u64> {
    let (arrived, restyled) = use_icon_arrivals();
    arrived.read();
    restyled
}

/// As `use_icon_updates`, with the count of thumbnails arrived beside it, for a memo that waits on one; neither is read.
pub fn use_icon_arrivals() -> (State<u64>, State<u64>) {
    let arrived = use_state(|| THUMBNAILS_ARRIVED.get());
    let since = use_hook(|| RESTYLES.get());
    let restyled = use_state(|| 0);
    let waker = use_hook(move || {
        let waker = Arc::new(Timers::get().wakeup(move || {
            forget_changed_icons();
            let (mut arrived, mut restyled) = (arrived, restyled);
            arrived.set_if_modified(THUMBNAILS_ARRIVED.get());
            restyled.set_if_modified(RESTYLES.get() - since);
        }));
        platform::add_icon_waker(Arc::downgrade(&waker));
        lock(&WAKERS).push(Arc::downgrade(&waker));
        waker
    });
    use_drop(move || waker.invalidate());
    (arrived, restyled)
}

fn forget_changed_icons() {
    let paged = std::mem::take(&mut *lock(&PAGES_MADE));
    if !paged.is_empty() {
        change(paged);
    }
    let changed = platform::changed_icons();
    let restyled = std::mem::take(&mut *lock(&RESTYLED));
    if changed.is_empty() && restyled.is_empty() {
        return;
    }
    platform::forget_thumbnails(&restyled);
    // A relist after a checkout restyles thousands of paths: sets keep the retains linear.
    let restyled: HashSet<PathBuf> = restyled.into_iter().collect();
    let changed: HashSet<Key> = changed.into_iter().collect();
    PICTURES.with(|pictures| {
        pictures
            .borrow_mut()
            .icons
            .retain(|(key, _), _| !restyled.contains(&key.0) && !changed.contains(key))
    });
    CACHE.with(|cache| {
        cache
            .borrow_mut()
            .icons
            .retain(|key, _| !restyled.contains(&key.0) && !changed.contains(key));
    });
    change(
        restyled
            .into_iter()
            .chain(changed.into_iter().map(|key| key.0)),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_listed_item_whose_status_changed_draws_again() {
        let path = std::env::temp_dir().join(format!("fushi-listed-{}", std::process::id()));
        fs::write(&path, b"").unwrap();
        let key = (path.clone(), 16);
        CACHE.with(|cache| cache.borrow_mut().icons.insert(key.clone(), None));
        listed(&path, &fs::metadata(&path).unwrap());
        listed(&path, &fs::metadata(&path).unwrap());
        assert!(CACHE.with(|cache| cache.borrow().icons.contains_key(&key)));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let beside = path.with_extension("beside");
        let (before, others) = (generation(&path), generation(&beside));
        listed(&path, &fs::metadata(&path).unwrap());
        forget_changed_icons();
        assert!(!CACHE.with(|cache| cache.borrow().icons.contains_key(&key)));
        assert_ne!(generation(&path), before);
        assert_eq!(generation(&beside), others);
        change_all();
        assert_ne!(generation(&beside), others);
        fs::remove_file(path).unwrap();
    }
}
