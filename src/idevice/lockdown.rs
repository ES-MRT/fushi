//! lockdownd on port 62078 and the services it starts (docs/ios-devices.md). Fushi reads values, sets only
//! `EnableWifiConnections`, and starts only the services in `ALLOWED`; it never pairs: a session takes the pair
//! record usbmuxd already keeps.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use super::crypto;
use super::tls::Tls;
use super::usbmux;
use crate::platform::lock;
use crate::plist::{self, Value};

const PORT: u16 = 62078;
const LABEL: &str = "fushi";
const MAX_MESSAGE: usize = 1 << 26;
/// How long one read or write waits on a device; a message cut for longer than `WAITS` of these fails.
pub const TIMEOUT: Duration = Duration::from_secs(10);
const WAITS: u32 = 6;
/// The services Fushi starts: the media files, the sync notifications, a backup and the app list.
const ALLOWED: [&str; 4] = [
    "com.apple.afc",
    "com.apple.mobile.notification_proxy",
    "com.apple.mobilebackup2",
    "com.apple.mobile.installation_proxy",
];
/// lockdownd's name for a host without a pair record, which Fushi also gives when usbmuxd has none.
pub const MISSING_PAIR_RECORD: &str = "MissingPairRecord";

/// How a device is reached now: USB or Wi-Fi.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Link {
    Usb,
    Wifi,
}

/// One attach or detach, by UDID and link.
pub enum Attachment {
    Attached(String, Link),
    Detached(String, Link),
}

/// Where a device answers: usbmuxd's number for it on USB, or its address on Wi-Fi.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Route {
    Usb(i64),
    Wifi(Ipv4Addr),
}

fn routes() -> &'static Mutex<HashMap<String, Vec<Route>>> {
    static ROUTES: OnceLock<Mutex<HashMap<String, Vec<Route>>>> = OnceLock::new();
    ROUTES.get_or_init(Mutex::default)
}

/// Keeps or forgets `route` to `udid`, as usbmuxd and the Wi-Fi browse hear it come and go; a route that leaves
/// ends the connections open over it.
pub fn reach(udid: &str, route: Route, up: bool) {
    let mut routes = lock(routes());
    let known = routes.entry(udid.to_owned()).or_default();
    known.retain(|known| *known != route);
    if up {
        known.push(route);
    } else {
        lock(connections()).retain(|(_, over, end)| {
            if *over == route {
                end();
            }
            *over != route
        });
    }
}

type End = Box<dyn Fn() + Send>;

// Each open connection's number, route and a way to end it.
fn connections() -> &'static Mutex<Vec<(u64, Route, End)>> {
    static CONNECTIONS: Mutex<Vec<(u64, Route, End)>> = Mutex::new(Vec::new());
    &CONNECTIONS
}

// A connection that a detach ends at once: a device gone from Wi-Fi, or a usbmuxd that keeps the socket, would
// otherwise hold a read for `WAITS` timeouts, and an idle backup for ever.
struct Tracked<S> {
    stream: S,
    number: u64,
}

fn track<S: ReadWrite + 'static>(stream: S, route: Route, end: End) -> Stream {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    lock(connections()).push((number, route, end));
    Box::new(Tracked { stream, number })
}

impl<S: Read> Read for Tracked<S> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.stream.read(buffer)
    }
}

impl<S: Write> Write for Tracked<S> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.stream.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

impl<S> Drop for Tracked<S> {
    fn drop(&mut self) {
        lock(connections()).retain(|(number, _, _)| *number != self.number);
    }
}

/// The routes to `udid`, USB first.
pub fn routes_to(udid: &str) -> Vec<Route> {
    let mut found = lock(routes()).get(udid).cloned().unwrap_or_default();
    found.sort_by_key(|route| matches!(route, Route::Wifi(_)));
    found
}

/// A connection to a device port, plain or over TLS.
pub type Stream = Box<dyn ReadWrite>;

/// Read + Write + Send, boxable.
pub trait ReadWrite: Read + Write + Send {}
impl<T: Read + Write + Send> ReadWrite for T {}

// TCP `port` on the device: through usbmuxd on USB, straight to its address on Wi-Fi.
fn open(udid: &str, port: u16) -> io::Result<Stream> {
    let route = routes_to(udid).into_iter().next().ok_or_else(|| {
        io::Error::new(io::ErrorKind::NotConnected, "the device is not connected")
    })?;
    match route {
        Route::Usb(id) => {
            let stream = usbmux::connect(id, port)?;
            let end = stream.try_clone()?;
            Ok(track(
                stream,
                route,
                Box::new(move || drop(end.shutdown(Shutdown::Both))),
            ))
        }
        Route::Wifi(address) => {
            let stream = TcpStream::connect_timeout(&SocketAddr::from((address, port)), TIMEOUT)?;
            stream.set_read_timeout(Some(TIMEOUT))?;
            stream.set_write_timeout(Some(TIMEOUT))?;
            stream.set_nodelay(true)?;
            let end = stream.try_clone()?;
            Ok(track(
                stream,
                route,
                Box::new(move || drop(end.shutdown(Shutdown::Both))),
            ))
        }
    }
}

/// Fills `buffer`. A device that pauses longer than `TIMEOUT` mid-message is waited for `WAITS` times, so a message
/// or a TLS record is never cut in half by a timeout.
pub fn read_whole(stream: &mut (impl Read + ?Sized), buffer: &mut [u8]) -> io::Result<()> {
    let (mut at, mut waits) = (0, 0);
    while at < buffer.len() {
        match stream.read(&mut buffer[at..]) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(read) => (at, waits) = (at + read, 0),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) if timed_out(&error) && waits < WAITS => waits += 1,
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn timed_out(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

/// One message: a 4-byte big-endian length, then an XML plist. lockdownd and the plist services all take it.
fn frame(message: &Value) -> Vec<u8> {
    let body = plist::to_xml(message);
    let mut out = (body.len() as u32).to_be_bytes().to_vec();
    out.extend(body);
    out
}

pub fn send(stream: &mut (impl Write + ?Sized), message: &Value) -> io::Result<()> {
    stream.write_all(&frame(message))?;
    stream.flush()
}

/// The next message; None when `idle` and nothing arrives within `TIMEOUT`.
pub fn receive(stream: &mut (impl Read + ?Sized), idle: bool) -> io::Result<Option<Value>> {
    let mut length = [0; 4];
    match stream.read(&mut length) {
        Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
        Ok(read) => read_whole(stream, &mut length[read..])?,
        Err(error) if idle && timed_out(&error) => return Ok(None),
        Err(error) if timed_out(&error) || error.kind() == io::ErrorKind::Interrupted => {
            read_whole(stream, &mut length)?
        }
        Err(error) => return Err(error),
    }
    let length = u32::from_be_bytes(length) as usize;
    if length > MAX_MESSAGE {
        return Err(invalid("message too long"));
    }
    let mut body = vec![0; length];
    read_whole(stream, &mut body)?;
    plist::parse(&body)
        .map(Some)
        .ok_or_else(|| invalid("unreadable message"))
}

/// The next message, waiting as long as `read_whole` does.
pub fn receive_now(stream: &mut (impl Read + ?Sized)) -> io::Result<Value> {
    receive(stream, false)?.ok_or_else(|| invalid("no message"))
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_owned())
}

/// lockdownd's refusal, by its error string (`PasswordProtected`, `InvalidHostID`…).
#[derive(Debug)]
pub struct Refused(pub String);

impl std::fmt::Display for Refused {
    fn fmt(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(formatter, "lockdownd: {}", self.0)
    }
}

impl std::error::Error for Refused {}

fn refused(code: &str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, Refused(code.to_owned()))
}

/// A request as lockdownd wants it: `Label`, `Request`, then the fields.
fn request(kind: &str, fields: Vec<(String, Value)>) -> Value {
    let mut pairs = vec![
        ("Label".to_owned(), Value::from(LABEL)),
        ("Request".to_owned(), Value::from(kind)),
    ];
    pairs.extend(fields);
    Value::Dict(pairs)
}

/// The reply, or its `Error` as a `Refused`.
fn checked(reply: Value) -> io::Result<Value> {
    match reply.str("Error") {
        Some(code) => Err(refused(code)),
        None => Ok(reply),
    }
}

/// A lockdownd client: plain values first, the rest after `start_session`.
pub struct Lockdown {
    stream: Stream,
    udid: String,
    // The pair record, once a session runs on it.
    pair: Option<Value>,
}

impl Lockdown {
    /// lockdownd on the device with `udid`, checked to be lockdownd. QueryType only: nothing pairs.
    pub fn connect(udid: &str) -> io::Result<Self> {
        let mut lockdown = Lockdown {
            stream: open(udid, PORT)?,
            udid: udid.to_owned(),
            pair: None,
        };
        let reply = lockdown.request("QueryType", Vec::new())?;
        match reply.str("Type") {
            Some("com.apple.mobile.lockdown") => Ok(lockdown),
            _ => Err(invalid("not lockdownd")),
        }
    }

    fn request(&mut self, kind: &str, fields: Vec<(String, Value)>) -> io::Result<Value> {
        send(&mut self.stream, &request(kind, fields))?;
        checked(receive_now(&mut self.stream)?)
    }

    /// GetValue: one key of a domain, a whole domain with no key, or the main domain with neither.
    pub fn value(&mut self, domain: Option<&str>, key: Option<&str>) -> io::Result<Value> {
        let mut fields = Vec::new();
        if let Some(domain) = domain {
            fields.push(("Domain".to_owned(), Value::from(domain)));
        }
        if let Some(key) = key {
            fields.push(("Key".to_owned(), Value::from(key)));
        }
        let reply = self.request("GetValue", fields)?;
        reply
            .get("Value")
            .cloned()
            .ok_or_else(|| invalid("GetValue without Value"))
    }

    /// Sets `com.apple.mobile.wireless_lockdown` `EnableWifiConnections`, Finder's «Show this iPhone when on
    /// Wi-Fi»: the only setting Fushi writes on a device. Needs the session.
    pub fn set_wifi(&mut self, on: bool) -> io::Result<()> {
        let fields = vec![
            (
                "Domain".to_owned(),
                Value::from("com.apple.mobile.wireless_lockdown"),
            ),
            ("Key".to_owned(), Value::from("EnableWifiConnections")),
            ("Value".to_owned(), Value::Bool(on)),
        ];
        self.request("SetValue", fields).map(drop)
    }

    /// StartSession with this computer's pair record, turning TLS on when the device asks; a device never trusted
    /// refuses with `MISSING_PAIR_RECORD` and nothing is paired.
    pub fn start_session(&mut self) -> io::Result<()> {
        let pair = usbmux::pair_record(&self.udid).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => refused(MISSING_PAIR_RECORD),
            _ => error,
        })?;
        let host_id = pair.str("HostID").ok_or_else(|| missing("HostID"))?;
        let fields = vec![
            ("HostID".to_owned(), Value::from(host_id)),
            (
                "SystemBUID".to_owned(),
                Value::from(usbmux::buid()?.as_str()),
            ),
        ];
        let reply = self.request("StartSession", fields)?;
        if reply.bool("EnableSessionSSL") == Some(true) {
            let plain = std::mem::replace(&mut self.stream, Box::new(io::empty()));
            self.stream = Box::new(tls_over(plain, &pair)?);
        }
        self.pair = Some(pair);
        Ok(())
    }

    /// StartService for one of `ALLOWED`, with the pair record's escrow bag when `escrow` (mobilebackup2 wants it),
    /// then a connection to the port it returns, over TLS when the device asks. Needs the session.
    pub fn start_service(&mut self, service: &str, escrow: bool) -> io::Result<Stream> {
        if !ALLOWED.contains(&service) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Fushi does not start this service",
            ));
        }
        let pair = self
            .pair
            .clone()
            .ok_or_else(|| refused("SessionInactive"))?;
        let mut fields = vec![("Service".to_owned(), Value::from(service))];
        if escrow {
            let bag = pair.data("EscrowBag").ok_or_else(|| missing("EscrowBag"))?;
            fields.push(("EscrowBag".to_owned(), Value::Data(bag.to_vec())));
        }
        let reply = self.request("StartService", fields)?;
        let port = reply.int("Port").ok_or_else(|| missing("Port"))?;
        let stream = open(&self.udid, port as u16)?;
        match reply.bool("EnableServiceSSL") == Some(true) {
            true => Ok(Box::new(tls_over(stream, &pair)?)),
            false => Ok(stream),
        }
    }
}

fn missing(what: &str) -> io::Error {
    invalid(&format!("missing {what}"))
}

// TLS over `stream` with the pair record's host certificate and key, the device pinned to its certificate.
fn tls_over(stream: Stream, pair: &Value) -> io::Result<Tls<Stream>> {
    let pem = |key: &str| {
        pair.data(key)
            .and_then(crypto::pem)
            .ok_or_else(|| missing(key))
    };
    let key =
        crypto::private_key(&pem("HostPrivateKey")?).ok_or_else(|| missing("HostPrivateKey"))?;
    Tls::connect(
        stream,
        &pem("HostCertificate")?,
        &key,
        &pem("DeviceCertificate")?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_framed_with_its_label_first() {
        let bytes = frame(&request(
            "GetValue",
            vec![("Key".to_owned(), Value::from("ProductVersion"))],
        ));
        let length = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
        assert_eq!(length, bytes.len() - 4);
        let Value::Dict(pairs) = plist::parse(&bytes[4..]).unwrap() else {
            panic!()
        };
        let keys: Vec<&str> = pairs.iter().map(|(key, _)| key.as_str()).collect();
        assert_eq!(keys, ["Label", "Request", "Key"]);
    }

    #[test]
    fn an_error_reply_becomes_a_refusal() {
        let reply = Value::dict([
            ("Request", "StartSession".into()),
            ("Error", "PasswordProtected".into()),
        ]);
        let error = checked(reply).unwrap_err();
        let inner = error.get_ref().unwrap().downcast_ref::<Refused>().unwrap();
        assert_eq!(inner.0, "PasswordProtected");
        assert!(checked(Value::dict([("Value", "7.1.2".into())])).is_ok());
    }

    // Reads `bytes` a few at a time, with a timeout between every piece, as a slow device does.
    struct Slow(Vec<u8>, usize, bool);

    impl Read for Slow {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.2 = !self.2;
            if self.2 {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            let count = buf.len().min(3).min(self.0.len() - self.1);
            buf[..count].copy_from_slice(&self.0[self.1..self.1 + count]);
            self.1 += count;
            Ok(count)
        }
    }

    #[test]
    fn a_message_survives_pauses_and_an_idle_device_is_none() {
        let message = Value::Array(vec![Value::from("DLMessageDeviceReady")]);
        let mut slow = Slow(frame(&message), 0, false);
        assert_eq!(receive(&mut slow, true).unwrap(), None);
        assert_eq!(receive(&mut slow, true).unwrap(), Some(message));
        let mut cut = Slow(frame(&Value::from("x"))[..6].to_vec(), 0, true);
        assert!(receive(&mut cut, false).is_err());
    }

    #[test]
    fn usb_is_tried_before_wifi_and_routes_leave() {
        let address = Ipv4Addr::new(192, 0, 2, 9);
        reach("fake-routes", Route::Wifi(address), true);
        reach("fake-routes", Route::Usb(3), true);
        assert_eq!(
            routes_to("fake-routes"),
            [Route::Usb(3), Route::Wifi(address)]
        );
        reach("fake-routes", Route::Usb(3), false);
        assert_eq!(routes_to("fake-routes"), [Route::Wifi(address)]);
    }
}
