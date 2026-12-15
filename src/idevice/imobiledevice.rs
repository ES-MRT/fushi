//! libimobiledevice, opened at run time: Fushi runs without it and then lists no device (docs/ios-devices.md). Only
//! the calls Fushi reads with are taken; none pairs, writes to the device or starts a service other than AFC.

use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io;
use std::ptr;
use std::sync::{Arc, OnceLock};

use crate::plist::{self, Value};

type Handle = *mut c_void;

/// One attach or detach, by UDID and whether it is over USB or over Wi-Fi (usbmuxd's network devices).
pub enum Attachment {
    Attached(String, Link),
    Detached(String, Link),
}

/// How usbmuxd reaches a device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Link {
    Usb,
    Wifi,
}

#[repr(C)]
struct Event {
    kind: c_int,
    udid: *const c_char,
    connection: c_int,
}

macro_rules! library {
    ($($name:ident: fn($($argument:ty),*) $(-> $result:ty)?;)*) => {
        struct Library { $($name: unsafe extern "C" fn($($argument),*) $(-> $result)?,)* }

        fn load(handle: Handle) -> Option<Library> {
            Some(Library {
                $($name: {
                    // SAFETY: dlsym of a live handle; a found symbol is the C function its header declares as
                    // above, the same size as the pointer.
                    let found = unsafe { libc::dlsym(handle, concat!(stringify!($name), "\0").as_ptr().cast()) };
                    if found.is_null() {
                        return None;
                    }
                    unsafe { std::mem::transmute::<Handle, unsafe extern "C" fn($($argument),*) $(-> $result)?>(found) }
                },)*
            })
        }
    };
}

// dlsym on libimobiledevice's handle also finds libplist's and libusbmuxd's functions: it is linked to both.
library! {
    idevice_events_subscribe: fn(*mut Handle, extern "C" fn(*const Event, Handle), Handle) -> c_int;
    idevice_new_with_options: fn(*mut Handle, *const c_char, c_int) -> c_int;
    idevice_free: fn(Handle) -> c_int;
    lockdownd_client_new: fn(Handle, *mut Handle, *const c_char) -> c_int;
    lockdownd_client_free: fn(Handle) -> c_int;
    lockdownd_get_value: fn(Handle, *const c_char, *const c_char, *mut Handle) -> c_int;
    lockdownd_start_session: fn(Handle, *const c_char, *mut *mut c_char, *mut c_int) -> c_int;
    lockdownd_start_service: fn(Handle, *const c_char, *mut Handle) -> c_int;
    lockdownd_service_descriptor_free: fn(Handle) -> c_int;
    lockdownd_strerror: fn(c_int) -> *const c_char;
    afc_client_new: fn(Handle, Handle, *mut Handle) -> c_int;
    afc_client_free: fn(Handle) -> c_int;
    afc_get_device_info: fn(Handle, *mut *mut *mut c_char) -> c_int;
    afc_read_directory: fn(Handle, *const c_char, *mut *mut *mut c_char) -> c_int;
    afc_get_file_info: fn(Handle, *const c_char, *mut *mut *mut c_char) -> c_int;
    afc_file_open: fn(Handle, *const c_char, c_int, *mut u64) -> c_int;
    afc_file_read: fn(Handle, u64, *mut c_char, u32, *mut u32) -> c_int;
    afc_file_close: fn(Handle, u64) -> c_int;
    afc_dictionary_free: fn(*mut *mut c_char) -> c_int;
    plist_to_bin: fn(Handle, *mut *mut c_char, *mut u32) -> c_int;
    plist_free: fn(Handle);
    plist_mem_free: fn(Handle);
    usbmuxd_read_pair_record: fn(*const c_char, *mut *mut c_char, *mut u32) -> c_int;
    plist_from_memory: fn(*const c_char, u32, *mut Handle, *mut c_int) -> c_int;
    lockdownd_start_service_with_escrow_bag: fn(Handle, *const c_char, *mut Handle) -> c_int;
    afc_file_lock: fn(Handle, u64, c_int) -> c_int;
    np_client_new: fn(Handle, Handle, *mut Handle) -> c_int;
    np_client_free: fn(Handle) -> c_int;
    np_post_notification: fn(Handle, *const c_char) -> c_int;
    mobilebackup2_client_new: fn(Handle, Handle, *mut Handle) -> c_int;
    mobilebackup2_client_free: fn(Handle) -> c_int;
    mobilebackup2_receive_message: fn(Handle, *mut Handle, *mut *mut c_char) -> c_int;
    mobilebackup2_send_raw: fn(Handle, *const c_char, u32, *mut u32) -> c_int;
    mobilebackup2_receive_raw: fn(Handle, *mut c_char, u32, *mut u32) -> c_int;
    mobilebackup2_version_exchange: fn(*mut c_void, *mut f64, c_char, *mut f64) -> c_int;
    mobilebackup2_send_request: fn(Handle, *const c_char, *const c_char, *const c_char, Handle) -> c_int;
    mobilebackup2_send_status_response: fn(Handle, c_int, *const c_char, Handle) -> c_int;
    instproxy_client_new: fn(Handle, Handle, *mut Handle) -> c_int;
    instproxy_client_free: fn(Handle) -> c_int;
    instproxy_browse: fn(Handle, Handle, *mut Handle) -> c_int;
    lockdownd_set_value: fn(Handle, *const c_char, *const c_char, Handle) -> c_int;
    mobilebackup2_send_message: fn(Handle, *const c_char, Handle) -> c_int;
}

fn library() -> io::Result<&'static Library> {
    static LIBRARY: OnceLock<Option<Library>> = OnceLock::new();
    LIBRARY
        .get_or_init(|| {
            crate::platform::IMOBILEDEVICE.iter().find_map(|file| {
                let file = CString::new(*file).ok()?;
                // SAFETY: a C string; the handle is kept for the life of the process.
                let handle =
                    unsafe { libc::dlopen(file.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
                (!handle.is_null()).then(|| load(handle)).flatten()
            })
        })
        .as_ref()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "libimobiledevice is not installed"))
}

fn text(value: &str) -> io::Result<CString> {
    CString::new(value).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
}

/// A refusal from lockdownd, by its `lockdownd_error_t`.
#[derive(Debug)]
pub struct Refused(pub i32);

/// lockdownd's `MissingPairRecord`: this computer holds no pair record for the device.
pub const MISSING_PAIR_RECORD: i32 = -29;

impl std::fmt::Display for Refused {
    fn fmt(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        let name = library()
            .ok()
            // SAFETY: lockdownd_strerror returns a static C string for every number.
            .map(|library| unsafe { CStr::from_ptr((library.lockdownd_strerror)(self.0)) })
            .map(|name| name.to_string_lossy().into_owned());
        write!(
            formatter,
            "lockdownd: {}",
            name.unwrap_or_else(|| self.0.to_string())
        )
    }
}

impl std::error::Error for Refused {}

fn refused(code: c_int) -> io::Result<()> {
    match code {
        0 => Ok(()),
        code => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            Refused(code),
        )),
    }
}

/// The error an AFC status means.
pub fn afc_error(code: i32) -> io::Error {
    use io::ErrorKind::*;
    let kind = match code {
        7 => InvalidInput,
        8 => NotFound,
        9 => IsADirectory,
        10 => PermissionDenied,
        11 | 30 => NotConnected,
        12 => TimedOut,
        16 => AlreadyExists,
        18 => StorageFull,
        21 => Interrupted,
        _ => Other,
    };
    io::Error::new(kind, format!("AFC error {code}"))
}

fn afc_result(code: c_int) -> io::Result<()> {
    match code {
        0 => Ok(()),
        code => Err(afc_error(code)),
    }
}

/// Calls `heard` with each USB attach and detach from now on, starting with the devices attached now.
pub fn subscribe(heard: fn(Attachment)) -> io::Result<()> {
    extern "C" fn on_event(event: *const Event, heard: Handle) {
        // SAFETY: libimobiledevice passes a live event; `heard` is the fn pointer given to subscribe.
        let (event, heard) = unsafe {
            (
                &*event,
                std::mem::transmute::<Handle, fn(Attachment)>(heard),
            )
        };
        let link = match event.connection {
            1 => Link::Usb,
            2 => Link::Wifi,
            _ => return,
        };
        if event.udid.is_null() {
            return;
        }
        // SAFETY: a C string for the length of the call.
        let udid = unsafe { CStr::from_ptr(event.udid) }
            .to_string_lossy()
            .into_owned();
        match event.kind {
            1 => heard(Attachment::Attached(udid, link)),
            2 => heard(Attachment::Detached(udid, link)),
            _ => {}
        }
    }
    let library = library()?;
    let mut context = ptr::null_mut();
    // SAFETY: the context is never unsubscribed, so it lives as long as the process.
    let code =
        unsafe { (library.idevice_events_subscribe)(&mut context, on_event, heard as Handle) };
    match code {
        0 => Ok(()),
        code => Err(io::Error::other(format!("idevice error {code}"))),
    }
}

// An idevice_t, freed on drop.
struct Device(Handle);

// SAFETY: the handle is only read and freed once; libimobiledevice locks what it shares between connections.
unsafe impl Send for Device {}
unsafe impl Sync for Device {}

impl Device {
    fn open(udid: &str) -> io::Result<Self> {
        let library = library()?;
        let udid = text(udid)?;
        let mut device = ptr::null_mut();
        // SAFETY: out-pointer and C string; USB first, else Wi-Fi (IDEVICE_LOOKUP_USBMUX | IDEVICE_LOOKUP_NETWORK).
        match unsafe {
            (library.idevice_new_with_options)(&mut device, udid.as_ptr(), 1 << 1 | 1 << 2)
        } {
            0 => Ok(Device(device)),
            _ => Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "the device is not connected",
            )),
        }
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        if let Ok(library) = library() {
            // SAFETY: a device from idevice_new_with_options, freed once.
            unsafe { (library.idevice_free)(self.0) };
        }
    }
}

/// A lockdownd client: plain values first, the rest after `start_session`.
pub struct Lockdown {
    client: Handle,
    device: Arc<Device>,
    udid: String,
}

impl Lockdown {
    /// lockdownd on the device with `udid`: lockdownd_client_new only asks QueryType and GetValue, never pairs.
    pub fn connect(udid: &str) -> io::Result<Self> {
        let library = library()?;
        let device = Device::open(udid)?;
        let mut client = ptr::null_mut();
        // SAFETY: a live device, an out-pointer and a C string.
        refused(unsafe {
            (library.lockdownd_client_new)(device.0, &mut client, c"fushi".as_ptr())
        })?;
        Ok(Lockdown {
            client,
            device: Arc::new(device),
            udid: udid.to_owned(),
        })
    }

    /// The value of `key` in `domain`; both `None` give the whole domain.
    pub fn value(&mut self, domain: Option<&str>, key: Option<&str>) -> io::Result<Value> {
        let library = library()?;
        let (domain, key) = (domain.map(text).transpose()?, key.map(text).transpose()?);
        let raw = |name: &Option<CString>| name.as_ref().map_or(ptr::null(), |name| name.as_ptr());
        let mut node = ptr::null_mut();
        // SAFETY: a live client, C strings or null, an out-pointer.
        refused(unsafe {
            (library.lockdownd_get_value)(self.client, raw(&domain), raw(&key), &mut node)
        })?;
        // SAFETY: a node lockdownd gave, owned here.
        unsafe { from_node(library, node) }
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "unreadable lockdownd value"))
    }
    /// Sets `com.apple.mobile.wireless_lockdown` `EnableWifiConnections`, Finder's «Show this iPhone when on
    /// Wi-Fi»: the only setting Fushi writes on a device. Needs the session.
    pub fn set_wifi(&mut self, on: bool) -> io::Result<()> {
        let library = library()?;
        let node = to_node(library, &Value::Bool(on))?;
        // SAFETY: a live client in session, C strings and a node the call takes over.
        refused(unsafe {
            (library.lockdownd_set_value)(
                self.client,
                c"com.apple.mobile.wireless_lockdown".as_ptr(),
                c"EnableWifiConnections".as_ptr(),
                node,
            )
        })
    }

    /// Opens the TLS session with this computer's pair record; a device never trusted refuses with
    /// `MISSING_PAIR_RECORD` and nothing is paired.
    pub fn start_session(&mut self) -> io::Result<()> {
        let library = library()?;
        let host = text(&host_id(&self.udid)?)?;
        let (mut session, mut tls) = (ptr::null_mut(), 0);
        // SAFETY: a live client, a C string and out-pointers; the session id is malloc'd by the library.
        let code = unsafe {
            (library.lockdownd_start_session)(self.client, host.as_ptr(), &mut session, &mut tls)
        };
        // SAFETY: null or malloc'd.
        unsafe { libc::free(session.cast()) };
        refused(code)
    }
}

// A libplist node as Fushi's value; the node is freed.
//
// SAFETY: `node` is a live node owned by the caller, or null.
unsafe fn from_node(library: &Library, node: Handle) -> Option<Value> {
    let (mut bytes, mut length) = (ptr::null_mut(), 0u32);
    // SAFETY: the caller's node; its binary form is copied out before both are freed.
    unsafe {
        (library.plist_to_bin)(node, &mut bytes, &mut length);
        let parsed = (!bytes.is_null())
            .then(|| {
                plist::parse(std::slice::from_raw_parts(
                    bytes.cast::<u8>(),
                    length as usize,
                ))
            })
            .flatten();
        (library.plist_mem_free)(bytes.cast());
        (library.plist_free)(node);
        parsed
    }
}

// Fushi's value as a libplist node the caller frees (or hands to a call that takes it).
fn to_node(library: &Library, value: &Value) -> io::Result<Handle> {
    let xml = plist::to_xml(value);
    let mut node = ptr::null_mut();
    // SAFETY: `xml.len()` bytes and an out-pointer; the format out-pointer may be null.
    let code = unsafe {
        (library.plist_from_memory)(
            xml.as_ptr().cast(),
            xml.len() as u32,
            &mut node,
            ptr::null_mut(),
        )
    };
    match code {
        0 if !node.is_null() => Ok(node),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unwritable property list",
        )),
    }
}

impl Drop for Lockdown {
    fn drop(&mut self) {
        if let Ok(library) = library() {
            // SAFETY: a client from lockdownd_client_new, freed once, before its device.
            unsafe { (library.lockdownd_client_free)(self.client) };
        }
    }
}

// The HostID of this computer's pair record for `udid`, read from usbmuxd.
fn host_id(udid: &str) -> io::Result<String> {
    let library = library()?;
    let udid = text(udid)?;
    let (mut data, mut length) = (ptr::null_mut(), 0u32);
    // SAFETY: a C string and out-pointers; the record is malloc'd by libusbmuxd.
    let code = unsafe { (library.usbmuxd_read_pair_record)(udid.as_ptr(), &mut data, &mut length) };
    let record = (code == 0 && !data.is_null())
        // SAFETY: `length` bytes at `data`, freed right after.
        .then(|| {
            plist::parse(unsafe { std::slice::from_raw_parts(data.cast::<u8>(), length as usize) })
        })
        .flatten();
    // SAFETY: null or malloc'd.
    unsafe { libc::free(data.cast()) };
    match record.as_ref().and_then(|record| record.str("HostID")) {
        Some(host) => Ok(host.to_owned()),
        None => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            Refused(MISSING_PAIR_RECORD),
        )),
    }
}

/// One AFC connection to the media folder.
pub struct Afc {
    client: Handle,
    // AFC's connection belongs to the device: it is freed after the client.
    _device: Arc<Device>,
}

// SAFETY: an AFC client is used by one thread at a time (Fushi keeps it in a Mutex); libimobiledevice holds no
// thread-local state for it.
unsafe impl Send for Afc {}

/// What AFC tells of one path.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    /// Nanoseconds since 1970.
    pub modified: Option<u64>,
}

/// AFC's key and value list as a map.
pub fn pairs(list: &[String]) -> HashMap<String, String> {
    list.as_chunks::<2>()
        .0
        .iter()
        .map(|[key, value]| (key.clone(), value.clone()))
        .collect()
}

/// The info `pairs` describe.
pub fn info(pairs: &HashMap<String, String>) -> Info {
    let number = |key: &str| pairs.get(key).and_then(|value| value.parse::<u64>().ok());
    let kind = pairs.get("st_ifmt").map(String::as_str);
    Info {
        is_dir: kind == Some("S_IFDIR"),
        is_link: kind == Some("S_IFLNK"),
        size: number("st_size").unwrap_or(0),
        modified: number("st_mtime"),
    }
}

const CHUNK: u32 = 1 << 20;

impl Afc {
    /// AFC on the device with `udid`: a lockdownd session starts the service, then closes.
    pub fn connect(udid: &str) -> io::Result<Self> {
        let library = library()?;
        let mut lockdown = Lockdown::connect(udid)?;
        lockdown.start_session()?;
        let mut service = ptr::null_mut();
        // SAFETY: a live client in session and a C string; only AFC is ever started.
        refused(unsafe {
            (library.lockdownd_start_service)(
                lockdown.client,
                c"com.apple.afc".as_ptr(),
                &mut service,
            )
        })?;
        let mut client = ptr::null_mut();
        // SAFETY: the device and service just made; the descriptor is freed once AFC holds its connection.
        let code = unsafe {
            let code = (library.afc_client_new)(lockdown.device.0, service, &mut client);
            (library.lockdownd_service_descriptor_free)(service);
            code
        };
        afc_result(code)?;
        Ok(Afc {
            client,
            _device: lockdown.device.clone(),
        })
    }

    // Calls `call` for a NULL-ended list of C strings and copies it out.
    fn list(
        &mut self,
        call: impl FnOnce(&Library, *mut *mut *mut c_char) -> c_int,
    ) -> io::Result<Vec<String>> {
        let library = library()?;
        let mut list = ptr::null_mut();
        afc_result(call(library, &mut list))?;
        let mut found = Vec::new();
        // SAFETY: a NULL-ended array of C strings from libimobiledevice, freed by afc_dictionary_free.
        unsafe {
            let mut at = list;
            while !at.is_null() && !(*at).is_null() {
                found.push(CStr::from_ptr(*at).to_string_lossy().into_owned());
                at = at.add(1);
            }
            (library.afc_dictionary_free)(list);
        }
        Ok(found)
    }

    pub fn read_dir(&mut self, path: &str) -> io::Result<Vec<String>> {
        let (client, path) = (self.client, text(path)?);
        // SAFETY: a live client and a C string.
        let names = self.list(|library, out| unsafe {
            (library.afc_read_directory)(client, path.as_ptr(), out)
        })?;
        Ok(names
            .into_iter()
            .filter(|name| name != "." && name != ".." && !name.contains('/'))
            .collect())
    }

    pub fn info(&mut self, path: &str) -> io::Result<Info> {
        let (client, path) = (self.client, text(path)?);
        // SAFETY: a live client and a C string.
        let list = self.list(|library, out| unsafe {
            (library.afc_get_file_info)(client, path.as_ptr(), out)
        })?;
        Ok(info(&pairs(&list)))
    }

    /// The file system's figures: `FSTotalBytes`, `FSFreeBytes`, `FSBlockSize`, `Model`.
    pub fn device_info(&mut self) -> io::Result<HashMap<String, String>> {
        let client = self.client;
        // SAFETY: a live client.
        Ok(pairs(&self.list(|library, out| unsafe {
            (library.afc_get_device_info)(client, out)
        })?))
    }

    /// Reads the file at `path` into `out`; `progress` gets the bytes read so far and stops by returning false.
    pub fn read_file(
        &mut self,
        path: &str,
        out: &mut dyn io::Write,
        progress: &mut dyn FnMut(u64) -> bool,
    ) -> io::Result<u64> {
        let library = library()?;
        let path = text(path)?;
        let mut handle = 0;
        // SAFETY: a live client, a C string and an out-pointer; AFC_FOPEN_RDONLY.
        afc_result(unsafe { (library.afc_file_open)(self.client, path.as_ptr(), 1, &mut handle) })?;
        let mut chunk = vec![0u8; CHUNK as usize];
        let result = (|| {
            let mut done = 0u64;
            loop {
                let mut read = 0;
                // SAFETY: `chunk` holds CHUNK bytes.
                afc_result(unsafe {
                    (library.afc_file_read)(
                        self.client,
                        handle,
                        chunk.as_mut_ptr().cast(),
                        CHUNK,
                        &mut read,
                    )
                })?;
                if read == 0 {
                    return Ok(done);
                }
                out.write_all(&chunk[..read as usize])?;
                done += u64::from(read);
                if !progress(done) {
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"));
                }
            }
        })();
        // SAFETY: the handle afc_file_open gave, closed once.
        unsafe { (library.afc_file_close)(self.client, handle) };
        result
    }
}

/// The apps on the device that share files with a computer (`UIFileSharingEnabled`), as bundle id and name:
/// installation_proxy's Browse, which only reads.
pub fn shared_apps(udid: &str) -> io::Result<Vec<(String, String)>> {
    let library = library()?;
    let mut lockdown = Lockdown::connect(udid)?;
    lockdown.start_session()?;
    let mut service = ptr::null_mut();
    // SAFETY: a live client in session, a C string and an out-pointer.
    refused(unsafe {
        (library.lockdownd_start_service)(
            lockdown.client,
            c"com.apple.mobile.installation_proxy".as_ptr(),
            &mut service,
        )
    })?;
    let mut client = ptr::null_mut();
    // SAFETY: the device and the service just started; the descriptor is freed once the client holds it.
    let code = unsafe {
        let code = (library.instproxy_client_new)(lockdown.device.0, service, &mut client);
        (library.lockdownd_service_descriptor_free)(service);
        code
    };
    if code != 0 {
        return Err(io::Error::other(format!("installation_proxy error {code}")));
    }
    let attributes = [
        "CFBundleIdentifier",
        "CFBundleDisplayName",
        "CFBundleName",
        "UIFileSharingEnabled",
    ];
    let options = Value::Dict(vec![
        (
            "ApplicationType".to_owned(),
            Value::String("User".to_owned()),
        ),
        (
            "ReturnAttributes".to_owned(),
            Value::Array(
                attributes
                    .iter()
                    .map(|name| Value::String((*name).to_owned()))
                    .collect(),
            ),
        ),
    ]);
    let options = to_node(library, &options);
    let mut result = ptr::null_mut();
    // SAFETY: a live client, a node and an out-pointer; the client and the options are freed once.
    let code = unsafe {
        let code = match options {
            Ok(options) => {
                let code = (library.instproxy_browse)(client, options, &mut result);
                (library.plist_free)(options);
                code
            }
            Err(_) => -1,
        };
        (library.instproxy_client_free)(client);
        code
    };
    if code != 0 {
        return Err(io::Error::other(format!("installation_proxy error {code}")));
    }
    // SAFETY: the result node browse gave, owned here.
    let Some(Value::Array(apps)) = (unsafe { from_node(library, result) }) else {
        return Ok(Vec::new());
    };
    let mut shared: Vec<(String, String)> = apps
        .iter()
        .filter(|app| app.get("UIFileSharingEnabled") == Some(&Value::Bool(true)))
        .filter_map(|app| {
            let id = app.str("CFBundleIdentifier")?.to_owned();
            let name = app
                .str("CFBundleDisplayName")
                .or(app.str("CFBundleName"))
                .unwrap_or(&id)
                .to_owned();
            Some((id, name))
        })
        .collect();
    shared.sort_by_key(|(_, name)| name.to_lowercase());
    Ok(shared)
}

/// A mobilebackup2 connection with what a backup holds around it: the notification proxy that tells the device
/// a sync runs, and AFC with the sync lock iTunes takes. Dropping it releases the lock and frees all three.
pub struct Backup2 {
    client: Handle,
    notifications: Handle,
    files: Afc,
    lock: Option<u64>,
}

// SAFETY: one backup runs on one thread; libimobiledevice holds no thread-local state for these clients.
unsafe impl Send for Backup2 {}

/// The status of one raw frame of a backup's file stream.
pub const RAW_DATA: u8 = 0x0c;

impl Backup2 {
    /// mobilebackup2 on the device with `udid`, protocol 2.0 or 2.1, inside the sync lock; also the device's
    /// values Info.plist needs. Fails, starting nothing more, when the lock cannot be had in 10 seconds.
    pub fn connect(udid: &str) -> io::Result<(Self, Value)> {
        let library = library()?;
        let mut lockdown = Lockdown::connect(udid)?;
        lockdown.start_session()?;
        let values = lockdown.value(None, None)?;
        let service = |name: &CStr, escrow: bool| -> io::Result<Handle> {
            let mut service = ptr::null_mut();
            // SAFETY: a live client in session, a C string and an out-pointer.
            refused(unsafe {
                match escrow {
                    true => (library.lockdownd_start_service_with_escrow_bag)(
                        lockdown.client,
                        name.as_ptr(),
                        &mut service,
                    ),
                    false => (library.lockdownd_start_service)(
                        lockdown.client,
                        name.as_ptr(),
                        &mut service,
                    ),
                }
            })?;
            Ok(service)
        };
        let made = |code: c_int, what: &str| match code {
            0 => Ok(()),
            code => Err(io::Error::other(format!("{what} error {code}"))),
        };
        let notify = service(c"com.apple.mobile.notification_proxy", false)?;
        let mut notifications = ptr::null_mut();
        // SAFETY: the device and the service just started; the descriptor is freed once the client holds it.
        made(
            unsafe {
                let code = (library.np_client_new)(lockdown.device.0, notify, &mut notifications);
                (library.lockdownd_service_descriptor_free)(notify);
                code
            },
            "notification_proxy",
        )?;
        let files = Afc::connect(udid)?;
        let backup = service(c"com.apple.mobilebackup2", true)?;
        let mut client = ptr::null_mut();
        // SAFETY: as above.
        let code = unsafe {
            let code = (library.mobilebackup2_client_new)(lockdown.device.0, backup, &mut client);
            (library.lockdownd_service_descriptor_free)(backup);
            code
        };
        let mut connection = Backup2 {
            client: ptr::null_mut(),
            notifications,
            files,
            lock: None,
        };
        made(code, "mobilebackup2")?;
        connection.client = client;
        let (mut versions, mut chosen) = ([2.0f64, 2.1], 0.0f64);
        // SAFETY: two versions and an out-pointer.
        made(
            unsafe {
                (library.mobilebackup2_version_exchange)(
                    client,
                    versions.as_mut_ptr(),
                    2,
                    &mut chosen,
                )
            },
            "mobilebackup2 version",
        )?;
        connection.take_lock()?;
        Ok((connection, values))
    }

    fn post(&mut self, name: &CStr) {
        if let Ok(library) = library() {
            // SAFETY: a live client and a C string.
            unsafe { (library.np_post_notification)(self.notifications, name.as_ptr()) };
        }
    }

    // iTunes' sync lock: syncWillStart, an exclusive lock on /com.apple.itunes.lock_sync, syncDidStart.
    fn take_lock(&mut self) -> io::Result<()> {
        let library = library()?;
        self.post(c"com.apple.itunes-mobdev.syncWillStart");
        let mut handle = 0;
        // SAFETY: a live client, a C string and an out-pointer; AFC_FOPEN_RW, as iTunes opens the lock file.
        afc_result(unsafe {
            (library.afc_file_open)(
                self.files.client,
                c"/com.apple.itunes.lock_sync".as_ptr(),
                2,
                &mut handle,
            )
        })?;
        self.post(c"com.apple.itunes-mobdev.syncLockRequest");
        for _ in 0..50 {
            // SAFETY: the handle just opened; AFC_LOCK_EX.
            match unsafe { (library.afc_file_lock)(self.files.client, handle, 2 | 4) } {
                0 => {
                    self.lock = Some(handle);
                    self.post(c"com.apple.itunes-mobdev.syncDidStart");
                    return Ok(());
                }
                19 => std::thread::sleep(std::time::Duration::from_millis(200)),
                code => {
                    // SAFETY: the handle just opened, closed once.
                    unsafe { (library.afc_file_close)(self.files.client, handle) };
                    return Err(afc_error(code));
                }
            }
        }
        // SAFETY: as above.
        unsafe { (library.afc_file_close)(self.files.client, handle) };
        Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "another sync holds the device",
        ))
    }

    /// Sends `request` ("Backup") for `udid`, with `options` if any.
    pub fn request(
        &mut self,
        request: &str,
        udid: &str,
        options: Option<&Value>,
    ) -> io::Result<()> {
        let library = library()?;
        let (request, udid) = (text(request)?, text(udid)?);
        let options = options
            .map(|options| to_node(library, options))
            .transpose()?;
        // SAFETY: a live client, C strings and a node or null, freed after the call copies it.
        let code = unsafe {
            let code = (library.mobilebackup2_send_request)(
                self.client,
                request.as_ptr(),
                udid.as_ptr(),
                udid.as_ptr(),
                options.unwrap_or(ptr::null_mut()),
            );
            if let Some(options) = options {
                (library.plist_free)(options);
            }
            code
        };
        match code {
            0 => Ok(()),
            code => Err(io::Error::other(format!(
                "mobilebackup2 refused the request ({code})"
            ))),
        }
    }

    /// Sends the message `name` with `options` merged in (ChangePassword), not wrapped as a request.
    pub fn message(&mut self, name: &str, options: &Value) -> io::Result<()> {
        let library = library()?;
        let name = text(name)?;
        let options = to_node(library, options)?;
        // SAFETY: a live client, a C string and a node freed after the call copies it.
        let code = unsafe {
            let code = (library.mobilebackup2_send_message)(self.client, name.as_ptr(), options);
            (library.plist_free)(options);
            code
        };
        match code {
            0 => Ok(()),
            code => Err(io::Error::other(format!("mobilebackup2 error {code}"))),
        }
    }

    /// The next DeviceLink message, or None while the device is not ready.
    pub fn receive(&mut self) -> io::Result<Option<Value>> {
        let library = library()?;
        let (mut message, mut name) = (ptr::null_mut(), ptr::null_mut());
        // SAFETY: a live client and out-pointers; the name is malloc'd, the node is freed by from_node.
        let code = unsafe {
            (library.mobilebackup2_receive_message)(self.client, &mut message, &mut name)
        };
        // SAFETY: null or malloc'd.
        unsafe { libc::free(name.cast()) };
        match code {
            0 => Ok(unsafe { from_node(library, message) }),
            -5 => Ok(None),
            code => Err(io::Error::other(format!("mobilebackup2 error {code}"))),
        }
    }

    /// DLMessageStatusResponse with `code`, `description` and `value` (empty when None).
    pub fn status(
        &mut self,
        code: i64,
        description: Option<&str>,
        value: Option<&Value>,
    ) -> io::Result<()> {
        let library = library()?;
        let description = description.map(text).transpose()?;
        let value = value.map(|value| to_node(library, value)).transpose()?;
        // SAFETY: a live client, a C string or null, and a node or null that is freed after the call copies it.
        let code = unsafe {
            let code = (library.mobilebackup2_send_status_response)(
                self.client,
                code as c_int,
                description
                    .as_ref()
                    .map_or(ptr::null(), |text| text.as_ptr()),
                value.unwrap_or(ptr::null_mut()),
            );
            if let Some(value) = value {
                (library.plist_free)(value);
            }
            code
        };
        match code {
            0 => Ok(()),
            code => Err(io::Error::other(format!("mobilebackup2 error {code}"))),
        }
    }

    /// Writes all of `bytes` to the raw file stream.
    pub fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        let library = library()?;
        let mut at = 0;
        while at < bytes.len() {
            let mut sent = 0;
            // SAFETY: the rest of `bytes`.
            let code = unsafe {
                (library.mobilebackup2_send_raw)(
                    self.client,
                    bytes[at..].as_ptr().cast(),
                    (bytes.len() - at) as u32,
                    &mut sent,
                )
            };
            if code != 0 || sent == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "the device stopped reading",
                ));
            }
            at += sent as usize;
        }
        Ok(())
    }

    /// Fills `buffer` from the raw file stream.
    pub fn receive_exact(&mut self, buffer: &mut [u8]) -> io::Result<()> {
        let library = library()?;
        let (mut at, mut idle) = (0, 0);
        while at < buffer.len() {
            let mut read = 0;
            // SAFETY: the rest of `buffer`.
            let code = unsafe {
                (library.mobilebackup2_receive_raw)(
                    self.client,
                    buffer[at..].as_mut_ptr().cast(),
                    (buffer.len() - at) as u32,
                    &mut read,
                )
            };
            match (code, read) {
                (0 | -5, 0) if idle < 300 => idle += 1,
                (0, read) => (at, idle) = (at + read as usize, 0),
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "the device stopped sending",
                    ));
                }
            }
        }
        Ok(())
    }
}

impl Drop for Backup2 {
    fn drop(&mut self) {
        let Ok(library) = library() else {
            return;
        };
        if let Some(handle) = self.lock.take() {
            // SAFETY: the lock's handle, unlocked (AFC_LOCK_UN) and closed once.
            unsafe {
                (library.afc_file_lock)(self.files.client, handle, 8 | 4);
                (library.afc_file_close)(self.files.client, handle);
            }
            self.post(c"com.apple.itunes-mobdev.syncDidFinish");
        }
        // SAFETY: clients from their _new calls, or null, freed once.
        unsafe {
            if !self.client.is_null() {
                (library.mobilebackup2_client_free)(self.client);
            }
            (library.np_client_free)(self.notifications);
        }
    }
}

impl Drop for Afc {
    fn drop(&mut self) {
        if let Ok(library) = library() {
            // SAFETY: a client from afc_client_new, freed once, before its device.
            unsafe { (library.afc_client_free)(self.client) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn afc_lists_read_as_info() {
        let list: Vec<String> = [
            "st_size",
            "300",
            "st_ifmt",
            "S_IFDIR",
            "st_mtime",
            "1700000000000000000",
        ]
        .map(String::from)
        .to_vec();
        let found = info(&pairs(&list));
        assert!(found.is_dir && !found.is_link);
        assert_eq!(found.size, 300);
        assert_eq!(found.modified, Some(1_700_000_000_000_000_000));
    }

    #[test]
    fn afc_statuses_keep_their_meaning() {
        assert_eq!(afc_error(8).kind(), io::ErrorKind::NotFound);
        assert_eq!(afc_error(10).kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(afc_error(99).kind(), io::ErrorKind::Other);
    }
}
