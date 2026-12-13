pub mod index;

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex, Weak};
use std::time::Instant;

use block2::RcBlock;
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{AnyThread, msg_send};
use objc2_app_kit::{
    NSBitmapImageFileType, NSBitmapImageRep, NSCalibratedRGBColorSpace, NSColorSpace, NSFont,
    NSGraphicsContext, NSImage, NSWorkspace,
};
use objc2_foundation::{
    NSArray, NSData, NSDate, NSDictionary, NSFileManager, NSMetadataItem,
    NSMetadataItemLastUsedDateKey, NSNumber, NSPoint, NSPropertyListFormat,
    NSPropertyListMutabilityOptions, NSPropertyListSerialization, NSRect, NSSize, NSString, NSURL,
    NSURLHasHiddenExtensionKey, NSURLLocalizedTypeDescriptionKey,
};

use crate::folder::{self, Item};
use crate::folder_style::Adornment;
use crate::places::{Place, PlaceKind};
use crate::platform::burst::Burst;
use crate::platform::pdf_page;
use crate::platform::{App, Ask, ShowRequest, Volume};
use crate::platform::{lock, wake_all};
use crate::search::{Comparison, Criterion, DateField, Kind, Query, iso_date};
use crate::tags::TagColor;

pub fn places(home: &Path) -> Vec<Place> {
    [
        (
            PlaceKind::Applications,
            Path::new("/Applications").to_path_buf(),
        ),
        (PlaceKind::Desktop, home.join("Desktop")),
        (PlaceKind::Documents, home.join("Documents")),
        (PlaceKind::Downloads, home.join("Downloads")),
        (PlaceKind::Movies, home.join("Movies")),
        (PlaceKind::Music, home.join("Music")),
        (PlaceKind::Pictures, home.join("Pictures")),
        (PlaceKind::Trash, home.join(".Trash")),
    ]
    .into_iter()
    .map(|(kind, path)| Place { kind, path })
    .collect()
}

/// The PNG of the icon Finder shows for `path`, `size` pixels square: its thumbnail once QuickLook has
/// made one, as Finder's icon preview, else the artwork for that size, scaled with AppKit's own filter.
/// A symlink shows its kind's artwork with the alias arrow, as Finder's.
/// `previews` off draws the kind's artwork even where a thumbnail would show.
pub fn icon(path: &Path, size: u32, previews: bool) -> Option<Vec<u8>> {
    let scale = *bk::prelude::Platform::get()
        .current_window()
        .scale_factor
        .read();
    if previews
        && !path.is_symlink()
        && f64::from(size) >= thumbnail_minimum(path) * scale
        && let Some(png) = thumbnail(path, size)
    {
        return Some(png);
    }
    let icon = NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(path.to_str()?));
    square_png(&artwork(icon, f64::from(size) / scale, size), size, false)
}

// The icon's smallest artwork at least `points` and `pixels` big, as Finder draws a 64 pt icon from the 128 pt
// artwork where AppKit would pick the 32 pt @2x one, which the generic app icon draws differently (sweep R7).
fn artwork(icon: Retained<NSImage>, points: f64, pixels: u32) -> Retained<NSImage> {
    let chosen = icon
        .representations()
        .iter()
        .filter(|rep| rep.size().width >= points && rep.pixelsWide() >= pixels as isize)
        .min_by(|a, b| {
            (a.size().width, a.pixelsWide())
                .partial_cmp(&(b.size().width, b.pixelsWide()))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    let Some(rep) = chosen else {
        return icon;
    };
    let image = NSImage::initWithSize(NSImage::alloc(), rep.size());
    image.addRepresentation(&rep);
    image
}

/// Opens the system's Character Viewer, which types into the focused field, as Finder's «Emojis» does.
pub fn show_character_picker() {
    if let Some(main_thread) = objc2::MainThreadMarker::new() {
        objc2_app_kit::NSApplication::sharedApplication(main_thread)
            .orderFrontCharacterPalette(None);
    }
}

/// Customize Folder's symbol set: SF Symbols, which macOS draws at run time.
pub const FOLDER_SYMBOLS: &str = "sf";

/// The pixels of one point of the font a symbol image is drawn at, for a grid cell or a folder's face at any size.
pub const SYMBOL_EM: u32 = 128;

/// The SF Symbol `name` as a PNG at a `SYMBOL_EM` font, black on clear for a template; None when this macOS has no
/// symbol of that name.
pub fn symbol_image(name: &str) -> Option<Vec<u8>> {
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(name),
        None,
    )?;
    let natural = image.size();
    // A symbol's natural size is at the system font's size.
    let scale = f64::from(SYMBOL_EM) / NSFont::systemFontSize();
    let size = |side: f64| (side * scale).round() as u32;
    png(&image, (size(natural.width), size(natural.height)), false)
}

// shortcut: the QLThumbnailMinimumDimension of macOS 27.2's own QuickLook extensions
// (/System/Library/ExtensionKit/Extensions/*ThumbnailExtension.appex; PDF's QLThumbnailMinimumSize in
// /System/Library/QuickLook/PDF.qlgenerator), below which Finder draws the kind's artwork; a third-party
// extension's own minimum is not read, read the extensions' Info.plist if one must be.
const THUMBNAIL_MINIMUMS: [(&str, f64); 10] = [
    ("public.image", 0.0),
    ("public.audiovisual-content", 0.0),
    ("public.plain-text", 33.0),
    ("public.rtf", 33.0),
    ("com.apple.rtfd", 33.0),
    ("com.apple.property-list", 33.0),
    ("public.xml", 33.0),
    ("public.json", 33.0),
    ("org.oasis-open.opendocument.text", 33.0),
    ("public.font", 33.0),
];
const THUMBNAIL_MINIMUM: f64 = 17.0;

// The smallest size in points at which Finder shows the thumbnail of `path`, by the extension that makes it.
#[allow(deprecated)]
fn thumbnail_minimum(path: &Path) -> f64 {
    let workspace = NSWorkspace::sharedWorkspace();
    let Some(kind) = path
        .to_str()
        .and_then(|path| workspace.typeOfFile_error(&NSString::from_str(path)).ok())
    else {
        return THUMBNAIL_MINIMUM;
    };
    THUMBNAIL_MINIMUMS
        .iter()
        .find(|(conformed, _)| workspace.type_conformsToType(&kind, &NSString::from_str(conformed)))
        .map_or(THUMBNAIL_MINIMUM, |(_, minimum)| *minimum)
}

// shortcut: a uniform type has no one MIME type, so only the types Quick Look tells apart are named; enough while macOS
// is a test platform.
const QUICK_LOOK_TYPES: [(&str, &str); 7] = [
    ("public.svg-image", "image/svg+xml"),
    ("public.image", "image/*"),
    ("public.comma-separated-values-text", "text/csv"),
    ("public.rtf", "application/rtf"),
    ("public.html", "text/html"),
    ("public.yaml", "application/yaml"),
    ("public.text", "text/plain"),
];

/// The MIME types of the uniform types `path` conforms to, as far as `QUICK_LOOK_TYPES` names them.
#[allow(deprecated)]
pub fn content_types(path: &Path) -> Vec<String> {
    let workspace = NSWorkspace::sharedWorkspace();
    let Some(kind) = path
        .to_str()
        .and_then(|path| workspace.typeOfFile_error(&NSString::from_str(path)).ok())
    else {
        return Vec::new();
    };
    QUICK_LOOK_TYPES
        .iter()
        .filter(|(conformed, _)| {
            workspace.type_conformsToType(&kind, &NSString::from_str(conformed))
        })
        .map(|(_, mime)| mime.to_string())
        .collect()
}

// `image` drawn `size` pixels square, fitted inside with its proportions kept, or `filled` and cropped.
fn square_png(image: &NSImage, size: u32, filled: bool) -> Option<Vec<u8>> {
    png(image, (size, size), filled)
}

// `image` at its own proportions, its longer side `side` pixels, as the gallery's big preview sizes it.
fn natural_png(image: &NSImage, side: u32) -> Option<Vec<u8>> {
    let natural = image.size();
    let scale = f64::from(side) / natural.width.max(natural.height).max(1.0);
    let pixels = |length: f64| (length * scale).round().max(1.0) as u32;
    png(
        image,
        (pixels(natural.width), pixels(natural.height)),
        false,
    )
}

// `image` drawn in `width` × `height` pixels with its proportions kept: fitted inside, or `filled` and cropped.
fn png(image: &NSImage, (width, height): (u32, u32), filled: bool) -> Option<Vec<u8>> {
    // SAFETY: null planes make the bitmap own its pixels, and the color space name is AppKit's constant.
    let bitmap = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            width as isize,
            height as isize,
            8,
            4,
            true,
            false,
            NSCalibratedRGBColorSpace,
            0,
            0,
        )
    }?
    .bitmapImageRepByRetaggingWithColorSpace(&NSColorSpace::sRGBColorSpace())?;
    let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&bitmap)?;
    let previous = NSGraphicsContext::currentContext();
    NSGraphicsContext::setCurrentContext(Some(&context));
    let (room_width, room_height) = (f64::from(width), f64::from(height));
    let natural = image.size();
    let (across, down) = (
        room_width / natural.width.max(1.0),
        room_height / natural.height.max(1.0),
    );
    let scale = match filled {
        true => across.max(down),
        false => across.min(down),
    };
    let (drawn_width, drawn_height) = (natural.width * scale, natural.height * scale);
    let origin = NSPoint::new(
        (room_width - drawn_width) / 2.0,
        (room_height - drawn_height) / 2.0,
    );
    image.drawInRect(NSRect::new(origin, NSSize::new(drawn_width, drawn_height)));
    NSGraphicsContext::setCurrentContext(previous.as_deref());
    // SAFETY: an empty properties dictionary is valid for PNG.
    let png = unsafe {
        bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }?;
    Some(png.to_vec())
}

#[link(name = "QuickLookThumbnailing", kind = "framework")]
unsafe extern "C" {}

type IconKey = (PathBuf, u32);

// Thumbnails QuickLook made, by file and size in pixels: None while one is made or when a file has none.
static THUMBNAILS: LazyLock<Mutex<HashMap<IconKey, Option<Vec<u8>>>>> =
    LazyLock::new(Mutex::default);
// The same without icon mode, by file, size and whether the picture fills its square.
type PictureKey = (PathBuf, u32, bool);
static PICTURES: LazyLock<Mutex<HashMap<PictureKey, Option<Vec<u8>>>>> =
    LazyLock::new(Mutex::default);
// The thumbnails made since the views last asked, and how to wake each view still open.
static MADE: Mutex<Vec<IconKey>> = Mutex::new(Vec::new());
static ICON_WAKERS: Mutex<Vec<Weak<bk::platform::WakeHandle>>> = Mutex::new(Vec::new());
// QLThumbnailGenerationRequestRepresentationTypeThumbnail (QLThumbnailGenerationRequest.h).
const THUMBNAIL_REPRESENTATION: usize = 1 << 2;

/// The thumbnail of `path` once QuickLook made it; the first call asks for it. Folders and bundles show
/// their icons, as Finder's.
pub fn thumbnail(path: &Path, size: u32) -> Option<Vec<u8>> {
    let key = (path.to_path_buf(), size);
    {
        let mut made = lock(&THUMBNAILS);
        if let Some(found) = made.get(&key) {
            return found.clone();
        }
        made.insert(key.clone(), None);
    }
    if !path.is_dir() {
        request_thumbnail(key, None);
    }
    None
}

/// The picture of `path` once QuickLook made it, without icon mode's plate, rim and shadow, as Finder's gallery
/// shows it: its longer side `size` pixels, or `filled` and cropped to `size` square; the first call asks for it.
/// None for a folder.
pub fn picture(path: &Path, size: u32, filled: bool) -> Option<Vec<u8>> {
    let key = (path.to_path_buf(), size, filled);
    {
        let mut made = lock(&PICTURES);
        if let Some(found) = made.get(&key) {
            return found.clone();
        }
        made.insert(key.clone(), None);
    }
    if !path.is_dir() {
        request_thumbnail((key.0, size), Some(filled));
    }
    None
}

/// QuickLook's thumbnails carry no page count: the page arrows ask `page` for it.
pub fn page_count(_path: &Path) -> Option<u32> {
    None
}

/// Page `index` (from 0) of a PDF, its longer side `pixels`, and the document's page count, as Finder's page
/// arrows show them: QLThumbnailGenerator has no page, so BK's renderer draws it in a child process, as on Linux
/// (`pdf_page::RENDER_PDF`). None for another type. Blocks: call it off the UI thread.
pub fn page(path: &Path, index: u32, pixels: u32) -> Option<(Vec<u8>, u32)> {
    static RUNS: AtomicU32 = AtomicU32::new(0);
    if !path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
    {
        return None;
    }
    let run = RUNS.fetch_add(1, Ordering::Relaxed);
    let output = std::env::temp_dir().join(format!("fushi-page-{}-{run}.png", std::process::id()));
    let mut child = Command::new(std::env::current_exe().ok()?)
        .args(pdf_page::arguments(path, index, pixels, &output))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let rendered = pdf_page::finished(&mut child);
    let mut pages = String::new();
    let counted = child
        .stdout
        .take()
        .is_some_and(|mut out| out.read_to_string(&mut pages).is_ok());
    let png = fs::read(&output).ok();
    let _ = fs::remove_file(&output);
    let pages = pages.trim().parse().ok().filter(|_| rendered && counted)?;
    Some((bk::symbol::icon_mode(&png?, pixels)?, pages))
}

// Asks QLThumbnailGenerator for a thumbnail off the UI thread: in icon mode as Finder's icon preview, landing in
// THUMBNAILS, or for a `picture` that fills its square or not, landing in PICTURES; then wakes the window.
fn request_thumbnail(key: IconKey, picture: Option<bool>) {
    let (Some(requests), Some(generators)) = (
        AnyClass::get(c"QLThumbnailGenerationRequest"),
        AnyClass::get(c"QLThumbnailGenerator"),
    ) else {
        return;
    };
    let Some(text) = key.0.to_str() else {
        return;
    };
    let url = NSURL::fileURLWithPath(&NSString::from_str(text));
    let side = f64::from(key.1);
    let done = RcBlock::new(move |thumbnail: *mut AnyObject, _error: *mut AnyObject| {
        // SAFETY: QuickLook hands a live QLThumbnailRepresentation or null; its NSImage is a property.
        let image: Option<Retained<NSImage>> = unsafe { thumbnail.as_ref() }
            .and_then(|thumbnail| unsafe { msg_send![thumbnail, NSImage] });
        let png = image.and_then(|image| match picture {
            Some(false) => natural_png(&image, key.1),
            _ => square_png(&image, key.1, picture == Some(true)),
        });
        match picture {
            Some(filled) => lock(&PICTURES).insert((key.0.clone(), key.1, filled), png),
            None => lock(&THUMBNAILS).insert(key.clone(), png),
        };
        lock(&MADE).push(key.clone());
        wake_all(&ICON_WAKERS);
    });
    // SAFETY: the selectors and argument types are QuickLookThumbnailing's (QLThumbnailGenerationRequest.h,
    // QLThumbnailGenerator.h); the generator copies the block.
    unsafe {
        let allocated: Allocated<AnyObject> = msg_send![requests, alloc];
        let request: Option<Retained<AnyObject>> = msg_send![
            allocated,
            initWithFileAtURL: &*url,
            size: NSSize::new(side, side),
            scale: 1.0f64,
            representationTypes: THUMBNAIL_REPRESENTATION,
        ];
        let Some(request) = request else {
            return;
        };
        let _: () = msg_send![&request, setIconMode: picture.is_none()];
        let generator: Retained<AnyObject> = msg_send![generators, sharedGenerator];
        let _: () = msg_send![
            &generator,
            generateBestRepresentationForRequest: &*request,
            completionHandler: &*done,
        ];
    }
}

/// Wakes a view each time an icon changes until it drops the handle: QuickLook's thumbnails arrive off the UI thread.
pub fn add_icon_waker(waker: Weak<bk::platform::WakeHandle>) {
    lock(&ICON_WAKERS).push(waker);
}

/// The icons that changed since the last call, by file and size in pixels.
pub fn changed_icons() -> Vec<(PathBuf, u32)> {
    std::mem::take(&mut *lock(&MADE))
}

pub fn open(path: &Path) {
    if let Ok(mut child) = Command::new("open").arg(path).spawn() {
        std::thread::spawn(move || child.wait());
    }
}

pub fn has_terminal() -> bool {
    true
}

pub fn open_in_terminal(folder: &Path) -> io::Result<()> {
    let mut child = Command::new("open")
        .args(["-a", "Terminal"])
        .arg(folder)
        .spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// The Mac's name as Sharing settings set it, which Finder's computer row shows.
pub fn computer_name() -> String {
    Command::new("scutil")
        .args(["--get", "ComputerName"])
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .unwrap_or_default()
}

/// The name Finder shows: localized for the system folders, "Macintosh HD" for `/`.
pub fn display_name(path: &Path) -> String {
    // NSFileManager reads the volume, which would wait on one that does not answer.
    if crate::live::on_silent_volume(path) {
        let name = path.file_name().unwrap_or(path.as_os_str());
        return name.to_string_lossy().into_owned();
    }
    // A file that hides its extension: Fushi's own «Mostrar extensiones…» decides, not the system's.
    if path.is_file() && has_hidden_extension(path) {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        return match SHOWS_ALL_EXTENSIONS.load(Ordering::Relaxed) {
            true => name.into_owned(),
            false => crate::ops::split_extension(&name, false).0.to_owned(),
        };
    }
    let Some(path) = path.to_str() else {
        return String::new();
    };
    NSFileManager::defaultManager()
        .displayNameAtPath(&NSString::from_str(path))
        .to_string()
}

/// Finder browses the network on macOS, so Fushi's Network place is Linux's alone (finder-menus.md, «Left out»).
pub const BROWSES_NETWORK: bool = false;

/// Finder owns the desktop on macOS; Fushi runs on top of it and never draws one (docs/desktop.md).
pub const OWNS_DESKTOP: bool = false;

/// An app's Icon Composer document: none, as a Mac app's bundle icon draws itself (`icon`).
pub fn app_icon_document(_path: &Path) -> Option<PathBuf> {
    None
}

/// /Applications is a folder on macOS, so Fushi lists no apps of its own.
pub const LISTS_APPLICATIONS: bool = false;

pub fn installed_apps() -> Vec<PathBuf> {
    Vec::new()
}

/// Finder's ⌥⌘⌫: the kit's Control is the Mac's Command.
pub const DELETE_IMMEDIATELY_SHORTCUT: bk::app::Shortcut = bk::app::Shortcut::new(
    bk::prelude::Modifiers::CONTROL.union(bk::prelude::Modifiers::ALT),
    bk::app::ShortcutKey::Named(bk::prelude::NamedKey::Backspace),
);

/// Finder browses the network on macOS; Fushi lists nothing there.
pub fn network_items() -> Vec<(String, String)> {
    Vec::new()
}

/// Finder connects on macOS, so Connect to Server always can.
pub fn can_connect() -> bool {
    true
}

/// Hands `uri` to Finder's own Connect to Server, which asks for credentials and mounts under /Volumes; nothing is
/// left for Fushi to open.
pub fn connect(
    uri: &str,
    _ask: &mut dyn FnMut(Ask) -> Option<String>,
) -> io::Result<Option<PathBuf>> {
    Command::new("open").arg(uri).status()?;
    Ok(None)
}

pub fn utilities() -> Option<PathBuf> {
    Some(PathBuf::from("/Applications/Utilities"))
}

/// Where Finder's «Esta Mac» search looks: Spotlight indexes every volume, so the whole tree.
pub fn this_computer() -> PathBuf {
    PathBuf::from("/")
}

/// The whole computer's name in the scope bar and its Settings choice: Finder's, which says Mac.
pub fn this_computer_labels() -> (&'static str, &'static str) {
    (
        crate::localize::tr!("this-mac"),
        crate::localize::tr!("search-this-mac"),
    )
}

static SHOWS_ALL_EXTENSIONS: AtomicBool = AtomicBool::new(false);

/// Settings ▸ Advanced «Mostrar extensiones de los nombres de archivo»: on, every file's name shows its extension.
pub fn show_all_extensions(on: bool) {
    SHOWS_ALL_EXTENSIONS.store(on, Ordering::Relaxed);
}

/// Whether `path`'s name shows without its extension: a file with Finder's hidden-extension flag while «Mostrar
/// extensiones…» is off.
pub fn hides_extension(path: &Path) -> bool {
    !SHOWS_ALL_EXTENSIONS.load(Ordering::Relaxed) && path.is_file() && has_hidden_extension(path)
}

/// Finder can hide a file's extension: `NSURLHasHiddenExtensionKey`, set by Get Info or a save panel.
pub const EXTENSIONS_HIDE: bool = true;

fn has_hidden_extension(path: &Path) -> bool {
    let Some(path) = path.to_str() else {
        return false;
    };
    let url = NSURL::fileURLWithPath(&NSString::from_str(path));
    let mut value = None;
    // SAFETY: the key is a valid NSURLResourceKey and `value` receives an NSNumber or nothing.
    let _ = unsafe { url.getResourceValue_forKey_error(&mut value, NSURLHasHiddenExtensionKey) };
    value
        .and_then(|value| value.downcast::<NSNumber>().ok())
        .is_some_and(|hidden| hidden.boolValue())
}

/// Finder's Kind column: the localized type description, "Carpeta" for a folder.
pub fn kind(path: &Path, _is_dir: bool) -> String {
    let Some(path) = path.to_str() else {
        return String::new();
    };
    let url = NSURL::fileURLWithPath(&NSString::from_str(path));
    let mut value = None;
    // SAFETY: the key is a valid NSURLResourceKey and `value` receives an NSString or nothing.
    let _ =
        unsafe { url.getResourceValue_forKey_error(&mut value, NSURLLocalizedTypeDescriptionKey) };
    value
        .and_then(|value| value.downcast::<NSString>().ok())
        .map(|kind| kind.to_string())
        .unwrap_or_default()
}

/// Whether the file carries BSD's `UF_HIDDEN` flag, which Finder honors (Library, for one).
pub fn hidden_flag(metadata: &std::fs::Metadata) -> bool {
    use std::os::macos::fs::MetadataExt;
    metadata.st_flags() & libc::UF_HIDDEN != 0
}

/// Moves `path` to the Trash as Finder does and returns where it lies there.
pub fn trash(path: &Path) -> std::io::Result<PathBuf> {
    let url = NSURL::fileURLWithPath(&NSString::from_str(
        path.to_str().ok_or(std::io::ErrorKind::InvalidInput)?,
    ));
    let mut resulting = None;
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, Some(&mut resulting))
        .map_err(|error| std::io::Error::other(error.localizedDescription().to_string()))?;
    resulting
        .and_then(|url| url.path())
        .map(|trashed| PathBuf::from(trashed.to_string()))
        .ok_or_else(|| std::io::ErrorKind::NotFound.into())
}

/// `rename(2)` that fails with `AlreadyExists` instead of replacing `to` (`renamex_np`, `RENAME_EXCL`).
pub fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let from_c = std::ffi::CString::new(from.as_os_str().as_bytes())?;
    let to_c = std::ffi::CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both paths are NUL-terminated and outlive the call.
    match unsafe { libc::renamex_np(from_c.as_ptr(), to_c.as_ptr(), libc::RENAME_EXCL) } {
        0 => Ok(()),
        _ => Err(std::io::Error::last_os_error()),
    }
}

fn file_url(path: &Path) -> Option<objc2::rc::Retained<NSURL>> {
    Some(NSURL::fileURLWithPath(&NSString::from_str(path.to_str()?)))
}

/// The apps Launch Services offers for `path`, the default first.
pub fn open_with_apps(path: &Path) -> Vec<App> {
    let Some(url) = file_url(path) else {
        return Vec::new();
    };
    let workspace = NSWorkspace::sharedWorkspace();
    let default = workspace
        .URLForApplicationToOpenURL(&url)
        .and_then(|app| app.path())
        .map(|app| app.to_string());
    let mut apps: Vec<App> = workspace
        .URLsForApplicationsToOpenURL(&url)
        .iter()
        .filter_map(|app| {
            let id = app.path()?.to_string();
            Some(App {
                name: display_name(Path::new(&id)),
                path: PathBuf::from(&id),
                is_default: default.as_ref() == Some(&id),
                id,
            })
        })
        .collect();
    apps.sort_by_key(|app| !app.is_default);
    apps
}

pub fn open_with(path: &Path, app: &App) -> std::io::Result<()> {
    let mut child = Command::new("open")
        .arg("-a")
        .arg(&app.path)
        .arg(path)
        .spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Makes `app` open every file of `path`'s type, as Get Info's Change All… does.
pub fn set_default_app(path: &Path, app: &App) -> std::io::Result<()> {
    let (Some(file), Some(app)) = (file_url(path), file_url(&app.path)) else {
        return Err(std::io::ErrorKind::InvalidInput.into());
    };
    NSWorkspace::sharedWorkspace()
        .setDefaultApplicationAtURL_toOpenContentTypeOfFileAtURL_completionHandler(
            &app, &file, None,
        );
    Ok(())
}

/// Finder's Open With ▸ Other…: an open panel on the Applications folder, then the chosen app opens `path`.
pub async fn open_with_other(path: PathBuf, window: bk::platform::WindowControls) {
    let chosen = bk::file_dialog::FileDialog::open()
        .title(crate::localize::tr!("choose-app"))
        .directory("/Applications")
        .present(&window)
        .await;
    if let Some(app) = chosen.into_iter().next() {
        let app = App {
            id: app.to_string_lossy().into_owned(),
            name: display_name(&app),
            path: app,
            is_default: false,
        };
        let _ = open_with(&path, &app);
    }
}

/// The extended attributes and ACL of `from` onto `to`, which a chunked copy leaves out (copyfile(3), COPYFILE_METADATA).
pub fn copy_attributes(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let from = std::ffi::CString::new(from.as_os_str().as_bytes())?;
    let to = std::ffi::CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both paths are NUL-terminated and outlive the call; copyfile takes a null state.
    match unsafe {
        libc::copyfile(
            from.as_ptr(),
            to.as_ptr(),
            std::ptr::null_mut(),
            libc::COPYFILE_METADATA,
        )
    } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

/// The sidebar's user favorites, in GTK's bookmarks format in Fushi's own settings folder: Finder keeps its own
/// list where no other app reads it.
pub fn bookmarks_file() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
        .join("Library/Application Support/org.malaysia.Fushi/bookmarks")
}

/// What a name cannot hold: Finder refuses a colon (RN31), which the disk stores as the slash Finder shows, and the
/// separator and NUL.
pub const FORBIDDEN_IN_NAMES: &[char] = &['/', ':', '\0'];

/// The volumes in `/Volumes`; the boot volume is the link to `/` there and does not eject.
pub fn volumes() -> Vec<Volume> {
    use std::os::unix::fs::MetadataExt;
    let (Ok(entries), Ok(folder)) = (std::fs::read_dir("/Volumes"), std::fs::metadata("/Volumes"))
    else {
        return Vec::new();
    };
    // A mount point lies on a device of its own and the startup disk is a link to `/`; a plain folder left in /Volumes
    // is no volume.
    let mounted =
        |path: &Path| std::fs::metadata(path).is_ok_and(|metadata| metadata.dev() != folder.dev());
    entries
        .flatten()
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .filter(|entry| std::fs::read_link(entry.path()).is_ok() || mounted(&entry.path()))
        .map(|entry| {
            let path = entry.path();
            let boot = std::fs::read_link(&path).is_ok();
            Volume {
                name: display_name(&path),
                id: path.to_string_lossy().into_owned(),
                path: Some(if boot { PathBuf::from("/") } else { path }),
                ejectable: !boot,
            }
        })
        .collect()
}

/// Finder's Quick Actions come from macOS services Fushi does not reach; the menu keeps only «Personalizar…».
pub fn quick_actions(_paths: &[PathBuf]) -> Vec<crate::platform::QuickAction> {
    Vec::new()
}

pub fn run_quick_action(_paths: &[PathBuf], _id: &str) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// The whole disk a `/dev/diskNsM` device lies on: `disk5` for `/dev/disk5s1`.
fn whole_disk(device: &str) -> &str {
    let name = device.trim_start_matches("/dev/");
    let number = name.trim_start_matches("disk");
    let end = number
        .find('s')
        .map_or(name.len(), |slice| name.len() - number.len() + slice);
    &name[..end]
}

/// The device a mount point is mounted from (statfs(2) `f_mntfromname`).
fn mounted_from(path: &Path) -> Option<String> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stats = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: the path is NUL-terminated and `stats` is written in full when statfs returns 0.
    let stats = match unsafe { libc::statfs(path.as_ptr(), stats.as_mut_ptr()) } {
        0 => unsafe { stats.assume_init() },
        _ => return None,
    };
    // SAFETY: statfs NUL-terminates `f_mntfromname`.
    let from = unsafe { std::ffi::CStr::from_ptr(stats.f_mntfromname.as_ptr()) };
    Some(from.to_string_lossy().into_owned())
}

/// How many mounted volumes share the volume's disk, for Finder's Eject / Eject All question (N202).
// shortcut: an APFS container counts as its own disk, so an APFS volume and an HFS partition of one drive count
// apart; walk `diskutil info` to the physical store if such a drive shows up.
pub fn disk_volumes(volume: &Volume) -> usize {
    let Some(disk) = mounted_from(Path::new(&volume.id)) else {
        return 1;
    };
    volumes()
        .iter()
        .filter(|other| other.ejectable)
        .filter_map(|other| mounted_from(Path::new(&other.id)))
        .filter(|from| whole_disk(from) == whole_disk(&disk))
        .count()
        .max(1)
}

/// Unmounts and ejects the volume's disk; `only` unmounts just this volume (Finder's Eject Only), `force` even in use
/// (`diskutil unmount force`). An open file makes it fail with `ResourceBusy`.
pub fn eject(volume: &Volume, force: bool, only: bool) -> io::Result<()> {
    if force || only {
        let output = Command::new("diskutil")
            .arg("unmount")
            .args(force.then_some("force"))
            .arg(&volume.id)
            .output()?;
        let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return match output.status.success() {
            true => Ok(()),
            // diskutil names the process that keeps the volume busy: "dissented by PID".
            false if message.contains("dissented") => {
                Err(io::Error::new(io::ErrorKind::ResourceBusy, message))
            }
            false => Err(io::Error::other(message)),
        };
    }
    let url = file_url(Path::new(&volume.id)).ok_or(io::ErrorKind::InvalidInput)?;
    NSWorkspace::sharedWorkspace()
        .unmountAndEjectDeviceAtURL_error(&url)
        .map_err(|error| {
            // fBsyErr (-47): a file on the volume is open.
            let kind = if error.code() == -47 {
                io::ErrorKind::ResourceBusy
            } else {
                io::ErrorKind::Other
            };
            io::Error::new(kind, error.localizedDescription().to_string())
        })
}

/// Calls `changed` with the volumes at once and each time `/Volumes` gains or loses one, until the `Watcher` drops.
pub fn watch_volumes(changed: impl Fn(Vec<Volume>) + Send + Sync + 'static) -> io::Result<Watcher> {
    let changed = std::sync::Arc::new(changed);
    let first = changed.clone();
    std::thread::spawn(move || first(volumes()));
    watch(vec![PathBuf::from("/Volumes")], move |_| changed(volumes()))
}

/// A Spotlight search under way; dropping it ends `mdfind`.
pub struct Search(Option<std::process::Child>);

impl Drop for Search {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Finds what under `scope` (home for This Mac) matches `query` in its name or contents, through Spotlight
/// (`mdfind`), as a Finder search does: `found` gets each batch, then an empty one with `true` when the search ends.
pub fn search(
    query: Query,
    scope: PathBuf,
    found: impl Fn(Vec<Item>, bool) + Send + 'static,
) -> Search {
    let mut mdfind = Command::new("mdfind");
    // `-onlyin /` stops at the boot volume: the whole computer is a query with no scope, over every indexed volume.
    if scope != this_computer() {
        mdfind.arg("-onlyin").arg(&scope);
    }
    let child = mdfind
        .arg(spotlight_query(&query))
        .stdout(std::process::Stdio::piped())
        .spawn();
    let Ok(mut child) = child else {
        found(Vec::new(), true);
        return Search(None);
    };
    if let Some(stdout) = child.stdout.take() {
        std::thread::spawn(move || {
            use std::io::BufRead;
            let (mut batch, mut since) = (Vec::new(), Instant::now());
            for line in std::io::BufReader::new(stdout)
                .lines()
                .map_while(Result::ok)
            {
                batch.extend(folder::found_at(Path::new(&line)));
                if since.elapsed() >= std::time::Duration::from_millis(100) {
                    found(std::mem::take(&mut batch), false);
                    since = Instant::now();
                }
            }
            if !batch.is_empty() {
                found(batch, false);
            }
            found(Vec::new(), true);
        });
    }
    Search(Some(child))
}

/// `query` as `mdfind` takes it: the words alone as Spotlight's free text (names and contents, as Finder's field),
/// else a predicate over Spotlight's attributes with every criterion (File Metadata Query Expression Syntax).
fn spotlight_query(query: &Query) -> String {
    match query.criteria.is_empty() {
        true => query.words.join(" "),
        false => spotlight_predicate(query),
    }
}

// Every word and criterion of `query` as a Spotlight predicate, as a `.savedSearch`'s `RawQuery` holds it.
fn spotlight_predicate(query: &Query) -> String {
    let words = query.words.iter().map(|word| {
        format!(
            "(kMDItemFSName == \"*{0}*\"cd || kMDItemTextContent == \"{0}*\"cdw)",
            spotlight_text(word)
        )
    });
    words
        .chain(query.criteria.iter().map(criterion_predicate))
        .collect::<Vec<_>>()
        .join(" && ")
}

// User text sits inside a quoted Spotlight string: escaped, it cannot end the string or add a wildcard.
fn spotlight_text(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('*', "\\*")
        .replace('?', "\\?")
}

fn criterion_predicate(criterion: &Criterion) -> String {
    match criterion {
        Criterion::Kind(Kind::Document) => {
            "(kMDItemContentTypeTree == \"public.composite-content\" || kMDItemContentTypeTree == \"public.text\")"
                .to_owned()
        }
        Criterion::Kind(kind) => format!("kMDItemContentTypeTree == \"{}\"", content_type(*kind)),
        Criterion::Tag(tag) => format!("kMDItemUserTags == \"{}\"cd", spotlight_text(tag)),
        Criterion::Name(name) => format!("kMDItemFSName == \"*{}*\"cd", spotlight_text(name)),
        Criterion::Date(field, comparison, day) => {
            let attribute = match field {
                DateField::Modified => "kMDItemFSContentChangeDate",
                DateField::Created => "kMDItemFSCreationDate",
            };
            let at = |sign: &str, day: i64| format!("{attribute} {sign} $time.iso({})", iso_date(day));
            match comparison {
                Comparison::Before => at("<", *day),
                Comparison::OnOrBefore => at("<", day + 1),
                Comparison::On => format!("({} && {})", at(">=", *day), at("<", day + 1)),
                Comparison::OnOrAfter => at(">=", *day),
                Comparison::After => at(">=", day + 1),
            }
        }
        Criterion::Not(inner) => format!("!({})", criterion_predicate(inner)),
        Criterion::Any(any) => format!(
            "({})",
            any.iter().map(criterion_predicate).collect::<Vec<_>>().join(" || ")
        ),
    }
}

// The uniform type each `kind:` names; a file's `kMDItemContentTypeTree` holds every type it conforms to.
fn content_type(kind: Kind) -> &'static str {
    match kind {
        Kind::Application => "com.apple.application",
        Kind::Archive => "public.archive",
        Kind::Document => "public.composite-content",
        Kind::Folder => "public.folder",
        Kind::Image => "public.image",
        Kind::Movie => "public.movie",
        Kind::Music => "public.audio",
        Kind::Pdf => "com.adobe.pdf",
        Kind::Presentation => "public.presentation",
        Kind::Text => "public.text",
    }
}

/// Finder keeps a Smart Folder as a `.savedSearch` property list, in `~/Library/Saved Searches` unless the save sheet
/// picks another folder.
pub const SAVED_SEARCH_EXTENSION: &str = "savedSearch";

pub fn saved_searches_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Library/Saved Searches")
}

/// Writes a search to `path`: Finder's `RawQuery` and scope keys, so Finder opens it, and the search field's text and
/// scope under Fushi's own keys, so Fushi opens it as typed.
pub fn save_search(path: &Path, text: &str, scope: &Path) -> io::Result<()> {
    let today = crate::search::day_of(std::time::SystemTime::now());
    let predicate = spotlight_predicate(&crate::search::parse(text, today));
    std::fs::write(
        path,
        saved_search_plist(text, &scope.to_string_lossy(), &predicate),
    )
}

/// A `.savedSearch`'s text and scope: Fushi's own keys as typed, else Finder's `RawQuery` turned into the keywords
/// Fushi's search reads (`predicate_keywords`) and its first search scope. The file may be XML or binary; `plutil`
/// reads both.
pub fn read_saved_search(path: &Path) -> Option<(String, PathBuf)> {
    let output = Command::new("plutil")
        .args(["-convert", "json", "-o", "-"])
        .arg(path)
        .output()
        .ok()?;
    let plist: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    if let (Some(text), Some(scope)) = (plist["FushiQuery"].as_str(), plist["FushiScope"].as_str())
    {
        return Some((text.to_owned(), PathBuf::from(scope)));
    }
    let today = crate::search::day_of(std::time::SystemTime::now());
    let text = predicate_keywords(plist["RawQuery"].as_str()?, today);
    let scope = plist["RawQueryDict"]["SearchScopes"][0]
        .as_str()
        .or(plist["SearchCriteria"]["FXScopeArrayOfPaths"][0].as_str());
    Some((text, saved_scope(scope)))
}

// A saved search's scope: a folder path, the user's files (`kMDQueryScopeHome`, `kMDQueryScopeMyFiles`) as home, else
// the whole computer.
fn saved_scope(scope: Option<&str>) -> PathBuf {
    match scope {
        Some(path) if path.starts_with('/') => PathBuf::from(path),
        Some("kMDQueryScopeHome" | "kMDQueryScopeMyFiles") => {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
        }
        _ => this_computer(),
    }
}

/// A Finder `RawQuery` as the keywords Fushi's search reads: each top-level `&&` clause on a kind, a name, the
/// contents, a tag or a modified or created date, an `||` group of them as `OR`, and `!=` or `!(…)` as `-`. A clause
/// Fushi cannot express (another attribute, or a group with one) is left out whole, so the search finds more than
/// Finder's would, never less.
fn predicate_keywords(raw: &str, today: i64) -> String {
    raw.split("&&")
        .filter_map(|clause| clause_keyword(clause.trim(), today))
        .collect::<Vec<_>>()
        .join(" ")
}

fn clause_keyword(clause: &str, today: i64) -> Option<String> {
    let clause = clause
        .strip_prefix('(')
        .and_then(|inner| inner.strip_suffix(')'))
        .unwrap_or(clause)
        .trim();
    if let Some(negated) = clause.strip_prefix('!') {
        return match negated.contains("||") {
            true => None,
            false => clause_keyword(negated.trim(), today).map(|keyword| format!("-{keyword}")),
        };
    }
    if clause.contains("||") {
        let any: Option<Vec<String>> = clause
            .split("||")
            .map(|one| clause_keyword(one.trim(), today))
            .collect();
        return any.map(|any| any.join(" OR "));
    }
    if let Some((attribute, value)) = clause.split_once("!=") {
        return clause_keyword(&format!("{attribute}={value}"), today)
            .map(|keyword| format!("-{keyword}"));
    }
    let (at, sign) = [">=", "<=", "!=", "==", "=", "<", ">"]
        .iter()
        .find_map(|sign| Some((clause.find(sign)?, *sign)))?;
    let attribute = clause[..at].trim();
    let value = clause[at + sign.len()..].trim();
    // A quoted value may carry Spotlight's modifiers after its closing quote (`"x*"cdw`).
    let value = match value.strip_prefix('"') {
        Some(quoted) => &quoted[..quoted.rfind('"')?],
        None => value,
    };
    let text = value.trim_matches('*').replace('"', "");
    let equals = sign == "=" || sign == "==";
    match attribute {
        "kMDItemContentTypeTree" if equals => kind_of(value).map(|kind| format!("kind:{kind}")),
        "kMDItemDisplayName" | "kMDItemFSName" if equals && !text.is_empty() => {
            Some(format!("name:\"{text}\""))
        }
        "kMDItemTextContent" | "**" | "*" if equals && !text.is_empty() => {
            Some(format!("\"{text}\""))
        }
        "kMDItemUserTags" if equals && !text.is_empty() => Some(format!("tag:\"{text}\"")),
        "kMDItemFSContentChangeDate" | "kMDItemContentModificationDate" => {
            date_keyword("modified", sign, value, today)
        }
        "kMDItemFSCreationDate" | "kMDItemContentCreationDate" => {
            date_keyword("created", sign, value, today)
        }
        _ => None,
    }
}

// The `kind:` value of a uniform type `content_type` names.
fn kind_of(content_type: &str) -> Option<&'static str> {
    Some(match content_type {
        "com.apple.application" | "com.apple.application-bundle" => "application",
        "public.archive" => "archive",
        "public.composite-content" | "public.content" => "document",
        "public.folder" => "folder",
        "public.image" => "image",
        "public.movie" => "movie",
        "public.audio" => "music",
        "com.adobe.pdf" => "pdf",
        "public.presentation" => "presentation",
        "public.text" => "text",
        _ => return None,
    })
}

// A date clause's keyword: `$time.iso(YYYY-MM-DD…)`, `$time.today` or `$time.today(N)` (days from today).
fn date_keyword(key: &str, sign: &str, value: &str, today: i64) -> Option<String> {
    let day = match value.strip_prefix("$time.iso(") {
        Some(iso) => iso.get(..10)?.to_owned(),
        None => {
            let offset = match value.strip_prefix("$time.today") {
                Some("") => 0,
                Some(rest) => rest
                    .strip_prefix('(')?
                    .strip_suffix(')')?
                    .trim()
                    .parse::<i64>()
                    .ok()?,
                None => return None,
            };
            crate::search::iso_date(today + offset)
        }
    };
    let sign = match sign {
        "=" | "==" => "",
        "!=" => return None,
        sign => sign,
    };
    Some(format!("{key}:{sign}{day}"))
}

fn saved_search_plist(text: &str, scope: &str, predicate: &str) -> String {
    let (text, scope, predicate) = (escape_xml(text), escape_xml(scope), escape_xml(predicate));
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CompatibleVersion</key>
	<integer>1</integer>
	<key>FushiQuery</key>
	<string>{text}</string>
	<key>FushiScope</key>
	<string>{scope}</string>
	<key>RawQuery</key>
	<string>{predicate}</string>
	<key>RawQueryDict</key>
	<dict>
		<key>RawQuery</key>
		<string>{predicate}</string>
		<key>SearchScopes</key>
		<array>
			<string>{scope}</string>
		</array>
	</dict>
	<key>SearchCriteria</key>
	<dict>
		<key>FXScopeArrayOfPaths</key>
		<array>
			<string>{scope}</string>
		</array>
	</dict>
</dict>
</plist>
"#
    )
}

fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Finder's Last Opened: Spotlight's `kMDItemLastUsedDate`, which only opening an item sets.
pub fn last_opened(path: &Path) -> Option<std::time::SystemTime> {
    let url = file_url(path)?;
    let item = NSMetadataItem::initWithURL(NSMetadataItem::alloc(), &url)?;
    // SAFETY: the key is a static NSString that Foundation exports.
    let key = unsafe { NSMetadataItemLastUsedDateKey };
    let date = item.valueForAttribute(key)?.downcast::<NSDate>().ok()?;
    let seconds = date.timeIntervalSince1970();
    (seconds >= 0.0).then(|| std::time::UNIX_EPOCH + std::time::Duration::from_secs_f64(seconds))
}

/// Finder's Date Added column: Spotlight's `kMDItemDateAdded`.
pub fn date_added(path: &Path) -> Option<std::time::SystemTime> {
    metadata_date(path, "kMDItemDateAdded")
}

/// Finder's Version column: Spotlight's `kMDItemVersion`, an app's version.
pub fn version(path: &Path) -> Option<String> {
    metadata_text(path, "kMDItemVersion")
}

fn metadata(path: &Path, key: &str) -> Option<Retained<AnyObject>> {
    let url = file_url(path)?;
    NSMetadataItem::initWithURL(NSMetadataItem::alloc(), &url)?
        .valueForAttribute(&NSString::from_str(key))
}

/// Spotlight's date `key` (a `kMDItem…` name) for `path`.
pub fn metadata_date(path: &Path, key: &str) -> Option<std::time::SystemTime> {
    let date = metadata(path, key)?.downcast::<NSDate>().ok()?;
    let seconds = date.timeIntervalSince1970();
    (seconds >= 0.0).then(|| std::time::UNIX_EPOCH + std::time::Duration::from_secs_f64(seconds))
}

/// Spotlight's `key` (a `kMDItem…` name) for `path` as text: a string, a number, or a list of strings joined
/// by commas.
pub fn metadata_text(path: &Path, key: &str) -> Option<String> {
    let value = match metadata(path, key)?.downcast::<NSString>() {
        Ok(text) => return Some(text.to_string()),
        Err(value) => value,
    };
    let value = match value.downcast::<NSNumber>() {
        Ok(number) => return Some(number.stringValue().to_string()),
        Err(value) => value,
    };
    let texts: Vec<String> = value
        .downcast::<NSArray>()
        .ok()?
        .iter()
        .filter_map(|entry| entry.downcast::<NSString>().ok())
        .map(|entry| entry.to_string())
        .collect();
    (!texts.is_empty()).then(|| texts.join(", "))
}

// shortcut: an mdfind child, unsorted; upgrade to NSMetadataQuery sorted by kMDItemLastUsedDate when Recents needs Finder's order.
/// Finder's Recents: the files Spotlight saw opened in the last 30 days.
pub fn recents() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME") else {
        return Vec::new();
    };
    Command::new("mdfind")
        .arg("-onlyin")
        .arg(home)
        .arg("kMDItemLastUsedDate >= $time.today(-30)")
        .output()
        .map(|output| {
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default()
}

/// macOS has no FileManager1: Finder's reveal comes from Apple Events, so nothing is served.
pub fn serve_file_manager(
    _on_request: impl Fn(ShowRequest) + Send + Sync + 'static,
) -> std::io::Result<()> {
    Ok(())
}

/// macOS draws the icons NSWorkspace gives, which no icon theme setting changes.
pub fn icon_revision() -> u64 {
    0
}

/// Watches until it drops: dropping it closes the pipe that ends the watcher thread.
pub struct Watcher {
    _stop: io::PipeWriter,
}

fn kevent(ident: i32, filter: i16, fflags: u32, udata: usize) -> libc::kevent {
    libc::kevent {
        ident: ident as usize,
        filter,
        flags: libc::EV_ADD | libc::EV_CLEAR,
        fflags,
        data: 0,
        udata: udata as *mut libc::c_void,
    }
}

/// Calls `changed` on its own thread with the folders whose entries were added, removed or renamed, a burst at a
/// time: kqueue's `EVFILT_VNODE` on each folder. A folder that cannot be opened is left out.
pub fn watch(
    folders: Vec<PathBuf>,
    changed: impl Fn(Vec<PathBuf>) + Send + 'static,
) -> io::Result<Watcher> {
    let opened: Vec<(std::fs::File, PathBuf)> = folders
        .into_iter()
        .filter_map(|folder| {
            let file = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_EVTONLY)
                .open(&folder)
                .ok()?;
            Some((file, folder))
        })
        .collect();
    let (stopped, stop) = io::pipe()?;
    // SAFETY: kqueue takes no arguments; it returns -1 or a new descriptor that nothing else owns.
    let queue = match unsafe { libc::kqueue() } {
        -1 => return Err(io::Error::last_os_error()),
        // SAFETY: the descriptor is new and owned by this `OwnedFd` alone.
        descriptor => unsafe { OwnedFd::from_raw_fd(descriptor) },
    };
    let vnode = libc::NOTE_WRITE
        | libc::NOTE_DELETE
        | libc::NOTE_RENAME
        | libc::NOTE_ATTRIB
        | libc::NOTE_EXTEND;
    let mut changes: Vec<libc::kevent> = opened
        .iter()
        .enumerate()
        .map(|(index, (file, _))| kevent(file.as_raw_fd(), libc::EVFILT_VNODE, vnode, index))
        .collect();
    changes.push(kevent(
        stopped.as_raw_fd(),
        libc::EVFILT_READ,
        0,
        usize::MAX,
    ));
    // SAFETY: `changes` holds `changes.len()` initialized kevents, and no event list is asked for.
    let registered = unsafe {
        libc::kevent(
            queue.as_raw_fd(),
            changes.as_ptr(),
            changes.len() as i32,
            std::ptr::null_mut(),
            0,
            std::ptr::null(),
        )
    };
    if registered == -1 {
        return Err(io::Error::last_os_error());
    }
    std::thread::spawn(move || {
        let _stopped = stopped;
        let mut burst = Burst::default();
        let mut events = [kevent(0, 0, 0, 0); 8];
        loop {
            let wait = burst.wait(Instant::now()).map(|wait| libc::timespec {
                tv_sec: wait.as_secs() as libc::time_t,
                tv_nsec: wait.subsec_nanos() as libc::c_long,
            });
            let timeout = wait
                .as_ref()
                .map_or(std::ptr::null(), |wait| wait as *const _);
            // SAFETY: `events` has room for its length of kevents, and `timeout` is null or points at `wait`.
            let count = unsafe {
                libc::kevent(
                    queue.as_raw_fd(),
                    std::ptr::null(),
                    0,
                    events.as_mut_ptr(),
                    events.len() as i32,
                    timeout,
                )
            };
            if count == -1 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return;
            }
            let now = Instant::now();
            for event in &events[..count as usize] {
                // The pipe's end of file, when the `Watcher` drops, is the only event without a folder.
                let Some((_, folder)) = opened.get(event.udata as usize) else {
                    return;
                };
                burst.add(folder.clone(), now);
            }
            if let Some(folders) = burst.take_due(now) {
                changed(folders);
            }
        }
    });
    Ok(Watcher { _stop: stop })
}

/// Whether `path` is a bundle Finder shows as one item, such as an app.
pub fn is_package(path: &Path) -> bool {
    path.to_str().is_some_and(|path| {
        NSWorkspace::sharedWorkspace().isFilePackageAtPath(&NSString::from_str(path))
    })
}

/// The value of the extended attribute `name` of `path`, following a symlink; None when it has none.
pub fn attribute(path: &Path, name: &str) -> Option<Vec<u8>> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let name = std::ffi::CString::new(name).ok()?;
    // SAFETY: both strings are NUL-terminated; a null buffer of size 0 asks only for the value's size.
    let size =
        unsafe { libc::getxattr(path.as_ptr(), name.as_ptr(), std::ptr::null_mut(), 0, 0, 0) };
    let mut value = vec![0u8; usize::try_from(size).ok()?];
    // SAFETY: `value` holds `value.len()` writable bytes for the call to fill.
    let read = unsafe {
        libc::getxattr(
            path.as_ptr(),
            name.as_ptr(),
            value.as_mut_ptr().cast(),
            value.len(),
            0,
            0,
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
            true => libc::removexattr(path.as_ptr(), name.as_ptr(), 0),
            false => libc::setxattr(
                path.as_ptr(),
                name.as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
                0,
            ),
        }
    };
    match (result, std::io::Error::last_os_error()) {
        (0, _) => Ok(()),
        (_, error) if value.is_empty() && error.raw_os_error() == Some(libc::ENOATTR) => Ok(()),
        (_, error) => Err(error),
    }
}

/// macOS has no icon themes; a Malaysia theme under `$XDG_DATA_DIRS` still draws customized folders, for testing.
pub fn icon_theme_dirs() -> Vec<PathBuf> {
    std::env::var_os("XDG_DATA_DIRS")
        .map(|dirs| {
            std::env::split_paths(&dirs)
                .map(|dir| dir.join("icons"))
                .collect()
        })
        .unwrap_or_default()
}

/// macOS draws no theme icon by name.
pub fn named_icon(_names: &[&str], _size: u32) -> Option<Vec<u8>> {
    None
}

const FINDER_TAGS: &str = "com.apple.metadata:_kMDItemUserTags";

/// An item's tags: Finder's record, which every Mac app shares. An item Fushi tagged before it wrote that record shows its
/// `user.xdg.tags` until the next write.
pub fn tags(path: &Path) -> Vec<String> {
    match finder_record(path) {
        Some(entries) => entries
            .iter()
            .map(|entry| finder_name(entry).to_owned())
            .filter(|name| !name.is_empty())
            .collect(),
        None => attribute(path, crate::tags::TAGS)
            .map(|value| crate::tags::parse(&value))
            .unwrap_or_default(),
    }
}

/// Writes `tags` into Finder's record, each with its color number, and drops `user.xdg.tags`; no tags removes the record.
pub fn set_tags(path: &Path, tags: &[String]) -> io::Result<()> {
    let old = finder_record(path).unwrap_or_default();
    let entries = crate::tags::with_colored(|colored| record_entries(tags, &old, colored));
    let record = match entries.is_empty() {
        true => Vec::new(),
        false => binary_plist(&entries)?,
    };
    set_attribute(path, FINDER_TAGS, &record)?;
    set_attribute(path, crate::tags::TAGS, b"")
}

// Finder's record as its `"Name\nColor"` strings, from a binary plist; None when the item has none.
fn finder_record(path: &Path) -> Option<Vec<String>> {
    let value = attribute(path, FINDER_TAGS)?;
    // SAFETY: a null format pointer is allowed, and the data outlives the call.
    let list = unsafe {
        NSPropertyListSerialization::propertyListWithData_options_format_error(
            &NSData::with_bytes(&value),
            NSPropertyListMutabilityOptions::Immutable,
            std::ptr::null_mut(),
        )
    };
    let list = list.ok()?.downcast::<NSArray>().ok()?;
    Some(
        list.iter()
            .filter_map(|entry| entry.downcast::<NSString>().ok())
            .map(|entry| entry.to_string())
            .collect(),
    )
}

fn binary_plist(entries: &[String]) -> io::Result<Vec<u8>> {
    let strings: Vec<Retained<NSString>> = entries
        .iter()
        .map(|entry| NSString::from_str(entry))
        .collect();
    let list = NSArray::from_retained_slice(&strings);
    // SAFETY: an array of strings is a valid property list, and no write options are passed.
    let data = unsafe {
        NSPropertyListSerialization::dataWithPropertyList_format_options_error(
            &list,
            NSPropertyListFormat::BinaryFormat_v1_0,
            0,
        )
    }
    .map_err(|error| io::Error::other(error.localizedDescription().to_string()))?;
    Ok(data.to_vec())
}

// Finder's record entries, `"Name\nColor"`, for `tags`: each color from Settings ▸ Tags' `colored`, else the one the item's
// `old` entries gave that name, else none, as macOS writes a colorless tag.
fn record_entries(tags: &[String], old: &[String], colored: &[(String, TagColor)]) -> Vec<String> {
    tags.iter()
        .map(|tag| {
            let color = colored
                .iter()
                .find(|(name, _)| name == tag)
                .map(|(_, color)| finder_number(*color).to_string())
                .or_else(|| {
                    old.iter()
                        .filter_map(|entry| entry.split_once('\n'))
                        .find(|(name, _)| name == tag)
                        .map(|(_, color)| color.to_owned())
                })
                .unwrap_or_else(|| "0".to_owned());
            format!("{tag}\n{color}")
        })
        .collect()
}

// The tag's name in one of Finder's record entries.
fn finder_name(entry: &str) -> &str {
    entry.split_once('\n').map_or(entry, |(name, _)| name)
}

// Finder's numbers in its record, as macOS writes them: 0 none, 1 gray, 2 green, 3 purple, 4 blue, 5 yellow, 6 red,
// 7 orange.
fn finder_number(color: TagColor) -> u8 {
    [6, 7, 5, 2, 4, 3, 1][color as usize]
}

// Fushi's record, as on Linux, and Finder's: its JSON, which IconServices reads only beside FinderInfo's custom icon
// flag (folder-customization.md §4).
const FOLDER_RECORD: &str = "user.fushi.folder";
const FINDER_RECORD: &str = "com.apple.icon.folder#S";
const FINDER_INFO: &str = "com.apple.FinderInfo";
const HAS_CUSTOM_ICON: u16 = 0x0400;
const IS_STATIONERY: u16 = 0x0800;

#[derive(Default, serde::Deserialize, serde::Serialize)]
struct FinderFolder {
    #[serde(skip_serializing_if = "Option::is_none")]
    sym: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    emoji: Option<String>,
}

fn finder_folder(adornment: &Adornment) -> Option<FinderFolder> {
    match adornment {
        Adornment::Figure(_) => None,
        Adornment::Symbol(name) => Some(FinderFolder {
            sym: Some(name.clone()),
            emoji: None,
        }),
        Adornment::Emoji(emoji) => Some(FinderFolder {
            sym: None,
            emoji: Some(emoji.clone()),
        }),
    }
}

fn from_finder(record: &[u8]) -> Option<Adornment> {
    let folder: FinderFolder = serde_json::from_slice(record).ok()?;
    match (folder.sym, folder.emoji) {
        (_, Some(emoji)) => Some(Adornment::Emoji(emoji)),
        (Some(symbol), None) => Some(Adornment::Symbol(symbol)),
        (None, None) => None,
    }
}

pub fn folder_adornment(path: &Path) -> Option<Adornment> {
    attribute(path, FOLDER_RECORD)
        .and_then(|value| Adornment::parse(&value))
        .or_else(|| from_finder(&attribute(path, FINDER_RECORD)?))
}

/// Writes the folder's figure or emoji in Fushi's record and in Finder's; None removes both.
pub fn set_folder_adornment(path: &Path, adornment: Option<&Adornment>) -> io::Result<()> {
    set_attribute(
        path,
        FOLDER_RECORD,
        adornment.map_or("", Adornment::value).as_bytes(),
    )?;
    let finder = adornment.and_then(finder_folder);
    let json = finder
        .as_ref()
        .map(serde_json::to_vec)
        .transpose()
        .map_err(io::Error::other)?
        .unwrap_or_default();
    set_attribute(path, FINDER_RECORD, &json)?;
    set_finder_flag(
        path,
        HAS_CUSTOM_ICON,
        finder.is_some() || path.join("Icon\r").exists(),
    )?;
    if let Some(path) = path.to_str() {
        NSWorkspace::sharedWorkspace().noteFileSystemChanged_(&NSString::from_str(path));
    }
    Ok(())
}

// FinderInfo's finderFlags, the big-endian word at byte 8 (Files.h `FileInfo`).
fn finder_flag(path: &Path, flag: u16) -> bool {
    attribute(path, FINDER_INFO)
        .is_some_and(|info| info.len() >= 10 && u16::from_be_bytes([info[8], info[9]]) & flag != 0)
}

fn set_finder_flag(path: &Path, flag: u16, on: bool) -> io::Result<()> {
    let mut info = attribute(path, FINDER_INFO).unwrap_or_default();
    info.resize(32, 0);
    let flags = u16::from_be_bytes([info[8], info[9]]);
    let flags = match on {
        true => flags | flag,
        false => flags & !flag,
    };
    info[8..10].copy_from_slice(&flags.to_be_bytes());
    let empty = info.iter().all(|byte| *byte == 0);
    set_attribute(path, FINDER_INFO, if empty { &[] } else { &info })
}

/// Finder's records are what other apps read on macOS: nothing else is named.
pub fn set_folder_icon_name(_path: &Path, _name: Option<&str>) -> io::Result<()> {
    Ok(())
}

/// Whether the item shows an image of its own: the custom icon flag without Finder's symbol record.
pub fn has_custom_icon(path: &Path) -> bool {
    finder_flag(path, HAS_CUSTOM_ICON) && attribute(path, FINDER_RECORD).is_none()
}

/// Get Info's «Plantilla» (Stationery pad): FinderInfo's `kIsStationery`; None where it cannot be read.
pub fn stationery(path: &Path) -> Option<bool> {
    Some(finder_flag(path, IS_STATIONERY))
}

pub fn set_stationery(path: &Path, on: bool) -> io::Result<()> {
    set_finder_flag(path, IS_STATIONERY, on)
}

/// Get Info's «Bloqueado» (Locked): BSD's user immutable flag, which Finder sets; None where it cannot be read.
pub fn locked(path: &Path) -> Option<bool> {
    use std::os::macos::fs::MetadataExt;
    Some(std::fs::metadata(path).ok()?.st_flags() & libc::UF_IMMUTABLE != 0)
}

pub fn set_locked(path: &Path, on: bool) -> io::Result<()> {
    use std::os::macos::fs::MetadataExt;
    use std::os::unix::ffi::OsStrExt;
    let flags = std::fs::metadata(path)?.st_flags();
    let flags = match on {
        true => flags | libc::UF_IMMUTABLE,
        false => flags & !libc::UF_IMMUTABLE,
    };
    let path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: the path is NUL-terminated and outlives the call.
    match unsafe { libc::chflags(path.as_ptr(), flags) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

/// NSWorkspace gives files images of their own too.
pub const FILE_ICONS: bool = true;

/// Gives the item an image of its own through NSWorkspace, as Finder's Paste in Get Info; None removes it.
pub fn set_custom_icon(path: &Path, png: Option<&[u8]>) -> io::Result<()> {
    let image = png
        .map(|png| {
            NSImage::initWithData(NSImage::alloc(), &objc2_foundation::NSData::with_bytes(png))
                .ok_or(io::ErrorKind::InvalidData)
        })
        .transpose()?;
    let path_text = NSString::from_str(path.to_str().ok_or(io::ErrorKind::InvalidInput)?);
    let workspace = NSWorkspace::sharedWorkspace();
    if !workspace.setIcon_forFile_options(
        image.as_deref(),
        &path_text,
        objc2_app_kit::NSWorkspaceIconCreationOptions::empty(),
    ) {
        return Err(io::Error::other("NSWorkspace did not set the icon"));
    }
    workspace.noteFileSystemChanged_(&path_text);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negations_and_any_groups_become_spotlight_operators() {
        let query = crate::search::parse("kind:pdf OR kind:image -tag:Rojo", 0);
        assert_eq!(
            spotlight_predicate(&query),
            "(kMDItemContentTypeTree == \"com.adobe.pdf\" || kMDItemContentTypeTree == \"public.image\") && \
             !(kMDItemUserTags == \"Rojo\"cd)"
        );
    }

    #[test]
    fn a_saved_search_keeps_finders_keys_and_reads_back_as_typed() {
        let path = std::env::temp_dir().join(format!("fushi-{}.savedSearch", std::process::id()));
        save_search(&path, "a<b & c kind:pdf", Path::new("/tmp/Fotos & más")).unwrap();
        let plist = std::fs::read_to_string(&path).unwrap();
        assert!(plist.contains("<key>RawQuery</key>"));
        assert!(plist.contains("kMDItemContentTypeTree == \"com.adobe.pdf\""));
        assert_eq!(
            read_saved_search(&path),
            Some(("a<b & c kind:pdf".into(), PathBuf::from("/tmp/Fotos & más")))
        );
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_finder_raw_query_becomes_the_keywords_fushi_can_express() {
        let crate::search::Criterion::Date(_, _, today) =
            crate::search::parse("modified:2026-11-30", 0).criteria[0]
        else {
            unreachable!()
        };
        assert_eq!(
            predicate_keywords(
                r#"(kMDItemContentTypeTree = "public.image"cd) && (kMDItemFSContentChangeDate >= $time.today(-7)) && (kMDItemDisplayName = "*viaje*"cdw) && (kMDItemUserTags = "Rojo"cd)"#,
                today
            ),
            r#"kind:image modified:>=2026-11-23 name:"viaje" tag:"Rojo""#
        );
        assert_eq!(
            predicate_keywords(
                r#"(kMDItemLastUsedDate = "*") && ((kMDItemContentTypeTree = public.content) || (kMDItemContentTypeTree = public.archive))"#,
                today
            ),
            "kind:document OR kind:archive"
        );
        assert_eq!(
            predicate_keywords(
                r#"(kMDItemContentTypeTree = public.content) || (kMDItemContentTypeTree = "com.microsoft.*"cdw)"#,
                today
            ),
            ""
        );
        assert_eq!(
            predicate_keywords(
                "kMDItemFSCreationDate < $time.iso(2026-01-05T00:00:00Z)",
                today
            ),
            "created:<2026-01-05"
        );
        assert_eq!(
            predicate_keywords(
                r#"((kMDItemContentTypeTree = public.image) || (kMDItemContentTypeTree = "com.adobe.pdf"cd)) && (kMDItemUserTags != "Rojo"cd) && !(kMDItemDisplayName = "*borrador*"cd)"#,
                today
            ),
            r#"kind:image OR kind:pdf -tag:"Rojo" -name:"borrador""#
        );
        assert_eq!(saved_scope(Some("kMDQueryScopeComputer")), this_computer());
    }

    #[test]
    fn a_query_with_criteria_becomes_a_spotlight_predicate() {
        let query = crate::search::parse("a*b kind:pdf tag:Rojo modified:2026-11-30", 0);
        assert_eq!(
            spotlight_query(&query),
            "(kMDItemFSName == \"*a\\*b*\"cd || kMDItemTextContent == \"a\\*b*\"cdw) && \
             kMDItemContentTypeTree == \"com.adobe.pdf\" && kMDItemUserTags == \"Rojo\"cd && \
             (kMDItemFSContentChangeDate >= $time.iso(2026-11-30) && \
             kMDItemFSContentChangeDate < $time.iso(2026-12-01))"
        );
        assert_eq!(
            spotlight_query(&crate::search::parse("two words", 0)),
            "two words"
        );
        assert_eq!(iso_date(-1), "1969-12-31");
    }

    #[test]
    fn a_hidden_extension_shows_only_while_all_extensions_are_shown() {
        let path = std::env::temp_dir().join(format!("fushi-hidden-{}.txt", std::process::id()));
        std::fs::write(&path, b"x").unwrap();
        let url = NSURL::fileURLWithPath(&NSString::from_str(path.to_str().unwrap()));
        // SAFETY: the key is a valid NSURLResourceKey and takes an NSNumber.
        unsafe {
            url.setResourceValue_forKey_error(
                Some(&NSNumber::new_bool(true)),
                NSURLHasHiddenExtensionKey,
            )
        }
        .unwrap();
        let stem = format!("fushi-hidden-{}", std::process::id());
        assert!(hides_extension(&path));
        assert_eq!(display_name(&path), stem);
        show_all_extensions(true);
        assert!(!hides_extension(&path));
        assert_eq!(display_name(&path), format!("{stem}.txt"));
        show_all_extensions(false);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn finders_entries_take_settings_colors_then_the_old_record_then_none() {
        let colored = [
            ("Rojo".to_owned(), TagColor::Red),
            ("Gris".to_owned(), TagColor::Gray),
        ];
        let tags = ["Rojo", "Proyecto", "Trabajo", "Gris"].map(str::to_owned);
        let old = ["Proyecto\n3", "Rojo\n4"].map(str::to_owned);
        assert_eq!(
            record_entries(&tags, &old, &colored),
            ["Rojo\n6", "Proyecto\n3", "Trabajo\n0", "Gris\n1"]
        );
        assert_eq!(finder_name("Rojo\n6"), "Rojo");
        assert_eq!(finder_name("Rojo"), "Rojo");
    }

    // `["Rojo\n6", "Azul\n4"]` as a binary plist, the way Finder writes it.
    const RECORD: &[u8] = b"bplist00\xa2\x01\x02VRojo\n6VAzul\n4\x08\x0b\x12\0\0\0\0\0\0\x01\x01\0\0\0\0\0\0\0\x03\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x19";

    #[test]
    fn set_tags_writes_finders_record_and_reads_it_back() {
        use crate::tags::TagColor;
        let file = std::env::temp_dir().join(format!("fushi-tag-record-{}", std::process::id()));
        std::fs::write(&file, b"").unwrap();
        crate::tags::set_colored(vec![("Rojo".to_owned(), TagColor::Red)]);
        let tags = ["Rojo", "Trabajo"].map(str::to_owned);
        set_tags(&file, &tags).unwrap();
        assert_eq!(finder_record(&file).unwrap(), ["Rojo\n6", "Trabajo\n0"]);
        assert_eq!(crate::tags::tags(&file), tags);
        assert_eq!(attribute(&file, crate::tags::TAGS), None);
        set_tags(&file, &[]).unwrap();
        assert_eq!(attribute(&file, FINDER_TAGS), None);
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn an_item_with_both_records_takes_finders_and_drops_fushis_on_the_next_write() {
        let file = std::env::temp_dir().join(format!("fushi-both-records-{}", std::process::id()));
        std::fs::write(&file, b"").unwrap();
        set_attribute(&file, crate::tags::TAGS, b"Verde,Trabajo").unwrap();
        set_attribute(&file, FINDER_TAGS, RECORD).unwrap();
        assert_eq!(crate::tags::tags(&file), ["Rojo", "Azul"]);
        crate::tags::set_colored(Vec::new());
        set_tags(&file, &["Azul", "Trabajo"].map(str::to_owned)).unwrap();
        assert_eq!(finder_record(&file).unwrap(), ["Azul\n4", "Trabajo\n0"]);
        assert_eq!(attribute(&file, crate::tags::TAGS), None);
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn finders_tag_record_gives_an_item_its_tags_and_their_dots() {
        let file = std::env::temp_dir().join(format!("fushi-finder-tags-{}", std::process::id()));
        std::fs::write(&file, b"").unwrap();
        set_attribute(&file, FINDER_TAGS, RECORD).unwrap();
        let tags = crate::tags::tags(&file);
        assert_eq!(tags, ["Rojo", "Azul"]);
        use crate::tags::TagColor;
        crate::tags::set_colored(
            [("Rojo", TagColor::Red), ("Azul", TagColor::Blue)]
                .map(|(name, color)| (name.to_owned(), color))
                .to_vec(),
        );
        let blue = (TagColor::Blue.rgba(), TagColor::Blue.rim());
        assert_eq!(crate::tags::dots(&tags).first(), Some(&blue));
        assert_eq!(crate::tags::dots(&tags).len(), 2);
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn whole_disk_drops_the_slice() {
        assert_eq!(whole_disk("/dev/disk5s1"), "disk5");
        assert_eq!(whole_disk("/dev/disk12s3s1"), "disk12");
        assert_eq!(whole_disk("/dev/disk4"), "disk4");
    }

    #[test]
    fn finders_record_holds_the_symbol_or_the_emoji() {
        let dog = Adornment::Symbol("dog.fill".into());
        let json = serde_json::to_vec(&finder_folder(&dog).unwrap()).unwrap();
        assert_eq!(json, br#"{"sym":"dog.fill"}"#);
        assert_eq!(from_finder(&json), Some(dog));
        let emoji = Adornment::Emoji("😍".into());
        let json = serde_json::to_vec(&finder_folder(&emoji).unwrap()).unwrap();
        assert_eq!(from_finder(&json), Some(emoji));
        assert!(finder_folder(&Adornment::Figure("folder-code".into())).is_none());
        assert!(symbol_image("dog.fill").is_some());
        assert!(symbol_image("no.such.symbol").is_none());
    }

    #[test]
    fn a_folders_records_survive_a_round_trip() {
        let folder = std::env::temp_dir().join(format!("fushi-adornment-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let star = Adornment::Symbol("star.fill".into());
        set_folder_adornment(&folder, Some(&star)).unwrap();
        assert_eq!(folder_adornment(&folder), Some(star));
        assert!(attribute(&folder, FINDER_RECORD).is_some());
        assert!(!has_custom_icon(&folder));
        set_folder_adornment(&folder, None).unwrap();
        assert_eq!(folder_adornment(&folder), None);
        assert_eq!(attribute(&folder, FINDER_INFO), None);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_folders_image_outlasts_its_records_until_it_is_removed() {
        // A 1 × 1 transparent PNG.
        const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89\0\0\0\nIDATx\x9cc\0\x01\0\0\x05\0\x01\r\n-\xb4\0\0\0\0IEND\xaeB`\x82";
        let folder = std::env::temp_dir().join(format!("fushi-image-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        set_custom_icon(&folder, Some(PNG)).unwrap();
        assert!(has_custom_icon(&folder) && folder.join("Icon\r").exists());
        set_folder_adornment(&folder, None).unwrap();
        assert!(has_custom_icon(&folder));
        set_custom_icon(&folder, None).unwrap();
        assert!(!has_custom_icon(&folder));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_thumbnail_starts_at_its_quicklook_extensions_minimum() {
        let folder = std::env::temp_dir().join(format!("fushi-minimum-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        for (name, minimum) in [
            ("a.txt", 33.0),
            ("a.sh", 33.0),
            ("a.json", 33.0),
            ("a.jpg", 0.0),
            ("a.svg", 0.0),
            ("a.mov", 0.0),
            ("a.pdf", 17.0),
            ("a.html", 17.0),
        ] {
            std::fs::write(folder.join(name), b"").unwrap();
            assert_eq!(thumbnail_minimum(&folder.join(name)), minimum, "{name}");
        }
        std::fs::remove_dir_all(folder).unwrap();
    }
}
