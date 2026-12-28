#[cfg(target_os = "linux")]
mod accounts;
pub mod bookmarks;
mod burst;
#[cfg(target_os = "linux")]
mod file_chooser;
#[cfg(target_os = "linux")]
mod file_manager1;
// macOS has no portal, so there only the tests ask.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub mod file_requests;
#[cfg(target_os = "linux")]
mod inotify;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "linux")]
mod media;
#[cfg(target_os = "linux")]
mod tools1;

// Pure freedesktop parsers: they build on Linux and in the tests of every OS.
#[cfg(any(target_os = "linux", test))]
mod desktop_entry;
// macOS builds it only for its tests, which use part of its layouts.
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(target_os = "macos", allow(dead_code))]
mod frames;
#[cfg(any(target_os = "linux", test))]
mod gvfs;
#[cfg(any(target_os = "linux", test))]
mod mimeapps;
// macOS has no LocalSearch: its walk keeps the SPARQL helpers it never calls.
#[cfg_attr(target_os = "macos", allow(dead_code))]
mod search;
#[cfg(any(target_os = "linux", test))]
mod volumes;
#[cfg(any(target_os = "linux", test))]
mod xdg;

#[cfg(target_os = "linux")]
use linux as sys;
#[cfg(target_os = "macos")]
use macos as sys;

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError, Weak};

use bk::platform::WakeHandle;

/// The file libcurl is opened from: the soname on Linux, the system's copy on macOS.
#[cfg(target_os = "linux")]
pub const CURL: [&str; 1] = ["libcurl.so.4"];
/// The file libcurl is opened from: the soname on Linux, the system's copy on macOS.
#[cfg(target_os = "macos")]
pub const CURL: [&str; 1] = ["/usr/lib/libcurl.4.dylib"];

/// A poisoned lock still serves: a panicked worker leaves no half-written cache entry.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Wakes each view in `wakers` still open and forgets the closed ones.
pub fn wake_all(wakers: &Mutex<Vec<Weak<WakeHandle>>>) {
    lock(wakers).retain(|waker| waker.upgrade().inspect(|waker| waker.wake()).is_some());
}

/// The hidden subcommand that decodes a movie or a HEIF picture in the thumbnail sandbox, so a hostile file cannot
/// reach the app: `fushi --media frame|heif INPUT PIXELS OUT` writes a PNG fitted in PIXELS (0: the picture's own
/// size), `fushi --media play INPUT PIXELS START_US` streams a movie's frames to standard output.
pub const MEDIA: &str = "--media";

/// One frame of a movie as Quick Look plays it: its size, its time from the start and its RGBA.
pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    pub time_us: u64,
    pub rgba: Vec<u8>,
}

pub use search::{Search, find, gather, name_has_words, read_saved_search, save_search, search};
pub use sys::content_types;
pub use sys::forget_thumbnails;
pub use sys::{EXTENSIONS_HIDE, hides_extension, show_all_extensions};
pub use sys::{
    FILE_ICONS, FOLDER_SYMBOLS, FORBIDDEN_IN_NAMES, SYMBOL_EM, Watcher, add_icon_waker, attribute,
    bookmarks_file, can_connect, changed_icons, computer_name, connect, copy_attributes,
    disk_volumes, display_name, eject, folder_adornment, has_custom_icon, hidden_flag, icon,
    icon_revision, icon_theme_dirs, is_package, kind, last_opened, named_icon, network_items, open,
    open_with, open_with_apps, open_with_other, page, page_count, picture, places, recents,
    rename_new, serve_file_chooser, serve_file_manager, serve_tools, set_attribute,
    set_custom_icon, set_default_app, set_folder_adornment, set_folder_icon_name, set_tags,
    show_character_picker, symbol_image, sync_file_system, tags, thumbnail, utilities, volumes,
    wait_for, warm, watch, watch_volumes,
};
pub use sys::{LISTS_APPLICATIONS, installed_apps};
pub use sys::{SANDBOXED_PREVIEWS, full_picture, play_video, run_media};
pub use sys::{SAVED_SEARCH_EXTENSION, backups_dir, opened_dir, saved_searches_dir};
pub use sys::{bring_dir, disk, launch_app, mount_read_only, start_service};
pub use sys::{copy_on_share, is_account_drive, is_share, on_share};
pub use sys::{date_added, metadata_date, metadata_text, version};
pub use sys::{edit_widgets, has_widgets};
pub use sys::{has_terminal, has_wallpaper_settings, open_in_terminal, open_wallpaper_settings};
pub use sys::{locked, set_locked, set_stationery, stationery};
pub use sys::{quick_actions, run_quick_action};

/// One row of the item menu's Quick Actions: `id` runs it through `run_quick_action`.
#[derive(Clone, Debug, PartialEq)]
pub struct QuickAction {
    pub id: String,
    pub name: String,
}
pub use sys::{ADDS_TO_DOCK, add_recent_folder, add_to_dock, clear_recent_folders};
pub use sys::{BROWSES_NETWORK, DELETE_IMMEDIATELY_SHORTCUT, OWNS_DESKTOP, app_icon_document};
pub use sys::{this_computer, this_computer_labels};

/// An app that opens a file. `path` is its desktop entry (Linux) or bundle (macOS): `icon(&app.path, size)` draws it.
#[derive(Clone, Debug, PartialEq)]
pub struct App {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub is_default: bool,
}

/// What connecting to a server asks the user while it mounts (docs/linux-integration.md §11).
// GVfs asks these on Linux; macOS hands the URI to Finder, which asks them itself.
#[cfg_attr(target_os = "macos", allow(dead_code))]
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    /// A field by GLib's English label (`User`, `Domain`, `Password`) and its default.
    Field {
        label: String,
        default: Option<String>,
    },
    /// The server's question, such as an unknown host key, and its answers.
    Choice {
        message: String,
        choices: Vec<String>,
    },
}

/// A volume for the sidebar's Locations. `path` is None while it is not mounted.
#[derive(Clone, Debug, PartialEq)]
pub struct Volume {
    pub name: String,
    pub path: Option<PathBuf>,
    pub ejectable: bool,
    /// The UDisks2 block object on Linux, empty for a mount UDisks2 does not manage; the mount path on macOS.
    pub id: String,
}

/// Whether a volume's folder is the storage of a cloud account, as GVfs names it (`onedrive:host=…,user=…`).
pub fn cloud_storage(path: &std::path::Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with("onedrive:"))
}

/// What another app asks through `org.freedesktop.FileManager1`, or a folder a second `fushi` hands over.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Show {
    /// Open each folder in a window.
    Folders,
    /// Open each item's folder with the item selected.
    Items,
    /// Open Get Info for each item.
    ItemProperties,
    /// Connect to each server or cloud account, whose URI is the path, and open it.
    Servers,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShowRequest {
    pub show: Show,
    pub paths: Vec<PathBuf>,
    /// The xdg-activation token for the new window; may be empty.
    pub startup_id: String,
}

// Fushi's own schemes carry ShowItems and ShowItemProperties through BK's `Open` path; ShowFolders needs none.
const ITEMS: &str = "x-fushi-show-items:";
const ITEM_PROPERTIES: &str = "x-fushi-show-item-properties:";

// The addresses `fushi URI` connects to: those of GNOME Online Accounts' files and of Connect to Server.
const SERVERS: [&str; 7] = [
    "onedrive://",
    "davs://",
    "dav://",
    "smb://",
    "sftp://",
    "ftp://",
    "ftps://",
];

impl ShowRequest {
    /// The request as the URIs `Instance::open` takes: one per folder, or one holding every item (space-separated
    /// file URIs, which escape spaces), so the items keep sharing one window.
    pub fn uris(&self) -> Vec<String> {
        let uris = self.paths.iter().map(|path| bk::portal::file_uri(path));
        match self.show {
            Show::Folders => uris.collect(),
            Show::Servers => (self.paths.iter())
                .map(|uri| uri.to_string_lossy().into_owned())
                .collect(),
            Show::Items => vec![format!("{ITEMS}{}", uris.collect::<Vec<_>>().join(" "))],
            Show::ItemProperties => vec![format!(
                "{ITEM_PROPERTIES}{}",
                uris.collect::<Vec<_>>().join(" ")
            )],
        }
    }

    /// What `on_open_url` hands over: a folder opens, a file is selected in its folder, Fushi's schemes come back.
    pub fn from_opened(url: bk::prelude::OpenedUrl) -> Option<Self> {
        let (show, paths) = match url {
            bk::prelude::OpenedUrl::File(path) if path.is_dir() => (Show::Folders, vec![path]),
            bk::prelude::OpenedUrl::File(path) => (Show::Items, vec![path]),
            bk::prelude::OpenedUrl::Other(uri)
                if SERVERS.iter().any(|kind| uri.starts_with(kind)) =>
            {
                (Show::Servers, vec![PathBuf::from(uri)])
            }
            bk::prelude::OpenedUrl::Other(text) => {
                let (show, uris) = [
                    (Show::Items, ITEMS),
                    (Show::ItemProperties, ITEM_PROPERTIES),
                ]
                .into_iter()
                .find_map(|(show, scheme)| Some((show, text.strip_prefix(scheme)?.to_owned())))?;
                (
                    show,
                    uris.split(' ').filter_map(bk::portal::file_path).collect(),
                )
            }
        };
        (!paths.is_empty()).then(|| Self {
            show,
            paths,
            startup_id: String::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bk::prelude::OpenedUrl;

    #[test]
    fn show_requests_survive_the_open_path() {
        let items = ShowRequest {
            show: Show::Items,
            paths: vec![PathBuf::from("/tmp/a b.txt"), PathBuf::from("/tmp/c")],
            startup_id: "token".into(),
        };
        let [uri] = &items.uris()[..] else { panic!() };
        let back = ShowRequest::from_opened(OpenedUrl::Other(uri.clone())).unwrap();
        assert_eq!((back.show, back.paths), (Show::Items, items.paths.clone()));
        let properties = ShowRequest {
            show: Show::ItemProperties,
            ..items.clone()
        };
        let back = ShowRequest::from_opened(OpenedUrl::Other(properties.uris().remove(0))).unwrap();
        assert_eq!(back.show, Show::ItemProperties);
        let folders = ShowRequest {
            show: Show::Folders,
            ..items
        };
        assert_eq!(folders.uris(), ["file:///tmp/a%20b.txt", "file:///tmp/c"]);
        let folder = ShowRequest::from_opened(OpenedUrl::File(std::env::temp_dir())).unwrap();
        assert_eq!(folder.show, Show::Folders);
        let cloud = "davs://ana@example.org/remote.php/webdav".to_owned();
        let server = ShowRequest::from_opened(OpenedUrl::Other(cloud.clone())).unwrap();
        assert_eq!((server.show, server.uris()), (Show::Servers, vec![cloud]));
        assert_eq!(
            ShowRequest::from_opened(OpenedUrl::Other("mailto:ana@example.org".into())),
            None
        );
        assert_eq!(
            ShowRequest::from_opened(OpenedUrl::Other(ITEMS.into())),
            None
        );
    }
}
