//! The usbmuxd client: devices, attach and detach, a pipe to a port on a device, and its pair record. usbmuxd listens
//! on the same socket on macOS and Linux (research/iphone/NOTES.md §1).

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;

use super::plist::{self, Value};

const SOCKET: &str = "/var/run/usbmuxd";
// Header: length (with the header), version 1 (plist), message 8 (plist), tag; all u32 little-endian.
const HEADER: usize = 16;
const PLIST_VERSION: u32 = 1;
const PLIST_MESSAGE: u32 = 8;
// A plist larger than this is not usbmuxd talking.
const MAX_MESSAGE: usize = 1 << 20;
const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// A device usbmuxd knows.
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    /// usbmuxd's number for this attachment; it changes on each plug.
    pub id: i64,
    /// The device's UDID (usbmuxd's `SerialNumber`).
    pub udid: String,
    /// Over USB rather than Wi-Fi.
    pub usb: bool,
}

/// What `listen` hears.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Attached(Device),
    Detached(i64),
}

/// One framed request: header and XML plist.
pub fn frame(tag: u32, message: &Value) -> Vec<u8> {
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
pub fn body_length(header: &[u8; HEADER]) -> io::Result<usize> {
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

fn read_message(stream: &mut UnixStream) -> io::Result<Value> {
    let mut header = [0; HEADER];
    stream.read_exact(&mut header)?;
    let mut body = vec![0; body_length(&header)?];
    stream.read_exact(&mut body)?;
    plist::parse(&body).ok_or_else(|| invalid("unreadable usbmuxd reply"))
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_owned())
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
    let mut stream = UnixStream::connect(SOCKET)?;
    stream.write_all(&frame(1, &request(kind, extra)))?;
    let reply = read_message(&mut stream)?;
    Ok((stream, reply))
}

/// Result codes usbmuxd answers (`Number`): 0 is fine, 3 is a refused connection, 2 a device that left.
fn result(reply: &Value) -> io::Result<()> {
    match reply.int("Number") {
        None | Some(0) => Ok(()),
        Some(2) => Err(io::Error::new(
            io::ErrorKind::NotFound,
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
pub fn device(message: &Value) -> Option<Device> {
    let properties = message.get("Properties").unwrap_or(message);
    Some(Device {
        id: message
            .int("DeviceID")
            .or_else(|| properties.int("DeviceID"))?,
        udid: properties.str("SerialNumber")?.to_owned(),
        usb: properties.str("ConnectionType") != Some("Network"),
    })
}

/// The devices attached now (the live test's way in; Fushi listens instead).
#[cfg(test)]
pub fn devices() -> io::Result<Vec<Device>> {
    let (_, reply) = ask("ListDevices", Vec::new())?;
    match reply.get("DeviceList") {
        Some(Value::Array(list)) => Ok(list.iter().filter_map(device).collect()),
        _ => Err(invalid("ListDevices without DeviceList")),
    }
}

/// Calls `heard` for each attach and detach until it returns false or usbmuxd goes away; usbmuxd first replays an
/// `Attached` for each device already there. Blocks the thread: usbmuxd pushes, nothing polls.
pub fn listen(mut heard: impl FnMut(Event) -> bool) -> io::Result<()> {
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
    // A device that stops answering without leaving fails its call instead of holding the thread and the device.
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    Ok(stream)
}

/// usbmuxd keeps no pair record for the device: this computer was never trusted.
#[derive(Debug)]
pub struct NoPairRecord;

impl std::fmt::Display for NoPairRecord {
    fn fmt(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        formatter.write_str("no pair record")
    }
}

impl std::error::Error for NoPairRecord {}

/// The host's pair record for `udid`, which usbmuxd keeps; a `NoPairRecord` when this computer was never trusted.
pub fn pair_record(udid: &str) -> io::Result<Value> {
    let (_, reply) = ask(
        "ReadPairRecord",
        vec![("PairRecordID".to_owned(), Value::from(udid))],
    )?;
    if reply.int("Number").is_some_and(|code| code != 0) {
        return Err(io::Error::new(io::ErrorKind::NotFound, NoPairRecord));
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
                    ("LocationID", Value::Int(336592896)),
                    ("ProductID", Value::Int(4759)),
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
    fn the_port_goes_in_network_order() {
        assert_eq!(62078u16.swap_bytes(), 0x7EF2);
    }

    #[test]
    fn result_codes_name_their_failure() {
        assert!(result(&Value::dict([("Number", Value::Int(0))])).is_ok());
        let refused = result(&Value::dict([("Number", Value::Int(3))])).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::ConnectionRefused);
    }
}
