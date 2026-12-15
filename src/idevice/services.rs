//! The plist services past AFC (docs/ios-devices.md): installation_proxy's Browse for the apps that share files,
//! notification_proxy for the sync notifications, and mobilebackup2 over DeviceLink for a backup.

use std::io::{self, Read, Write};

use super::afc::{self, Afc};
use super::lockdown::{self, Lockdown, Stream};
use crate::plist::Value;

const EMPTY: &str = "___EmptyParameterString___";
// DeviceLink's version, mobilebackup2's as libimobiledevice gives it (`MBACKUP2_VERSION_INT1`).
const DEVICE_LINK_MAJOR: i64 = 300;
/// The status of one raw frame of a backup's file stream.
pub const RAW_DATA: u8 = 0x0c;

fn text(value: &str) -> Value {
    Value::String(value.to_owned())
}

fn dict(pairs: Vec<(&str, Value)>) -> Value {
    Value::Dict(
        pairs
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

/// The apps on the device that share files with a computer (`UIFileSharingEnabled`), as bundle id and name:
/// installation_proxy's Browse, which only reads.
pub fn shared_apps(udid: &str) -> io::Result<Vec<(String, String)>> {
    let mut lockdown = Lockdown::connect(udid)?;
    lockdown.start_session()?;
    let mut stream = lockdown.start_service("com.apple.mobile.installation_proxy", false)?;
    Ok(shared_in(&browse(&mut stream)?))
}

// Browse for the user's apps: the device sends the list in parts, then `Status` Complete.
fn browse(stream: &mut (impl Read + Write + ?Sized)) -> io::Result<Vec<Value>> {
    let attributes = [
        "CFBundleIdentifier",
        "CFBundleDisplayName",
        "CFBundleName",
        "UIFileSharingEnabled",
    ];
    let options = dict(vec![
        ("ApplicationType", text("User")),
        (
            "ReturnAttributes",
            Value::Array(attributes.iter().map(|name| text(name)).collect()),
        ),
    ]);
    lockdown::send(
        stream,
        &dict(vec![
            ("Command", text("Browse")),
            ("ClientOptions", options),
        ]),
    )?;
    let mut apps = Vec::new();
    loop {
        let reply = lockdown::receive_now(stream)?;
        if let Some(error) = reply.str("Error") {
            return Err(io::Error::other(format!("installation_proxy: {error}")));
        }
        if let Some(Value::Array(part)) = reply.get("CurrentList") {
            apps.extend(part.iter().cloned());
        }
        if reply.str("Status") == Some("Complete") {
            return Ok(apps);
        }
    }
}

fn shared_in(apps: &[Value]) -> Vec<(String, String)> {
    let mut shared: Vec<(String, String)> = apps
        .iter()
        .filter(|app| app.bool("UIFileSharingEnabled") == Some(true))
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
    shared
}

/// A mobilebackup2 connection with what a backup holds around it: the notification proxy that tells the device
/// a sync runs, and AFC with the sync lock iTunes takes. Dropping it releases the lock and says goodbye to both.
pub struct Backup2 {
    stream: Stream,
    notifications: Stream,
    files: Afc,
    lock: Option<u64>,
}

impl Backup2 {
    /// mobilebackup2 on the device with `udid`, protocol 2.0 or 2.1, inside the sync lock; also the device's
    /// values Info.plist needs. Fails, starting nothing more, when the lock cannot be had in 10 seconds.
    pub fn connect(udid: &str) -> io::Result<(Self, Value)> {
        let mut lockdown = Lockdown::connect(udid)?;
        lockdown.start_session()?;
        let values = lockdown.value(None, None)?;
        let notifications = lockdown.start_service("com.apple.mobile.notification_proxy", false)?;
        let files = Afc::connect(udid)?;
        let mut stream = lockdown.start_service("com.apple.mobilebackup2", true)?;
        drop(lockdown);
        hello(&mut stream)?;
        let mut connection = Backup2 {
            stream,
            notifications,
            files,
            lock: None,
        };
        connection.take_lock()?;
        Ok((connection, values))
    }

    fn post(&mut self, name: &str) {
        let message = dict(vec![
            ("Command", text("PostNotification")),
            ("Name", text(name)),
        ]);
        let _ = lockdown::send(&mut self.notifications, &message);
    }

    // iTunes' sync lock: syncWillStart, an exclusive lock on /com.apple.itunes.lock_sync, syncDidStart.
    fn take_lock(&mut self) -> io::Result<()> {
        self.post("com.apple.itunes-mobdev.syncWillStart");
        let handle = self
            .files
            .open("/com.apple.itunes.lock_sync", afc::READ_WRITE)?;
        self.post("com.apple.itunes-mobdev.syncLockRequest");
        for _ in 0..50 {
            match self.files.lock(handle, afc::LOCK_EXCLUSIVE) {
                Ok(()) => {
                    self.lock = Some(handle);
                    self.post("com.apple.itunes-mobdev.syncDidStart");
                    return Ok(());
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(200))
                }
                Err(error) => {
                    let _ = self.files.close(handle);
                    return Err(error);
                }
            }
        }
        let _ = self.files.close(handle);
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
        let mut pairs = vec![
            ("MessageName", text(request)),
            ("TargetIdentifier", text(udid)),
            ("SourceIdentifier", text(udid)),
        ];
        pairs.extend(options.map(|options| ("Options", options.clone())));
        process(&mut self.stream, dict(pairs))
    }

    /// Sends the message `name` with `options` merged in (ChangePassword), not wrapped as a request.
    pub fn message(&mut self, name: &str, options: &Value) -> io::Result<()> {
        let mut pairs = match options {
            Value::Dict(pairs) => pairs.clone(),
            _ => Vec::new(),
        };
        pairs.retain(|(key, _)| key != "MessageName");
        pairs.push(("MessageName".to_owned(), text(name)));
        process(&mut self.stream, Value::Dict(pairs))
    }

    /// The next DeviceLink message, or None while the device is not ready.
    pub fn receive(&mut self) -> io::Result<Option<Value>> {
        lockdown::receive(&mut self.stream, true)
    }

    /// DLMessageStatusResponse with `code`, `description` and `value` (empty when None).
    pub fn status(
        &mut self,
        code: i64,
        description: Option<&str>,
        value: Option<&Value>,
    ) -> io::Result<()> {
        lockdown::send(&mut self.stream, &status_message(code, description, value))
    }

    /// Writes all of `bytes` to the raw file stream.
    pub fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.stream.write_all(bytes)?;
        self.stream.flush()
    }

    /// Fills `buffer` from the raw file stream.
    pub fn receive_exact(&mut self, buffer: &mut [u8]) -> io::Result<()> {
        lockdown::read_whole(&mut self.stream, buffer)
    }
}

impl Drop for Backup2 {
    fn drop(&mut self) {
        if let Some(handle) = self.lock.take() {
            let _ = self.files.lock(handle, afc::UNLOCK);
            let _ = self.files.close(handle);
            self.post("com.apple.itunes-mobdev.syncDidFinish");
        }
        let goodbye = Value::Array(vec![text("DLMessageDisconnect"), text(EMPTY)]);
        let _ = lockdown::send(&mut self.stream, &goodbye);
        let _ = lockdown::send(
            &mut self.notifications,
            &dict(vec![("Command", text("Shutdown"))]),
        );
    }
}

fn process(stream: &mut (impl Write + ?Sized), message: Value) -> io::Result<()> {
    lockdown::send(
        stream,
        &Value::Array(vec![text("DLMessageProcessMessage"), message]),
    )
}

fn status_message(code: i64, description: Option<&str>, value: Option<&Value>) -> Value {
    Value::Array(vec![
        text("DLMessageStatusResponse"),
        Value::Int(code),
        text(description.unwrap_or(EMPTY)),
        value.cloned().unwrap_or_else(|| text(EMPTY)),
    ])
}

fn unexpected(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("mobilebackup2: {what}"))
}

fn named(message: &Value, name: &str) -> bool {
    matches!(message, Value::Array(items) if items.first() == Some(&text(name)))
}

// DeviceLink's version exchange, then mobilebackup2's Hello with protocols 2.0 and 2.1.
fn hello(stream: &mut (impl Read + Write + ?Sized)) -> io::Result<()> {
    let offer = lockdown::receive_now(stream)?;
    let major = match &offer {
        Value::Array(items) if named(&offer, "DLMessageVersionExchange") => match items.get(1) {
            Some(Value::Int(major)) => *major,
            _ => return Err(unexpected("no DeviceLink version")),
        },
        _ => return Err(unexpected("no DeviceLink version exchange")),
    };
    if major > DEVICE_LINK_MAJOR {
        return Err(unexpected("a newer DeviceLink"));
    }
    lockdown::send(
        stream,
        &Value::Array(vec![
            text("DLMessageVersionExchange"),
            text("DLVersionsOk"),
            Value::Int(DEVICE_LINK_MAJOR),
        ]),
    )?;
    if !named(&lockdown::receive_now(stream)?, "DLMessageDeviceReady") {
        return Err(unexpected("the device is not ready"));
    }
    let versions = Value::Array(vec![Value::Real(2.0), Value::Real(2.1)]);
    process(
        stream,
        dict(vec![
            ("MessageName", text("Hello")),
            ("SupportedProtocolVersions", versions),
        ]),
    )?;
    let reply = lockdown::receive_now(stream)?;
    match &reply {
        Value::Array(items) if named(&reply, "DLMessageProcessMessage") => {
            match items.get(1).and_then(|answer| answer.int("ErrorCode")) {
                Some(0) => Ok(()),
                code => Err(unexpected(&format!("Hello refused ({code:?})"))),
            }
        }
        _ => Err(unexpected("no answer to Hello")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plist;

    // A device that answers from `replies` and keeps what the host sends.
    struct Device {
        replies: io::Cursor<Vec<u8>>,
        sent: Vec<u8>,
    }

    impl Device {
        fn new(replies: &[Value]) -> Self {
            let mut bytes = Vec::new();
            for reply in replies {
                lockdown::send(&mut bytes, reply).unwrap();
            }
            Device {
                replies: io::Cursor::new(bytes),
                sent: Vec::new(),
            }
        }

        fn sent(&self) -> Vec<Value> {
            let mut reading = io::Cursor::new(self.sent.clone());
            std::iter::from_fn(|| lockdown::receive_now(&mut reading).ok()).collect()
        }
    }

    impl Read for Device {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.replies.read(buf)
        }
    }

    impl Write for Device {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.sent.write(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn array(items: Vec<Value>) -> Value {
        Value::Array(items)
    }

    #[test]
    fn hello_follows_the_device_link_exchange() {
        let mut device = Device::new(&[
            array(vec![
                text("DLMessageVersionExchange"),
                Value::Int(300),
                Value::Int(0),
            ]),
            array(vec![text("DLMessageDeviceReady")]),
            array(vec![
                text("DLMessageProcessMessage"),
                dict(vec![
                    ("ErrorCode", Value::Int(0)),
                    ("ProtocolVersion", Value::Real(2.1)),
                ]),
            ]),
        ]);
        hello(&mut device).unwrap();
        let sent = device.sent();
        assert_eq!(
            sent[0],
            array(vec![
                text("DLMessageVersionExchange"),
                text("DLVersionsOk"),
                Value::Int(300)
            ])
        );
        let Value::Array(items) = &sent[1] else {
            panic!()
        };
        assert_eq!(items[1].str("MessageName"), Some("Hello"));
        assert_eq!(
            items[1].get("SupportedProtocolVersions"),
            Some(&array(vec![Value::Real(2.0), Value::Real(2.1)]))
        );
    }

    #[test]
    fn a_refused_hello_is_an_error() {
        let mut device = Device::new(&[
            array(vec![text("DLMessageVersionExchange"), Value::Int(300)]),
            array(vec![text("DLMessageDeviceReady")]),
            array(vec![
                text("DLMessageProcessMessage"),
                dict(vec![("ErrorCode", Value::Int(-1))]),
            ]),
        ]);
        assert!(hello(&mut device).is_err());
    }

    #[test]
    fn a_status_fills_its_empty_parts() {
        let message = plist::to_xml(&status_message(0, None, None));
        let parsed = plist::parse(&message).unwrap();
        assert_eq!(
            parsed,
            array(vec![
                text("DLMessageStatusResponse"),
                Value::Int(0),
                text(EMPTY),
                text(EMPTY)
            ])
        );
    }

    #[test]
    fn browse_gathers_the_parts_and_keeps_shared_apps() {
        let app = |id: &str, name: &str, shared: bool| {
            dict(vec![
                ("CFBundleIdentifier", text(id)),
                ("CFBundleDisplayName", text(name)),
                ("UIFileSharingEnabled", Value::Bool(shared)),
            ])
        };
        let mut device = Device::new(&[
            dict(vec![
                ("Status", text("BrowsingApplications")),
                (
                    "CurrentList",
                    array(vec![app("org.example.b", "beta", true)]),
                ),
            ]),
            dict(vec![
                ("Status", text("BrowsingApplications")),
                (
                    "CurrentList",
                    array(vec![
                        app("org.example.a", "Alpha", true),
                        app("org.example.c", "Gamma", false),
                    ]),
                ),
            ]),
            dict(vec![("Status", text("Complete"))]),
        ]);
        let apps = browse(&mut device).unwrap();
        assert_eq!(
            shared_in(&apps),
            [
                ("org.example.a".to_owned(), "Alpha".to_owned()),
                ("org.example.b".to_owned(), "beta".to_owned())
            ]
        );
        assert_eq!(device.sent()[0].str("Command"), Some("Browse"));
    }
}
