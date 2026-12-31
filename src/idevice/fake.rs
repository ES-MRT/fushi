//! A usbmuxd with one device it plays, for tests that unplug the device mid-listing, mid-copy and mid-backup. It
//! speaks usbmuxd's plist protocol, lockdownd without TLS, AFC and DeviceLink as far as Fushi asks; the device's
//! files are a fixed tree whose bytes follow their offset.

use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::{afc, lockdown, usbmux};
use crate::platform::lock;
use crate::plist::{self, Value};

pub const UDID: &str = "fa4efa4efa4efa4efa4efa4efa4efa4efa4efa4e";
pub const PHOTOS: &str = "/DCIM/100APPLE";
pub const PHOTO: &str = "/DCIM/100APPLE/IMG_0001.JPG";
pub const MOVIE: &str = "/DCIM/100APPLE/IMG_0002.MOV";
const LOCK_FILE: &str = "/com.apple.itunes.lock_sync";
const PHOTO_SIZE: u64 = 4096;
const MOVIE_SIZE: u64 = 8 * afc::CHUNK as u64;
const AFC_PORT: u16 = 49152;
const NOTIFICATION_PORT: u16 = 49153;
const BACKUP_PORT: u16 = 49154;
const EMPTY: &str = "___EmptyParameterString___";

/// When the device leaves.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Moment {
    #[default]
    Never,
    /// On ReadDir of `PHOTOS`.
    Listing,
    /// After two chunks of `MOVIE`.
    Copy,
    /// After the backup's first step.
    Backup,
}

/// How the device leaves.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Unplug {
    /// usbmuxd's `Detached`, and its connections to the device close: a cable pulled.
    #[default]
    Both,
    /// `Detached` only: the device's connections stay open and silent, as one on Wi-Fi that walks away.
    Message,
    /// Every socket closes without a word, as when usbmuxd dies.
    Close,
}

#[derive(Default)]
struct State {
    plugged: bool,
    id: i64,
    moment: Moment,
    unplug: Unplug,
    listeners: Vec<UnixStream>,
    links: Vec<UnixStream>,
}

/// The fake usbmuxd, serving on its socket until the process ends.
#[derive(Clone)]
pub struct Fake(Arc<Mutex<State>>);

impl Fake {
    pub fn start(path: &Path) -> io::Result<Fake> {
        let _ = std::fs::remove_file(path);
        let listener = UnixListener::bind(path)?;
        let fake = Fake(Arc::default());
        let server = fake.clone();
        std::thread::spawn(move || {
            for client in listener.incoming().flatten() {
                let fake = server.clone();
                std::thread::spawn(move || drop(fake.serve(client)));
            }
        });
        Ok(fake)
    }

    /// Plugs the device in with a new usbmuxd number; it leaves by `unplug` at `moment`.
    pub fn plug(&self, moment: Moment, unplug: Unplug) {
        let mut state = lock(&self.0);
        state.plugged = true;
        state.id += 1;
        (state.moment, state.unplug) = (moment, unplug);
        let attached = attached(state.id);
        state
            .listeners
            .retain_mut(|listener| listener.write_all(&attached).is_ok());
    }

    pub fn unplug(&self) {
        let mut state = lock(&self.0);
        state.plugged = false;
        let detached = usbmux::frame(
            0,
            &Value::dict([
                ("MessageType", "Detached".into()),
                ("DeviceID", Value::Int(state.id)),
            ]),
        );
        if state.unplug != Unplug::Close {
            state
                .listeners
                .retain_mut(|listener| listener.write_all(&detached).is_ok());
        }
        if state.unplug != Unplug::Message {
            for link in state.links.drain(..) {
                let _ = link.shutdown(Shutdown::Both);
            }
        }
        if state.unplug == Unplug::Close {
            for listener in state.listeners.drain(..) {
                let _ = listener.shutdown(Shutdown::Both);
            }
        }
    }

    fn plugged(&self) -> bool {
        lock(&self.0).plugged
    }

    // Unplugs the device if it is to leave at `moment`; true when it did.
    fn leaves_at(&self, moment: Moment) -> bool {
        let leaves = {
            let state = lock(&self.0);
            state.plugged && state.moment == moment
        };
        if leaves {
            self.unplug();
        }
        leaves
    }

    fn serve(&self, mut client: UnixStream) -> io::Result<()> {
        let request = usbmux::read_message(&mut client)?;
        let reply = |client: &mut UnixStream, pairs: Vec<(&str, Value)>| {
            let pairs = pairs
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value));
            client.write_all(&usbmux::frame(1, &Value::Dict(pairs.collect())))
        };
        let result = |number: i64| {
            vec![
                ("MessageType", Value::from("Result")),
                ("Number", Value::Int(number)),
            ]
        };
        match request.str("MessageType") {
            Some("Listen") => {
                reply(&mut client, result(0))?;
                let mut state = lock(&self.0);
                if state.plugged {
                    client.write_all(&attached(state.id))?;
                }
                state.listeners.push(client);
                Ok(())
            }
            Some("ListDevices") => {
                let state = lock(&self.0);
                let listed = state.plugged.then(|| attached_message(state.id));
                let listed = Value::Array(listed.into_iter().collect());
                reply(&mut client, vec![("DeviceList", listed)])
            }
            Some("ReadPairRecord") => {
                let record = Value::dict([
                    ("HostID", "FAKE-HOST".into()),
                    ("EscrowBag", Value::Data(vec![0; 16])),
                ]);
                reply(
                    &mut client,
                    vec![("PairRecordData", Value::Data(plist::to_xml(&record)))],
                )
            }
            Some("ReadBUID") => reply(&mut client, vec![("BUID", "FAKE-BUID".into())]),
            Some("Connect") => {
                let id = request.int("DeviceID");
                {
                    let mut state = lock(&self.0);
                    if !state.plugged || id != Some(state.id) {
                        drop(state);
                        return reply(&mut client, result(2));
                    }
                    state.links.push(client.try_clone()?);
                }
                reply(&mut client, result(0))?;
                let port = request.int("PortNumber").unwrap_or(0) as u16;
                match port.swap_bytes() {
                    62078 => self.lockdownd(client),
                    AFC_PORT => self.afc(client),
                    BACKUP_PORT => self.backup(client),
                    _ => io::copy(&mut client, &mut io::sink()).map(drop),
                }
            }
            _ => reply(&mut client, result(1)),
        }
    }

    fn lockdownd(&self, mut stream: UnixStream) -> io::Result<()> {
        loop {
            let message = lockdown::receive_now(&mut stream)?;
            if !self.plugged() {
                return Ok(());
            }
            let reply = match message.str("Request") {
                Some("QueryType") => Value::dict([("Type", "com.apple.mobile.lockdown".into())]),
                Some("GetValue") => match value(message.str("Domain"), message.str("Key")) {
                    Some(value) => Value::dict([("Value", value)]),
                    None => Value::dict([("Error", "MissingValue".into())]),
                },
                Some("StartSession") => Value::dict([("SessionID", "FAKE".into())]),
                Some("StartService") => match message.str("Service") {
                    Some("com.apple.afc") => port(AFC_PORT),
                    Some("com.apple.mobile.notification_proxy") => port(NOTIFICATION_PORT),
                    Some("com.apple.mobilebackup2") => port(BACKUP_PORT),
                    _ => Value::dict([("Error", "InvalidService".into())]),
                },
                _ => Value::dict([("Error", "NotSupported".into())]),
            };
            lockdown::send(&mut stream, &reply)?;
        }
    }

    fn afc(&self, mut stream: UnixStream) -> io::Result<()> {
        let mut open: Vec<(String, u64)> = Vec::new();
        loop {
            let mut header = [0; afc::HEADER];
            stream.read_exact(&mut header)?;
            let word =
                |i: usize| u64::from_le_bytes(header[8 + i * 8..16 + i * 8].try_into().unwrap());
            let (entire, this, number, operation) = (word(0), word(1), word(2), word(3));
            let mut payload = vec![0; entire as usize - afc::HEADER];
            stream.read_exact(&mut payload)?;
            if !self.plugged() {
                return Ok(());
            }
            let fields = &payload[..this as usize - afc::HEADER];
            let number_at = |at: usize| u64::from_le_bytes(fields[at..at + 8].try_into().unwrap());
            let path = |at: usize| {
                String::from_utf8_lossy(fields[at..].split(|b| *b == 0).next().unwrap_or(&[]))
                    .into_owned()
            };
            let status = |code: u64| (afc::STATUS, code.to_le_bytes().to_vec());
            let (kind, body) = match operation {
                afc::READ_DIR => {
                    let folder = path(0);
                    if folder == PHOTOS && self.leaves_at(Moment::Listing) {
                        return Ok(());
                    }
                    match children(&folder) {
                        Some(names) => (
                            afc::DATA,
                            nul_joined([".", ".."].into_iter().chain(names.iter().copied())),
                        ),
                        None => status(8),
                    }
                }
                afc::GET_FILE_INFO => match kind(&path(0)) {
                    Some((is_dir, size)) => {
                        let ifmt = if is_dir { "S_IFDIR" } else { "S_IFREG" };
                        let size = size.to_string();
                        let pairs = [
                            "st_size",
                            &size,
                            "st_ifmt",
                            ifmt,
                            "st_mtime",
                            "1700000000000000000",
                        ];
                        (afc::DATA, nul_joined(pairs))
                    }
                    None => status(8),
                },
                afc::GET_DEVICE_INFO => {
                    let pairs = [
                        "FSTotalBytes",
                        "16000000000",
                        "FSFreeBytes",
                        "8000000000",
                        "FSBlockSize",
                        "4096",
                        "Model",
                        "iPhone3,1",
                    ];
                    (afc::DATA, nul_joined(pairs))
                }
                afc::FILE_OPEN => match kind(&path(8)) {
                    Some((false, _)) => {
                        open.push((path(8), 0));
                        (
                            afc::FILE_OPEN_RESULT,
                            (open.len() as u64).to_le_bytes().to_vec(),
                        )
                    }
                    _ => status(8),
                },
                afc::FILE_READ => {
                    let (handle, wanted) = (number_at(0) as usize, number_at(8));
                    let Some((file, offset)) =
                        handle.checked_sub(1).and_then(|at| open.get_mut(at))
                    else {
                        return Ok(());
                    };
                    if *file == MOVIE
                        && *offset >= 2 * afc::CHUNK as u64
                        && self.leaves_at(Moment::Copy)
                    {
                        return Ok(());
                    }
                    let size = kind(file).map_or(0, |(_, size)| size);
                    let end = size.min(*offset + wanted);
                    let bytes = (*offset..end).map(byte_at).collect();
                    *offset = end;
                    (afc::DATA, bytes)
                }
                afc::FILE_CLOSE | afc::FILE_LOCK => status(0),
                _ => status(1),
            };
            stream.write_all(&afc::packet(number, kind, &body, &[]))?;
        }
    }

    // DeviceLink's version exchange and Hello, the Backup request, one directory to make, then the device leaves.
    fn backup(&self, mut stream: UnixStream) -> io::Result<()> {
        let text = |text: &str| Value::String(text.to_owned());
        let array = Value::Array;
        lockdown::send(
            &mut stream,
            &array(vec![
                text("DLMessageVersionExchange"),
                Value::Int(300),
                Value::Int(0),
            ]),
        )?;
        lockdown::receive_now(&mut stream)?;
        lockdown::send(&mut stream, &array(vec![text("DLMessageDeviceReady")]))?;
        lockdown::receive_now(&mut stream)?;
        let ok = Value::dict([("ErrorCode", Value::Int(0))]);
        lockdown::send(
            &mut stream,
            &array(vec![text("DLMessageProcessMessage"), ok]),
        )?;
        lockdown::receive_now(&mut stream)?;
        let folder = format!("{UDID}/Snapshot");
        let step = vec![
            text("DLMessageCreateDirectory"),
            text(&folder),
            text(EMPTY),
            Value::Real(5.0),
        ];
        lockdown::send(&mut stream, &array(step))?;
        lockdown::receive_now(&mut stream)?;
        if self.leaves_at(Moment::Backup) {
            return Ok(());
        }
        let failed = Value::dict([
            ("ErrorCode", Value::Int(1)),
            ("ErrorDescription", "fake".into()),
        ]);
        lockdown::send(
            &mut stream,
            &array(vec![text("DLMessageProcessMessage"), failed]),
        )?;
        io::copy(&mut stream, &mut io::sink()).map(drop)
    }
}

fn attached(id: i64) -> Vec<u8> {
    usbmux::frame(0, &attached_message(id))
}

fn attached_message(id: i64) -> Value {
    Value::dict([
        ("MessageType", "Attached".into()),
        ("DeviceID", Value::Int(id)),
        (
            "Properties",
            Value::dict([
                ("ConnectionType", "USB".into()),
                ("DeviceID", Value::Int(id)),
                ("SerialNumber", UDID.into()),
            ]),
        ),
    ])
}

fn port(port: u16) -> Value {
    Value::dict([
        ("Port", Value::Int(port as i64)),
        ("Service", "fake".into()),
    ])
}

// lockdownd's values of an iPhone 4 on iOS 7.1.2 that Fushi reads; None for the rest, as MissingValue.
fn value(domain: Option<&str>, key: Option<&str>) -> Option<Value> {
    let main = Value::dict([
        ("DeviceName", "Fake iPhone".into()),
        ("DeviceClass", "iPhone".into()),
        ("ProductType", "iPhone3,1".into()),
        ("ProductVersion", "7.1.2".into()),
        ("BuildVersion", "11D257".into()),
        ("UniqueDeviceID", UDID.into()),
    ]);
    match (domain, key) {
        (None, None) => Some(main),
        (None, Some(key)) => main.get(key).cloned(),
        (Some("com.apple.disk_usage"), Some("TotalDataCapacity")) => {
            Some(Value::Int(16_000_000_000))
        }
        (Some("com.apple.disk_usage"), Some("AmountDataAvailable")) => {
            Some(Value::Int(8_000_000_000))
        }
        (Some("com.apple.mobile.battery"), Some("BatteryCurrentCapacity")) => Some(Value::Int(80)),
        _ => None,
    }
}

fn kind(path: &str) -> Option<(bool, u64)> {
    match path {
        "/" | "/DCIM" | PHOTOS => Some((true, 0)),
        PHOTO => Some((false, PHOTO_SIZE)),
        MOVIE => Some((false, MOVIE_SIZE)),
        LOCK_FILE => Some((false, 0)),
        _ => None,
    }
}

fn children(path: &str) -> Option<&'static [&'static str]> {
    match path {
        "/" => Some(&["DCIM", "com.apple.itunes.lock_sync"]),
        "/DCIM" => Some(&["100APPLE"]),
        PHOTOS => Some(&["IMG_0001.JPG", "IMG_0002.MOV"]),
        _ => None,
    }
}

fn nul_joined<'a>(parts: impl IntoIterator<Item = &'a str>) -> Vec<u8> {
    parts
        .into_iter()
        .flat_map(|part| part.bytes().chain([0]))
        .collect()
}

/// The byte at `offset` of every file on the device.
pub fn byte_at(offset: u64) -> u8 {
    (offset % 251) as u8
}

/// Runs `work` on a thread of its own and gives its result, or None when it takes longer than `limit`: a hang.
pub fn within<T: Send + 'static>(
    limit: Duration,
    work: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(work());
    });
    receiver.recv_timeout(limit).ok()
}

/// Waits up to `limit` for `done`.
pub fn until(limit: Duration, done: impl Fn() -> bool) -> bool {
    let started = Instant::now();
    while !done() {
        if started.elapsed() > limit {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

// Real usbmuxd ends a gone device's connections at once; a wait this long is a hang.
const SOON: Duration = Duration::from_secs(20);
/// Held by each test that plugs the one fake device of the test process.
pub static TURN: Mutex<()> = Mutex::new(());

/// The fake usbmuxd of the test process.
pub fn shared() -> &'static Fake {
    static FAKE: OnceLock<Fake> = OnceLock::new();
    FAKE.get_or_init(|| Fake::start(&usbmux::socket()).unwrap())
}

/// Plugs the device in, once Fushi saw it leave, and waits until Fushi can read it.
pub fn plug(moment: Moment, unplug: Unplug) {
    let left = until(SOON, || super::phone(UDID).is_none());
    assert!(left, "still there: {:?}", super::phone(UDID));
    shared().plug(moment, unplug);
    let ready = || super::phone(UDID).is_some_and(|phone| phone.access == super::Access::Ready);
    let shown = until(SOON, ready);
    assert!(shown, "not ready: {:?}", super::phone(UDID));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::idevice::{self, Access, backup};
    use crate::localize::tr;

    fn gone() -> bool {
        idevice::phone(UDID).is_none()
    }

    #[test]
    fn unplugging_mid_listing_copy_or_backup_fails_at_once_and_the_device_comes_back() {
        let _turn = lock(&TURN);
        let scratch = std::env::temp_dir().join(format!("fushi-unplug-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::create_dir_all(&scratch).unwrap();
        for unplug in [Unplug::Both, Unplug::Message, Unplug::Close] {
            plug(Moment::Listing, unplug);
            assert_eq!(idevice::list(UDID, "/DCIM").unwrap().len(), 1);
            let listed = within(SOON, || idevice::list(UDID, PHOTOS));
            let failed = listed.expect("a listing hangs").unwrap_err();
            assert_eq!(
                idevice::access_of(&failed),
                Access::Disconnected,
                "{unplug:?}"
            );
            assert!(
                until(SOON, gone),
                "{unplug:?}: the device stays after a listing"
            );

            plug(Moment::Copy, unplug);
            let phone = idevice::phone(UDID);
            let target = scratch.join(format!("{unplug:?}.MOV"));
            let to = target.clone();
            let copied = within(SOON, move || {
                idevice::copy_out(UDID, MOVIE, &to, &mut |_| true)
            });
            let failed = copied.expect("a copy hangs").unwrap_err();
            let (title, detail) =
                crate::window::device_copy_failure(phone.as_ref(), "IMG_0002.MOV", failed);
            let finder = tr!(
                "device-lost-copy",
                item = "IMG_0002.MOV",
                device = "iPhone",
                name = "Fake iPhone"
            );
            assert_eq!(title, finder.to_owned(), "{unplug:?}");
            assert_eq!(
                detail.to_string(),
                "",
                "{unplug:?}: the raw error reaches the alert"
            );
            assert!(!target.exists(), "{unplug:?}: a half copy is left");
            assert!(
                until(SOON, gone),
                "{unplug:?}: the device stays after a copy"
            );

            plug(Moment::Backup, unplug);
            let root = scratch.clone();
            let backed_up = within(SOON, move || backup::run(UDID, &root, &mut |_| true));
            let failed = backed_up.expect("a backup hangs").unwrap_err();
            assert!(idevice::connection_lost(&failed), "{unplug:?}: {failed}");
            assert!(
                until(SOON, gone),
                "{unplug:?}: the device stays after a backup"
            );
        }
        plug(Moment::Never, Unplug::Both);
        let target = scratch.join("whole.MOV");
        assert_eq!(
            idevice::copy_out(UDID, MOVIE, &target, &mut |_| true).unwrap(),
            MOVIE_SIZE
        );
        let bytes = std::fs::read(&target).unwrap();
        assert!(
            bytes
                .iter()
                .enumerate()
                .all(|(at, byte)| *byte == byte_at(at as u64))
        );
        let dated = std::fs::metadata(&target).unwrap().modified().unwrap();
        let device = std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        assert_eq!(dated, device);
        shared().unplug();
        std::fs::remove_dir_all(&scratch).unwrap();
    }

    #[test]
    fn what_an_earlier_plug_read_late_is_dropped() {
        let _turn = lock(&TURN);
        plug(Moment::Never, Unplug::Both);
        lock(idevice::registry()).phones.clear();
        idevice::keep_described(UDID.into(), 0);
        assert_eq!(idevice::phone(UDID), None);
        shared().unplug();
    }

    /// The fake device for a Fushi window, which must run with the same `USBMUXD_SOCKET_ADDRESS=UNIX:<path>`:
    /// `FAKE_MOMENT=listing|copy|backup USBMUXD_SOCKET_ADDRESS=UNIX:<path> cargo test fake_usbmuxd -- --ignored`.
    /// The device leaves at that moment, as a cable pulled, and comes back 10 seconds later.
    #[test]
    #[ignore]
    fn fake_usbmuxd() {
        let fake = Fake::start(&usbmux::socket()).unwrap();
        let moment = match std::env::var("FAKE_MOMENT").as_deref() {
            Ok("listing") => Moment::Listing,
            Ok("copy") => Moment::Copy,
            Ok("backup") => Moment::Backup,
            _ => Moment::Never,
        };
        loop {
            fake.plug(moment, Unplug::Both);
            until(Duration::MAX, || !fake.plugged());
            println!("fake device unplugged");
            std::thread::sleep(Duration::from_secs(10));
        }
    }
}
