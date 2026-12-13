use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::io::{self, Read, Seek, Write};
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Weak, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::folder::{self, Item};
use crate::folder_style::Adornment;
use crate::localize::tr;
use crate::places::{Place, PlaceKind};
use crate::platform::desktop_entry::{self, DesktopEntry};
use crate::platform::icon_theme::Icons;
pub use crate::platform::inotify::Watcher;
use crate::platform::mime::{self, Database};
use crate::platform::{
    App, Ask, ShowRequest, Volume, file_manager1, gvfs, inotify, mimeapps, search as walk, udisks,
    xdg,
};
use i18n_embed::LanguageLoader;
use nix::errno::Errno;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use simple::thumbnailing::cache;
// As modules they would clash with `recents()`, `volumes()` and `thumbnail()` below.
use crate::platform::pdf_page;
use crate::platform::recents as xbel;
use crate::platform::thumbnail as thumbnails;
use crate::platform::volumes as mounts;
use crate::platform::{lock, wake_all};
use crate::search::Query;

fn home() -> PathBuf {
    env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from)
}

fn search_dirs(variable: &str, default: &[&str]) -> Vec<PathBuf> {
    let dirs: Vec<PathBuf> = env::var_os(variable)
        .map(|value| {
            env::split_paths(&value)
                .filter(|path| path.is_absolute())
                .collect()
        })
        .unwrap_or_default();
    if dirs.is_empty() {
        default.iter().map(PathBuf::from).collect()
    } else {
        dirs
    }
}

fn data_dirs() -> Vec<PathBuf> {
    search_dirs("XDG_DATA_DIRS", &["/usr/local/share", "/usr/share"])
}

fn config_dirs() -> Vec<PathBuf> {
    search_dirs("XDG_CONFIG_DIRS", &["/etc/xdg"])
}

/// A text file, lossy: freedesktop files are UTF-8, but one bad byte must not hide the whole file.
fn read_text(path: &Path) -> Option<String> {
    fs::read(path)
        .ok()
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

fn languages() -> Vec<String> {
    vec![crate::localize::LOADER.current_language().to_string()]
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs() as i64)
}

fn mime_dirs() -> Vec<PathBuf> {
    std::iter::once(data_home(&home()))
        .chain(data_dirs())
        .map(|dir| dir.join("mime"))
        .collect()
}

static MIME: LazyLock<Database> = LazyLock::new(|| Database::load(&mime_dirs()));

// `watch` forgets the types of a folder's files when the folder goes on screen and each time it changes.
static TYPES: LazyLock<Mutex<HashMap<PathBuf, String>>> = LazyLock::new(Mutex::default);

/// The MIME type of `path`, following links: `inode/*` for non-regular files, else shared-mime-info's checking order.
fn mime_type(path: &Path) -> String {
    if let Some(known) = lock(&TYPES).get(path) {
        return known.clone();
    }
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_default();
    let found = match fs::metadata(path).map(|metadata| metadata.file_type()) {
        Ok(kind) if kind.is_dir() => "inode/directory".to_owned(),
        Ok(kind) if kind.is_char_device() => "inode/chardevice".to_owned(),
        Ok(kind) if kind.is_block_device() => "inode/blockdevice".to_owned(),
        Ok(kind) if kind.is_fifo() => "inode/fifo".to_owned(),
        Ok(kind) if kind.is_socket() => "inode/socket".to_owned(),
        Ok(_) => MIME.guess(&name, |length| {
            let mut head = Vec::new();
            if let Ok(file) = fs::File::open(path) {
                let _ = file.take(length as u64).read_to_end(&mut head);
            }
            head
        }),
        Err(_) if path.is_symlink() => "inode/symlink".to_owned(),
        Err(_) => MIME.guess(&name, |_| Vec::new()),
    };
    lock(&TYPES).insert(path.to_path_buf(), found.clone());
    found
}

/// `path`'s MIME type, then the types it is a kind of, nearest first (shared-mime-info's `sub-class-of`).
pub fn content_types(path: &Path) -> Vec<String> {
    MIME.lineage(&mime_type(path))
}

fn config_home(home: &Path) -> PathBuf {
    env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".config"))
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

/// Runs the Quick Action `id` on `paths` by its `Exec` argv, never through a shell.
pub fn run_quick_action(paths: &[PathBuf], id: &str) -> io::Result<()> {
    let entry = service_actions(paths)
        .into_iter()
        .find(|entry| entry.id == id)
        .ok_or(io::ErrorKind::NotFound)?;
    for argv in entry.command_lines(paths) {
        let (program, args) = argv.split_first().ok_or(io::ErrorKind::InvalidData)?;
        let mut child = Command::new(program).args(args).spawn()?;
        std::thread::spawn(move || child.wait());
    }
    Ok(())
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
    let local = data_home(&home()).join("kio/servicemenus");
    let dirs = std::iter::once(local.clone()).chain(
        data_dirs()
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

fn data_home(home: &Path) -> PathBuf {
    env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".local/share"))
}

pub fn places(home: &Path) -> Vec<Place> {
    let file =
        std::fs::read_to_string(config_home(home).join("user-dirs.dirs")).unwrap_or_default();
    let dirs = xdg::user_dirs(&file, home);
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
        (PlaceKind::Trash, Some(data_home(home).join("Trash/files"))),
    ]
    .into_iter()
    .filter_map(|(kind, path)| Some(Place { kind, path: path? }))
    .collect()
}

/// The folders of GTK's `settings.ini`, user's first, GTK 4's before GTK 3's.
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

fn gtk_settings_dirs() -> Vec<PathBuf> {
    std::iter::once(config_home(&home()))
        .chain(config_dirs())
        .chain([PathBuf::from("/etc")])
        .flat_map(|dir| ["gtk-4.0", "gtk-3.0"].map(|gtk| dir.join(gtk)))
        .collect()
}

/// The desktop's icon theme (GTK's `gtk-icon-theme-name`, which Malaysia's settings write, else `hicolor`), the icon
/// base dirs (`~/.icons`, as GTK also `$XDG_DATA_HOME/icons`, each `$XDG_DATA_DIRS/icons`, pixmaps) and the files
/// found per (names, size). `watch` reads it again when GTK's settings change.
struct IconTheme {
    name: String,
    icons: Icons,
    found: HashMap<(Vec<String>, u32), Option<PathBuf>>,
}

impl IconTheme {
    fn read() -> Self {
        let name = gtk_settings_dirs()
            .iter()
            .find_map(|dir| {
                let groups = xdg::key_file(&read_text(&dir.join("settings.ini"))?);
                xdg::group(&groups, "Settings")?
                    .get("gtk-icon-theme-name")
                    .map(str::to_owned)
            })
            .or_else(gnome_icon_theme)
            // GTK 4's own default when nothing names a theme; the lookup still ends in hicolor.
            .unwrap_or_else(|| "Adwaita".to_owned());
        Self {
            name,
            icons: Icons::new(icon_theme_dirs()),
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
                    name,
                )
            })
            .clone()
    }
}

/// The icon base dirs, as the Icon Theme spec's lookup searches them.
pub fn icon_theme_dirs() -> Vec<PathBuf> {
    let home = home();
    [home.join(".icons"), data_home(&home).join("icons")]
        .into_iter()
        .chain(data_dirs().into_iter().map(|dir| dir.join("icons")))
        .chain([PathBuf::from("/usr/share/pixmaps")])
        .collect()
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
    let file = read_text(&config_home(&home).join("user-dirs.dirs")).unwrap_or_default();
    xdg::user_dirs(&file, &home)
        .into_iter()
        .filter_map(|(key, dir)| Some((dir, names.iter().find(|(name, _)| *name == key)?.1)))
        .chain([
            (home.clone(), "user-home"),
            (PathBuf::from("/"), "drive-harddisk"),
        ])
        .collect()
});

fn icon_names(path: &Path) -> Vec<String> {
    if path.is_dir() {
        let trash = data_home(&home()).join("Trash/files");
        let special = if path == trash {
            let full = fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_some());
            Some(if full {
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
    env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home().join(".cache"))
}

fn modified_seconds(path: &Path) -> Option<String> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    Some(
        modified
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_secs()
            .to_string(),
    )
}

// The thumbnails the worker read or made, until a view takes them, and the ones asked and not answered yet.
static READY: LazyLock<Mutex<HashMap<IconKey, Vec<u8>>>> = LazyLock::new(Mutex::default);
static ASKED: LazyLock<Mutex<HashSet<IconKey>>> = LazyLock::new(Mutex::default);

/// `path`'s thumbnail once the worker read a current one from the cache (Thumbnail Managing Standard,
/// docs/linux-integration.md §4) or made it; until then None, and the views pick it up through `changed_icons`.
pub fn thumbnail(path: &Path, size: u32) -> Option<Vec<u8>> {
    let key = (path.to_path_buf(), size);
    if let Some(png) = lock(&READY).remove(&key) {
        return Some(png);
    }
    // The spec forbids thumbnails of thumbnails.
    if !path.starts_with(cache_home().join("thumbnails")) && lock(&ASKED).insert(key.clone()) {
        let _ = THUMBNAILER.send(key);
    }
    None
}

fn cached_thumbnail(path: &Path, size: u32) -> Option<Vec<u8>> {
    let mtime = modified_seconds(path)?;
    let uri = bk::portal::file_uri(path);
    cache::candidates(&cache_home(), &uri, size)
        .into_iter()
        .find_map(|file| {
            let png = fs::read(file).ok()?;
            cache::is_current(&png, &uri, &mtime).then_some(png)
        })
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

/// The picture of a file, as Finder's gallery shows it: the freedesktop thumbnail, which has no icon plate.
/// shortcut: `filled` is not cropped here, as the cache keeps the picture's proportions; crop it when the gallery
/// strip's pictures must fill their squares on Linux too.
pub fn picture(path: &Path, size: u32, _filled: bool) -> Option<Vec<u8>> {
    path.is_file().then(|| thumbnail(path, size)).flatten()
}

// shortcut: one worker, in the order the views ask; add workers if folders of large photos fill slowly.
static THUMBNAILER: LazyLock<mpsc::Sender<IconKey>> = LazyLock::new(|| {
    let (sender, asked) = mpsc::channel::<IconKey>();
    std::thread::spawn(move || {
        for key in asked {
            let (path, size) = (&key.0, key.1);
            let png = cached_thumbnail(path, size)
                .or_else(|| make_thumbnail(path, size).then(|| cached_thumbnail(path, size))?);
            lock(&ASKED).remove(&key);
            if let Some(png) = png {
                lock(&READY).insert(key.clone(), png);
                lock(&MADE).push(key);
                wake_all(&ICON_WAKERS);
            }
        }
    });
    sender
});

// The `.thumbnailer` entries of the data dirs, the user's first; a file name hides the same name in later dirs.
static THUMBNAILERS: LazyLock<Vec<thumbnails::Thumbnailer>> = LazyLock::new(|| {
    let mut names = HashSet::new();
    std::iter::once(data_home(&home()))
        .chain(data_dirs())
        .filter_map(|dir| fs::read_dir(dir.join("thumbnailers")).ok())
        .flatten()
        .flatten()
        .filter(|file| names.insert(file.file_name()))
        .filter_map(|file| thumbnails::Thumbnailer::parse(&read_text(&file.path())?))
        .collect()
});

// The types BK's Skia decodes (`symbol::fit_png`); other pictures go to their thumbnailer.
const PICTURES: [&str; 7] = [
    "image/png",
    "image/jpeg",
    "image/webp",
    "image/gif",
    "image/bmp",
    "image/vnd.microsoft.icon",
    "image/svg+xml",
];
// The spec's per-app failure dir: `fail/<program>-<version>/`.
const FAIL_DIR: &str = concat!("fushi-", env!("CARGO_PKG_VERSION"));

/// Writes `path`'s thumbnail for `size` into the cache: a picture decoded here, any other type through its
/// `.thumbnailer`. A file that fails gets a failure record and is not tried again until it changes. True when the
/// cache holds the thumbnail.
fn make_thumbnail(path: &Path, size: u32) -> bool {
    let Some(mtime) = modified_seconds(path) else {
        return false;
    };
    let mime = mime_type(path);
    let picture = PICTURES.contains(&mime.as_str());
    let pdf = mime == "application/pdf" && SANDBOX.is_some();
    let thumbnailer = THUMBNAILERS.iter().find(|entry| {
        SANDBOX.is_some()
            && !pdf
            && entry.mime_types.contains(&mime)
            && entry.try_exec.as_deref().is_none_or(installed)
    });
    let text = thumbnailer.is_none() && MIME.is_a(&mime, "text/plain");
    if !picture && !text && !pdf && thumbnailer.is_none() {
        return false;
    }
    let uri = bk::portal::file_uri(path);
    let cache = cache_home().join("thumbnails");
    let name = cache::name(&uri);
    let (flavor, pixels) = cache::flavor(size);
    let current =
        |file: PathBuf| fs::read(file).is_ok_and(|png| cache::is_current(&png, &uri, &mtime));
    // Another size of the same flavor may have made it already.
    if current(cache.join(flavor).join(&name)) {
        return true;
    }
    let failed = fs::read_dir(cache.join("fail"))
        .into_iter()
        .flatten()
        .flatten()
        .any(|app| current(app.path().join(&name)));
    if failed {
        return false;
    }
    let made = picture
        .then(|| fit_picture(path, &mime, pixels))
        .flatten()
        .or_else(|| text.then(|| text_page(path, pixels)).flatten())
        .or_else(|| {
            let (png, pages) = pdf.then(|| render_pdf(path, 0, pixels)).flatten()?;
            let mut counts = lock(&PAGE_COUNTS);
            if counts.len() >= PAGE_COUNTS_KEPT {
                counts.clear();
            }
            counts.insert(path.to_path_buf(), pages);
            Some(png)
        })
        .or_else(|| run_thumbnailer(thumbnailer?, path, pixels))
        .and_then(|png| cache::with_keys(&png, &uri, &mtime));
    match made {
        Some(png) => save(&cache.join(flavor), &name, &png).is_ok(),
        None => {
            let _ = save(
                &cache.join("fail").join(FAIL_DIR),
                &name,
                &cache::failure(&uri, &mtime),
            );
            false
        }
    }
}

// A picture decodes in Fushi's own process, at full size: past these a header of 40000×40000 would need gigabytes.
const PICTURE_BYTES: u64 = 64 << 20;
const PICTURE_PIXELS: u64 = 64 << 20;

fn fit_picture(path: &Path, mime: &str, pixels: u32) -> Option<Vec<u8>> {
    if fs::metadata(path).ok()?.len() > PICTURE_BYTES {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    // An icon file holds at most 256×256 pixels, and an SVG renders at the thumbnail's own size.
    let small = matches!(mime, "image/svg+xml" | "image/vnd.microsoft.icon");
    if !small && thumbnails::declared_pixels(&bytes)? > PICTURE_PIXELS {
        return None;
    }
    bk::symbol::fit_png(&bytes, pixels)
}

// Finder's text thumbnail: the file's first lines in small black type on a 3:4 white page, drawn as QuickLook's icon
// mode draws a page (`symbol::icon_mode`); the lines under the folded corner stop short of it.
const BLANK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1 1"/>"#;
const PAGE_LINES: usize = 21;
const PAGE_COLUMNS: usize = 36;
const PAGE_ASPECT: (u32, u32) = (3, 4);
const PAGE_TEXT_SIZE: f32 = 0.026;

fn text_page(path: &Path, pixels: u32) -> Option<Vec<u8>> {
    let fold = bk::styles::THUMBNAIL_PAGE.fold;
    let (across, down) = PAGE_ASPECT;
    let folded = (
        (fold * PAGE_LINES as f32).ceil() as usize,
        (fold * (down as f32 / across as f32) * PAGE_COLUMNS as f32).ceil() as usize,
    );
    let mut head = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(4096)
        .read_to_end(&mut head)
        .ok()?;
    let text = thumbnails::page_text(
        &String::from_utf8_lossy(&head),
        PAGE_LINES,
        PAGE_COLUMNS,
        folded,
    );
    let page = bk::symbol::icon_mode(&simple::thumbnailing::blank_page(across, down), pixels)?;
    // `overlay_text` paints in SkParagraph's default white, so its picture serves as a mask laid on the page in ink.
    let mask =
        bk::symbol::overlay_text(BLANK.as_bytes(), pixels, &text, (0.5, 0.5), PAGE_TEXT_SIZE)?;
    let ink = bk::prelude::Rgba::rgba8(34, 34, 34, 1.0);
    bk::symbol::overlay_image(&page, pixels, &mask, (0.5, 0.5), (1.0, 1.0), ink)
}

// A thumbnailer parses untrusted files, so it runs only in bubblewrap, with no network and no home: it sees the
// system dirs, the file and the dir it writes to (docs/linux-integration.md §4). Without a working bwrap, files
// that need one keep their type icons.
// The probe runs `true` in the same sandbox, so a bwrap that cannot build it marks no file as failed.
static SANDBOX: LazyLock<Option<PathBuf>> = LazyLock::new(|| {
    let bwrap = program_path("bwrap")?;
    let probe = program_path("true")?;
    sandbox(&bwrap, &probe)
        .arg("--")
        .arg(&probe)
        .status()
        .ok()?
        .success()
        .then_some(bwrap)
});
const SYSTEM_DIRS: [&str; 7] = [
    "/usr",
    "/etc",
    "/bin",
    "/sbin",
    "/lib",
    "/lib64",
    "/nix/store",
];

fn sandbox(bwrap: &Path, program: &Path) -> Command {
    let mut command = Command::new(bwrap);
    command.args(
        SYSTEM_DIRS
            .iter()
            .flat_map(|dir| ["--ro-bind-try", dir, dir]),
    );
    // A program outside them, as a Nix profile link, is bound at its own path, not resolved: a link into a
    // multi-call binary runs by its name.
    if !SYSTEM_DIRS.iter().any(|dir| program.starts_with(dir)) {
        command.arg("--ro-bind").args([program, program]);
    }
    // Only PATH passes in: the app's environment may hold secrets, and a nix shell's LD_LIBRARY_PATH breaks loaders.
    command
        .args(["--clearenv", "--setenv", "PATH"])
        .arg(env::var_os("PATH").unwrap_or_default())
        .args(["--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp"])
        .args(["--unshare-all", "--die-with-parent", "--new-session"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Fontconfig's file names the fonts that draw a PDF's text when it embeds none.
    if let Some(fonts) = env::var_os("FONTCONFIG_FILE") {
        command.args(["--setenv", "FONTCONFIG_FILE"]).arg(fonts);
    }
    command
}
fn run_thumbnailer(entry: &thumbnails::Thumbnailer, path: &Path, pixels: u32) -> Option<Vec<u8>> {
    let program = program_path(entry.exec.first()?)?;
    // Some thumbnailers read the type from the extension.
    let input = match path.extension() {
        Some(extension) => PathBuf::from("/tmp/input").with_extension(extension),
        None => PathBuf::from("/tmp/input"),
    };
    let output = Path::new("/tmp/out/thumbnail.png");
    let arguments = entry.arguments(pixels, &bk::portal::file_uri(&input), &input, output);
    let work = work_dir("thumbnail")?;
    let png = run_sandboxed(
        &program,
        arguments.get(1..)?,
        path,
        &input,
        &work,
        Stdio::null(),
    )
    .then(|| fs::read(work.join("thumbnail.png")).ok())
    .flatten();
    let _ = fs::remove_dir_all(&work);
    png
}

// A private dir for one sandboxed run's output, in the user's own cache, not the shared /tmp, where another user
// could make the dir first and read or swap what it holds.
fn work_dir(name: &str) -> Option<PathBuf> {
    // The pager and the thumbnail worker run at once: each run needs a dir of its own.
    static RUNS: AtomicU64 = AtomicU64::new(0);
    let run = RUNS.fetch_add(1, Ordering::Relaxed);
    let work = cache_home().join(format!("fushi-{name}-{}-{run}", std::process::id()));
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&work)
        .ok()?;
    Some(work)
}

/// Runs `program` in the sandbox on `path`, bound read-only at `input`, with `work` writable at `/tmp/out` and its
/// standard output sent to `stdout`. True when it exits successfully in time (`pdf_page::finished`).
fn run_sandboxed(
    program: &Path,
    arguments: &[impl AsRef<std::ffi::OsStr>],
    path: &Path,
    input: &Path,
    work: &Path,
    stdout: Stdio,
) -> bool {
    let Some(bwrap) = SANDBOX.as_ref() else {
        return false;
    };
    let spawned = sandbox(bwrap, program)
        .arg("--ro-bind")
        .args([path, input])
        .arg("--bind")
        .args([work, Path::new("/tmp/out")])
        .arg("--")
        .arg(program)
        .args(arguments)
        .stdout(stdout)
        .spawn();
    let Ok(mut child) = spawned else {
        return false;
    };
    pdf_page::finished(&mut child)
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

// Fushi itself renders the page (`pdf_page::RENDER_PDF`), re-run inside the sandbox on the file bound read-only.
fn render_pdf(path: &Path, index: u32, pixels: u32) -> Option<(Vec<u8>, u32)> {
    let program = env::current_exe().ok()?;
    let input = Path::new("/tmp/input.pdf");
    let work = work_dir(&format!("page-{index}-{pixels}"))?;
    let arguments = pdf_page::arguments(input, index, pixels, Path::new("/tmp/out/page.png"));
    let rendered = fs::File::create(work.join("pages"))
        .is_ok_and(|out| run_sandboxed(&program, &arguments, path, input, &work, out.into()));
    let found = rendered
        .then(|| {
            let pages = fs::read_to_string(work.join("pages"))
                .ok()?
                .trim()
                .parse()
                .ok()?;
            Some((fs::read(work.join("page.png")).ok()?, pages))
        })
        .flatten();
    let _ = fs::remove_dir_all(&work);
    found
}

// The spec's 0700 dirs and 0600 files, written then renamed so a reader never sees half a PNG.
fn save(dir: &Path, name: &str, png: &[u8]) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let partial = dir.join(format!("{name}.fushi-{}", std::process::id()));
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&partial)?
        .write_all(png)?;
    fs::rename(partial, dir.join(name))
}

/// The PNG or SVG bytes of the icon for `path`, `size` pixels square: a file's thumbnail, as Finder previews
/// its icons; else the theme icon of a special folder by name, a `.desktop` launcher by its `Icon` (as Finder draws
/// an app bundle) or any other file by its MIME type.
/// `previews` off draws the kind's icon even where a thumbnail would show. A symlink carries Finder's alias badge.
pub fn icon(path: &Path, size: u32, previews: bool) -> Option<Vec<u8>> {
    let icon = unbadged(path, size, previews)?;
    match path.is_symlink() {
        true => alias_badged(&icon, size).or(Some(icon)),
        false => Some(icon),
    }
}

/// A launcher's Icon Composer document, `icons/hicolor/scalable/apps/<Icon>.icon` in the data dirs, which BK draws in
/// the icon style as the Dock does; looked up once per launcher.
pub fn app_icon_document(path: &Path) -> Option<PathBuf> {
    static FOUND: Mutex<Vec<(PathBuf, Option<PathBuf>)>> = Mutex::new(Vec::new());
    if path
        .extension()
        .is_none_or(|extension| extension != "desktop")
    {
        return None;
    }
    if let Some((_, found)) = lock(&FOUND).iter().find(|(known, _)| known == path) {
        return found.clone();
    }
    let name = DesktopEntry::parse(String::new(), path.to_path_buf(), &read_text(path)?, &[])?
        .icon
        .filter(|icon| !icon.contains('/'));
    let found = name.and_then(|name| {
        std::iter::once(data_home(&home()))
            .chain(data_dirs())
            .map(|dir| dir.join(format!("icons/hicolor/scalable/apps/{name}.icon")))
            .find(|document| document.join("icon.json").is_file())
    });
    lock(&FOUND).push((path.to_path_buf(), found.clone()));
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
        if let Some(icon) = entry
            .icon
            .as_ref()
            .filter(|icon| Path::new(icon).is_absolute())
        {
            return fs::read(icon).ok();
        }
        // The app's own icon in every theme before the generic app's, which the user's theme may have.
        let mut icons = lock(&ICONS);
        let found = entry
            .icon
            .and_then(|icon| icons.find(vec![icon], size))
            .or_else(|| icons.find(vec!["application-x-executable".to_owned()], size))?;
        return fs::read(found).ok();
    }
    let scale = *bk::prelude::Platform::get()
        .current_window()
        .scale_factor
        .read();
    // A symlink shows its kind's icon with the alias badge, never its target's thumbnail, as Finder's.
    if previews
        && !path.is_symlink()
        && path.is_file()
        && f64::from(size) >= thumbnail_minimum(&mime_type(path)) * scale
        && let Some(png) = thumbnail(path, size)
    {
        return Some(match is_document(&mime_type(path)) {
            true => bk::symbol::icon_mode(&png, size).unwrap_or(png),
            false => png,
        });
    }
    let names = match path.is_dir().then(|| directory_icon(path)).flatten() {
        Some(icon) if icon.contains('/') => return fs::read(path.join(icon)).ok(),
        Some(icon) => [icon].into_iter().chain(icon_names(path)).collect(),
        None => icon_names(path),
    };
    fs::read(lock(&ICONS).find(names, size)?).ok()
}

// A type whose thumbnail Finder draws as a page (QuickLook's icon mode): not pictures, video or audio, which show
// as they are, nor text, whose page `text_page` draws itself.
fn is_document(mime: &str) -> bool {
    let top = mime.split('/').next().unwrap_or_default();
    !["image", "video", "audio"].contains(&top) && !MIME.is_a(mime, "text/plain")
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
    let contents = read_text(&file).unwrap_or_default();
    let updated = xdg::set_key(&contents, DESKTOP_ENTRY, "Icon", icon);
    match updated.lines().any(|line| line.contains('=')) {
        true => fs::write(file, updated),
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

/// Writes `tags` to the item; no tags removes the attribute.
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
            fs::write(&image, png)?;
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

/// The mimeapps levels with their desktop entries, read on each call so a new app shows at once.
fn levels() -> Vec<mimeapps::Level> {
    fn entries(
        applications: &Path,
        dir: &Path,
        languages: &[String],
        found: &mut Vec<DesktopEntry>,
    ) {
        let mut paths: Vec<PathBuf> = fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .collect();
        paths.sort();
        for path in paths {
            if path.is_dir() {
                entries(applications, &path, languages, found);
            } else if path
                .extension()
                .is_some_and(|extension| extension == "desktop")
            {
                let id = desktop_entry::id(applications, &path);
                if let Some(id) = id {
                    let text = read_text(&path).unwrap_or_default();
                    let entry = DesktopEntry::parse(id.clone(), path.clone(), &text, languages);
                    found.push(entry.unwrap_or_else(|| DesktopEntry::shadow(id, path)));
                }
            }
        }
    }
    let home = home();
    let names = mimeapps::list_names(&env::var("XDG_CURRENT_DESKTOP").unwrap_or_default());
    let languages = languages();
    mimeapps::level_dirs(
        config_home(&home),
        &config_dirs(),
        data_home(&home),
        &data_dirs(),
    )
    .into_iter()
    .map(|(dir, has_entries)| {
        let mut level = mimeapps::Level {
            lists: names
                .iter()
                .filter_map(|name| {
                    Some(mimeapps::parse(
                        &read_text(&dir.join(name))?,
                        name != "mimeapps.list",
                    ))
                })
                .collect(),
            entries: Vec::new(),
        };
        if has_entries {
            entries(&dir, &dir, &languages, &mut level.entries);
        }
        level
    })
    .collect()
}

fn installed(program: &str) -> bool {
    program_path(program).is_some()
}

/// Where `program` runs from: itself when it holds a `/`, else the first executable of that name in `PATH`.
fn program_path(program: &str) -> Option<PathBuf> {
    let executable = |path: &Path| {
        path.metadata()
            .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    };
    if program.contains('/') {
        return executable(Path::new(program)).then(|| PathBuf::from(program));
    }
    env::split_paths(&env::var_os("PATH")?)
        .map(|dir| dir.join(program))
        .find(|path| executable(path))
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

/// `org.freedesktop.Application.Open` on the app's bus name and path (Desktop Entry spec, "D-Bus Activation"),
/// with the focus token under both keys GLib's launch context sets.
fn activate(entry: &DesktopEntry, files: &[PathBuf], token: Option<&str>) -> zbus::Result<()> {
    let name = entry.id.strip_suffix(".desktop").unwrap_or(&entry.id);
    let object = format!("/{}", name.replace('.', "/").replace('-', "_"));
    let uris: Vec<String> = files
        .iter()
        .map(|file| bk::portal::file_uri(file))
        .collect();
    let platform_data: HashMap<&str, zbus::zvariant::Value> = token
        .into_iter()
        .flat_map(|token| {
            [
                ("activation-token", token.into()),
                ("desktop-startup-id", token.into()),
            ]
        })
        .collect();
    let connection = zbus::blocking::Connection::session()?;
    connection.call_method(
        Some(name),
        object.as_str(),
        Some("org.freedesktop.Application"),
        "Open",
        &(uris, platform_data),
    )?;
    Ok(())
}

/// Starts `entry` on `path` by D-Bus or by its `Exec` argv (never a shell), then records the file in Recents.
fn launch(entry: &DesktopEntry, files: &[PathBuf], token: Option<String>) -> io::Result<()> {
    if !(entry.dbus_activatable && activate(entry, files, token.as_deref()).is_ok()) {
        let argvs = entry.command_lines(files);
        if argvs.is_empty() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        for argv in argvs {
            let (program, args) = argv.split_first().ok_or(io::ErrorKind::InvalidData)?;
            let mut command = Command::new(program);
            command.args(args);
            if let Some(dir) = &entry.working_directory {
                command.current_dir(dir);
            }
            // GLib's launch context sets both; Fushi's own token, if it was started with one, is spent.
            for variable in ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"] {
                match &token {
                    Some(token) => command.env(variable, token),
                    None => command.env_remove(variable),
                };
            }
            let mut child = command.spawn()?;
            std::thread::spawn(move || child.wait());
        }
    }
    Ok(())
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
            if launch(&entry, &files, token).is_ok()
                && let [path] = files.as_slice()
            {
                add_recent(path, &mime);
            }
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
    let dirs: Vec<PathBuf> = std::iter::once(data_home(&home()))
        .chain(data_dirs())
        .collect();
    if !desktop_entry::is_authorized(path, &dirs) {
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
    let levels = levels();
    let desktops = xdg::list(&env::var("XDG_CURRENT_DESKTOP").unwrap_or_default(), ':');
    let apps = desktop_entry::listed(levels.iter().flat_map(|level| &level.entries), &desktops);
    // A packaged app's entry is often a link into the package; the file itself carries no alias badge.
    apps.into_iter()
        .filter(|entry| usable(entry))
        .map(|entry| {
            entry
                .path
                .canonicalize()
                .unwrap_or_else(|_| entry.path.clone())
        })
        .collect()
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
    let dirs = std::iter::once(config_home(&home()))
        .chain(config_dirs())
        .chain(
            data_dirs()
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
    let token =
        bk::portal::activation_token(entry.id.strip_suffix(".desktop").unwrap_or(&entry.id));
    bk::prelude::spawn_global(async move {
        let token = token.await;
        let (program, args) = argv
            .split_first()
            .expect("terminal_command returns a program");
        let mut command = Command::new(program);
        command.args(args).current_dir(&folder);
        for variable in ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"] {
            match &token {
                Some(token) => command.env(variable, token),
                None => command.env_remove(variable),
            };
        }
        if let Ok(mut child) = command.spawn() {
            std::thread::spawn(move || child.wait());
        }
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

/// Makes `app` the default for `path`'s type in the user's `mimeapps.list`, as Get Info's Change All… does; Linux
/// has no per-file choice (docs/linux-integration.md §10).
pub fn set_default_app(path: &Path, app: &App) -> io::Result<()> {
    let config = config_home(&home());
    let mime = mime_type(path);
    // The desktop-specific lists are read first, so one that names another default would keep winning.
    let desktops = mimeapps::list_names(&env::var("XDG_CURRENT_DESKTOP").unwrap_or_default());
    for name in desktops.iter().filter(|name| *name != "mimeapps.list") {
        let file = config.join(name);
        if let Some(text) =
            read_text(&file).and_then(|text| mimeapps::without_default(&text, &mime))
        {
            replace_text(&file, &text)?;
        }
    }
    let file = config.join("mimeapps.list");
    let changed = mimeapps::with_default(&read_text(&file).unwrap_or_default(), &mime, &app.id);
    fs::create_dir_all(&config)?;
    replace_text(&file, &changed)
}

/// A temporary file renamed over the old one, so a reader never sees half the file.
fn replace_text(file: &Path, text: &str) -> io::Result<()> {
    let temporary = file.with_extension("list.fushi");
    fs::write(&temporary, text)?;
    fs::rename(&temporary, file)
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
    config_home(&home()).join("gtk-3.0").join("bookmarks")
}

/// What a name cannot hold: the path separator and NUL; a colon is an ordinary character on Linux.
pub const FORBIDDEN_IN_NAMES: &[char] = &['/', '\0'];

/// GTK records the app that used a file; Fushi records itself, as `gtk_recent_manager_add_item` would.
const RECENTS_APP: (&str, &str) = ("Fushi", "fushi %u");

fn recents_file() -> PathBuf {
    data_home(&home()).join("recently-used.xbel")
}

fn add_recent(path: &Path, mime: &str) {
    let file = recents_file();
    let mut bookmarks = match fs::read(&file) {
        Ok(bytes) => match xbel::parse(&String::from_utf8_lossy(&bytes)) {
            Some(bookmarks) => bookmarks,
            None => return,
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(_) => return,
    };
    xbel::add(
        &mut bookmarks,
        &bk::portal::file_uri(path),
        mime,
        RECENTS_APP,
        &xbel::iso8601(now()),
    );
    // A temporary file renamed over the old one, as GLib's g_file_set_contents, so readers never see half a file.
    let temporary = file.with_extension("xbel.fushi");
    let written = file
        .parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| fs::write(&temporary, xbel::write(&bookmarks)))
        .and_then(|()| fs::set_permissions(&temporary, fs::Permissions::from_mode(0o600)))
        .and_then(|()| fs::rename(&temporary, &file));
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
}

/// The files of the Recents place, newest first: what GTK lists from `recently-used.xbel`.
pub fn recents() -> Vec<PathBuf> {
    let bookmarks = read_text(&recents_file())
        .and_then(|text| xbel::parse(&text))
        .unwrap_or_default();
    xbel::listed(&bookmarks, now(), RECENTS_APP.0)
        .into_iter()
        .filter_map(|bookmark| bk::portal::file_path(&bookmark.href))
        .filter(|path| path.exists())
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
/// for an item no app recorded (a file's access time changes whenever anything reads it).
pub fn last_opened(path: &Path) -> Option<SystemTime> {
    let href = bk::portal::file_uri(path);
    let bookmarks = read_text(&recents_file()).and_then(|text| xbel::parse(&text))?;
    let bookmark = bookmarks.iter().find(|bookmark| bookmark.href == href)?;
    let seconds = [&bookmark.modified, &bookmark.visited]
        .into_iter()
        .filter_map(|time| xbel::seconds(time))
        .max()?;
    Some(UNIX_EPOCH + std::time::Duration::from_secs(u64::try_from(seconds).ok()?))
}

fn accessible(path: &Path) -> bool {
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `path` is NUL-terminated and outlives the call.
    unsafe { libc::access(path.as_ptr(), libc::R_OK | libc::X_OK) == 0 }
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
    let shown = |mount: &mounts::Mount| {
        mounts::user_visible(mount, &home, &user, is_root, accessible, block)
    };
    let mounts = mounts::mountinfo(&fs::read("/proc/self/mountinfo").unwrap_or_default());
    let visible = |path: &Path| {
        mounts
            .iter()
            .any(|mount| mount.path == path && shown(mount))
    };
    let unnamed = |size| tr!("volume-size", size = crate::format::byte_count(size));
    let mut found = udisks::volumes(visible, display_name, unnamed).unwrap_or_default();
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

/// Unmounts the volume's drive and powers it off or ejects it; `force` unmounts busy file systems too. A busy file
/// system fails with `ResourceBusy` (UDisks2's `DeviceBusy`). A share UDisks2 does not manage (sshfs, NFS, CIFS)
/// is unmounted as its owner may: `fusermount3 -u` for FUSE, else `umount`; `force` makes it lazy (`-z`, `-l`).
/// How many mounted volumes share the volume's drive; a share counts alone.
pub fn disk_volumes(volume: &Volume) -> usize {
    match volume.id.is_empty() {
        true => 1,
        false => udisks::disk_volumes(&volume.id).unwrap_or(1).max(1),
    }
}

/// `only` unmounts just this file system and leaves the drive on (Finder's Eject Only).
pub fn eject(volume: &Volume, force: bool, only: bool) -> io::Result<()> {
    if volume.id.is_empty() {
        let path = volume.path.as_ref().ok_or(io::ErrorKind::NotFound)?;
        if let Some(uri) = gvfs_share(path).and_then(|name| gvfs::share_uri(&name)) {
            let output = Command::new("gio").args(["mount", "-u", &uri]).output()?;
            return match output.status.success() {
                true => Ok(()),
                false => Err(io::Error::other(
                    String::from_utf8_lossy(&output.stderr).trim().to_owned(),
                )),
            };
        }
        let run = |program: &str, flags: &[&str]| -> io::Result<()> {
            let output = Command::new(program).args(flags).arg(path).output()?;
            let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            match output.status.success() {
                true => Ok(()),
                false if message.to_lowercase().contains("busy") => {
                    Err(io::Error::new(io::ErrorKind::ResourceBusy, message))
                }
                false => Err(io::Error::other(message)),
            }
        };
        let fuse = run("fusermount3", if force { &["-u", "-z"] } else { &["-u"] });
        return match fuse {
            Err(error) if error.kind() != io::ErrorKind::ResourceBusy => {
                run("umount", if force { &["-l"] } else { &[] })
            }
            unmounted => unmounted,
        };
    }
    udisks::eject(&volume.id, force, only).map_err(|error| {
        let busy = matches!(&error, zbus::Error::MethodError(name, ..) if name.as_str() == "org.freedesktop.UDisks2.Error.DeviceBusy");
        io::Error::new(if busy { io::ErrorKind::ResourceBusy } else { io::ErrorKind::Other }, error)
    })
}

type VolumesChanged = Arc<dyn Fn(Vec<Volume>) + Send + Sync>;

/// The windows' `watch_volumes` callbacks the app's one UDisks2 follower calls, each while its watcher's thread lives.
static DISK_LISTENERS: Mutex<Vec<(Weak<()>, VolumesChanged)>> = Mutex::new(Vec::new());

/// Calls `changed` from its own threads with the volumes: at once, after each mount or unmount (`poll` on
/// mountinfo, proc(5)) and after each disk UDisks2 adds or removes, until the `Watcher` drops. A disk UDisks2 says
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
    // One follower for the app: each window would otherwise mount a new disk again and keep a bus connection.
    static FOLLOWING: std::sync::Once = std::sync::Once::new();
    FOLLOWING.call_once(|| {
        std::thread::spawn(|| {
            udisks::follow(|| {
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
            })
        });
    });
    std::thread::spawn(move || {
        let _alive = alive;
        changed(volumes());
        let mut scratch = Vec::new();
        let mut shares = gvfs_shares();
        loop {
            let mut fds = [
                PollFd::new(mountinfo.as_fd(), PollFlags::POLLPRI),
                PollFd::new(stopped.as_fd(), PollFlags::POLLIN),
            ];
            // shortcut: GVfs mounts change no mountinfo line, so its FUSE dir is read every 2 s; watch GVfs's
            // D-Bus mount tracker instead if that shows in profiles.
            let ready = match poll(&mut fds, PollTimeout::from(2000u16)) {
                Ok(ready) => ready,
                Err(Errno::EINTR) => 0,
                Err(_) => return,
            };
            if fds[1].revents().is_some_and(|events| !events.is_empty()) {
                return;
            }
            if ready == 0 {
                let now = gvfs_shares();
                if now != shares {
                    shares = now;
                    changed(volumes());
                }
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

/// A search under way; dropping it stops the walk at the next folder.
pub struct Search(Arc<AtomicBool>);

impl Drop for Search {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Finds what under `scope` (home for This Mac) matches `query`, on its own thread: `found` gets each batch, then an
/// empty one with `true` when the search ends. LocalSearch's index answers the words first when it runs, matching
/// names and contents; the walk adds the names the index left out, as Nautilus pairs its LocalSearch and simple
/// engines (docs/linux-integration.md, section 9). Every result meets the query's criteria.
pub fn search(
    query: Query,
    scope: PathBuf,
    found: impl Fn(Vec<Item>, bool) + Send + 'static,
) -> Search {
    let cancelled = Arc::new(AtomicBool::new(false));
    let stop = cancelled.clone();
    std::thread::spawn(move || {
        let meets = |path: &Path| walk::meets(path, &query.criteria, mime_type, tags);
        let mut seen: HashSet<PathBuf> = HashSet::new();
        // Fushi's name index answers first, from RAM (docs/indexing.md); the walk covers only what it does not.
        let names = walk::index_query(&query, &scope, &crate::index::known_tags());
        let covered = crate::index::search(&names, |hits| {
            let fresh: Vec<Item> = hits
                .into_iter()
                .filter(|hit| meets(&hit.path))
                .filter_map(found_item)
                .collect();
            seen.extend(fresh.iter().map(|item| item.path.clone()));
            if !fresh.is_empty() {
                found(fresh, false);
            }
            !stop.load(Ordering::Relaxed)
        });
        // LocalSearch adds what only contents match.
        // shortcut: LocalSearch gets the words only and its rows are checked against the criteria here; push the
        // criteria into the SPARQL when a criteria-only search over a big index shows the cost.
        let indexed: Vec<Item> = match query.words.is_empty() || stop.load(Ordering::Relaxed) {
            true => Vec::new(),
            false => localsearch(&query.words.join(" "), &scope)
                .unwrap_or_default()
                .into_iter()
                .filter(|path| !seen.contains(path) && meets(path))
                .filter_map(|path| folder::found_at(&path))
                .collect(),
        };
        seen.extend(indexed.iter().map(|item| item.path.clone()));
        if !indexed.is_empty() {
            found(indexed, false);
        }
        if !covered {
            let matches = |path: &Path| walk::name_has_words(path, &query.words) && meets(path);
            walk::walk(&scope, &stop, &crate::index::covered(), matches, |batch| {
                let fresh: Vec<Item> = batch
                    .into_iter()
                    .filter(|path| seen.insert(path.clone()))
                    .filter_map(|path| folder::found_at(&path))
                    .collect();
                if !fresh.is_empty() {
                    found(fresh, false);
                }
            });
        }
        if !stop.load(Ordering::Relaxed) {
            found(Vec::new(), true);
        }
    });
    Search(cancelled)
}

// A file the index found, from its size and mtime with no stat; a folder or a link is stat'ed, as the index keeps a
// folder's ctime in its stamp and a link's own type.
fn found_item(hit: crate::index::Hit) -> Option<Item> {
    match hit.kind {
        crate::index::Kind::File => {
            let modified = u64::try_from(hit.stamp)
                .ok()
                .filter(|&stamp| stamp > 0)
                .map(|stamp| UNIX_EPOCH + Duration::from_nanos(stamp));
            folder::found(&hit.path, false, hit.size, modified)
        }
        _ => folder::found_at(&hit.path),
    }
}

/// LocalSearch's `Endpoint.Query` (docs/linux-integration.md, section 9): the indexed files under `scope` whose
/// names contain `query` or whose contents match its words (`fts:match`, as Nautilus's LocalSearch engine); an error
/// when no index runs.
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
        literal(&bk::portal::file_uri(scope)),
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

/// Owns `org.freedesktop.FileManager1` and calls `on_request` (on a D-Bus thread) for each request.
pub fn serve_file_manager(
    on_request: impl Fn(ShowRequest) + Send + Sync + 'static,
) -> io::Result<()> {
    file_manager1::serve(on_request).map_err(io::Error::other)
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

/// Fushi's saved searches on Linux: `.fushi-search` key files under `$XDG_DATA_HOME/fushi/saved-searches`; GNOME and
/// KDE have no shared format worth matching (docs/linux-integration.md, section 9).
pub const SAVED_SEARCH_EXTENSION: &str = "fushi-search";

pub fn saved_searches_dir() -> PathBuf {
    data_home(&home()).join("fushi").join("saved-searches")
}

pub fn save_search(path: &Path, text: &str, scope: &Path) -> io::Result<()> {
    fs::write(
        path,
        walk::saved_search_file(text, &bk::portal::file_uri(scope)),
    )
}

pub fn read_saved_search(path: &Path) -> Option<(String, PathBuf)> {
    let (text, scope) = walk::read_saved_search_file(&fs::read_to_string(path).ok()?)?;
    Some((text, bk::portal::file_path(&scope)?))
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

fn gvfs_shares() -> Vec<String> {
    fs::read_dir(gvfs_root())
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect()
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
    let mut child = Command::new("gio")
        .args(["mount", uri])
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
    // Bytes, decoded whole: a multibyte character may span two reads.
    let mut output = Vec::new();
    let mut chunk = [0; 1024];
    loop {
        let read = stdout.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        output.extend_from_slice(&chunk[..read]);
        let Some(asked) = gvfs::waiting_for(&String::from_utf8_lossy(&output)) else {
            continue;
        };
        output.clear();
        match ask(asked) {
            Some(answer) => writeln!(stdin, "{answer}")?,
            None => {
                let _ = child.kill();
                let _ = child.wait();
                return Ok(None);
            }
        }
    }
    let errors = stderr
        .and_then(|thread| thread.join().ok())
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    let mounted = child.wait()?.success() || errors.contains("already mounted");
    // GVfs adds the folder once the mount is done; give the FUSE dir a moment to list it.
    for _ in 0..20 {
        if let Some(share) = gvfs::share_for(uri, &before, &gvfs_shares()).filter(|_| mounted) {
            return Ok(Some(gvfs_root().join(share)));
        }
        std::thread::sleep(Duration::from_millis(100));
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
    crate::window::home()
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
            let xml = mime_dirs()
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

/// Moves `path` into its freedesktop trash and returns where it lies there.
pub fn trash(path: &Path) -> std::io::Result<PathBuf> {
    let home = env::var_os("HOME").ok_or(std::io::ErrorKind::NotFound)?;
    crate::platform::trash::put(path, &data_home(Path::new(&home)).join("Trash"))
}

/// `rename(2)` that fails with `AlreadyExists` instead of replacing `to`.
pub fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let from_c = std::ffi::CString::new(from.as_os_str().as_bytes())?;
    let to_c = std::ffi::CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both paths are NUL-terminated and outlive the call; AT_FDCWD resolves relative ones.
    let renamed = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from_c.as_ptr(),
            libc::AT_FDCWD,
            to_c.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    match renamed {
        0 => Ok(()),
        _ => match std::io::Error::last_os_error() {
            // NFS and some FUSE file systems lack RENAME_NOREPLACE (rename(2), EINVAL).
            error
                if error.raw_os_error() == Some(libc::EINVAL) && to.symlink_metadata().is_err() =>
            {
                std::fs::rename(from, to)
            }
            error => Err(error),
        },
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
}
