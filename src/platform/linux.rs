use std::collections::{HashMap, HashSet};
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read, Seek, Write};
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::folder::is_folder;
use crate::folder_style::{self, Adornment};
use crate::localize::tr;
use crate::places::{Place, PlaceKind};
use crate::platform::desktop_entry::{self, DesktopEntry};
pub use crate::platform::inotify::{Watcher, wait_for};
use crate::platform::volumes::user_visible;
use crate::platform::{
    App, Ask, ShowRequest, Volume, accounts, file_chooser, file_manager1, gvfs, inotify, mimeapps,
    search as walk, tools1, xdg,
};
use ctappearance::icon_theme::{self, Icons};
use ctappearance::mounts::{Mount, mountinfo};
use i18n_embed::LanguageLoader;
use nix::errno::Errno;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use simple::disks;
use simple::mime::{self, Database};
use simple::thumbnailing::cache;
use simple::thumbnailing::queue::{Event, Failure, Generator, Handle, Priority, Queue, Request};
use simple::thumbnailing::sandbox::{self, program_path};
use simple::thumbnailing::thumbnailer;
use simple::thumbnailing::{image, page};
// As a module it would clash with `recents()` below.
use crate::platform::{lock, wake_all};
use crate::window::home;
use simple::recents as xbel;

/// A text file, lossy: freedesktop files are UTF-8, but one bad byte must not hide the whole file.
fn read_text(path: &Path) -> Option<String> {
    read_small(path, TEXT_BYTES).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

// The text of a file Fushi rewrites whole: only a missing file reads as empty, so an unreadable, special, huge or
// non-UTF-8 file is never replaced by one holding only Fushi's key.
fn read_to_rewrite(path: &Path) -> io::Result<String> {
    if let Err(error) = fs::symlink_metadata(path) {
        return match error.kind() {
            io::ErrorKind::NotFound => Ok(String::new()),
            _ => Err(error),
        };
    }
    let bytes = read_small(path, TEXT_BYTES).ok_or(io::ErrorKind::InvalidData)?;
    String::from_utf8(bytes).map_err(|_| io::ErrorKind::InvalidData.into())
}

const TEXT_BYTES: u64 = 16 << 20;
const ICON_BYTES: u64 = 8 << 20;

// A regular file of at most `limit` bytes: a launcher or `.directory` in a browsed folder may be, or name, a FIFO that
// would block the UI thread, a device that never ends, or a huge file.
fn read_small(path: &Path, limit: u64) -> Option<Vec<u8>> {
    crate::folder::head(path, limit + 1).filter(|bytes| bytes.len() as u64 <= limit)
}

fn languages() -> Vec<String> {
    vec![crate::localize::LOADER.current_language().to_string()]
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs() as i64)
}

static MIME: LazyLock<Database> = LazyLock::new(|| Database::load(&mime::dirs()));

// `watch` forgets the types of a folder's files when the folder goes on screen and each time it changes.
// shortcut: emptied whole at TYPES_KEPT, as a search's `kind:` reads every file under home; an LRU if it shows.
static TYPES: LazyLock<Mutex<HashMap<PathBuf, String>>> = LazyLock::new(Mutex::default);
const TYPES_KEPT: usize = 200_000;

// Targets of the menu entries `installed_apps` listed from an `applications` dir: a NixOS entry links into its package.
static APP_TARGETS: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Mutex::default);

/// The MIME type of `path`, following links: `inode/*` for non-regular files, else shared-mime-info's checking order.
pub fn mime_type(path: &Path) -> String {
    if let Some(known) = lock(&TYPES).get(path) {
        return known.clone();
    }
    // By its name alone on a share: its first bytes are a trip to the server, and the UI thread asks this.
    let found = match on_share(path) {
        true if is_folder(path) => "inode/directory".to_owned(),
        true => {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            MIME.guess(&name, |_| Vec::new())
        }
        false => MIME.of_path(path),
    };
    let mut types = lock(&TYPES);
    if types.len() >= TYPES_KEPT {
        types.clear();
    }
    types.insert(path.to_path_buf(), found.clone());
    found
}

/// `path`'s MIME type, then the types it is a kind of, nearest first (shared-mime-info's `sub-class-of`).
pub fn content_types(path: &Path) -> Vec<String> {
    MIME.lineage(&mime_type(path))
}

// HOME unset or relative: the root, as `home()`, which no user writes into.
fn config_home() -> PathBuf {
    ctappearance::xdg::config_home().unwrap_or_else(home)
}

/// The service menus that take every one of `paths`' types (KDE's `kio/servicemenus`, a local one only when it is
/// executable, as Dolphin asks), one row per action, in the order of the dirs and the file names.
pub fn quick_actions(paths: &[PathBuf]) -> Vec<crate::platform::QuickAction> {
    service_actions(paths)
        .into_iter()
        .map(|entry| crate::platform::QuickAction {
            id: entry.id,
            name: entry.name,
        })
        .collect()
}

/// Runs the Quick Action `id` on `paths` by its `Exec` argv, never through a shell. Blocks on D-Bus: call it off the
/// UI thread.
pub fn run_quick_action(paths: &[PathBuf], id: &str) -> io::Result<()> {
    let entry = service_actions(paths)
        .into_iter()
        .find(|entry| entry.id == id)
        .ok_or(io::ErrorKind::NotFound)?;
    reap(simple::launch::launch(&entry, None, paths, None)?);
    Ok(())
}

fn reap(children: Vec<Child>) {
    std::thread::spawn(move || {
        for mut child in children {
            let _ = child.wait();
        }
    });
}

type ServiceMenus = Arc<Vec<(Vec<String>, Vec<DesktopEntry>)>>;

fn service_actions(paths: &[PathBuf]) -> Vec<DesktopEntry> {
    let mimes: Vec<String> = paths.iter().map(|path| mime_type(path)).collect();
    service_menus()
        .iter()
        .filter(|(patterns, _)| {
            !mimes.is_empty()
                && mimes
                    .iter()
                    .all(|mime| desktop_entry::mime_matches(patterns, mime))
        })
        .flat_map(|(_, actions)| actions.clone())
        .collect()
}

// Every item menu asks, and the gallery builds one per thumbnail on each render: the dirs are read again only after
// SERVICE_MENUS_FRESH, so a new service menu shows within it.
const SERVICE_MENUS_FRESH: Duration = Duration::from_secs(2);

fn service_menus() -> ServiceMenus {
    static READ: Mutex<Option<(Instant, ServiceMenus)>> = Mutex::new(None);
    let mut read = lock(&READ);
    if let Some((at, menus)) = read.as_ref()
        && at.elapsed() < SERVICE_MENUS_FRESH
    {
        return menus.clone();
    }
    let menus: ServiceMenus = Arc::new(read_service_menus());
    *read = Some((Instant::now(), menus.clone()));
    menus
}

fn read_service_menus() -> Vec<(Vec<String>, Vec<DesktopEntry>)> {
    use std::os::unix::fs::PermissionsExt;
    let local = data_home().join("kio/servicemenus");
    let dirs = std::iter::once(local.clone()).chain(
        ctappearance::xdg::data_dirs()
            .into_iter()
            .map(|dir| dir.join("kio/servicemenus")),
    );
    let languages = languages();
    dirs.flat_map(|dir| {
        let mut files: Vec<PathBuf> = fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|file| {
                file.extension()
                    .is_some_and(|extension| extension == "desktop")
            })
            .filter(|file| {
                !file.starts_with(&local)
                    || fs::metadata(file).is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0)
            })
            .collect();
        files.sort();
        files
    })
    .filter_map(|file| {
        let contents = fs::read_to_string(&file).ok()?;
        let id = file.file_name()?.to_string_lossy().into_owned();
        desktop_entry::service_menu(&id, file, &contents, &languages)
    })
    .collect()
}

fn data_home() -> PathBuf {
    ctappearance::xdg::data_home().unwrap_or_else(home)
}

pub fn places(_home: &Path) -> Vec<Place> {
    let dirs = ctappearance::xdg::user_dirs();
    let dir = |name: &str| {
        dirs.iter()
            .find(|(key, _)| key == name)
            .map(|(_, path)| path.clone())
    };
    [
        (PlaceKind::Desktop, dir("DESKTOP")),
        (PlaceKind::Documents, dir("DOCUMENTS")),
        (PlaceKind::Downloads, dir("DOWNLOAD")),
        (PlaceKind::Movies, dir("VIDEOS")),
        (PlaceKind::Music, dir("MUSIC")),
        (PlaceKind::Pictures, dir("PICTURES")),
        (PlaceKind::Trash, bk::trash::trash_directory()),
    ]
    .into_iter()
    .filter_map(|(kind, path)| Some(Place { kind, path: path? }))
    .collect()
}

// GNOME keeps the theme in GSettings, not in settings.ini.
fn gnome_icon_theme() -> Option<String> {
    if !installed("gsettings") {
        return None;
    }
    let output = Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "icon-theme"])
        .output()
        .ok()?;
    let name = String::from_utf8_lossy(&output.stdout)
        .trim()
        .trim_matches('\'')
        .to_owned();
    (output.status.success() && !name.is_empty()).then_some(name)
}

/// The folders of GTK's `settings.ini` that exist, user's first, GTK 4's before GTK 3's.
fn gtk_settings_dirs() -> Vec<PathBuf> {
    std::iter::once(config_home())
        .chain(ctappearance::xdg::config_dirs())
        .chain([PathBuf::from("/etc")])
        .flat_map(|dir| ["gtk-4.0", "gtk-3.0"].map(|gtk| dir.join(gtk)))
        .filter(|dir| dir.is_dir())
        .collect()
}

/// The desktop's icon theme (GTK's `gtk-icon-theme-name`, which Malaysia's settings write, else GNOME's, else none
/// and the lookup starts at `hicolor`), and the files found per (names, size). `watch` reads it again when GTK's
/// settings change.
struct IconTheme {
    name: Option<String>,
    icons: Icons,
    found: HashMap<(Vec<String>, u32), Option<PathBuf>>,
}

impl IconTheme {
    fn read() -> Self {
        Self {
            name: icon_theme::user_theme().or_else(gnome_icon_theme),
            icons: Icons::new(icon_theme::base_dirs()),
            found: HashMap::new(),
        }
    }

    fn find(&mut self, names: Vec<String>, size: u32) -> Option<PathBuf> {
        let IconTheme { name, icons, found } = self;
        found
            .entry((names.clone(), size))
            .or_insert_with(|| {
                icons.find(
                    &names.iter().map(String::as_str).collect::<Vec<_>>(),
                    size,
                    1,
                    name.as_deref(),
                )
            })
            .clone()
    }
}

/// The icon base dirs, as the Icon Theme spec's lookup searches them.
pub fn icon_theme_dirs() -> Vec<PathBuf> {
    icon_theme::base_dirs()
}

static ICONS: LazyLock<Mutex<IconTheme>> = LazyLock::new(|| Mutex::new(IconTheme::read()));
static ICON_REVISION: AtomicU64 = AtomicU64::new(0);

/// Changes each time the icon theme does, so a cache of `icon` results asks again.
pub fn icon_revision() -> u64 {
    ICON_REVISION.load(Ordering::Relaxed)
}

type IconKey = (PathBuf, u32);

// The thumbnails made since the views last asked, and how to wake each view still open.
static MADE: Mutex<Vec<IconKey>> = Mutex::new(Vec::new());
static ICON_WAKERS: Mutex<Vec<Weak<bk::platform::WakeHandle>>> = Mutex::new(Vec::new());

/// Wakes a view each time an icon changes until it drops the handle: thumbnails are made off the UI thread.
pub fn add_icon_waker(waker: Weak<bk::platform::WakeHandle>) {
    lock(&ICON_WAKERS).push(waker);
}

/// Forgets the thumbnails asked or made of `paths`, so the next ask makes them again from the changed files.
pub fn forget_thumbnails(paths: &[PathBuf]) {
    let paths: HashSet<&PathBuf> = paths.iter().collect();
    lock(&ASKED).retain(|(path, _), _| !paths.contains(path));
    lock(&READY).retain(|(path, _), _| !paths.contains(path));
}

/// The icons that changed since the last call, by file and size in pixels (a theme change bumps `icon_revision`).
pub fn changed_icons() -> Vec<(PathBuf, u32)> {
    std::mem::take(&mut *lock(&MADE))
}

/// The user dirs, home and `/` with their Icon Naming spec names, as Nautilus maps them.
static SPECIAL_FOLDERS: LazyLock<Vec<(PathBuf, &str)>> = LazyLock::new(|| {
    let home = home();
    let names = [
        ("DESKTOP", "user-desktop"),
        ("DOCUMENTS", "folder-documents"),
        ("DOWNLOAD", "folder-download"),
        ("MUSIC", "folder-music"),
        ("PICTURES", "folder-pictures"),
        ("PUBLICSHARE", "folder-publicshare"),
        ("TEMPLATES", "folder-templates"),
        ("VIDEOS", "folder-videos"),
        ("PROJECTS", "folder-projects"),
    ];
    ctappearance::xdg::user_dirs()
        .into_iter()
        .filter_map(|(key, dir)| Some((dir, names.iter().find(|(name, _)| *name == key)?.1)))
        .chain([
            (home.clone(), "user-home"),
            (PathBuf::from("/"), "drive-harddisk"),
        ])
        .collect()
});

fn icon_names(path: &Path) -> Vec<String> {
    if is_folder(path) {
        let special = if bk::trash::trash_directory().as_deref() == Some(path) {
            Some(if bk::trash::has_items(path) {
                "user-trash-full"
            } else {
                "user-trash"
            })
        } else {
            SPECIAL_FOLDERS
                .iter()
                .find(|(dir, _)| dir == path)
                .map(|(_, name)| *name)
        };
        return special
            .into_iter()
            .chain(["folder"])
            .map(str::to_owned)
            .collect();
    }
    MIME.icon_names(&mime_type(path)).into()
}

fn cache_home() -> PathBuf {
    ctappearance::xdg::cache_home().unwrap_or_else(home)
}

// The thumbnails the worker read or made, until a view takes them, and the ones asked and not answered yet.
// shortcut: READY is emptied whole at READY_KEPT, as a view gone before taking its thumbnails never takes them; a
// view still on screen asks again and reads them from the cache.
static READY: LazyLock<Mutex<HashMap<IconKey, Vec<u8>>>> = LazyLock::new(Mutex::default);
const READY_KEPT: usize = 2048;
static ASKED: LazyLock<Mutex<HashMap<IconKey, Handle>>> = LazyLock::new(Mutex::default);

/// `path`'s thumbnail once the worker read a current one from the cache (Thumbnail Managing Standard,
/// docs/linux-integration.md §4) or made it; until then None, and the views pick it up through `changed_icons`.
pub fn thumbnail(path: &Path, size: u32) -> Option<Vec<u8>> {
    let key = (path.to_path_buf(), size);
    if let Some(png) = lock(&READY).remove(&key) {
        return Some(png);
    }
    // The spec forbids thumbnails of thumbnails.
    if path.starts_with(cache_home().join("thumbnails")) {
        return None;
    }
    // Held until the handle is kept, so the worker's answer always finds it.
    let mut asked = lock(&ASKED);
    asked.entry(key).or_insert_with(|| {
        let request = Request {
            uri: bk::portal::file_uri(path),
            mime: mime_type(path),
        };
        THUMBNAILS.push(&[request], size, Priority::Visible)
    });
    None
}

fn cached_thumbnail(path: &Path, size: u32) -> Option<Vec<u8>> {
    let mtime = cache::mtime(path)?;
    fs::read(cache::current(
        &cache_home(),
        &bk::portal::file_uri(path),
        &mtime,
        size,
    )?)
    .ok()
}

/// Get Info's «Plantilla» (Stationery pad) has no Linux equivalent (docs/linux-integration.md §10): None, and
/// the checkbox shows disabled.
pub fn stationery(_path: &Path) -> Option<bool> {
    None
}

pub fn set_stationery(_path: &Path, _on: bool) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Get Info's «Bloqueado» (Locked): the nearest flag, `FS_IMMUTABLE_FL` (`chattr +i`), needs
/// `CAP_LINUX_IMMUTABLE` (ioctl_iflags(2)), which a file manager does not hold: None, and the checkbox shows disabled.
pub fn locked(_path: &Path) -> Option<bool> {
    None
}

pub fn set_locked(_path: &Path, _on: bool) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// The picture of a file, as Finder's gallery shows it: the freedesktop thumbnail, which has no icon plate; text
/// keeps its page.
/// shortcut: `filled` is not cropped here, as the cache keeps the picture's proportions; crop it when the gallery
/// strip's pictures must fill their squares on Linux too.
pub fn picture(path: &Path, size: u32, _filled: bool) -> Option<Vec<u8>> {
    let png = path.is_file().then(|| thumbnail(path, size)).flatten()?;
    Some(match MIME.is_a(&mime_type(path), "text/plain") {
        true => bk::symbol::icon_mode(&png, size).unwrap_or(png),
        false => png,
    })
}

const WORKERS: usize = 2;

static GENERATOR: LazyLock<Option<Generator>> = LazyLock::new(|| {
    let installed = thumbnailer::installed();
    Some(
        Generator::new(env::current_exe().ok()?)?.with_renderer(move |path, mime, pixels| {
            if mime == "application/pdf" {
                return Some(render_pdf(path, 0, pixels).map(|(png, pages)| {
                    let mut counts = lock(&PAGE_COUNTS);
                    if counts.len() >= PAGE_COUNTS_KEPT {
                        counts.clear();
                    }
                    counts.insert(path.to_path_buf(), pages);
                    png
                }));
            }
            if !sandbox::available()
                && let Some(made) = draw_here(path, mime, pixels)
            {
                return Some(made);
            }
            match decode_media(media_kind(mime)?, path, pixels) {
                // The `.thumbnailer` of the type may read what Fushi's decoders do not.
                None if thumbnailer::find(&installed, &MIME, mime).is_some() => None,
                made => Some(made),
            }
        }),
    )
});

const PICTURE_BYTES: u64 = 64 << 20;
const TEXT_HEAD: u64 = 4096;

// Without a working `bwrap`, pictures and text are drawn in this process; None for a type only a child may read.
fn draw_here(path: &Path, mime: &str, pixels: u32) -> Option<Option<Vec<u8>>> {
    if image::TYPES.contains(&mime) {
        return Some(
            read_small(path, PICTURE_BYTES).and_then(|bytes| image::thumbnail(&bytes, pixels)),
        );
    }
    if mime == "image/svg+xml" {
        return Some(read_small(path, PICTURE_BYTES).and_then(|bytes| image::svg(&bytes, pixels)));
    }
    MIME.is_a(mime, "text/plain")
        .then(|| page::text_page(&crate::folder::head(path, TEXT_HEAD)?, pixels))
}

static THUMBNAILS: LazyLock<Queue> = LazyLock::new(|| {
    let make = |uri: &str, mime: &str, pixels| {
        let generator = GENERATOR.as_ref().ok_or(Failure::Unsupported)?;
        generator.make(uri, mime, pixels)
    };
    Queue::new(WORKERS, make, |event| match event {
        Event::Ready(handle, ..) => thumbnail_made(handle, true),
        Event::Failed(handle, ..) => thumbnail_made(handle, false),
        Event::Started(_) | Event::Finished(_) => {}
    })
});

fn thumbnail_made(handle: Handle, ready: bool) {
    let mut asked = lock(&ASKED);
    let key = asked
        .iter()
        .find(|(_, asked)| **asked == handle)
        .map(|(key, _)| key.clone());
    // Forgotten since: the view asks again.
    let Some(key) = key else {
        return;
    };
    asked.remove(&key);
    drop(asked);
    if !ready {
        return;
    }
    // None when the file changed while its thumbnail was made: the woken view asks again.
    if let Some(png) = cached_thumbnail(&key.0, key.1) {
        let mut ready = lock(&READY);
        if ready.len() >= READY_KEPT {
            ready.clear();
        }
        ready.insert(key.clone(), png);
    }
    lock(&MADE).push(key);
    wake_all(&ICON_WAKERS);
}

// A movie's frame and a HEIF picture decode in Fushi itself (platform::media), re-run in the sandbox on the file
// bound read-only, as a PDF's page: ferricast's demuxers and decoders and libheif, the ones Malaysia's wallpaper
// ships, so no thumbnailer program is needed. A type they cannot read fails and keeps its type icon.
fn media_kind(mime: &str) -> Option<&'static str> {
    match mime {
        "image/heif" | "image/heic" | "image/heif-sequence" | "image/heic-sequence" => Some("heif"),
        _ if mime.starts_with("video/") => Some("frame"),
        _ => None,
    }
}

fn decode_media(kind: &str, path: &Path, pixels: u32) -> Option<Vec<u8>> {
    let input = Path::new(sandbox::INPUT);
    let out = Path::new(sandbox::OUTPUT).join("media.png");
    let pixels = pixels.to_string();
    let arguments = [
        OsStr::new(crate::platform::MEDIA),
        OsStr::new(kind),
        input.as_os_str(),
        OsStr::new(&pixels),
        out.as_os_str(),
    ];
    sandbox::run(&env::current_exe().ok()?, &arguments, path, input)?.read("media.png")
}

/// A HEIF picture at its own size, for Quick Look, which Skia cannot decode; None for another type or without bwrap.
/// Blocks: call it off the UI thread.
pub fn full_picture(path: &Path) -> Option<Vec<u8>> {
    (media_kind(&mime_type(path))? == "heif")
        .then(|| decode_media("heif", path, 0))
        .flatten()
}

/// Quick Look plays a movie and reads a PDF from the thumbnail sandbox.
pub const SANDBOXED_PREVIEWS: bool = true;

// A frame's RGBA past this is no frame Quick Look asked for: the run is broken or hostile.
const FRAME_BYTES: u64 = 64 << 20;

/// The movie at `path` from `start_us`, its frames at most `pixels` wide or high: its length, then its frames as
/// they decode in the sandbox, which stops when the iterator drops. None for a movie ferricast cannot open.
pub fn play_video(
    path: &Path,
    pixels: u32,
    start_us: u64,
) -> Option<(
    u64,
    Box<dyn Iterator<Item = crate::platform::VideoFrame> + Send>,
)> {
    media_kind(&mime_type(path)).filter(|kind| *kind == "frame")?;
    let input = Path::new(sandbox::INPUT);
    let (pixels, start_us) = (pixels.to_string(), start_us.to_string());
    let arguments = [
        OsStr::new(crate::platform::MEDIA),
        OsStr::new("play"),
        input.as_os_str(),
        OsStr::new(&pixels),
        OsStr::new(&start_us),
    ];
    let mut stream = sandbox::spawn(&env::current_exe().ok()?, &arguments, path, input)?;
    let mut length = [0; 8];
    stream.stdout()?.read_exact(&mut length).ok()?;
    let frames = std::iter::from_fn(move || {
        let out = stream.stdout()?;
        let mut header = [0; 16];
        out.read_exact(&mut header).ok()?;
        let word =
            |at: usize| u32::from_le_bytes(header[at..at + 4].try_into().unwrap_or_default());
        let (width, height) = (word(0), word(4));
        let bytes = u64::from(width) * u64::from(height) * 4;
        if bytes == 0 || bytes > FRAME_BYTES {
            return None;
        }
        let mut rgba = vec![0; bytes as usize];
        out.read_exact(&mut rgba).ok()?;
        let time_us = u64::from_le_bytes(header[8..].try_into().unwrap_or_default());
        Some(crate::platform::VideoFrame {
            width,
            height,
            time_us,
            rgba,
        })
    });
    Some((u64::from_le_bytes(length), Box::new(frames)))
}

/// The sandboxed side of `platform::MEDIA`: its exit code.
pub fn run_media(arguments: &[String]) -> i32 {
    super::media::run(arguments)
}

// Each PDF's page count from its thumbnail's render, so hovering its icon needs no render of its own.
static PAGE_COUNTS: LazyLock<Mutex<HashMap<PathBuf, u32>>> = LazyLock::new(Mutex::default);
const PAGE_COUNTS_KEPT: usize = 4096;

/// The page count of the PDF at `path` when Fushi rendered its thumbnail this run.
pub fn page_count(path: &Path) -> Option<u32> {
    lock(&PAGE_COUNTS).get(path).copied()
}

/// Page `index` (from 0) of a PDF, its longer side `pixels`, and the document's page count, as Finder's page
/// arrows show them: the Thumbnail Managing Standard has no page, so BK's renderer draws it in the thumbnailers'
/// sandbox (docs/linux-integration.md §4). None for another type, or without bwrap. Blocks: call it off the UI thread.
pub fn page(path: &Path, index: u32, pixels: u32) -> Option<(Vec<u8>, u32)> {
    if mime_type(path) != "application/pdf" {
        return None;
    }
    let (png, pages) = render_pdf(path, index, pixels)?;
    Some((bk::symbol::icon_mode(&png, pixels)?, pages))
}

// Fushi itself renders the page (`sandbox::RENDER_PDF`), re-run inside the sandbox on the file bound read-only.
fn render_pdf(path: &Path, index: u32, pixels: u32) -> Option<(Vec<u8>, u32)> {
    sandbox::render_pdf_page(&env::current_exe().ok()?, path, index, pixels)
}

/// The PNG or SVG bytes of the icon for `path`, `size` pixels square: a file's thumbnail, as Finder previews
/// its icons; else the theme icon of a special folder by name, a `.desktop` launcher by its `Icon` (as Finder draws
/// an app bundle) or any other file by its MIME type.
/// `previews` off draws the kind's icon even where a thumbnail would show. A symlink carries Finder's alias badge.
pub fn icon(path: &Path, size: u32, previews: bool) -> Option<Vec<u8>> {
    let icon = unbadged(path, size, previews)?;
    match !on_share(path) && path.is_symlink() {
        true => alias_badged(&icon, size).or(Some(icon)),
        false => Some(icon),
    }
}

/// A launcher's Icon Composer document, `icons/hicolor/scalable/apps/<Icon>.icon` in the data dirs, which BK draws in
/// the icon style as the Dock does; looked up once per launcher.
pub fn app_icon_document(path: &Path) -> Option<PathBuf> {
    static FOUND: LazyLock<Mutex<HashMap<PathBuf, Option<PathBuf>>>> =
        LazyLock::new(Mutex::default);
    if path
        .extension()
        .is_none_or(|extension| extension != "desktop")
    {
        return None;
    }
    if let Some(found) = lock(&FOUND).get(path) {
        return found.clone();
    }
    let name = DesktopEntry::parse(String::new(), path.to_path_buf(), &read_text(path)?, &[])?
        .icon
        .filter(|icon| !icon.contains('/'));
    let found = name.and_then(|name| {
        std::iter::once(data_home())
            .chain(ctappearance::xdg::data_dirs())
            .map(|dir| dir.join(format!("icons/hicolor/scalable/apps/{name}.icon")))
            .find(|document| document.join("icon.json").is_file())
    });
    lock(&FOUND).insert(path.to_path_buf(), found.clone());
    found
}

fn unbadged(path: &Path, size: u32, previews: bool) -> Option<Vec<u8>> {
    // A launcher draws as an app, as Finder an app bundle: never its file's page or type icon.
    let launcher = path
        .extension()
        .filter(|extension| *extension == "desktop")
        .and_then(|_| {
            DesktopEntry::parse(String::new(), path.to_path_buf(), &read_text(path)?, &[])
        });
    if let Some(entry) = launcher {
        // The app's own icon (an absolute `Icon=` file too) in every theme before the generic app's, which the user's
        // theme may have. A launcher in a browsed folder names any file it likes.
        let mut icons = lock(&ICONS);
        let found = entry
            .icon
            .and_then(|icon| icons.find(vec![icon], size))
            .or_else(|| icons.find(vec!["application-x-executable".to_owned()], size))?;
        return read_small(&found, ICON_BYTES);
    }
    let scale = *bk::prelude::Platform::get()
        .current_window()
        .scale_factor
        .read();
    // A symlink shows its kind's icon with the alias badge, never its target's thumbnail, as Finder's.
    let (shared, folder) = (on_share(path), is_folder(path));
    if previews
        && (shared || !path.is_symlink() && path.is_file())
        && !folder
        && f64::from(size) >= thumbnail_minimum(&mime_type(path)) * scale
        && let Some(png) = thumbnail(path, size)
    {
        return Some(match is_document(&mime_type(path)) {
            true => bk::symbol::icon_mode(&png, size).unwrap_or(png),
            false => png,
        });
    }
    let names = match (folder && !shared).then(|| directory_icon(path)).flatten() {
        Some(icon) if icon.contains('/') => return read_small(&path.join(icon), ICON_BYTES),
        Some(icon) => [icon].into_iter().chain(icon_names(path)).collect(),
        None => {
            let names = icon_names(path);
            if folder && let Some(svg) = names.first().and_then(|name| colored_folder(name)) {
                return Some(svg);
            }
            names
        }
    };
    fs::read(lock(&ICONS).find(names, size)?).ok()
}

// The theme's folder `name` in the desktop's Folder color, which leaves the Trash as it is.
fn colored_folder(name: &str) -> Option<Vec<u8>> {
    let color = folder_style::color().filter(|_| !name.starts_with("user-trash"))?;
    folder_style::compose(name, Some(color))
}

// A type whose thumbnail Finder draws as a page (QuickLook's icon mode): not pictures, video or audio, which show
// as they are.
fn is_document(mime: &str) -> bool {
    let top = mime.split('/').next().unwrap_or_default();
    !["image", "video", "audio"].contains(&top)
}

// The smallest size in points at which Finder shows a thumbnail, by the QuickLook extension that makes it
// (icon-view.md «Mostrar ícono de vista previa»): pictures, video and audio at any size, text from 33, the rest from 17.
fn thumbnail_minimum(mime: &str) -> f64 {
    let top = mime.split('/').next().unwrap_or_default();
    match () {
        _ if ["image", "video", "audio"].contains(&top) => 0.0,
        _ if MIME.is_a(mime, "text/plain") => 33.0,
        _ => 17.0,
    }
}

// Finder's alias badge: a white disc with a black arrow that rises and turns right, at the icon's lower left, 22 % of its
// edge and never under 7 pixels (measured at 64 and 16 points).
const ALIAS_DISC: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="8" cy="8" r="8"/></svg>"#;
const ALIAS_ARROW: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M5.4 13.2V10.8A4.2 4.2 0 0 1 9.6 6.6" fill="none" stroke="#000" stroke-width="2.8" stroke-linecap="round"/><path d="M6.6 2.6H13.4V9.4Z" stroke="#000" stroke-width="0.8" stroke-linejoin="round"/></svg>"##;
const ALIAS_CENTER: (f32, f32) = (0.195, 0.875);

fn alias_badged(icon: &[u8], size: u32) -> Option<Vec<u8>> {
    let side = (0.22 * size as f32).max(7.0) / size as f32;
    let center = (
        ALIAS_CENTER.0.max(side / 2.0),
        ALIAS_CENTER.1.min(1.0 - side / 2.0),
    );
    let white = bk::prelude::Rgba::rgba8(255, 255, 255, 1.0);
    let disc = bk::symbol::overlay_image(
        icon,
        size,
        ALIAS_DISC.as_bytes(),
        center,
        (side, side),
        white,
    )?;
    let ink = bk::prelude::Rgba::rgba8(34, 34, 34, 1.0);
    bk::symbol::overlay_image(
        &disc,
        size,
        ALIAS_ARROW.as_bytes(),
        center,
        (side, side),
        ink,
    )
}

/// The first of `names` the icon theme has, `size` pixels square.
pub fn named_icon(names: &[&str], size: u32) -> Option<Vec<u8>> {
    let names = names.iter().map(|name| name.to_string()).collect();
    fs::read(lock(&ICONS).find(names, size)?).ok()
}

const DIRECTORY: &str = ".directory";
const DESKTOP_ENTRY: &str = "Desktop Entry";
// Customize Folder's figure or emoji; the color is the last color tag (folder-customization.md §5).
const FOLDER_RECORD: &str = "user.fushi.folder";
const FOLDER_IMAGE: &str = ".folder.png";
const CUSTOM_IMAGE: &str = "./.folder.png";

// A folder's `.directory` `Icon`, as KIO reads it: a theme name, an absolute path or `./` relative to the folder.
fn directory_icon(path: &Path) -> Option<String> {
    let contents = read_text(&path.join(DIRECTORY))?;
    let groups = xdg::key_file(&contents);
    xdg::group(&groups, DESKTOP_ENTRY)?
        .get("Icon")
        .filter(|icon| !icon.is_empty())
        .map(str::to_owned)
}

// Writes `.directory` with `Icon` set or removed; a file left with no key is deleted.
fn set_directory_icon(path: &Path, icon: Option<&str>) -> io::Result<()> {
    let file = path.join(DIRECTORY);
    let contents = read_to_rewrite(&file)?;
    let updated = xdg::set_key(&contents, DESKTOP_ENTRY, "Icon", icon);
    match updated.lines().any(|line| line.contains('=')) {
        // Replaced whole: a full disk or a kill mid-write must not cut the folder's KDE settings short.
        true => {
            let mode = fs::metadata(&file).map_or(0o644, |old| old.permissions().mode() & 0o777);
            ctappearance::replace_file(&file, updated.as_bytes(), mode)
        }
        false if file.exists() => fs::remove_file(file),
        false => Ok(()),
    }
}

// shortcut: GVfs metadata goes through `gio` when it is installed, as its D-Bus service promises no stable
// interface (folder-customization.md §5); without it Nautilus and Nemo just miss the name.
fn set_gvfs(path: &Path, key: &str, value: Option<&str>) {
    let mut gio = Command::new("gio");
    match value {
        Some(value) => gio
            .args(["set", "-t", "string"])
            .arg(path)
            .args([key, value]),
        None => gio.args(["set", "-t", "unset"]).arg(path).arg(key),
    };
    let _ = gio
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

/// An item's tags: KDE's `user.xdg.tags`, which Dolphin shares (linux-integration.md §8).
pub fn tags(path: &Path) -> Vec<String> {
    attribute(path, crate::tags::TAGS)
        .map(|value| crate::tags::parse(&value))
        .unwrap_or_default()
}

pub fn set_tags(path: &Path, tags: &[String]) -> io::Result<()> {
    set_attribute(path, crate::tags::TAGS, tags.join(",").as_bytes())
}

pub fn folder_adornment(path: &Path) -> Option<Adornment> {
    Adornment::parse(&attribute(path, FOLDER_RECORD)?)
}

/// Writes the folder's figure or emoji; None removes it.
pub fn set_folder_adornment(path: &Path, adornment: Option<&Adornment>) -> io::Result<()> {
    set_attribute(
        path,
        FOLDER_RECORD,
        adornment.map_or("", Adornment::value).as_bytes(),
    )
}

/// Names the folder's theme icon for Dolphin (`.directory`) and for Nautilus and Nemo (GVfs); a custom image stays.
pub fn set_folder_icon_name(path: &Path, name: Option<&str>) -> io::Result<()> {
    let current = directory_icon(path);
    if current.as_deref().is_some_and(|icon| icon.contains('/')) || current.as_deref() == name {
        return Ok(());
    }
    set_directory_icon(path, name)?;
    set_gvfs(path, "metadata::custom-icon-name", name);
    Ok(())
}

/// Whether the item shows an image of its own instead of its icon: here a folder's `.directory` image.
pub fn has_custom_icon(path: &Path) -> bool {
    directory_icon(path).is_some_and(|icon| icon.contains('/'))
}

/// Linux keeps a file's image only in GVfs, which KDE lacks: only folders take one.
pub const FILE_ICONS: bool = false;

/// Customize Folder's symbol set: the icon theme's symbolic icons.
pub const FOLDER_SYMBOLS: &str = "theme";

/// The size a symbolic icon is drawn at, one point of the font it stands in for.
pub const SYMBOL_EM: u32 = 16;

/// The icon theme's symbolic icon `name` as SVG bytes, for a template; None when the theme has none.
pub fn symbol_image(name: &str) -> Option<Vec<u8>> {
    fs::read(lock(&ICONS).find(vec![name.to_owned()], SYMBOL_EM)?).ok()
}

/// Malaysia ships no emoji picker Fushi can call, so «Emojis» leaves its field focused to type or paste into, where
/// IBus types emoji with its own shortcut.
pub fn show_character_picker() {}

/// Gives a folder a PNG of its own, named in `.directory` and GVfs (folder-customization.md §5); None removes it.
pub fn set_custom_icon(path: &Path, png: Option<&[u8]>) -> io::Result<()> {
    if !path.is_dir() {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let image = path.join(FOLDER_IMAGE);
    match png {
        Some(png) => {
            ctappearance::replace_file(&image, png, 0o644)?;
            set_directory_icon(path, Some(CUSTOM_IMAGE))?;
            set_gvfs(
                path,
                "metadata::custom-icon",
                Some(&bk::portal::file_uri(&image)),
            );
        }
        None => {
            if directory_icon(path).as_deref() == Some(CUSTOM_IMAGE) {
                set_directory_icon(path, None)?;
            }
            match fs::remove_file(&image) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => set_gvfs(path, "metadata::custom-icon", None),
            }
        }
    }
    Ok(())
}

static LEVELS: LazyLock<Mutex<Option<Arc<Vec<mimeapps::Level>>>>> = LazyLock::new(Mutex::default);

// shortcut: the mimeapps levels and their desktop entries are read once and kept: the first open would pay
// every .desktop file of every data dir on the UI thread, and startup warms it instead (`warm`). What Fushi
// itself changes rereads them at once (`installed_apps`, `set_default_app`); a list another app edits shows
// with the next listing of Applications.
fn levels() -> Arc<Vec<mimeapps::Level>> {
    lock(&LEVELS)
        .get_or_insert_with(|| Arc::new(read_levels()))
        .clone()
}

/// Rereads the mimeapps levels and keeps them, so what the caller just changed shows at once.
fn relevels() -> Arc<Vec<mimeapps::Level>> {
    let levels = Arc::new(read_levels());
    *lock(&LEVELS) = Some(levels.clone());
    levels
}

/// The mimeapps levels with their desktop entries, read fresh from disk.
fn read_levels() -> Vec<mimeapps::Level> {
    let names = mimeapps::list_names(&env::var("XDG_CURRENT_DESKTOP").unwrap_or_default());
    let languages = languages();
    mimeapps::level_dirs(
        config_home(),
        &ctappearance::xdg::config_dirs(),
        data_home(),
        &ctappearance::xdg::data_dirs(),
    )
    .into_iter()
    .map(|(dir, has_entries)| mimeapps::Level {
        lists: names
            .iter()
            .filter_map(|name| {
                Some(mimeapps::parse(
                    &read_text(&dir.join(name))?,
                    name != "mimeapps.list",
                ))
            })
            .collect(),
        entries: match has_entries {
            true => ctappearance::desktop_entry::entries(&dir, &languages),
            false => Vec::new(),
        },
    })
    .collect()
}

fn installed(program: &str) -> bool {
    program_path(program).is_some()
}

// shortcut: Terminal=true apps are left out until the Terminal Intent spec (draft) settles which terminal runs them.
/// An app Fushi can launch: its `TryExec` and program are installed, or it starts by D-Bus.
fn usable(entry: &DesktopEntry) -> bool {
    !entry.terminal
        && entry.try_exec.as_deref().is_none_or(installed)
        && (entry.dbus_activatable || entry.program().is_some_and(|program| installed(&program)))
}

/// The apps for `mime`, the default first, then the associated apps of the type and of each parent type.
fn applications<'a>(mime: &str, levels: &'a [mimeapps::Level]) -> Vec<(&'a DesktopEntry, bool)> {
    let same = |a: &str, b: &str| MIME.unalias(a) == MIME.unalias(b);
    let lineage = MIME.lineage(mime);
    let default = lineage
        .iter()
        .find_map(|mime| mimeapps::default(mime, levels, same, usable));
    let mut apps: Vec<&DesktopEntry> = default.into_iter().collect();
    for mime in &lineage {
        for entry in mimeapps::associated(mime, levels, same) {
            if usable(entry) && !apps.iter().any(|known| known.id == entry.id) {
                apps.push(entry);
            }
        }
    }
    apps.into_iter()
        .map(|entry| (entry, default.is_some_and(|default| default.id == entry.id)))
        .collect()
}

/// Launches `entry` on `path`, or with no file, once the compositor hands over a token that lets it take the focus;
/// an opened file joins the recent files.
fn launch_focused(entry: DesktopEntry, path: Option<&Path>, mime: String) {
    let token =
        bk::portal::activation_token(entry.id.strip_suffix(".desktop").unwrap_or(&entry.id));
    let files: Vec<PathBuf> = path.map(Path::to_path_buf).into_iter().collect();
    bk::prelude::spawn_global(async move {
        let token = token.await;
        // D-Bus activation waits for the app to start, and the recent files are rewritten: off the UI loop.
        std::thread::spawn(move || {
            let Ok(children) = simple::launch::launch(&entry, None, &files, token.as_deref())
            else {
                return;
            };
            if let [path] = files.as_slice() {
                add_recent(path, &mime);
            }
            reap(children);
        });
    });
}

/// The desktop entry `path` is when it launches an app: what Applications lists and what opening it starts, as an app
/// bundle on macOS.
fn app_entry(path: &Path) -> Option<DesktopEntry> {
    if path
        .extension()
        .is_none_or(|extension| extension != "desktop")
    {
        return None;
    }
    let dirs: Vec<PathBuf> = std::iter::once(data_home())
        .chain(ctappearance::xdg::data_dirs())
        .collect();
    if !ctappearance::desktop_entry::is_authorized(path, &dirs)
        && !lock(&APP_TARGETS).contains(path)
    {
        return None;
    }
    let text = read_text(path)?;
    let id = path.file_name()?.to_string_lossy().into_owned();
    DesktopEntry::parse(id, path.to_path_buf(), &text, &languages())
}

/// Lists /Applications as macOS does: Linux has no such folder, so it lists the installed apps, each app's first
/// desktop entry of its ID that menus show and that can launch.
pub const LISTS_APPLICATIONS: bool = true;

pub fn installed_apps() -> Vec<PathBuf> {
    // The Applications place lists again on each ask: reread, so an app installed meanwhile shows.
    let levels = relevels();
    let desktops = xdg::list(&env::var("XDG_CURRENT_DESKTOP").unwrap_or_default(), ':');
    let apps = ctappearance::desktop_entry::listed(
        levels.iter().flat_map(|level| &level.entries),
        &desktops,
    );
    // A packaged app's entry is often a link into the package; the file itself carries no alias badge.
    apps.into_iter()
        .filter(|entry| usable(entry))
        .map(|entry| app_target(&entry.path))
        .collect()
}

/// The file the menu entry `path` links to, trusted from now on by `app_entry`.
fn app_target(path: &Path) -> PathBuf {
    let target = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    lock(&APP_TARGETS).insert(target.clone());
    target
}

/// The terminal xdg-terminal-exec picks: the first installed one its `xdg-terminals.list` files name
/// (`<desktop>-xdg-terminals.list` before the plain one, in the config dirs, then in each data dir's
/// `xdg-terminal-exec/`), else the first installed terminal.
fn terminal(levels: &[mimeapps::Level]) -> Option<DesktopEntry> {
    let entry = |id: &str| {
        levels
            .iter()
            .flat_map(|level| &level.entries)
            .find(|entry| entry.id == id)
            .filter(|entry| !entry.hidden && entry.is_terminal() && usable(entry))
            .cloned()
    };
    let names = mimeapps::list_names(&env::var("XDG_CURRENT_DESKTOP").unwrap_or_default())
        .into_iter()
        .map(|name| name.replace("mimeapps.list", "xdg-terminals.list"))
        .collect::<Vec<_>>();
    let dirs = std::iter::once(config_home())
        .chain(ctappearance::xdg::config_dirs())
        .chain(
            ctappearance::xdg::data_dirs()
                .into_iter()
                .map(|dir| dir.join("xdg-terminal-exec")),
        );
    dirs.flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .filter_map(|file| read_text(&file))
        .flat_map(|text| desktop_entry::terminal_list(&text))
        .find_map(|id| entry(&id))
        .or_else(|| {
            let mut ids: Vec<&str> = levels
                .iter()
                .flat_map(|level| &level.entries)
                .filter(|entry| entry.is_terminal())
                .map(|entry| entry.id.as_str())
                .collect();
            ids.sort_unstable();
            ids.into_iter().find_map(entry)
        })
}

/// Whether Open in Terminal has a terminal to open.
pub fn has_terminal() -> bool {
    terminal(&levels()).is_some()
}

/// Finder's Open in Terminal: the terminal xdg-terminal-exec picks, opened at `folder` with the focus token.
pub fn open_in_terminal(folder: &Path) -> io::Result<()> {
    let entry = terminal(&levels()).ok_or(io::ErrorKind::NotFound)?;
    let argv = entry
        .terminal_command(folder)
        .ok_or(io::ErrorKind::InvalidData)?;
    let folder = folder.to_path_buf();
    let id = entry.id.strip_suffix(".desktop").unwrap_or(&entry.id);
    let (token, id) = (bk::portal::activation_token(id), id.to_owned());
    bk::prelude::spawn_global(async move {
        let token = token.await;
        std::thread::spawn(move || {
            let (program, args) = argv
                .split_first()
                .expect("terminal_command returns a program");
            let mut command = Command::new(program);
            command.args(args).current_dir(&folder);
            if let Ok(mut child) = simple::launch::spawn(&mut command, &id, token.as_deref()) {
                let _ = child.wait();
            }
        });
    });
    Ok(())
}

/// Opens `path` with the default app of its type (mimeapps.list, then the associated apps).
pub fn open(path: &Path) {
    if let Some(app) = app_entry(path).filter(usable) {
        launch_focused(app, None, String::new());
        return;
    }
    let mime = mime_type(path);
    let levels = levels();
    if let Some((entry, _)) = applications(&mime, &levels).first() {
        launch_focused((*entry).clone(), Some(path), mime);
    }
}

/// Starts the app with the desktop file ID `id`, without its extension; false when it is not installed.
pub fn launch_app(id: &str) -> bool {
    let (id, levels) = (format!("{id}.desktop"), levels());
    let mut entries = levels.iter().flat_map(|level| &level.entries);
    let entry = entries.find(|entry| entry.id == id && !entry.hidden && usable(entry));
    if let Some(entry) = entry {
        launch_focused(entry.clone(), None, String::new());
    }
    entry.is_some()
}

/// The apps that open `path`, the default first: what File ▸ Open With lists.
pub fn open_with_apps(path: &Path) -> Vec<App> {
    let levels = levels();
    applications(&mime_type(path), &levels)
        .into_iter()
        .map(|(entry, is_default)| App {
            id: entry.id.clone(),
            name: entry.name.clone(),
            path: entry.path.clone(),
            is_default,
        })
        .collect()
}

/// Fails when `app` is no longer installed; the launch itself runs once the focus token arrives.
pub fn open_with(path: &Path, app: &App) -> io::Result<()> {
    let levels = levels();
    let entry = levels
        .iter()
        .flat_map(|level| &level.entries)
        .find(|entry| entry.id == app.id)
        .filter(|entry| !entry.hidden)
        .ok_or(io::ErrorKind::NotFound)?;
    launch_focused(entry.clone(), Some(path), mime_type(path));
    Ok(())
}

/// Malaysia's System Settings, whose `x-malaysia-settings:` argument names the pane it opens. No specification says how
/// to open a desktop's wallpaper settings, so elsewhere the desktop's menu leaves the item out.
fn wallpaper_settings() -> Option<DesktopEntry> {
    let levels = levels();
    let mut entries = levels.iter().flat_map(|level| &level.entries);
    let entry = entries.find(|entry| entry.id == "org.malaysia.Settings.desktop")?;
    (!entry.hidden && usable(entry)).then(|| DesktopEntry {
        exec: format!("{} x-malaysia-settings:wallpaper", entry.exec),
        ..entry.clone()
    })
}

pub fn has_wallpaper_settings() -> bool {
    wallpaper_settings().is_some()
}

pub fn open_wallpaper_settings() {
    if let Some(entry) = wallpaper_settings() {
        launch_focused(entry, None, String::new());
    }
}

const WIDGETS: &str = "malaysia-shell";

/// Malaysia's shell draws the desktop's widgets; elsewhere the desktop's menu leaves the item out.
pub fn has_widgets() -> bool {
    installed(WIDGETS)
}

pub fn edit_widgets() {
    if let Ok(mut child) = Command::new(WIDGETS).args(["widgets", "--edit"]).spawn() {
        std::thread::spawn(move || child.wait());
    }
}

/// Makes `app` the default for `path`'s type in the user's `mimeapps.list`, as Get Info's Change All… does; Linux
/// has no per-file choice (docs/linux-integration.md §10).
pub fn set_default_app(path: &Path, app: &App) -> io::Result<()> {
    let config = config_home();
    let mime = mime_type(path);
    // The desktop-specific lists are read first, so one that names another default would keep winning.
    let desktops = mimeapps::list_names(&env::var("XDG_CURRENT_DESKTOP").unwrap_or_default());
    for name in desktops.iter().filter(|name| *name != "mimeapps.list") {
        let file = config.join(name);
        if let Some(text) = mimeapps::without_default(&read_to_rewrite(&file)?, &mime) {
            ctappearance::replace_file(&file, text.as_bytes(), 0o644)?;
        }
    }
    let file = config.join("mimeapps.list");
    let changed = mimeapps::with_default(&read_to_rewrite(&file)?, &mime, &app.id);
    let written = ctappearance::replace_file(&file, changed.as_bytes(), 0o644);
    // The lists are kept: Change All… takes effect on the next open.
    let _ = relevels();
    written
}

/// Reads what the first open would otherwise pay the UI thread for: the MIME database, the mimeapps levels
/// and their desktop entries. Startup calls it off-thread (main).
pub fn warm() {
    LazyLock::force(&MIME);
    let _ = installed_apps();
}

/// The desktop's app chooser for `path`, through the OpenURI portal, as Finder's Open With ▸ Other….
pub async fn open_with_other(path: PathBuf, _window: bk::platform::WindowControls) {
    bk::portal::open_file(path, true).await;
}

/// Copies the `user.*` extended attributes (tags, comment, origin), which `fs::copy` leaves behind on Linux; a
/// file system without them (FAT, some network shares) copies without them.
pub fn copy_attributes(from: &Path, to: &Path) -> io::Result<()> {
    match copy_user_attributes(from, to) {
        Err(error) if error.raw_os_error() == Some(libc::ENOTSUP) => Ok(()),
        copied => copied,
    }
}

fn copy_user_attributes(from: &Path, to: &Path) -> io::Result<()> {
    let source = std::ffi::CString::new(from.as_os_str().as_bytes())?;
    // SAFETY: `source` is NUL-terminated; a null buffer of size 0 asks only for the list's size.
    let size = unsafe { libc::listxattr(source.as_ptr(), std::ptr::null_mut(), 0) };
    let mut names = vec![0u8; usize::try_from(size).map_err(|_| io::Error::last_os_error())?];
    // SAFETY: `names` holds `names.len()` writable bytes for the call to fill.
    let read = unsafe { libc::listxattr(source.as_ptr(), names.as_mut_ptr().cast(), names.len()) };
    names.truncate(usize::try_from(read).map_err(|_| io::Error::last_os_error())?);
    let user: Vec<_> = names
        .split(|&byte| byte == 0)
        .filter_map(|name| std::str::from_utf8(name).ok())
        .filter(|name| name.starts_with("user."))
        .filter_map(|name| Some((name, attribute(from, name)?)))
        .collect();
    if user.is_empty() {
        return Ok(());
    }
    // The kernel asks write access for user.* attributes, so a read-only copy opens up while they land.
    let permissions = fs::metadata(to)?.permissions();
    fs::set_permissions(to, fs::Permissions::from_mode(permissions.mode() | 0o200))?;
    let copied = user
        .iter()
        .try_for_each(|(name, value)| set_attribute(to, name, value));
    fs::set_permissions(to, permissions)?;
    copied
}

/// GTK's bookmarks file, which holds the sidebar's user favorites (docs/linux-integration.md §1).
pub fn bookmarks_file() -> PathBuf {
    config_home().join("gtk-3.0").join("bookmarks")
}

/// What a name cannot hold: the path separator and NUL; a colon is an ordinary character on Linux.
pub const FORBIDDEN_IN_NAMES: &[char] = &['/', '\0'];

/// GTK records the app that used a file; Fushi records itself, as `gtk_recent_manager_add_item` would.
const RECENTS_APP: (&str, &str) = ("Fushi", "fushi %u");

fn add_recent(path: &Path, mime: &str) {
    let _ = xbel::change(|bookmarks| {
        xbel::add(
            bookmarks,
            &bk::portal::file_uri(path),
            mime,
            RECENTS_APP,
            &xbel::iso8601(now()),
        )
    });
}

/// Records a folder a window shows, for the Dock's list of Fushi's recent folders (docs/linux-integration.md §1).
pub fn add_recent_folder(folder: PathBuf) {
    std::thread::spawn(move || add_recent(&folder, xbel::FOLDER));
}

pub fn clear_recent_folders() {
    std::thread::spawn(|| {
        let _ = xbel::change(|bookmarks| xbel::forget_folders(bookmarks, RECENTS_APP.0));
    });
}

/// The files of the Recents place, newest first: what GTK lists from `recently-used.xbel`, less the folders.
pub fn recents() -> Vec<PathBuf> {
    xbel::listed(&xbel::read(), now(), RECENTS_APP.0)
        .into_iter()
        .filter_map(|bookmark| bk::portal::file_path(&bookmark.href))
        .filter(|path| path.is_file())
        .collect()
}

/// Finder's Date Added: no Linux file system records when an item entered its folder (linux-integration.md §8).
pub fn date_added(_path: &Path) -> Option<SystemTime> {
    None
}

/// Finder's Version column: Linux keeps no version on a file or a launcher (`Version=` is the spec's).
pub fn version(_path: &Path) -> Option<String> {
    None
}

// shortcut: LocalSearch's nie:contentCreated, nfo:pageCount and nie:generator hold some of the Spotlight keys
// Show More reads; query them when Linux shows those rows.
pub fn metadata_date(_path: &Path, _key: &str) -> Option<SystemTime> {
    None
}

/// Where From reads the download's `user.xdg.origin.url` (Common Extended Attributes), as browsers write it.
pub fn metadata_text(path: &Path, key: &str) -> Option<String> {
    (key == "kMDItemWhereFroms")
        .then(|| attribute(path, "user.xdg.origin.url"))
        .flatten()
        .and_then(|url| String::from_utf8(url).ok())
}

/// Finder's Last Opened: when an app last used `path`, as GTK records it in `recently-used.xbel`; none
/// for an item no app recorded (a file's access time changes whenever anything reads it). The file is
/// parsed once and kept until its mtime changes: a sort by this date would otherwise read and parse it
/// for every item.
pub fn last_opened(path: &Path) -> Option<SystemTime> {
    /// The file's mtime when the table was read, and each bookmark's path and time.
    type Read = (Option<SystemTime>, HashMap<PathBuf, SystemTime>);
    static OPENED: Mutex<Option<Read>> = Mutex::new(None);
    let mtime = xbel::file()
        .and_then(|file| fs::metadata(file).ok())
        .and_then(|m| m.modified().ok());
    let mut opened = lock(&OPENED);
    let table = match opened.as_ref() {
        Some((read, table)) if *read == mtime => table,
        _ => {
            let table = xbel::read()
                .iter()
                .filter_map(|bookmark| {
                    let path = bk::portal::file_path(&bookmark.href)?;
                    let seconds = u64::try_from(bookmark.last_use()?).ok()?;
                    Some((path, UNIX_EPOCH + Duration::from_secs(seconds)))
                })
                .collect();
            *opened = Some((mtime, table));
            &opened.as_ref().unwrap().1
        }
    };
    table.get(path).copied()
}

fn accessible(path: &Path) -> bool {
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `path` is NUL-terminated and outlives the call.
    unsafe { libc::access(path.as_ptr(), libc::R_OK | libc::X_OK) == 0 }
}

/// One connection for every call: opening one per call made each mountinfo event and each listener pay the
/// D-Bus handshake again.
fn system_bus() -> zbus::Result<zbus::blocking::Connection> {
    static OPEN: Mutex<Option<zbus::blocking::Connection>> = Mutex::new(None);
    let mut open = lock(&OPEN);
    if let Some(opened) = open.as_ref() {
        return Ok(opened.clone());
    }
    let opened = zbus::blocking::Connection::system()?;
    *open = Some(opened.clone());
    Ok(opened)
}

/// The volumes of the sidebar's Locations: UDisks2 file systems, then the other user-visible mounts of
/// `/proc/self/mountinfo` (network shares, FUSE mounts in home). It calls D-Bus: run it off the UI thread.
pub fn volumes() -> Vec<Volume> {
    let home = home();
    let user = nix::unistd::User::from_uid(nix::unistd::getuid())
        .ok()
        .flatten()
        .map(|user| user.name)
        .unwrap_or_default();
    // SAFETY: getuid has no preconditions and cannot fail.
    let is_root = unsafe { libc::getuid() } == 0;
    let block = |source: &str| {
        fs::metadata(source).is_ok_and(|metadata| metadata.file_type().is_block_device())
    };
    let shown = |mount: &Mount| user_visible(mount, &home, &user, is_root, accessible, block);
    let mounts = mountinfo(&fs::read("/proc/self/mountinfo").unwrap_or_default());
    let visible = |path: &Path| {
        mounts
            .iter()
            .any(|mount| mount.path == path && shown(mount))
    };
    let unnamed = |size| tr!("volume-size", size = crate::format::byte_count(size));
    let mut found: Vec<Volume> = system_bus()
        .and_then(|bus| disks::disks(&bus))
        .unwrap_or_default()
        .into_iter()
        .filter(|disk| !disk.system || disk.mount_points.iter().any(|point| visible(point)))
        .map(|disk| {
            let path = disk.mount_points.into_iter().next();
            Volume {
                name: Some(disk.label)
                    .filter(|label| !label.is_empty())
                    .or_else(|| path.as_deref().map(display_name))
                    .unwrap_or_else(|| unnamed(disk.size)),
                path,
                ejectable: disk.ejectable,
                id: disk.id,
            }
        })
        .collect();
    for mount in mounts.iter().filter(|mount| shown(mount)) {
        if !found
            .iter()
            .any(|volume| volume.path.as_deref() == Some(mount.path.as_path()))
        {
            found.push(Volume {
                name: display_name(&mount.path),
                path: Some(mount.path.clone()),
                ejectable: true,
                id: String::new(),
            });
        }
    }
    // A GVfs mount has no mountinfo line of its own: it is a folder of GVfs's FUSE dir (§11).
    let root = gvfs_root();
    found.extend(gvfs_shares().into_iter().map(|name| Volume {
        name: display_name(&root.join(&name)),
        path: Some(root.join(name)),
        ejectable: true,
        id: String::new(),
    }));
    found
}

/// The file system whose UUID is `uuid`, mounted or not; none while no disk connected holds it. It calls D-Bus.
pub fn disk(uuid: &str) -> io::Result<Option<Volume>> {
    system_bus()
        .and_then(|bus| disk_on(&bus, uuid))
        .map_err(io::Error::other)
}

fn disk_on(bus: &zbus::blocking::Connection, uuid: &str) -> zbus::Result<Option<Volume>> {
    let found = disks::disks(bus)?
        .into_iter()
        .filter(|disk| disk.uuid == uuid);
    // A Btrfs file system over several devices shows once for each, mounted on one of them.
    let disk = found.max_by_key(|disk| disk.mount_points.len());
    Ok(disk.map(|disk| Volume {
        name: disk.label,
        path: disk.mount_points.into_iter().next(),
        ejectable: disk.ejectable && !disk.system,
        id: disk.id,
    }))
}

/// Where `disk` is mounted, read-only when this call mounts it. One another user mounted (the session that sets the
/// computer up) opens for that user alone, so it is mounted again; polkit asks the person when it must.
pub fn mount_read_only(disk: &Volume) -> io::Result<PathBuf> {
    system_bus()
        .and_then(|bus| mount_read_only_on(&bus, disk))
        .map_err(io::Error::other)
}

fn mount_read_only_on(bus: &zbus::blocking::Connection, disk: &Volume) -> zbus::Result<PathBuf> {
    match &disk.path {
        Some(path) if fs::read_dir(path).is_ok() => return Ok(path.clone()),
        Some(_) => disks::unmount(bus, &disk.id, false)?,
        None => {}
    }
    disks::mount_read_only(bus, &disk.id).map(PathBuf::from)
}

/// How many mounted volumes share the volume's drive; a share counts alone.
pub fn disk_volumes(volume: &Volume) -> usize {
    match volume.id.is_empty() {
        true => 1,
        false => system_bus()
            .and_then(|bus| disks::mounted_on_drive(&bus, &volume.id))
            .unwrap_or(1)
            .max(1),
    }
}

/// Unmounts the volume's drive and powers it off or ejects it; `force` unmounts busy file systems too. A busy file
/// system fails with `ResourceBusy` (UDisks2's `DeviceBusy`). A share UDisks2 does not manage (sshfs, NFS, CIFS)
/// is unmounted as its owner may: `fusermount3 -u` for FUSE, else `umount`; `force` makes it lazy (`-z`, `-l`).
/// `only` unmounts just this file system and leaves the drive on (Finder's Eject Only).
pub fn eject(volume: &Volume, force: bool, only: bool) -> io::Result<()> {
    if volume.id.is_empty() {
        let path = volume.path.as_ref().ok_or(io::ErrorKind::NotFound)?;
        let run = |program: &str, flags: &[&str]| -> io::Result<()> {
            // In the C locale, as a busy mount is told by its English word.
            let output = Command::new(program)
                .args(flags)
                .arg(path)
                .env("LC_ALL", "C")
                .output()?;
            let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            match output.status.success() {
                true => Ok(()),
                false if message.to_lowercase().contains("busy") => {
                    Err(io::Error::new(io::ErrorKind::ResourceBusy, message))
                }
                false => Err(io::Error::other(message)),
            }
        };
        if is_share(path) {
            let force: &[&str] = if force { &["-f"] } else { &[] };
            return run("gio", &[&["mount", "-u"], force].concat());
        }
        let fuse = run("fusermount3", if force { &["-u", "-z"] } else { &["-u"] });
        return match fuse {
            Err(error) if error.kind() != io::ErrorKind::ResourceBusy => {
                run("umount", if force { &["-l"] } else { &[] })
            }
            unmounted => unmounted,
        };
    }
    let ejected = system_bus().and_then(|bus| match only {
        true => disks::unmount(&bus, &volume.id, force),
        false => disks::eject(&bus, &volume.id, force),
    });
    ejected.map_err(|error| {
        let busy = matches!(&error, zbus::Error::MethodError(name, ..) if name.as_str() == "org.freedesktop.UDisks2.Error.DeviceBusy");
        io::Error::new(if busy { io::ErrorKind::ResourceBusy } else { io::ErrorKind::Other }, error)
    })
}

type VolumesChanged = Arc<dyn Fn(Vec<Volume>) + Send + Sync>;

/// The windows' `watch_volumes` callbacks the app's one UDisks2 follower calls, each while its watcher's thread lives.
static DISK_LISTENERS: Mutex<Vec<(Weak<()>, VolumesChanged)>> = Mutex::new(Vec::new());

/// Calls `changed` from its own threads with the volumes: at once, after each mount or unmount (`poll` on
/// mountinfo, proc(5)), after each GVfs mount or unmount and after each disk UDisks2 adds or removes, until the
/// `Watcher` drops. A disk UDisks2 says
/// to mount on its own is mounted, as a desktop without GVfs must (docs/linux-integration.md, section 1).
pub fn watch_volumes(changed: impl Fn(Vec<Volume>) + Send + Sync + 'static) -> io::Result<Watcher> {
    let changed = Arc::new(changed);
    let mut mountinfo = fs::File::open("/proc/self/mountinfo")?;
    let (stopped, stop) = io::pipe()?;
    let alive = Arc::new(());
    let mut listeners = lock(&DISK_LISTENERS);
    // Closed windows go here too: without disk events the follower never prunes them.
    listeners.retain(|(alive, _)| alive.strong_count() > 0);
    listeners.push((Arc::downgrade(&alive), changed.clone()));
    drop(listeners);
    // One follower of each bus for the app: each window would otherwise mount a new disk again and keep a connection.
    static FOLLOWING: std::sync::Once = std::sync::Once::new();
    FOLLOWING.call_once(|| {
        std::thread::spawn(|| {
            system_bus().and_then(|bus| disks::follow(&bus, tell_disk_listeners))
        });
        std::thread::spawn(|| follow_gvfs(tell_disk_listeners));
        std::thread::spawn(accounts::follow);
    });
    std::thread::spawn(accounts::mount);
    std::thread::spawn(move || {
        let _alive = alive;
        changed(volumes());
        let mut scratch = Vec::new();
        loop {
            let mut fds = [
                PollFd::new(mountinfo.as_fd(), PollFlags::POLLPRI),
                PollFd::new(stopped.as_fd(), PollFlags::POLLIN),
            ];
            match poll(&mut fds, PollTimeout::NONE) {
                Ok(_) | Err(Errno::EINTR) => {}
                Err(_) => return,
            }
            if fds[1].revents().is_some_and(|events| !events.is_empty()) {
                return;
            }
            if !fds[0].revents().is_some_and(|events| !events.is_empty()) {
                continue;
            }
            // proc(5): the file stays marked until it is read again from the start.
            scratch.clear();
            let _ = mountinfo.rewind();
            let _ = mountinfo.read_to_end(&mut scratch);
            changed(volumes());
        }
    });
    Ok(Watcher::new(stop))
}

/// LocalSearch's `Endpoint.Query` (docs/linux-integration.md, section 9): the indexed files under `scope` whose
/// names contain `query` or whose contents match its words (`fts:match`, as Nautilus's LocalSearch engine); none
/// when no index runs.
pub fn content_matches(query: &str, scope: &Path) -> Vec<PathBuf> {
    localsearch(query, scope).unwrap_or_default()
}

fn localsearch(query: &str, scope: &Path) -> zbus::Result<Vec<PathBuf>> {
    // The query is user text: escaped as a SPARQL string literal, it cannot change the query around it.
    let literal = |text: &str| {
        text.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
            .replace('\r', "\\r")
    };
    let contents = walk::fts_terms(query).map_or_else(String::new, |terms| {
        format!(
            " UNION {{ ?content nie:isStoredAs ?file ; fts:match \"{}\" . }}",
            literal(&terms)
        )
    });
    let sparql = format!(
        "SELECT DISTINCT ?url WHERE {{ ?file a nfo:FileDataObject ; nie:url ?url . \
         FILTER (STRSTARTS(?url, \"{}/\")) \
         {{ ?file nfo:fileName ?name . FILTER (CONTAINS(LCASE(?name), \"{}\")) }}{contents} }}",
        literal(bk::portal::file_uri(scope).trim_end_matches('/')),
        literal(&query.to_lowercase())
    );
    let (mut reader, writer) = io::pipe()?;
    let reading = std::thread::spawn(move || {
        let mut rows = Vec::new();
        let _ = reader.read_to_end(&mut rows);
        rows
    });
    let arguments: HashMap<&str, zbus::zvariant::Value> = HashMap::new();
    let called = zbus::blocking::Connection::session().and_then(|connection| {
        connection.call_method(
            Some("org.freedesktop.Tracker3.Miner.Files"),
            "/org/freedesktop/Tracker3/Endpoint",
            Some("org.freedesktop.Tracker3.Endpoint"),
            "Query",
            &(
                sparql.as_str(),
                zbus::zvariant::Fd::from(&writer),
                arguments,
            ),
        )
    });
    // The endpoint writes its rows to its own copy of the pipe; ours closes so the reader sees the end.
    drop(writer);
    let rows = reading.join().unwrap_or_default();
    called?;
    Ok(walk::cursor_rows(&rows)
        .iter()
        .filter_map(|uri| bk::portal::file_path(uri))
        .collect())
}

/// Owns the FileChooser portal backend and calls `on_request` (on a D-Bus thread) with each request's id.
pub fn serve_file_chooser(on_request: impl Fn(u64) + Send + Sync + 'static) -> io::Result<()> {
    file_chooser::serve(on_request).map_err(io::Error::other)
}

/// Owns `org.freedesktop.FileManager1` and calls `on_request` (on a D-Bus thread) for each request.
pub fn serve_file_manager(
    on_request: impl Fn(ShowRequest) + Send + Sync + 'static,
) -> io::Result<()> {
    file_manager1::serve(on_request).map_err(io::Error::other)
}

/// Owns `org.malaysia.Fushi.Tools` and serves `org.malaysia.Tools1` with the catalog `list` and the dispatcher `call`.
pub fn serve_tools(list: fn() -> String, call: fn(&str, &str) -> String) -> io::Result<()> {
    tools1::serve(list, call).map_err(io::Error::other)
}

/// Has the session bus start Fushi through its user unit, or finds it running; false where no service is installed.
pub fn start_service() -> bool {
    const BUS: &str = "org.freedesktop.DBus";
    let start = (crate::ID, 0u32);
    zbus::blocking::Connection::session()
        .and_then(|bus| {
            let path = "/org/freedesktop/DBus";
            bus.call_method(Some(BUS), path, Some(BUS), "StartServiceByName", &start)
        })
        .is_ok()
}

/// The computer's name: machine-info(5)'s pretty name, which hostnamed keeps, else the host name.
pub fn computer_name() -> String {
    read_text(Path::new("/etc/machine-info"))
        .and_then(|text| xdg::pretty_hostname(&text))
        .unwrap_or_else(|| {
            let mut name = [0u8; 256];
            // SAFETY: `name` is writable for the length the call is given.
            let named = unsafe { libc::gethostname(name.as_mut_ptr().cast(), name.len()) } == 0;
            let end = name
                .iter()
                .position(|&byte| byte == 0)
                .unwrap_or(name.len());
            match named {
                true => String::from_utf8_lossy(&name[..end]).into_owned(),
                false => String::new(),
            }
        })
}

/// Fushi's saved searches on Linux: Finder's `.savedSearch` property lists under
/// `$XDG_DATA_HOME/fushi/saved-searches`; GNOME and KDE have no shared format worth matching
/// (docs/linux-integration.md, section 9).
pub const SAVED_SEARCH_EXTENSION: &str = "savedSearch";

/// The search field's text holds Fushi's own criteria, so Malaysia's search service gets only what it compares.
pub const SEARCH_SERVICE_READS_ALL: bool = false;

pub fn saved_searches_dir() -> PathBuf {
    data_home().join("fushi").join("saved-searches")
}

/// Where Fushi keeps iOS device backups: `$XDG_DATA_HOME/fushi/backups/<udid>` (docs/ios-devices.md).
pub fn backups_dir() -> PathBuf {
    data_home().join("fushi").join("backups")
}

/// Where the copies `fushi --bring` has under way are noted: `$XDG_STATE_HOME/fushi/bring`.
pub fn bring_dir() -> PathBuf {
    env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home().join(".local/state"))
        .join("fushi")
        .join("bring")
}

/// Where files opened from an iOS device are copied: `$XDG_CACHE_HOME/fushi/opened`, on disk rather than in the
/// runtime dir's RAM, as a video can be large (docs/ios-devices.md).
pub fn opened_dir() -> PathBuf {
    ctappearance::xdg::cache_home()
        .unwrap_or_else(std::env::temp_dir)
        .join("fushi")
        .join("opened")
}

/// Linux has no hidden-extension flag (docs/linux-integration.md §10): every name shows its extension.
pub fn show_all_extensions(_on: bool) {}

pub fn hides_extension(_path: &Path) -> bool {
    false
}

/// Linux has nothing to hide, so Settings ▸ Advanced draws «Mostrar extensiones…» disabled.
pub const EXTENSIONS_HIDE: bool = false;

pub fn display_name(path: &Path) -> String {
    if let Some(app) = app_entry(path).filter(|app| !app.name.is_empty()) {
        return app.name;
    }
    if let Some(label) = gvfs_share(path).and_then(|name| gvfs::share_label(&name)) {
        return label;
    }
    path.file_name().map_or_else(
        || crate::localize::tr!("file-system").to_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

// GVfs shows each mount as a folder of its FUSE dir (gvfsd-fuse(1), linux-integration.md §11).
fn gvfs_root() -> &'static Path {
    static ROOT: LazyLock<PathBuf> = LazyLock::new(|| {
        env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| PathBuf::from(format!("/run/user/{}", nix::unistd::getuid())))
            .join("gvfs")
    });
    &ROOT
}

// The share folder `path` is, when it is one of GVfs's FUSE dir.
fn gvfs_share(path: &Path) -> Option<String> {
    (path.parent()? == gvfs_root()).then(|| path.file_name()?.to_str().map(str::to_owned))?
}

/// Whether `path` is the folder of a GVfs share: a server or a cloud account, all on the one device of GVfs's FUSE dir.
pub fn is_share(path: &Path) -> bool {
    path.parent() == Some(gvfs_root())
}

/// Whether `path` is one of the drives at the top of a OneDrive account, which GVfs shows as folders: `OneDrive` holds
/// all of the user's files.
pub fn is_account_drive(path: &Path) -> bool {
    on_onedrive(path) && path.parent().is_some_and(is_share)
}

/// Whether `path` is a GVfs share or lies in one.
pub fn on_share(path: &Path) -> bool {
    path != gvfs_root() && path.starts_with(gvfs_root())
}

fn on_onedrive(path: &Path) -> bool {
    path.strip_prefix(gvfs_root())
        .is_ok_and(|inside| inside.as_os_str().as_bytes().starts_with(b"onedrive:"))
}

/// Copies the file `from` to the new path `to`, one of them on a GVfs share, telling `keep_going` the bytes as they
/// go; the bytes it told. It runs `gio copy`: a file written through GVfs's FUSE dir is sent after `close`, and an
/// upload that fails there is told to nobody (`vfs_release` in GVfs's `client/gvfsfusedaemon.c`).
// shortcut: Stop ends gio, but GVfs may still finish the upload it holds, and the whole file then shows at `to`; ending
// that needs GVfs's own D-Bus protocol, which is not a stable interface.
pub fn copy_on_share(from: &Path, to: &Path, keep_going: &dyn Fn(u64) -> bool) -> io::Result<u64> {
    let mut child = Command::new("gio")
        // Interactive with no answer: a taken name is left as it is, and gio prints its question.
        .args(["copy", "-p", "-i", "-T", "--"])
        .args([from, to])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let (Some(mut stdout), Some(mut stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return Err(io::Error::other("gio copy has no pipes"));
    };
    let errors = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stderr.read_to_end(&mut bytes);
        bytes
    });
    let (sender, received) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut chunk = [0; 1024];
        while let Ok(read @ 1..) = stdout.read(&mut chunk) {
            if sender.send(chunk[..read].to_vec()).is_err() {
                return;
            }
        }
    });
    let (mut output, mut told) = (Vec::new(), 0);
    loop {
        match received.recv_timeout(Duration::from_millis(100)) {
            Ok(chunk) => output.extend(chunk),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
        let done = gvfs::copied(&String::from_utf8_lossy(&output)).unwrap_or(0);
        let more = done.saturating_sub(told);
        told += more;
        if !keep_going(more) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(crate::ops::stopped());
        }
    }
    let copied = child.wait()?.success();
    let errors = errors.join().unwrap_or_default();
    match copied {
        true if String::from_utf8_lossy(&output).contains(": overwrite ") => {
            Err(io::ErrorKind::AlreadyExists.into())
        }
        true => Ok(told),
        false => Err(gvfs::copy_error(&String::from_utf8_lossy(&errors))),
    }
}

fn tell_disk_listeners() {
    let listeners: Vec<_> = {
        let mut listeners = lock(&DISK_LISTENERS);
        listeners.retain(|(alive, _)| alive.strong_count() > 0);
        listeners
            .iter()
            .map(|(_, changed)| changed.clone())
            .collect()
    };
    if !listeners.is_empty() {
        let volumes = volumes();
        listeners
            .iter()
            .for_each(|changed| changed(volumes.clone()));
    }
}

const GVFS_SETTLE: Duration = Duration::from_secs(2);

// GVfs mounts change no mountinfo line; its mount tracker signals each one (GVfs `common/org.gtk.vfs.xml`). gvfsd-fuse
// hears the same signal, so its folder may show the share a moment later.
fn follow_gvfs(changed: fn()) -> zbus::Result<()> {
    let connection = zbus::blocking::Connection::session()?;
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.gtk.vfs.MountTracker")?
        .build();
    let mut shares = gvfs_shares();
    for _ in zbus::blocking::MessageIterator::for_match_rule(rule, &connection, None)? {
        let asked = Instant::now();
        while gvfs_shares() == shares && asked.elapsed() < GVFS_SETTLE {
            std::thread::sleep(Duration::from_millis(100));
        }
        shares = gvfs_shares();
        changed();
    }
    Ok(())
}

fn gvfs_shares() -> Vec<String> {
    fs::read_dir(gvfs_root())
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect()
}

/// File ▸ Add to Dock reaches Malaysia's Dock (docs/linux-integration.md, section 6).
pub const ADDS_TO_DOCK: bool = true;

/// Malaysia's Dock keeps each folder (`org.malaysia.Dock.AddFolder`); with no Dock on the bus the call fails and
/// nothing happens, so Fushi needs no Malaysia to run.
pub fn add_to_dock(folders: Vec<PathBuf>) {
    std::thread::spawn(move || {
        let Ok(connection) = zbus::blocking::Connection::session() else {
            return;
        };
        for folder in folders.iter().filter_map(|folder| folder.to_str()) {
            let _ = connection.call_method(
                Some("org.malaysia.Dock"),
                "/org/malaysia/Dock",
                Some("org.malaysia.Dock"),
                "AddFolder",
                &(folder,),
            );
        }
    });
}

/// Fushi shows a Network place: GVfs's `network:///`.
pub const BROWSES_NETWORK: bool = true;

/// Fushi draws the desktop on Linux (docs/desktop.md).
pub const OWNS_DESKTOP: bool = true;

/// Delete Immediately takes Shift+Delete, as Nautilus and Dolphin do: Finder's ⌥⌘⌫ would be Ctrl+Alt+Backspace, which
/// ends a Malaysia session (linux-integration.md, «Trash»).
pub const DELETE_IMMEDIATELY_SHORTCUT: bk::app::Shortcut = bk::app::Shortcut::new(
    bk::prelude::Modifiers::SHIFT,
    bk::app::ShortcutKey::Named(bk::prelude::NamedKey::Delete),
);

/// The places GVfs finds on the network (`network:///`): each one's name and the URI that opens it, in gio's order.
/// It waits for `gio`, so it runs off the UI thread; no GVfs, no gio or nothing found gives an empty list.
pub fn network_items() -> Vec<(String, String)> {
    Command::new("gio")
        .args([
            "list",
            "-a",
            "standard::display-name,standard::target-uri",
            "network:///",
        ])
        .output()
        .map(|output| gvfs::network_entries(&String::from_utf8_lossy(&output.stdout)))
        .unwrap_or_default()
}

/// Whether Connect to Server can mount: GLib's `gio` is installed and GVfs shows its mounts in its FUSE dir.
pub fn can_connect() -> bool {
    installed("gio") && gvfs_root().is_dir()
}

/// Mounts `uri` through GVfs with `gio mount`, asking `ask` for each field or choice it waits for. The answers go to
/// its stdin and nowhere else. The share's folder in GVfs's FUSE dir, or None when the user cancelled.
pub fn connect(
    uri: &str,
    ask: &mut dyn FnMut(Ask) -> Option<String>,
) -> io::Result<Option<PathBuf>> {
    let before = gvfs_shares();
    // GVfs adds the folder once the mount is done; give the FUSE dir a moment to list it.
    let opened = || {
        (0..20).find_map(|tried| {
            std::thread::sleep(Duration::from_millis(100 * u64::from(tried > 0)));
            let share = gvfs::share_for(uri, &before, &gvfs_shares())?;
            Some(gvfs_root().join(share))
        })
    };
    if accounts::mount_one(uri)? {
        return opened().map(Some).ok_or(io::ErrorKind::TimedOut.into());
    }
    let mut child = Command::new("gio")
        .args(["mount", "--", uri])
        // gio's own prompts (User, Domain, Password, Choice) are what `gvfs::waiting_for` reads.
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let (Some(mut stdin), Some(mut stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err(io::Error::other("gio mount has no pipes"));
    };
    // On its own thread, so a chatty stderr never fills its pipe while this one waits on stdout.
    let stderr = child.stderr.take().map(|mut stderr| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = stderr.read_to_end(&mut bytes);
            bytes
        })
    });
    // Whether gio ran to its end (false: the person cancelled a prompt).
    let talked = (|| -> io::Result<bool> {
        // Bytes, decoded whole: a multibyte character may span two reads.
        let mut output = Vec::new();
        let mut chunk = [0; 1024];
        loop {
            let read = stdout.read(&mut chunk)?;
            if read == 0 {
                return Ok(true);
            }
            output.extend_from_slice(&chunk[..read]);
            let Some(asked) = gvfs::waiting_for(&String::from_utf8_lossy(&output)) else {
                continue;
            };
            output.clear();
            match ask(asked) {
                Some(answer) => writeln!(stdin, "{answer}")?,
                None => return Ok(false),
            }
        }
    })();
    if !matches!(talked, Ok(true)) {
        let _ = child.kill();
        let _ = child.wait();
    }
    if !talked? {
        return Ok(None);
    }
    let errors = stderr
        .and_then(|thread| thread.join().ok())
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    let mounted = child.wait()?.success() || errors.contains("already mounted");
    if mounted && let Some(share) = opened() {
        return Ok(Some(share));
    }
    Err(io::Error::other(
        errors.trim().trim_start_matches("gio: ").to_owned(),
    ))
}

pub fn utilities() -> Option<PathBuf> {
    None
}

/// Where «This Computer» search looks: LocalSearch indexes the home folder (linux-integration.md §9), and a walk of
/// the whole tree would read system folders the user never searches.
pub fn this_computer() -> PathBuf {
    home()
}

/// The whole computer's name in the scope bar and its Settings choice: a Linux computer is not a Mac.
pub fn this_computer_labels() -> (&'static str, &'static str) {
    (tr!("this-computer"), tr!("search-this-computer"))
}

static COMMENTS: LazyLock<Mutex<HashMap<String, Option<String>>>> = LazyLock::new(Mutex::default);

/// Finder's Kind column: "Folder", else the `comment` of the file's MIME type in the app's language, capitalized
/// as Finder writes kinds ("Plain text document").
pub fn kind(path: &Path, is_dir: bool) -> String {
    // Finder calls a symlink an alias, whatever it points at.
    if path.is_symlink() {
        return tr!("kind-alias").to_owned();
    }
    if is_dir {
        return tr!("folder").to_owned();
    }
    if app_entry(path).is_some() {
        return tr!("application").to_owned();
    }
    let mime = mime_type(path);
    let comment = lock(&COMMENTS)
        .entry(mime.clone())
        .or_insert_with(|| {
            let xml = mime::dirs()
                .iter()
                .find_map(|dir| read_text(&dir.join(format!("{mime}.xml"))))?;
            mime::comment(&xml, &languages())
        })
        .clone();
    let mut chars = comment.as_deref().unwrap_or(tr!("document")).chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

pub fn hidden_flag(_metadata: &std::fs::Metadata) -> bool {
    false
}

/// Writes back the file system that holds the folder `path` (syncfs(2)); since Linux 5.8 it also reports a writeback
/// error, as of a disk pulled out.
pub fn sync_file_system(path: &Path) -> io::Result<()> {
    let folder = fs::File::open(path)?;
    // SAFETY: `folder` holds the descriptor open for the call.
    match unsafe { libc::syncfs(std::os::fd::AsRawFd::as_raw_fd(&folder)) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

/// `rename(2)` that fails with `AlreadyExists` instead of replacing `to`.
pub fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    if on_onedrive(from) && from.parent() == to.parent() {
        return rename_on_onedrive(from, to);
    }
    let from_c = std::ffi::CString::new(from.as_os_str().as_bytes())?;
    let to_c = std::ffi::CString::new(to.as_os_str().as_bytes())?;
    match rename_noreplace(&from_c, &to_c) {
        // NFS, 9p and some FUSE lack the flag (rename(2), EINVAL), as do kernels before 3.15 (ENOSYS).
        Err(error) if matches!(error.raw_os_error(), Some(libc::EINVAL | libc::ENOSYS)) => {
            rename_onto_claim(from, to)
        }
        renamed => renamed,
    }
}

// GVfs's OneDrive renames by display name only: a rename(2) downloads the file, uploads it again and deletes the first
// one, and fails on a folder (`daemon/gvfsbackendonedrive.c`, which has no `move`). The folder is listed for a taken name
// as a rename that the server refuses hides the item for a minute, and as GVfs finds deleted names by their path.
fn rename_on_onedrive(from: &Path, to: &Path) -> std::io::Result<()> {
    let name = to.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    for entry in fs::read_dir(to.parent().ok_or(io::ErrorKind::InvalidInput)?)? {
        if entry?.file_name() == name {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
    }
    let output = Command::new("gio")
        .args(["rename", "--"])
        .args([from.as_os_str(), name])
        .env("LC_ALL", "C")
        .output()?;
    match output.status.success() {
        true => Ok(()),
        false => Err(gvfs::copy_error(&String::from_utf8_lossy(&output.stderr))),
    }
}

// An empty item takes `to` first, which fails on a taken name, so the rename replaces that item and no other: a plain
// rename after looking for a free name would overwrite one made in between.
fn rename_onto_claim(from: &Path, to: &Path) -> std::io::Result<()> {
    let is_dir = fs::symlink_metadata(from)?.is_dir();
    match is_dir {
        true => fs::create_dir(to)?,
        false => drop(fs::File::create_new(to)?),
    }
    fs::rename(from, to).inspect_err(|_| {
        // A server may rename and lose its answer: with `from` gone, `to` is the item and not the empty one.
        let _ = fs::symlink_metadata(from).and_then(|_| match is_dir {
            true => fs::remove_dir(to),
            false => fs::remove_file(to),
        });
    })
}

fn rename_noreplace(from: &std::ffi::CStr, to: &std::ffi::CStr) -> std::io::Result<()> {
    #[cfg(test)]
    if let Some(code) = tests::RENAME_REFUSED.get() {
        return Err(std::io::Error::from_raw_os_error(code));
    }
    // SAFETY: both paths are NUL-terminated and outlive the call; AT_FDCWD resolves relative ones.
    let renamed = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    match renamed {
        0 => Ok(()),
        _ => Err(std::io::Error::last_os_error()),
    }
}

fn forget_types(folders: &[PathBuf]) {
    lock(&TYPES).retain(|path, _| {
        !path
            .parent()
            .is_some_and(|parent| folders.iter().any(|folder| folder == parent))
    });
}

/// Calls `changed` from a watcher thread with the folders on screen whose entries changed, a burst at a time, until
/// the `Watcher` drops (docs/linux-integration.md, section 7). The folders' file types are worked out again, and a
/// change in GTK's settings reloads the icon theme and counts as a change of every folder.
pub fn watch(
    folders: Vec<PathBuf>,
    changed: impl Fn(Vec<PathBuf>) + Send + 'static,
) -> io::Result<Watcher> {
    forget_types(&folders);
    let settings = gtk_settings_dirs();
    let watched = [folders.clone(), settings.clone()].concat();
    inotify::watch(watched, move |dirs| {
        let theme_changed = dirs.iter().any(|dir| settings.contains(dir));
        if theme_changed {
            *lock(&ICONS) = IconTheme::read();
            ICON_REVISION.fetch_add(1, Ordering::Relaxed);
        }
        forget_types(&dirs);
        changed(if theme_changed { folders.clone() } else { dirs });
    })
}

/// Linux has no bundles that a file manager shows as one item.
pub fn is_package(_path: &Path) -> bool {
    false
}

/// The value of the extended attribute `name` of `path`, following a symlink; None when it has none.
pub fn attribute(path: &Path, name: &str) -> Option<Vec<u8>> {
    use std::os::unix::ffi::OsStrExt;
    // GVfs's FUSE dir has none, and says so only after asking the server for the file.
    if on_share(path) {
        return None;
    }
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let name = std::ffi::CString::new(name).ok()?;
    // SAFETY: both strings are NUL-terminated; a null buffer of size 0 asks only for the value's size.
    let size = unsafe { libc::getxattr(path.as_ptr(), name.as_ptr(), std::ptr::null_mut(), 0) };
    let mut value = vec![0u8; usize::try_from(size).ok()?];
    // SAFETY: `value` holds `value.len()` writable bytes for the call to fill.
    let read = unsafe {
        libc::getxattr(
            path.as_ptr(),
            name.as_ptr(),
            value.as_mut_ptr().cast(),
            value.len(),
        )
    };
    value.truncate(usize::try_from(read).ok()?);
    Some(value)
}

/// Sets the extended attribute `name` of `path`; an empty `value` removes it.
pub fn set_attribute(path: &Path, name: &str, value: &[u8]) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    let name = std::ffi::CString::new(name)?;
    // SAFETY: both strings are NUL-terminated and `value` is readable for its length.
    let result = unsafe {
        match value.is_empty() {
            true => libc::removexattr(path.as_ptr(), name.as_ptr()),
            false => libc::setxattr(
                path.as_ptr(),
                name.as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
            ),
        }
    };
    match (result, std::io::Error::last_os_error()) {
        (0, _) => Ok(()),
        (_, error) if value.is_empty() && error.raw_os_error() == Some(libc::ENODATA) => Ok(()),
        (_, error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // macOS types an extensionless file `public.data` by its name alone; shared-mime-info reads its first bytes.
    #[test]
    fn an_extensionless_text_file_is_text() {
        let dir = env::temp_dir().join(format!("fushi-sniff-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("LEEME");
        fs::write(&path, b"hola\n").unwrap();
        assert!(
            content_types(&path)
                .iter()
                .any(|known| known == "text/plain")
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn small_reads_refuse_what_is_not_a_small_regular_file() {
        let dir = env::temp_dir().join(format!("fushi-read-small-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("x.desktop");
        fs::write(&file, b"[Desktop Entry]").unwrap();
        assert_eq!(
            read_small(&file, 15).as_deref(),
            Some(&b"[Desktop Entry]"[..])
        );
        assert_eq!(read_small(&file, 14), None);
        let fifo = dir.join("trap.desktop");
        let name = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
        // SAFETY: `name` is a NUL-terminated path that lives through the call.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        assert_eq!(read_small(&fifo, 15), None);
        assert_eq!(read_small(Path::new("/dev/zero"), 15), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_folders_icon_name_and_image_round_trip_through_its_directory_file() {
        let folder = env::temp_dir().join(format!("fushi-directory-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        set_folder_icon_name(&folder, Some("folder-red")).unwrap();
        assert_eq!(directory_icon(&folder).as_deref(), Some("folder-red"));
        set_custom_icon(&folder, Some(b"png")).unwrap();
        assert!(has_custom_icon(&folder));
        set_folder_icon_name(&folder, Some("folder-blue")).unwrap();
        assert_eq!(directory_icon(&folder).as_deref(), Some(CUSTOM_IMAGE));
        set_custom_icon(&folder, None).unwrap();
        assert!(!folder.join(DIRECTORY).exists() && !folder.join(FOLDER_IMAGE).exists());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_rename_never_replaces_the_name_it_takes() {
        let dir = env::temp_dir().join(format!("fushi-rename-new-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("one"), b"one").unwrap();
        fs::write(dir.join("two"), b"two").unwrap();
        // A free name takes the file; a taken one is a clash, and the file there is untouched.
        rename_new(&dir.join("one"), &dir.join("three")).unwrap();
        assert_eq!(fs::read(dir.join("three")).unwrap(), b"one");
        assert!(fs::symlink_metadata(dir.join("one")).is_err());
        let clash = rename_new(&dir.join("two"), &dir.join("three")).unwrap_err();
        assert_eq!(clash.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(dir.join("three")).unwrap(), b"one");
        assert_eq!(fs::read(dir.join("two")).unwrap(), b"two");
        // A missing source is no clash, and nothing is renamed for it.
        assert_eq!(
            rename_new(&dir.join("gone"), &dir.join("three"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(fs::read(dir.join("three")).unwrap(), b"one");
        fs::remove_dir_all(dir).unwrap();
    }

    thread_local! {
        /// What `renameat2` answers instead of the kernel, as on a file system without RENAME_NOREPLACE.
        pub(super) static RENAME_REFUSED: std::cell::Cell<Option<i32>> =
            const { std::cell::Cell::new(None) };
    }

    #[test]
    fn a_disk_without_noreplace_renames_moves_and_replaces_and_overwrites_nothing() {
        use crate::ops;
        let dir = env::temp_dir().join(format!("fushi-refused-{}", std::process::id()));
        for code in [libc::EINVAL, libc::ENOSYS] {
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("folder")).unwrap();
            fs::write(dir.join("folder/inside"), "inside").unwrap();
            fs::write(dir.join("one"), "one").unwrap();
            fs::write(dir.join("two"), "two").unwrap();
            std::os::unix::fs::symlink("nowhere", dir.join("link")).unwrap();
            RENAME_REFUSED.set(Some(code));
            ops::rename_item(&dir.join("one"), &dir.join("three")).unwrap();
            assert_eq!(fs::read(dir.join("three")).unwrap(), b"one");
            assert!(fs::symlink_metadata(dir.join("one")).is_err());
            ops::move_item(&dir.join("folder"), &dir.join("moved"), &|_| true).unwrap();
            assert_eq!(fs::read(dir.join("moved/inside")).unwrap(), b"inside");
            assert!(fs::symlink_metadata(dir.join("folder")).is_err());
            rename_new(&dir.join("link"), &dir.join("alias")).unwrap();
            assert_eq!(
                fs::read_link(dir.join("alias")).unwrap(),
                Path::new("nowhere")
            );
            for (from, to) in [("two", "three"), ("two", "moved"), ("moved", "three")] {
                let clash = rename_new(&dir.join(from), &dir.join(to)).unwrap_err();
                assert_eq!(clash.kind(), io::ErrorKind::AlreadyExists);
            }
            let missing = rename_new(&dir.join("gone"), &dir.join("free")).unwrap_err();
            assert_eq!(missing.kind(), io::ErrorKind::NotFound);
            assert!(fs::symlink_metadata(dir.join("free")).is_err());
            let into_itself = rename_new(&dir.join("moved"), &dir.join("moved/deeper"));
            assert!(into_itself.is_err());
            assert_eq!(fs::read_dir(dir.join("moved")).unwrap().count(), 1);
            let trash = |path: &Path| {
                let to = dir.join("trashed");
                fs::rename(path, &to).map(|()| to)
            };
            let put = |to: &Path| ops::copy_item_counted(&dir.join("two"), to, &|_| true);
            let (trashed, placed) =
                ops::replace_item(&dir.join("two"), &dir.join("three"), false, put, trash).unwrap();
            placed.unwrap();
            assert_eq!(fs::read(dir.join("three")).unwrap(), b"two");
            assert_eq!(fs::read(trashed.unwrap()).unwrap(), b"one");
            RENAME_REFUSED.set(None);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_read_only_copies_tags_back_on_and_stays_read_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = env::temp_dir().join(format!("fushi-attributes-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (from, to) = (dir.join("from"), dir.join("to"));
        fs::write(&from, b"one").unwrap();
        fs::write(&to, b"two").unwrap();
        set_attribute(&from, "user.xdg.tags", b"Rojo").unwrap();
        fs::set_permissions(&to, fs::Permissions::from_mode(0o444)).unwrap();
        // The kernel asks write access for user.* attributes, so the copy opens up while they land.
        copy_user_attributes(&from, &to).unwrap();
        assert_eq!(
            attribute(&to, "user.xdg.tags").as_deref(),
            Some(&b"Rojo"[..])
        );
        // And the mode goes back, so the copy stays as read-only as its original.
        assert_eq!(
            fs::metadata(&to).unwrap().permissions().mode() & 0o777,
            0o444
        );
        // A file with no user attributes copies without touching anything.
        let plain = dir.join("plain");
        fs::write(&plain, b"").unwrap();
        copy_user_attributes(&plain, &to).unwrap();
        assert_eq!(
            fs::metadata(&to).unwrap().permissions().mode() & 0o777,
            0o444
        );
        fs::set_permissions(&to, fs::Permissions::from_mode(0o644)).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_menu_entry_linked_into_its_package_launches_by_its_name_and_a_loose_entry_does_not() {
        let root = env::temp_dir().join(format!("fushi-app-target-{}", std::process::id()));
        let (menu, store) = (root.join("data/applications"), root.join("store"));
        fs::create_dir_all(&menu).unwrap();
        fs::create_dir_all(&store).unwrap();
        let entry = "[Desktop Entry]\nType=Application\nName=Foot\nExec=foot\n";
        fs::write(store.join("foot.desktop"), entry).unwrap();
        fs::write(store.join("loose.desktop"), entry).unwrap();
        std::os::unix::fs::symlink(store.join("foot.desktop"), menu.join("foot.desktop")).unwrap();
        let target = app_target(&menu.join("foot.desktop"));
        assert_eq!(
            app_entry(&target).map(|entry| entry.name).as_deref(),
            Some("Foot")
        );
        assert!(app_entry(&store.join("loose.desktop")).is_none());
        fs::remove_dir_all(root).unwrap();
    }

    // A UDisks2 with one USB disk; its file system is the folder `folder` while `mounted`.
    #[derive(Clone)]
    struct FakeDisk {
        folder: PathBuf,
        mounted: bool,
        calls: Arc<Mutex<Vec<String>>>,
    }

    struct FakeBlock;
    #[zbus::interface(name = "org.freedesktop.UDisks2.Block")]
    impl FakeBlock {
        #[zbus(property)]
        fn preferred_device(&self) -> Vec<u8> {
            b"/dev/sdz1\0".to_vec()
        }
        #[zbus(property)]
        fn id_label(&self) -> &str {
            "Disco de Ana"
        }
        #[zbus(property, name = "IdUUID")]
        fn id_uuid(&self) -> &str {
            "5e1f-22"
        }
        #[zbus(property)]
        fn drive(&self) -> zbus::zvariant::OwnedObjectPath {
            zbus::zvariant::OwnedObjectPath::try_from(DRIVE).unwrap()
        }
    }

    #[zbus::interface(name = "org.freedesktop.UDisks2.Filesystem")]
    impl FakeDisk {
        #[zbus(property)]
        fn mount_points(&self) -> Vec<Vec<u8>> {
            let mut folder = self.folder.as_os_str().as_bytes().to_vec();
            folder.push(0);
            self.mounted.then_some(folder).into_iter().collect()
        }
        fn mount(&mut self, options: HashMap<String, zbus::zvariant::OwnedValue>) -> String {
            let asked = options.get("options").map(|asked| asked.to_string());
            lock(&self.calls).push(format!("mount {}", asked.unwrap_or_default()));
            self.mounted = true;
            self.folder.display().to_string()
        }
        fn unmount(&mut self, _options: HashMap<String, zbus::zvariant::OwnedValue>) {
            lock(&self.calls).push("unmount".to_owned());
            self.mounted = false;
        }
    }

    struct FakeDrive(Arc<Mutex<Vec<String>>>);
    #[zbus::interface(name = "org.freedesktop.UDisks2.Drive")]
    impl FakeDrive {
        #[zbus(property)]
        fn can_power_off(&self) -> bool {
            true
        }
        fn power_off(&self, _options: HashMap<String, zbus::zvariant::OwnedValue>) {
            lock(&self.0).push("power off".to_owned());
        }
    }

    const DRIVE: &str = "/org/freedesktop/UDisks2/drives/Stick";

    fn fake_udisks2<'a>(
        bus: zbus::blocking::connection::Builder<'a>,
        disk: &FakeDisk,
    ) -> zbus::Result<zbus::blocking::connection::Builder<'a>> {
        let block = "/org/freedesktop/UDisks2/block_devices/sdz1";
        bus.serve_at("/org/freedesktop/UDisks2", zbus::fdo::ObjectManager)?
            .serve_at(DRIVE, FakeDrive(disk.calls.clone()))?
            .serve_at(block, FakeBlock)?
            .serve_at(block, disk.clone())
    }

    #[test]
    fn a_disk_is_found_by_its_uuid_and_mounted_read_only_unless_its_files_open_already() {
        use std::os::unix::net::UnixStream;
        use zbus::blocking::connection::Builder;

        let there = env::temp_dir();
        let closed = there.join("fushi-no-such-mount");
        for (folder, mounted, calls) in [
            (&there, false, &["mount \"ro\""][..]),
            (&there, true, &[]),
            // As another user's /run/media folder, which answers nothing to this one.
            (&closed, true, &["unmount", "mount \"ro\""]),
        ] {
            let (ours, theirs) = UnixStream::pair().unwrap();
            let fake = FakeDisk {
                folder: folder.clone(),
                mounted,
                calls: Arc::default(),
            };
            let served = fake.clone();
            let daemon = std::thread::spawn(move || {
                let bus = Builder::async_io_unix_stream(theirs)
                    .server(zbus::Guid::generate())
                    .unwrap()
                    .p2p();
                fake_udisks2(bus, &served).unwrap().build().unwrap()
            });
            let bus = Builder::async_io_unix_stream(ours).p2p().build().unwrap();
            let _daemon = daemon.join().unwrap();

            assert_eq!(disk_on(&bus, "another").unwrap(), None);
            let disk = disk_on(&bus, "5e1f-22").unwrap().unwrap();
            assert_eq!((disk.name.as_str(), disk.ejectable), ("Disco de Ana", true));
            assert_eq!(disk.path.is_some(), mounted);
            assert_eq!(&mount_read_only_on(&bus, &disk).unwrap(), folder);
            assert_eq!(*lock(&fake.calls), calls);
        }
    }

    /// The fake disk for a Fushi window, which must run with the same private bus as its system bus; its file system is
    /// the folder `FAKE_DISK`: `FAKE_DISK=<folder> DBUS_SYSTEM_BUS_ADDRESS=<bus> cargo test serve_fake_disk -- --ignored`.
    #[test]
    fn a_share_is_its_own_folder_and_no_other() {
        let share = gvfs_root().join("dav:host=example.org,user=ana");
        assert!(is_share(&share) && on_share(&share));
        assert!(!is_share(&share.join("a")) && on_share(&share.join("a")));
        assert!(!is_share(gvfs_root()) && !on_share(gvfs_root()));
        let onedrive = gvfs_root().join("onedrive:host=example.org,user=ana");
        assert!(on_onedrive(&onedrive.join("a")) && !on_onedrive(&share.join("onedrive:")));
        assert!(crate::ops::is_mount_point(&onedrive.join("OneDrive")));
        assert!(
            !is_account_drive(&onedrive.join("OneDrive/a")) && !is_account_drive(&share.join("a"))
        );
        // Known with no question to the server: this one is not even mounted.
        assert!(is_folder(&share) && crate::ops::is_mount_point(&share));
    }

    #[test]
    #[ignore]
    fn serve_fake_disk() {
        let fake = FakeDisk {
            folder: PathBuf::from(env::var_os("FAKE_DISK").unwrap()),
            mounted: false,
            calls: Arc::default(),
        };
        let bus = zbus::blocking::connection::Builder::system().unwrap();
        let bus = fake_udisks2(bus, &fake).unwrap();
        let _bus = bus
            .name("org.freedesktop.UDisks2")
            .unwrap()
            .build()
            .unwrap();
        let mut told = 0;
        loop {
            let calls = lock(&fake.calls).clone();
            calls[told..].iter().for_each(|call| println!("{call}"));
            told = calls.len();
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}
