//! The usbmuxd client: devices on USB, attach and detach, a pipe to a port on a device, and its pair record. usbmuxd
//! listens on the same socket on macOS and Linux (docs/ios-devices.md).

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use super::lockdown::{self, Attachment, Link, Route};
use crate::idevice::invalid;
use crate::plist::{self, Value};

const SOCKET: &str = "/var/run/usbmuxd";
/// libusbmuxd's override (`UNIX:<path>`), which points Fushi at another usbmuxd, such as the lab's fake one.
const SOCKET_ADDRESS: &str = "USBMUXD_SOCKET_ADDRESS";
// Header: length (with the header), version 1 (plist), message 8 (plist), tag; all u32 little-endian.
const HEADER: usize = 16;
const PLIST_VERSION: u32 = 1;
const PLIST_MESSAGE: u32 = 8;
// A plist larger than this is not usbmuxd talking.
const MAX_MESSAGE: usize = 1 << 20;

/// A device usbmuxd knows.
#[derive(Clone, Debug, PartialEq)]
struct Device {
    /// usbmuxd's number for this attachment; it changes on each plug.
    pub id: i64,
    /// The device's UDID (usbmuxd's `SerialNumber`).
    pub udid: String,
    /// Over USB rather than Wi-Fi.
    pub usb: bool,
}

/// What `listen` hears.
#[derive(Clone, Debug, PartialEq)]
enum Event {
    Attached(Device),
    Detached(i64),
}

/// One framed request: header and XML plist.
pub(super) fn frame(tag: u32, message: &Value) -> Vec<u8> {
    let body = plist::to_xml(message);
    let mut out = Vec::with_capacity(HEADER + body.len());
    for word in [
        (HEADER + body.len()) as u32,
        PLIST_VERSION,
        PLIST_MESSAGE,
        tag,
    ] {
        out.extend(word.to_le_bytes());
    }
    out.extend(body);
    out
}

/// The body length a header announces; an error for a header that is not a plist message.
fn body_length(header: &[u8; HEADER]) -> io::Result<usize> {
    let word = |i: usize| u32::from_le_bytes(header[i * 4..i * 4 + 4].try_into().unwrap());
    let length = word(0) as usize;
    if word(1) != PLIST_VERSION
        || word(2) != PLIST_MESSAGE
        || !(HEADER..MAX_MESSAGE).contains(&length)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "not a usbmuxd plist message",
        ));
    }
    Ok(length - HEADER)
}

pub(super) fn read_message(stream: &mut UnixStream) -> io::Result<Value> {
    let mut header = [0; HEADER];
    stream.read_exact(&mut header)?;
    let mut body = vec![0; body_length(&header)?];
    stream.read_exact(&mut body)?;
    plist::parse(&body).ok_or_else(|| invalid("unreadable usbmuxd reply"))
}

// Every request names its client, as libusbmuxd does; usbmuxd logs it.
fn request(kind: &str, extra: Vec<(String, Value)>) -> Value {
    let mut pairs = vec![
        ("MessageType".to_owned(), Value::from(kind)),
        ("ProgName".to_owned(), Value::from("Fushi")),
        ("ClientVersionString".to_owned(), Value::from("fushi")),
        ("kLibUSBMuxVersion".to_owned(), Value::Int(3)),
    ];
    pairs.extend(extra);
    Value::Dict(pairs)
}

fn ask(kind: &str, extra: Vec<(String, Value)>) -> io::Result<(UnixStream, Value)> {
    let mut stream = UnixStream::connect(socket())?;
    stream.write_all(&frame(1, &request(kind, extra)))?;
    let reply = read_message(&mut stream)?;
    Ok((stream, reply))
}

/// usbmuxd's socket: `SOCKET_ADDRESS` when set, else the system's; tests default to their own, so they never reach a
/// real device.
pub(super) fn socket() -> PathBuf {
    let default = match cfg!(test) {
        true => std::env::temp_dir().join(format!("fushi-usbmuxd-{}", std::process::id())),
        false => PathBuf::from(SOCKET),
    };
    std::env::var(SOCKET_ADDRESS)
        .ok()
        .and_then(|address| address.strip_prefix("UNIX:").map(PathBuf::from))
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(default)
}

/// Result codes usbmuxd answers (`Number`): 0 is fine, 3 is a refused connection, 2 a device that left.
fn result(reply: &Value) -> io::Result<()> {
    match reply.int("Number") {
        None | Some(0) => Ok(()),
        Some(2) => Err(io::Error::new(
            io::ErrorKind::NotConnected,
            "the device is gone",
        )),
        Some(3) => Err(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            "the device refused the port",
        )),
        Some(code) => Err(io::Error::other(format!("usbmuxd error {code}"))),
    }
}

/// A device from usbmuxd's `Properties` (ListDevices) or an `Attached` message.
fn device(message: &Value) -> Option<Device> {
    let properties = message.get("Properties").unwrap_or(message);
    Some(Device {
        id: message
            .int("DeviceID")
            .or_else(|| properties.int("DeviceID"))?,
        udid: properties.str("SerialNumber")?.to_owned(),
        usb: properties.str("ConnectionType") != Some("Network"),
    })
}

/// Calls `heard` for each attach and detach until it returns false or usbmuxd goes away; usbmuxd first replays an
/// `Attached` for each device already there. Blocks the thread: usbmuxd pushes, nothing polls.
fn listen(mut heard: impl FnMut(Event) -> bool) -> io::Result<()> {
    let (mut stream, reply) = ask("Listen", Vec::new())?;
    result(&reply)?;
    loop {
        let message = read_message(&mut stream)?;
        let event = match message.str("MessageType") {
            Some("Attached") => device(&message).map(Event::Attached),
            Some("Detached") => message.int("DeviceID").map(Event::Detached),
            _ => None,
        };
        if let Some(event) = event
            && !heard(event)
        {
            return Ok(());
        }
    }
}

/// The devices on USB now, by UDID, each reachable by it from here on.
pub fn attached() -> io::Result<Vec<String>> {
    let (_, reply) = ask("ListDevices", Vec::new())?;
    let Some(Value::Array(listed)) = reply.get("DeviceList") else {
        return Err(invalid("ListDevices without DeviceList"));
    };
    Ok(listed
        .iter()
        .filter_map(device)
        .filter(|device| device.usb)
        .map(|device| {
            lockdown::reach(&device.udid, Route::Usb(device.id), true);
            device.udid
        })
        .collect())
}

/// A raw pipe to TCP `port` on the device: after usbmuxd says yes, the socket carries the device's bytes.
pub fn connect(device: i64, port: u16) -> io::Result<UnixStream> {
    let extra = vec![
        ("DeviceID".to_owned(), Value::Int(device)),
        // usbmuxd reads the port in network byte order from a little-endian field.
        (
            "PortNumber".to_owned(),
            Value::Int(port.swap_bytes() as i64),
        ),
    ];
    let (stream, reply) = ask("Connect", extra)?;
    result(&reply)?;
    stream.set_read_timeout(Some(lockdown::TIMEOUT))?;
    stream.set_write_timeout(Some(lockdown::TIMEOUT))?;
    Ok(stream)
}

/// Calls `heard` with each USB attach and detach, starting with the devices attached now, and keeps listening when
/// usbmuxd restarts. usbmuxd's own network devices are left out: Fushi's browse (`wifi.rs`) is the one source of
/// devices on Wi-Fi, so one source says when a device leaves it.
pub fn subscribe(heard: fn(Attachment)) {
    loop {
        let mut attached: HashMap<i64, String> = HashMap::new();
        let listened = listen(|event| {
            match event {
                Event::Attached(device) if device.usb => {
                    lockdown::reach(&device.udid, Route::Usb(device.id), true);
                    attached.insert(device.id, device.udid.clone());
                    heard(Attachment::Attached(device.udid, Link::Usb));
                }
                Event::Attached(_) => {}
                Event::Detached(id) => {
                    if let Some(udid) = attached.remove(&id) {
                        lockdown::reach(&udid, Route::Usb(id), false);
                        heard(Attachment::Detached(udid, Link::Usb));
                    }
                }
            }
            true
        });
        for (id, udid) in attached {
            lockdown::reach(&udid, Route::Usb(id), false);
            heard(Attachment::Detached(udid, Link::Usb));
        }
        // Linux starts usbmuxd when a device plugs in: until its socket shows, nothing is asked.
        let socket = socket();
        if listened.is_err() && !socket.exists() && crate::platform::wait_for(&socket).is_ok() {
            continue;
        }
        std::thread::sleep(Duration::from_secs(if listened.is_ok() { 1 } else { 5 }));
    }
}

/// The host's pair record for `udid`, which usbmuxd keeps; `NotFound` when this computer was never trusted.
pub fn pair_record(udid: &str) -> io::Result<Value> {
    let (_, reply) = ask(
        "ReadPairRecord",
        vec![("PairRecordID".to_owned(), Value::from(udid))],
    )?;
    if reply.int("Number").is_some_and(|code| code != 0) {
        return Err(io::Error::new(io::ErrorKind::NotFound, "no pair record"));
    }
    reply
        .data("PairRecordData")
        .and_then(plist::parse)
        .ok_or_else(|| invalid("unreadable pair record"))
}

/// usbmuxd's system BUID, which lockdownd's StartSession wants.
pub fn buid() -> io::Result<String> {
    let (_, reply) = ask("ReadBUID", Vec::new())?;
    reply
        .str("BUID")
        .map(str::to_owned)
        .ok_or_else(|| invalid("ReadBUID without BUID"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_carries_its_length_and_plist_type() {
        let bytes = frame(7, &request("ListDevices", Vec::new()));
        let header: [u8; HEADER] = bytes[..HEADER].try_into().unwrap();
        assert_eq!(body_length(&header).unwrap(), bytes.len() - HEADER);
        assert_eq!(&bytes[12..16], &7u32.to_le_bytes());
        let body = plist::parse(&bytes[HEADER..]).unwrap();
        assert_eq!(body.str("MessageType"), Some("ListDevices"));
        let mut binary = header;
        binary[8] = 3;
        assert!(body_length(&binary).is_err());
    }

    #[test]
    fn reads_attached_devices_and_their_kind() {
        // An anonymised Attached message as usbmuxd on macOS sends it.
        let attached = Value::dict([
            ("DeviceID", Value::Int(12)),
            ("MessageType", "Attached".into()),
            (
                "Properties",
                Value::dict([
                    ("ConnectionType", "USB".into()),
                    ("DeviceID", Value::Int(12)),
                    (
                        "SerialNumber",
                        "0123456789abcdef0123456789abcdef01234567".into(),
                    ),
                ]),
            ),
        ]);
        let found = device(&attached).unwrap();
        assert_eq!((found.id, found.usb), (12, true));
        assert_eq!(found.udid.len(), 40);
        let wifi = Value::dict([
            ("DeviceID", Value::Int(3)),
            (
                "Properties",
                Value::dict([
                    ("ConnectionType", "Network".into()),
                    ("SerialNumber", "x".into()),
                ]),
            ),
        ]);
        assert!(!device(&wifi).unwrap().usb);
    }

    #[test]
    fn result_codes_name_their_failure() {
        assert!(result(&Value::dict([("Number", Value::Int(0))])).is_ok());
        let refused = result(&Value::dict([("Number", Value::Int(3))])).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::ConnectionRefused);
    }
}
