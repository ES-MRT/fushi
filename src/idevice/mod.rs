//! iPhone, iPad and iPod touch over USB, from scratch: usbmuxd, lockdownd with its TLS session, and AFC, the same on
//! Linux and macOS (docs/ios-devices.md). Fushi reads the media folder and copies from it; it never pairs, and its
//! build has no write to the device at all (only the opt-in live test writes, inside its own folder).

pub mod afc;
mod crypto;
pub mod lockdown;
mod tls;
pub mod usbmux;

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use crate::platform::lock;
use crate::plist;
use afc::Afc;
use lockdown::{Lockdown, ServiceStream};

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
    /// usbmuxd's number for this attachment.
    pub id: i64,
    pub name: String,
    /// `iPhone`, `iPad` or `iPod`.
    pub class: String,
    /// The model identifier (`iPhone3,1`); empty until a session reads it.
    pub model: String,
    pub version: String,
    pub access: Access,
    /// Bytes on the data partition and free on it.
    pub capacity: Option<(u64, u64)>,
    pub battery: Option<i64>,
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

/// The access an error means.
pub fn access_of(error: &io::Error) -> Access {
    match lockdown::refusal(error) {
        Some(
            "InvalidHostID"
            | "PairingDialogResponsePending"
            | "UserDeniedPairing"
            | "SessionInactive",
        ) => Access::NotTrusted,
        Some("PasswordProtected") => Access::Locked,
        Some(code) => Access::Failed(code.to_owned()),
        None if error
            .get_ref()
            .is_some_and(|inner| inner.is::<usbmux::NoPairRecord>()) =>
        {
            Access::NotTrusted
        }
        None => Access::Failed(error.to_string()),
    }
}

// What lockdownd tells anyone, then what a session adds.
fn describe(device: &usbmux::Device) -> Phone {
    let mut phone = Phone {
        udid: device.udid.clone(),
        id: device.id,
        name: String::new(),
        class: String::new(),
        model: String::new(),
        version: String::new(),
        access: Access::Ready,
        capacity: None,
        battery: None,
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
    let mut plain = match Lockdown::connect(device.id) {
        Ok(lockdown) => lockdown,
        Err(error) => {
            phone.access = access_of(&error);
            return phone;
        }
    };
    phone.name = text(&mut plain, None, "DeviceName");
    phone.class = text(&mut plain, None, "DeviceClass");
    phone.version = text(&mut plain, None, "ProductVersion");
    let session = usbmux::pair_record(&device.udid)
        .and_then(|pair| plain.start_session(&pair, &usbmux::buid()?));
    match session {
        Ok(mut session) => {
            phone.model = text(&mut session, None, "ProductType");
            const DISK: &str = "com.apple.disk_usage";
            let total = number(&mut session, DISK, "TotalDataCapacity");
            let free = number(&mut session, DISK, "AmountDataAvailable");
            phone.capacity = total
                .zip(free)
                .map(|(total, free)| (total as u64, free as u64));
            phone.battery = number(
                &mut session,
                "com.apple.mobile.battery",
                "BatteryCurrentCapacity",
            );
        }
        Err(error) => phone.access = access_of(&error),
    }
    phone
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
    // usbmuxd's numbers of the attachments not detached since, so a describe that ends after an unplug is dropped.
    attached: std::collections::HashSet<i64>,
    // One AFC connection per device, reused across reads; dropped on its first error.
    files: HashMap<String, Arc<Mutex<Afc<ServiceStream>>>>,
}

fn registry() -> &'static Mutex<Registry> {
    static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        std::thread::spawn(watch_usbmuxd);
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

// usbmuxd pushes each attach and detach; a describe runs on a thread of its own so a slow device holds no other.
fn watch_usbmuxd() {
    loop {
        let heard = usbmux::listen(|event| {
            match event {
                usbmux::Event::Attached(device) if device.usb => {
                    let mut registry = lock(registry());
                    registry.attached.insert(device.id);
                    registry.ejected.retain(|udid| *udid != device.udid);
                    std::thread::spawn(move || keep_described(device));
                }
                usbmux::Event::Attached(_) => {}
                usbmux::Event::Detached(id) => {
                    let mut registry = lock(registry());
                    registry.attached.remove(&id);
                    let gone: Vec<String> = registry
                        .phones
                        .iter()
                        .filter(|p| p.id == id)
                        .map(|p| p.udid.clone())
                        .collect();
                    registry.phones.retain(|phone| phone.id != id);
                    gone.iter()
                        .for_each(|udid| drop(registry.files.remove(udid)));
                    publish(&mut registry);
                }
            }
            true
        });
        let mut registry = lock(registry());
        registry.attached.clear();
        if !registry.phones.is_empty() {
            registry.phones.clear();
            registry.files.clear();
            publish(&mut registry);
        }
        drop(registry);
        // shortcut: without usbmuxd (Linux starts it when a device plugs in) this retries every few seconds; watch
        // /var/run with inotify if that ever costs.
        std::thread::sleep(if heard.is_ok() {
            Duration::from_secs(1)
        } else {
            Duration::from_secs(5)
        });
    }
}

// Describes `device`, and again every few seconds while it waits to be unlocked or trusted, as long as it stays
// attached: a locked device shows its files once the person unlocks it.
fn keep_described(device: usbmux::Device) {
    loop {
        let phone = describe(&device);
        let waiting = matches!(phone.access, Access::Locked | Access::NotTrusted);
        {
            let mut registry = lock(registry());
            if !registry.attached.contains(&device.id) {
                return;
            }
            if !registry.phones.contains(&phone) {
                registry.phones.retain(|known| known.udid != phone.udid);
                registry.phones.push(phone);
                publish(&mut registry);
            }
        }
        if !waiting {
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
    registry.ejected.push(udid.to_owned());
    publish(&mut registry);
}

// The device with `udid`, if it is attached and readable.
fn ready(udid: &str) -> io::Result<Phone> {
    let phone = phone(udid)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "the device is not connected"))?;
    if phone.access != Access::Ready {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{:?}", phone.access),
        ));
    }
    Ok(phone)
}

/// Runs `work` on the device's AFC connection, opening one if needed; an error drops it so the next call reconnects.
fn with_files<T>(
    udid: &str,
    work: impl FnOnce(&mut Afc<ServiceStream>) -> io::Result<T>,
) -> io::Result<T> {
    let phone = ready(udid)?;
    let shared = lock(registry()).files.get(udid).cloned();
    let shared = match shared {
        Some(shared) => shared,
        None => {
            let stream = lockdown::service(phone.id, udid, "com.apple.afc")?;
            let shared = Arc::new(Mutex::new(Afc::new(stream)));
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
    pub info: afc::Info,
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
fn entries(files: &mut Afc<ServiceStream>, path: &str) -> io::Result<Vec<Entry>> {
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

/// The info of one path.
pub fn info(udid: &str, path: &str) -> io::Result<afc::Info> {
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
    let mut files = Afc::new(lockdown::service(phone.id, udid, "com.apple.afc")?);
    let mut done = 0;
    copy_into(&mut files, path, target, &mut done, progress)?;
    Ok(done)
}

fn copy_into(
    files: &mut Afc<ServiceStream>,
    path: &str,
    target: &Path,
    done: &mut u64,
    progress: &mut dyn FnMut(u64) -> bool,
) -> io::Result<()> {
    if files.info(path)?.is_dir {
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
        let refused = |code: &str| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                lockdown::Refused(code.to_owned()),
            )
        };
        assert_eq!(access_of(&refused("InvalidHostID")), Access::NotTrusted);
        assert_eq!(access_of(&refused("PasswordProtected")), Access::Locked);
        assert_eq!(
            access_of(&io::Error::new(
                io::ErrorKind::NotFound,
                usbmux::NoPairRecord
            )),
            Access::NotTrusted
        );
        // AFC's "no such item" is not a trust problem.
        assert!(matches!(
            access_of(&afc::status_error(8)),
            Access::Failed(_)
        ));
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
    fn joins_device_paths() {
        assert_eq!(join("/", "DCIM"), "/DCIM");
        assert_eq!(join("/DCIM", "100APPLE"), "/DCIM/100APPLE");
    }

    /// Opt-in, against a real device on USB: `cargo test live_device -- --ignored --nocapture`. Reads the media root
    /// and, only inside a new `/Fushi-Lab-test`, writes, reads back and removes two small files; it stops if that
    /// folder already exists, so nothing of the owner's is touched.
    #[test]
    #[ignore]
    fn live_device() {
        let device = usbmux::devices()
            .unwrap()
            .into_iter()
            .find(|device| device.usb)
            .expect("a device on USB");
        let phone = describe(&device);
        println!("{} iOS {} {:?}", phone.class, phone.version, phone.access);
        assert_eq!(
            phone.access,
            Access::Ready,
            "trust this computer on the device first"
        );
        let mut files =
            Afc::new(lockdown::service(device.id, &device.udid, "com.apple.afc").unwrap());
        assert!(
            files
                .read_dir("/")
                .unwrap()
                .iter()
                .any(|name| name == "DCIM")
        );
        const LAB: &str = "/Fushi-Lab-test";
        assert_eq!(
            files.info(LAB).unwrap_err().kind(),
            io::ErrorKind::NotFound,
            "{LAB} exists: not touching it"
        );
        files.make_dir(LAB).unwrap();
        let contents = [
            (join(LAB, "a.txt"), b"Fushi".to_vec()),
            (join(LAB, "b.bin"), vec![7u8; 300_000]),
        ];
        for (path, bytes) in &contents {
            files.create(path, bytes).unwrap();
            assert_eq!(
                files.create(path, b"again").unwrap_err().kind(),
                io::ErrorKind::AlreadyExists
            );
            let mut back = Vec::new();
            files.read_file(path, &mut back, &mut |_| true).unwrap();
            assert_eq!(&back, bytes);
        }
        assert_eq!(files.read_dir(LAB).unwrap().len(), 2);
        for (path, _) in &contents {
            files.remove(path).unwrap();
        }
        files.remove(LAB).unwrap();
        assert_eq!(files.info(LAB).unwrap_err().kind(), io::ErrorKind::NotFound);
    }
}
