//! libimobiledevice, opened at run time: Fushi runs without it and then lists no device (docs/ios-devices.md). Only
//! the calls Fushi reads with are taken; none pairs, writes to the device or starts a service other than AFC.

use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io;
use std::ptr;
use std::sync::{Arc, OnceLock};

use crate::plist::{self, Value};

type Handle = *mut c_void;

/// One USB attach or detach, by UDID.
pub enum Attachment {
    Attached(String),
    Detached(String),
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
        if event.connection != 1 || event.udid.is_null() {
            return;
        }
        // SAFETY: a C string for the length of the call.
        let udid = unsafe { CStr::from_ptr(event.udid) }
            .to_string_lossy()
            .into_owned();
        match event.kind {
            1 => heard(Attachment::Attached(udid)),
            2 => heard(Attachment::Detached(udid)),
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
        // SAFETY: out-pointer and C string; USB only (IDEVICE_LOOKUP_USBMUX).
        match unsafe { (library.idevice_new_with_options)(&mut device, udid.as_ptr(), 1 << 1) } {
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
        let (mut bytes, mut length) = (ptr::null_mut(), 0u32);
        // SAFETY: the node lockdownd gave; its binary form is copied out before both are freed.
        let parsed = unsafe {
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
        };
        parsed
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "unreadable lockdownd value"))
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
