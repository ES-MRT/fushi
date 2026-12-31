//! iPhone, iPad and iPod touch over USB and Wi-Fi through Fushi's own usbmuxd, lockdownd, TLS and service clients,
//! the same on Linux and macOS (docs/ios-devices.md). Fushi reads the media folder and copies from it; it never pairs
//! and never writes to the device's files.

mod afc;
// shortcut: restoring a backup and changing its password run only against the device the tests play, held in
// the window until the owner approves them on a real device.
#[cfg_attr(not(test), allow(dead_code))]
pub mod backup;
mod crypto;
mod curl;
#[cfg(test)]
pub mod fake;
mod lockdown;
// shortcut: restore runs only against the device the tests play; the window holds Restore until the owner
// approves it on a real device, then it needs a libirecovery `Restorable` and ASR.
#[cfg_attr(not(test), allow(dead_code))]
mod restore;
mod services;
pub mod software;
mod tls;
mod usbmux;
mod wifi;

use std::collections::HashMap;
use std::fs;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use crate::platform::lock;
use crate::plist;
use afc::Afc;
pub use afc::Info;
pub use lockdown::Link;
use lockdown::{Attachment, Lockdown, MISSING_PAIR_RECORD, Refused};

/// The URI scheme of a device's files, GVfs's: `afc://<udid>/DCIM/100APPLE`.
pub const SCHEME: &str = "afc";

/// Whether Fushi can read the device, and why not.
#[derive(Clone, Debug, PartialEq)]
pub enum Access {
    Ready,
    /// No pair record: the device was never trusted on this computer.
    NotTrusted,
    /// The device wants its passcode first.
    Locked,
    /// It was unplugged or ejected.
    Disconnected,
    /// Anything else, by its message.
    Failed(String),
}

/// A device on USB, as the sidebar and its page show it.
#[derive(Clone, Debug, PartialEq)]
pub struct Phone {
    pub udid: String,
    /// How usbmuxd reaches it now: USB, Wi-Fi or both.
    pub links: Vec<Link>,
    pub name: String,
    /// lockdownd's `DeviceClass`: "iPhone", "iPad", "iPod".
    pub class: String,
    /// The model identifier (`iPhone3,1`); empty until a session reads it.
    pub model: String,
    pub version: String,
    pub access: Access,
    /// Bytes on the data partition and free on it.
    pub capacity: Option<(u64, u64)>,
    pub battery: Option<i64>,
    /// What the device keeps for Finder's page: lockdownd's backup and Wi-Fi settings.
    pub settings: Settings,
}

/// The device's own settings the General tab shows; Fushi writes only `wifi`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Settings {
    /// `com.apple.mobile.backup` `CloudBackupEnabled`.
    pub cloud_backup: bool,
    /// `com.apple.mobile.backup` `WillEncrypt`: local backups are encrypted with a password the device keeps.
    pub encrypted: bool,
    /// `com.apple.mobile.wireless_lockdown` `EnableWifiConnections`.
    pub wifi: bool,
}

/// The name Finder shows for a model identifier (`iPhone3,1` → iPhone 4); the identifier itself for one not listed.
pub fn model_name(product_type: &str) -> String {
    // shortcut: the models that run the iOS versions Fushi was measured on and their neighbours; extend as needed.
    const NAMES: [(&str, &str); 24] = [
        ("iPhone1,1", "iPhone"),
        ("iPhone1,2", "iPhone 3G"),
        ("iPhone2,1", "iPhone 3GS"),
        ("iPhone3,1", "iPhone 4"),
        ("iPhone3,2", "iPhone 4"),
        ("iPhone3,3", "iPhone 4"),
        ("iPhone4,1", "iPhone 4s"),
        ("iPhone5,1", "iPhone 5"),
        ("iPhone5,2", "iPhone 5"),
        ("iPhone5,3", "iPhone 5c"),
        ("iPhone5,4", "iPhone 5c"),
        ("iPhone6,1", "iPhone 5s"),
        ("iPhone6,2", "iPhone 5s"),
        ("iPhone7,1", "iPhone 6 Plus"),
        ("iPhone7,2", "iPhone 6"),
        ("iPhone8,1", "iPhone 6s"),
        ("iPhone8,2", "iPhone 6s Plus"),
        ("iPhone8,4", "iPhone SE"),
        ("iPod4,1", "iPod touch"),
        ("iPod5,1", "iPod touch"),
        ("iPad2,1", "iPad 2"),
        ("iPad2,5", "iPad mini"),
        ("iPad3,1", "iPad"),
        ("iPad3,4", "iPad"),
    ];
    NAMES
        .iter()
        .find(|(id, _)| *id == product_type)
        .map_or_else(|| product_type.to_owned(), |(_, name)| (*name).to_owned())
}

/// Whether `error` means the connection to the device broke: it was unplugged, or usbmuxd went away.
pub fn connection_lost(error: &io::Error) -> bool {
    use io::ErrorKind::*;
    matches!(
        error.kind(),
        UnexpectedEof | BrokenPipe | ConnectionReset | ConnectionAborted | NotConnected
    )
}

/// The access an error means.
pub fn access_of(error: &io::Error) -> Access {
    if connection_lost(error) {
        return Access::Disconnected;
    }
    let code = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<Refused>())
        .map(|refused| refused.0.as_str());
    match code {
        Some(
            "UserDeniedPairing"
            | "PairingDialogResponsePending"
            | "InvalidHostID"
            | "SessionInactive"
            | MISSING_PAIR_RECORD,
        ) => Access::NotTrusted,
        Some("PasswordProtected") => Access::Locked,
        _ => Access::Failed(error.to_string()),
    }
}

// What lockdownd tells anyone, then what a session adds.
fn describe(udid: &str) -> Phone {
    let mut phone = Phone {
        udid: udid.to_owned(),
        links: Vec::new(),
        name: String::new(),
        class: String::new(),
        model: String::new(),
        version: String::new(),
        access: Access::Ready,
        capacity: None,
        battery: None,
        settings: Settings::default(),
    };
    let text = |lockdown: &mut Lockdown, domain: Option<&str>, key: &str| match lockdown
        .value(domain, Some(key))
    {
        Ok(plist::Value::String(text)) => text,
        _ => String::new(),
    };
    let number = |lockdown: &mut Lockdown, domain: &str, key: &str| match lockdown
        .value(Some(domain), Some(key))
    {
        Ok(plist::Value::Int(n)) => Some(n),
        _ => None,
    };
    let mut lockdown = match Lockdown::connect(udid) {
        Ok(lockdown) => lockdown,
        Err(error) => {
            phone.access = access_of(&error);
            return phone;
        }
    };
    phone.name = text(&mut lockdown, None, "DeviceName");
    phone.version = text(&mut lockdown, None, "ProductVersion");
    phone.class = text(&mut lockdown, None, "DeviceClass");
    match lockdown.start_session() {
        Ok(()) => {
            let session = &mut lockdown;
            phone.model = text(session, None, "ProductType");
            const DISK: &str = "com.apple.disk_usage";
            let total = number(session, DISK, "TotalDataCapacity");
            let free = number(session, DISK, "AmountDataAvailable");
            phone.capacity = total
                .zip(free)
                .map(|(total, free)| (total as u64, free as u64));
            phone.battery = number(
                session,
                "com.apple.mobile.battery",
                "BatteryCurrentCapacity",
            );
            phone.settings = settings(session);
            wifi::remember(&text(session, None, "WiFiAddress"), udid);
        }
        Err(error) => phone.access = access_of(&error),
    }
    phone
}

fn settings(session: &mut Lockdown) -> Settings {
    let mut flag = |domain: &str, key: &str| {
        matches!(
            session.value(Some(domain), Some(key)),
            Ok(plist::Value::Bool(true))
        )
    };
    Settings {
        cloud_backup: flag("com.apple.mobile.backup", "CloudBackupEnabled"),
        encrypted: flag("com.apple.mobile.backup", "WillEncrypt"),
        wifi: flag(
            "com.apple.mobile.wireless_lockdown",
            "EnableWifiConnections",
        ),
    }
}

type Subscriber = Weak<dyn Fn(Vec<Phone>) + Send + Sync>;

#[derive(Default)]
struct Registry {
    phones: Vec<Phone>,
    subscribers: Vec<Subscriber>,
    // The folders listings found, by device and path: an icon is drawn from the path alone.
    folders: std::collections::HashSet<(String, String)>,
    // Devices ejected from the sidebar: hidden until they are plugged in again.
    ejected: Vec<String>,
    // The devices attached and not detached since, with the number of that plug and the links that reach them, so a
    // describe that ends after an unplug is dropped, also when the device is back, and a device on USB and Wi-Fi at
    // once is one row.
    attached: HashMap<String, (u64, Vec<Link>)>,
    plugs: u64,
    // One AFC connection per device, reused across reads; dropped on its first error.
    files: HashMap<String, Arc<Mutex<Afc>>>,
}

fn registry() -> &'static Mutex<Registry> {
    static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        // usbmuxd pushes each USB attach and detach and the browse each Wi-Fi one, each on a thread of its own: the
        // first events may arrive before this registry exists.
        wifi::start(heard);
        std::thread::spawn(|| usbmux::subscribe(heard));
        Mutex::default()
    })
}

fn publish(registry: &mut Registry) {
    let phones = shown(registry);
    registry.subscribers.retain(|subscriber| {
        subscriber
            .upgrade()
            .inspect(|changed| changed(phones.clone()))
            .is_some()
    });
}

// A describe runs on a thread of its own, so a slow device holds no other.
fn heard(attachment: Attachment) {
    let mut registry = lock(registry());
    match attachment {
        Attachment::Attached(udid, link) => {
            registry.plugs += 1;
            let plug = registry.plugs;
            let (_, links) = registry
                .attached
                .entry(udid.clone())
                .or_insert_with(|| (plug, Vec::new()));
            let first = links.is_empty();
            if !links.contains(&link) {
                links.push(link);
            }
            let links = links.clone();
            registry.ejected.retain(|ejected| *ejected != udid);
            // The connection kept for browsing may ride the other link: the next read reopens it on the best one.
            registry.files.remove(&udid);
            match first {
                true => {
                    std::thread::spawn(move || keep_described(udid, plug));
                }
                false => {
                    set_links(&mut registry, &udid, links);
                }
            }
        }
        Attachment::Detached(udid, link) => {
            let (_, links) = registry.attached.entry(udid.clone()).or_default();
            links.retain(|known| *known != link);
            let left = links.clone();
            registry.files.remove(&udid);
            if left.is_empty() {
                registry.attached.remove(&udid);
                registry.phones.retain(|phone| phone.udid != udid);
                registry.folders.retain(|(on, _)| *on != udid);
            }
            set_links(&mut registry, &udid, left);
        }
    }
}

fn set_links(registry: &mut Registry, udid: &str, links: Vec<Link>) {
    for phone in registry
        .phones
        .iter_mut()
        .filter(|phone| phone.udid == udid)
    {
        phone.links = links.clone();
    }
    publish(registry);
}

// Describes the device, and again every few seconds while it waits to be unlocked or trusted, as long as it stays
// attached: a locked device shows its files once the person unlocks it.
fn keep_described(udid: String, plug: u64) {
    loop {
        let mut phone = describe(&udid);
        // A device on Wi-Fi that sleeps between its announcements is not reached at once: it gets no nameless row,
        // it is asked again until it answers or leaves.
        let unreached = phone.name.is_empty() && matches!(phone.access, Access::Failed(_));
        let waiting = matches!(phone.access, Access::Locked | Access::NotTrusted);
        let asleep;
        {
            let mut registry = lock(registry());
            let Some((_, links)) = registry.attached.get(&udid).filter(|(now, _)| *now == plug)
            else {
                return;
            };
            phone.links = links.clone();
            asleep = unreached && phone.links == [Link::Wifi];
            if !asleep && !registry.phones.contains(&phone) {
                registry.phones.retain(|known| known.udid != phone.udid);
                registry.phones.push(phone);
                publish(&mut registry);
            }
        }
        if !asleep && !waiting {
            return;
        }
        std::thread::sleep(Duration::from_secs(3));
    }
}

/// Keeps a `watch` going while it lives.
pub type Watch = Arc<dyn Fn(Vec<Phone>) + Send + Sync>;

/// Calls `changed` with every device now and on each change while the returned handle lives.
pub fn watch(changed: impl Fn(Vec<Phone>) + Send + Sync + 'static) -> Watch {
    let changed: Watch = Arc::new(changed);
    let mut registry = lock(registry());
    changed(shown(&registry));
    registry.subscribers.push(Arc::downgrade(&changed));
    changed
}

/// The device with `udid`, if it is attached.
pub fn phone(udid: &str) -> Option<Phone> {
    shown(&lock(registry()))
        .into_iter()
        .find(|phone| phone.udid == udid)
}

fn shown(registry: &Registry) -> Vec<Phone> {
    registry
        .phones
        .iter()
        .filter(|phone| !registry.ejected.contains(&phone.udid))
        .cloned()
        .collect()
}

/// Finder's Eject for a device: its connection closes and it leaves the sidebar until it is plugged in again.
pub fn eject(udid: &str) {
    let mut registry = lock(registry());
    registry.files.remove(udid);
    registry.folders.retain(|(on, _)| on != udid);
    registry.ejected.push(udid.to_owned());
    publish(&mut registry);
}

// The device with `udid`, if it is attached and readable.
fn ready(udid: &str) -> io::Result<Phone> {
    let phone = phone(udid).ok_or_else(|| {
        io::Error::new(io::ErrorKind::NotConnected, "the device is not connected")
    })?;
    if phone.access != Access::Ready {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{:?}", phone.access),
        ));
    }
    Ok(phone)
}

/// Runs `work` on the device's AFC connection, opening one if needed; an error drops it so the next call reconnects.
fn with_files<T>(udid: &str, work: impl FnOnce(&mut Afc) -> io::Result<T>) -> io::Result<T> {
    let phone = ready(udid)?;
    let shared = lock(registry()).files.get(udid).cloned();
    let shared = match shared {
        Some(shared) => shared,
        None => {
            let shared = Arc::new(Mutex::new(Afc::connect(&phone.udid)?));
            lock(registry())
                .files
                .insert(udid.to_owned(), shared.clone());
            shared
        }
    };
    let result = work(&mut lock(&shared));
    if result.as_ref().is_err_and(|error| {
        !matches!(
            error.kind(),
            io::ErrorKind::NotFound | io::ErrorKind::Interrupted
        )
    }) {
        lock(registry()).files.remove(udid);
    }
    result
}

/// One entry of a device folder.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub info: Info,
}

/// The entries of `path` (absolute, from the media root), each with its info.
pub fn list(udid: &str, path: &str) -> io::Result<Vec<Entry>> {
    let entries = with_files(udid, |files| entries(files, path))?;
    let folders = entries
        .iter()
        .filter(|entry| entry.info.is_dir)
        .map(|entry| (udid.to_owned(), join(path, &entry.name)));
    lock(registry()).folders.extend(folders);
    Ok(entries)
}

// An entry gone or closed to AFC since ReadDir is skipped; any other failure fails the listing, so a copy never
// passes over an item it could not read.
fn entries(files: &mut Afc, path: &str) -> io::Result<Vec<Entry>> {
    files
        .read_dir(path)?
        .into_iter()
        .filter_map(|name| match files.info(&join(path, &name)) {
            Ok(info) => Some(Ok(Entry { name, info })),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                ) =>
            {
                None
            }
            Err(error) => Some(Err(error)),
        })
        .collect()
}

/// Whether a listing found `path` on the device to be a folder.
pub fn is_folder(udid: &str, path: &str) -> bool {
    path == "/"
        || lock(registry())
            .folders
            .contains(&(udid.to_owned(), path.to_owned()))
}

/// Where backups go: `FUSHI_BACKUP_DIR` when set (the lab's live tests), else `platform::backups_dir`.
pub fn backups_root() -> std::path::PathBuf {
    std::env::var_os("FUSHI_BACKUP_DIR").map_or_else(crate::platform::backups_dir, Into::into)
}

/// Backs up the device with `udid` into `backups_root()`; `progress` gets the percent done and stops it by
/// returning false.
pub fn back_up(udid: &str, progress: &mut dyn FnMut(f64) -> bool) -> io::Result<()> {
    backup::run(&ready(udid)?.udid, &backups_root(), progress)
}

/// When this computer last backed up the device, if a backup of it finished.
pub fn last_backup(udid: &str) -> Option<std::time::SystemTime> {
    backup::made(&backups_root().join(udid))
}

/// Turns Finder's «Show this iPhone when on Wi-Fi» on or off on the device, then reads its settings again.
pub fn set_wifi(udid: &str, on: bool) -> io::Result<()> {
    let mut lockdown = Lockdown::connect(&ready(udid)?.udid)?;
    lockdown.start_session()?;
    lockdown.set_wifi(on)?;
    let settings = settings(&mut lockdown);
    let mut registry = lock(registry());
    for phone in registry
        .phones
        .iter_mut()
        .filter(|phone| phone.udid == udid)
    {
        phone.settings = settings;
    }
    publish(&mut registry);
    Ok(())
}

/// The apps that share files with this computer, as bundle id and name, by name.
pub fn shared_apps(udid: &str) -> io::Result<Vec<(String, String)>> {
    services::shared_apps(&ready(udid)?.udid)
}

/// The newest iOS release for the device, from Apple's catalog: today's answer unless `asked` for anew.
pub fn latest_release(udid: &str, asked: bool) -> io::Result<software::Release> {
    software::latest(&ready(udid)?.model, asked)
}

/// Whether Apple signs `release` for this device today; reads the device's board and ECID, writes nothing.
pub fn release_signed(udid: &str, release: &software::Release) -> io::Result<bool> {
    let (board, ecid) = chip(udid)?;
    software::signed(release, &board, ecid)
}

// The device's board and ECID, for a signing request, which is an image3 device's: to one for a later device Apple
// would answer that it does not sign.
fn chip(udid: &str) -> io::Result<(String, u64)> {
    let mut lockdown = Lockdown::connect(&ready(udid)?.udid)?;
    lockdown.start_session()?;
    if let Ok(plist::Value::Bool(true)) = lockdown.value(None, Some("Image4Supported")) {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let missing = |key: &str| invalid(&format!("no {key}"));
    let board = match lockdown.value(None, Some("HardwareModel"))? {
        plist::Value::String(board) => board,
        _ => return Err(missing("HardwareModel")),
    };
    match lockdown.value(None, Some("UniqueChipID"))? {
        plist::Value::Int(ecid) => Ok((board, ecid as u64)),
        _ => Err(missing("UniqueChipID")),
    }
}

/// The info of one path.
pub fn info(udid: &str, path: &str) -> io::Result<Info> {
    with_files(udid, |files| files.info(path))
}

/// Bytes free on the media partition.
pub fn free_space(udid: &str) -> Option<u64> {
    with_files(udid, |files| {
        Ok(files
            .device_info()?
            .get("FSFreeBytes")
            .and_then(|n| n.parse().ok()))
    })
    .ok()
    .flatten()
}

/// `path` on the device joined with `name`.
pub fn join(path: &str, name: &str) -> String {
    format!("{}/{name}", path.trim_end_matches('/'))
}

/// Copies `path` (a file, or a folder and all in it) from the device to `target`, which must not exist; `progress`
/// gets the bytes copied so far and stops the copy by returning false.
pub fn copy_out(
    udid: &str,
    path: &str,
    target: &Path,
    progress: &mut dyn FnMut(u64) -> bool,
) -> io::Result<u64> {
    // A copy reads on a connection of its own, so browsing the device does not wait for it to end.
    let phone = ready(udid)?;
    let mut files = Afc::connect(&phone.udid)?;
    let mut done = 0;
    crate::ops::make_item(target, |target| {
        copy_into(&mut files, path, target, &mut done, progress)
    })?;
    Ok(done)
}

/// One connection to a device's files, for a copy of many: each file would otherwise open one of its own.
pub struct Files(Afc);

impl Files {
    pub fn open(udid: &str) -> io::Result<Files> {
        // The routes the registry keeps come later, on threads: a device on USB is known at once this way.
        let _ = usbmux::attached();
        Afc::connect(udid).map(Files)
    }

    pub fn info(&mut self, path: &str) -> io::Result<Info> {
        self.0.info(path)
    }

    pub fn list(&mut self, path: &str) -> io::Result<Vec<Entry>> {
        entries(&mut self.0, path)
    }

    /// Copies the file `path` to `target`, which must not exist; `progress` gets the bytes copied so far, and
    /// answering false ends it as `ops::stopped`.
    pub fn copy(
        &mut self,
        path: &str,
        target: &Path,
        progress: &mut dyn FnMut(u64) -> bool,
    ) -> io::Result<()> {
        copy_into(&mut self.0, path, target, &mut 0, progress).map_err(|error| match error.kind() {
            io::ErrorKind::Interrupted => crate::ops::stopped(),
            _ => error,
        })
    }
}

/// The devices on USB now, each with its files when it trusts this computer and is unlocked.
pub fn on_usb() -> Vec<(Phone, Option<Files>)> {
    // Without a usbmuxd there is no device: Linux starts it when one is plugged in.
    usbmux::attached()
        .unwrap_or_default()
        .into_iter()
        .map(|udid| (describe(&udid), Files::open(&udid).ok()))
        .collect()
}

fn copy_into(
    files: &mut Afc,
    path: &str,
    target: &Path,
    done: &mut u64,
    progress: &mut dyn FnMut(u64) -> bool,
) -> io::Result<()> {
    let info = files.info(path)?;
    if info.is_dir {
        fs::create_dir(target)?;
        let copied = entries(files, path).and_then(|entries| {
            entries.iter().try_for_each(|entry| {
                copy_into(
                    files,
                    &join(path, &entry.name),
                    &target.join(&entry.name),
                    done,
                    progress,
                )
                .map_err(nested)
            })
        });
        // A half-copied folder is not left behind as if it were whole.
        if copied.is_err() {
            let _ = fs::remove_dir_all(target);
        }
        return copied;
    }
    let mut file = fs::File::create_new(target)?;
    let start = *done;
    match files.read_file(path, &mut file, &mut |n| progress(start + n)) {
        Ok(n) => {
            *done += n;
            // The device's own date stays, as Finder keeps it: a photo copied out is not dated today.
            if let Some(modified) = info.modified {
                let _ = file.set_modified(std::time::UNIX_EPOCH + Duration::from_nanos(modified));
            }
            Ok(())
        }
        Err(error) => {
            // A half-copied file is not left behind as if it were whole.
            drop(file);
            let _ = fs::remove_file(target);
            Err(error)
        }
    }
}

// Only a taken top target may fail with `AlreadyExists`: `ops::create_free` then tries the next name, and a clash
// deeper inside would have it copy the folder again without end.
fn nested(error: io::Error) -> io::Error {
    match error.kind() {
        io::ErrorKind::AlreadyExists => io::Error::other(error),
        _ => error,
    }
}

/// Copies the device file `path` into a new owner-only folder of this process's folder of `platform::opened_dir`,
/// for an app to open: apps read only local files. The copy goes when Fushi quits or, if it was killed, when it next
/// starts, unless it was edited.
pub fn copy_to_open(
    udid: &str,
    path: &str,
    name: &str,
    progress: &mut dyn FnMut(u64) -> bool,
) -> io::Result<PathBuf> {
    let mut stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let mut folder = own_opened_folder().join(stamp.to_string());
    // Two copies opened in one second need a folder each.
    while folder.exists() {
        stamp += 1;
        folder.set_file_name(stamp.to_string());
    }
    // Only its owner may read the copy: a shared cache would show the photos to other users.
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&folder)?;
    let target = folder.join(name);
    copy_out(udid, path, &target, progress)?;
    // The folder's stamp as the copy's modification time marks it unedited; whole seconds survive any file system.
    fs::File::options()
        .write(true)
        .open(&target)?
        .set_modified(unedited_time(stamp))?;
    Ok(target)
}

fn unedited_time(stamp: u64) -> std::time::SystemTime {
    std::time::UNIX_EPOCH + std::time::Duration::from_secs(stamp)
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_owned())
}

fn own_opened_folder() -> PathBuf {
    crate::platform::opened_dir().join(std::process::id().to_string())
}

/// Removes the unedited opened copies of Fushi processes that ended, then those of this one when it exits. Fushi
/// cannot know when the app it opened a copy with closes it, so it deletes the copy on quit, as Mail's «Remove
/// unedited downloads: When Mail Quits» (docs/ios-devices.md); an edited copy stays.
pub fn clean_opened() {
    sweep_opened(&crate::platform::opened_dir(), alive);
    extern "C" fn remove_own() {
        remove_unedited(&own_opened_folder());
    }
    // SAFETY: `remove_own` is a plain function that touches only its own folder and never unwinds past `exit`.
    unsafe { libc::atexit(remove_own) };
}

// Each folder in `root` named by the id of a process `alive` says has ended goes, with its copies.
fn sweep_opened(root: &Path, alive: impl Fn(u32) -> bool) {
    let Ok(folders) = fs::read_dir(root) else {
        return;
    };
    for folder in folders.flatten() {
        let ended = folder
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok())
            .is_some_and(|process| !alive(process));
        if ended {
            remove_unedited(&folder.path());
        }
    }
}

// Each copy in a process's folder whose modification time is still its folder's stamp goes; the folders go once
// empty.
fn remove_unedited(process: &Path) {
    let Ok(folders) = fs::read_dir(process) else {
        return;
    };
    for folder in folders.flatten() {
        let Some(stamp) = folder
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok())
        else {
            continue;
        };
        for copy in fs::read_dir(folder.path()).into_iter().flatten().flatten() {
            let unedited = copy.metadata().is_ok_and(|metadata| {
                metadata.is_file() && metadata.modified().ok() == Some(unedited_time(stamp))
            });
            if unedited {
                let _ = fs::remove_file(copy.path());
            }
        }
        let _ = fs::remove_dir(folder.path());
    }
    let _ = fs::remove_dir(process);
}

fn alive(process: u32) -> bool {
    // SAFETY: signal 0 only checks that the process exists; nothing is sent.
    let found = unsafe { libc::kill(process as libc::pid_t, 0) } == 0;
    found || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// The total size of `path` on the device, for a copy's progress.
pub fn size(udid: &str, path: &str) -> io::Result<u64> {
    let found = info(udid, path)?;
    if !found.is_dir {
        return Ok(found.size);
    }
    list(udid, path)?
        .iter()
        .map(|entry| match entry.info.is_dir {
            true => size(udid, &join(path, &entry.name)),
            false => Ok(entry.info.size),
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_name_the_access_the_person_must_fix() {
        let refused =
            |code: &str| io::Error::new(io::ErrorKind::PermissionDenied, Refused(code.to_owned()));
        assert_eq!(access_of(&refused("InvalidHostID")), Access::NotTrusted);
        assert_eq!(access_of(&refused(MISSING_PAIR_RECORD)), Access::NotTrusted);
        assert_eq!(access_of(&refused("PasswordProtected")), Access::Locked);
        let unplugged = io::Error::from(io::ErrorKind::UnexpectedEof);
        assert_eq!(access_of(&unplugged), Access::Disconnected);
        // AFC's "no such item" is not a trust problem.
        assert!(matches!(access_of(&afc::afc_error(8)), Access::Failed(_)));
        assert!(matches!(
            access_of(&refused("InvalidService")),
            Access::Failed(_)
        ));
    }

    #[test]
    fn model_names_follow_finder_and_keep_unknown_identifiers() {
        assert_eq!(model_name("iPhone3,1"), "iPhone 4");
        assert_eq!(model_name("iPhone99,9"), "iPhone99,9");
    }

    #[test]
    fn a_clash_inside_a_copied_folder_is_not_a_taken_name() {
        let tries = std::cell::Cell::new(0);
        let placed = crate::ops::create_free(
            &std::env::temp_dir(),
            |n| format!("fushi-no-such-folder {n}"),
            |_| {
                tries.set(tries.get() + 1);
                Err(nested(io::ErrorKind::AlreadyExists.into()))
            },
        );
        assert!(placed.is_err());
        assert_eq!(tries.get(), 1);
    }

    #[test]
    fn the_sweep_removes_only_the_copies_of_ended_processes() {
        let root = std::env::temp_dir().join(format!("fushi-sweep-{}", std::process::id()));
        for name in ["10", "20", "notes"] {
            fs::create_dir_all(root.join(name).join("1")).unwrap();
            let copy = root.join(name).join("1/IMG_0001.JPG");
            fs::write(&copy, b"x").unwrap();
            let file = fs::File::options().write(true).open(copy).unwrap();
            file.set_modified(unedited_time(1)).unwrap();
        }
        fs::create_dir_all(root.join("30/2")).unwrap();
        fs::write(root.join("30/2/edited.txt"), b"saved by an editor").unwrap();
        sweep_opened(&root, |process| process == 20);
        let left: std::collections::BTreeSet<_> = fs::read_dir(&root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(left, ["20", "30", "notes"].map(str::to_owned).into());
        assert!(root.join("30/2/edited.txt").exists());
        assert!(alive(std::process::id()));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn joins_device_paths() {
        assert_eq!(join("/", "DCIM"), "/DCIM");
        assert_eq!(join("/DCIM", "100APPLE"), "/DCIM/100APPLE");
    }

    /// Opt-in, against a real device on USB that trusts this computer:
    /// `USBMUXD_SOCKET_ADDRESS=UNIX:/var/run/usbmuxd cargo test live_device -- --ignored --nocapture`.
    /// Only reads: the device's description, the media root and one file's first bytes.
    #[test]
    #[ignore]
    fn live_device() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let _watch = watch(move |phones| {
            let _ = sender.send(phones);
        });
        let phone = receiver
            .iter()
            .flatten()
            .find(|phone| !phone.name.is_empty())
            .expect("a device on USB");
        println!("{} iOS {} {:?}", phone.model, phone.version, phone.access);
        assert_eq!(
            phone.access,
            Access::Ready,
            "trust this computer on the device first"
        );
        let root = list(&phone.udid, "/").unwrap();
        assert!(
            root.iter()
                .any(|entry| entry.name == "DCIM" && entry.info.is_dir)
        );
        assert!(free_space(&phone.udid).is_some());
        let file = root
            .iter()
            .find(|entry| !entry.info.is_dir && entry.info.size > 0);
        if let Some(file) = file {
            let mut bytes = Vec::new();
            let read = with_files(&phone.udid, |files| {
                files.read_file(&join("/", &file.name), &mut bytes, &mut |_| true)
            });
            assert_eq!(read.unwrap(), file.info.size);
        }
    }
}

#[cfg(test)]
mod live_software {
    /// Opt-in, against a real device on USB and Apple's servers:
    /// `USBMUXD_SOCKET_ADDRESS=UNIX:/var/run/usbmuxd cargo test live_software -- --ignored --nocapture`.
    /// Reads the catalog, the build manifest and asks Apple whether it signs the newest release.
    #[test]
    #[ignore]
    fn live_software() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let _watch = super::watch(move |phones| {
            let _ = sender.send(phones);
        });
        let phone = receiver
            .iter()
            .flatten()
            .find(|phone| !phone.model.is_empty())
            .unwrap();
        let release = super::latest_release(&phone.udid, true).unwrap();
        println!(
            "newest: iOS {} ({}), device: iOS {}",
            release.version, release.build, phone.version
        );
        let signed = super::release_signed(&phone.udid, &release).unwrap();
        println!(
            "Apple signs iOS {} for {}: {signed}",
            release.version, phone.model
        );
    }

    /// Opt-in, and it writes one setting: turns the device's «Show when on Wi-Fi» on, as its owner asked, and reads
    /// it back: `USBMUXD_SOCKET_ADDRESS=UNIX:/var/run/usbmuxd cargo test live_wifi -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_wifi() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let _watch = super::watch(move |phones| {
            let _ = sender.send(phones);
        });
        let phone = receiver
            .iter()
            .flatten()
            .find(|phone| !phone.model.is_empty())
            .unwrap();
        println!("before: {} over {:?}", phone.settings.wifi, phone.links);
        super::set_wifi(&phone.udid, true).unwrap();
        let after = super::phone(&phone.udid).unwrap();
        println!("after: {}", after.settings.wifi);
        assert!(after.settings.wifi);
        // usbmuxd finds it on the network in a while when this computer and the device share one.
        let started = std::time::Instant::now();
        while started.elapsed() < std::time::Duration::from_secs(60) {
            if super::phone(&phone.udid)
                .is_some_and(|phone| phone.links.contains(&super::Link::Wifi))
            {
                println!("also over Wi-Fi after {:?}", started.elapsed());
                return;
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        println!("not seen over Wi-Fi in 60 s");
    }

    /// Opt-in, with the device off USB and on this computer's Wi-Fi: waits up to five minutes for it over Wi-Fi,
    /// then reads its root and free space and backs it up into `FUSHI_BACKUP_DIR`: `FUSHI_BACKUP_DIR=<folder>
    /// USBMUXD_SOCKET_ADDRESS=UNIX:/var/run/usbmuxd cargo test live_over_wifi -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_over_wifi() {
        assert!(
            std::env::var_os("FUSHI_BACKUP_DIR").is_some(),
            "set FUSHI_BACKUP_DIR"
        );
        let (sender, receiver) = std::sync::mpsc::channel();
        let _watch = super::watch(move |phones| {
            let _ = sender.send(phones);
        });
        let started = std::time::Instant::now();
        let phone = receiver
            .iter()
            .take_while(|_| started.elapsed() < std::time::Duration::from_secs(300))
            .flatten()
            .find(|phone| phone.links == [super::Link::Wifi] && !phone.model.is_empty())
            .expect("the device over Wi-Fi only");
        println!(
            "over Wi-Fi after {:?}: {:?}",
            started.elapsed(),
            phone.access
        );
        let root = super::list(&phone.udid, "/").unwrap();
        println!(
            "root: {} entries, free: {:?}",
            root.len(),
            super::free_space(&phone.udid)
        );
        super::back_up(&phone.udid, &mut |_| true).unwrap();
        println!(
            "backup finished: {:?}",
            super::last_backup(&phone.udid).is_some()
        );
    }

    /// Opt-in: a full backup into `FUSHI_BACKUP_DIR`, which must be set: `FUSHI_BACKUP_DIR=<folder>
    /// USBMUXD_SOCKET_ADDRESS=UNIX:/var/run/usbmuxd cargo test live_backup -- --ignored --nocapture`.
    /// Reads the device; writes only that folder.
    #[test]
    #[ignore]
    fn live_backup() {
        assert!(
            std::env::var_os("FUSHI_BACKUP_DIR").is_some(),
            "set FUSHI_BACKUP_DIR"
        );
        let (sender, receiver) = std::sync::mpsc::channel();
        let _watch = super::watch(move |phones| {
            let _ = sender.send(phones);
        });
        let phone = receiver
            .iter()
            .flatten()
            .find(|phone| !phone.model.is_empty())
            .unwrap();
        let mut last = 0.0;
        super::back_up(&phone.udid, &mut |percent| {
            if percent >= last + 10.0 {
                println!("{percent:.0} %");
                last = percent;
            }
            true
        })
        .unwrap();
        println!("finished: {:?}", super::last_backup(&phone.udid));
    }
}
