//! Devices on Wi-Fi (docs/ios-devices.md). Linux's usbmuxd lists USB ones only, and macOS's misses an iPhone 4 on
//! Wi-Fi alone, so Fushi asks Bonjour for `_apple-mobdev2._tcp` itself and serves libusbmuxd a usbmuxd of its own:
//! the real one's USB devices, with the devices found on Wi-Fi added as network devices. libimobiledevice then reaches their lockdownd over TCP, and the real
//! usbmuxd keeps the pair records. A device found on Wi-Fi is known by the Wi-Fi address it gave over USB.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::platform::lock;
use crate::plist::{self, Value};

const SERVICE: [&str; 3] = ["_apple-mobdev2", "_tcp", "local"];
const MDNS: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::new(224, 0, 0, 251)), 5353);
const LOCKDOWN_PORT: u16 = 62078;
// A device's Wi-Fi sleeps between its answers; it counts as gone only after this long without one.
const GONE_AFTER: Duration = Duration::from_secs(30);

// A PTR question for the service from a port other than 5353: responders answer it to that port (RFC 6762 §6.7).
fn query() -> Vec<u8> {
    let mut packet = vec![0x46, 0x55, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in SERVICE {
        packet.push(label.len() as u8);
        packet.extend(label.as_bytes());
    }
    packet.extend([0, 0, 12, 0, 1]);
    packet
}

// A DNS name at `at`, following compression pointers, and where the record goes on after it.
fn name(packet: &[u8], mut at: usize) -> Option<(Vec<String>, usize)> {
    let mut labels = Vec::new();
    let mut after = None;
    for _ in 0..64 {
        let length = *packet.get(at)? as usize;
        match length {
            0 => return Some((labels, after.unwrap_or(at + 1))),
            pointer if pointer & 0xc0 == 0xc0 => {
                after.get_or_insert(at + 2);
                at = (pointer & 0x3f) << 8 | *packet.get(at + 1)? as usize;
            }
            length => {
                labels.push(
                    String::from_utf8_lossy(packet.get(at + 1..at + 1 + length)?).into_owned(),
                );
                at += 1 + length;
            }
        }
    }
    None
}

fn u16_at(packet: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_be_bytes(packet.get(at..at + 2)?.try_into().ok()?) as usize)
}

/// The Wi-Fi addresses an answer names: the service's instances are `<Wi-Fi address>@<IPv6 address>`.
fn macs(packet: &[u8]) -> Vec<String> {
    let mut found = Vec::new();
    let (Some(questions), Some(records)) = (u16_at(packet, 4), u16_at(packet, 6)) else {
        return found;
    };
    let records = records + u16_at(packet, 8).unwrap_or(0) + u16_at(packet, 10).unwrap_or(0);
    let mut at = 12;
    for _ in 0..questions {
        let Some((_, after)) = name(packet, at) else {
            return found;
        };
        at = after + 4;
    }
    for _ in 0..records {
        let Some((owner, after)) = name(packet, at) else {
            return found;
        };
        let (Some(kind), Some(length)) = (u16_at(packet, after), u16_at(packet, after + 8)) else {
            return found;
        };
        let service = owner.len() == 3
            && owner
                .iter()
                .zip(SERVICE)
                .all(|(a, b)| a.eq_ignore_ascii_case(b));
        if kind == 12
            && service
            && let Some((instance, _)) = name(packet, after + 10)
            && let Some(mac) = instance.first().and_then(|label| label.split_once('@'))
        {
            found.push(mac.0.to_ascii_lowercase());
        }
        at = after + 10 + length;
    }
    found
}

/// Asks once and gathers the answers for two seconds: each device's Wi-Fi address and the address it answered from.
fn browse_once(socket: &UdpSocket, target: SocketAddr) -> io::Result<Vec<(String, Ipv4Addr)>> {
    socket.send_to(&query(), target)?;
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut found = Vec::new();
    let mut buffer = [0u8; 9000];
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        socket.set_read_timeout(Some(left.max(Duration::from_millis(1))))?;
        match socket.recv_from(&mut buffer) {
            Ok((size, SocketAddr::V4(from))) => {
                found.extend(
                    macs(&buffer[..size])
                        .into_iter()
                        .map(|mac| (mac, *from.ip())),
                );
            }
            Ok(_) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                break;
            }
            Err(error) => return Err(error),
        }
    }
    Ok(found)
}

// A device on Wi-Fi as usbmuxd lists it: its id, its UDID and its address.
#[derive(Clone, Debug, PartialEq)]
struct Found {
    id: i64,
    udid: String,
    address: Ipv4Addr,
}

// The address as the BSD `sockaddr_in` usbmuxd sends and libimobiledevice reads (`idevice.c`, `idevice_connect`).
fn sockaddr(address: Ipv4Addr) -> Vec<u8> {
    let mut bytes = vec![16, 2];
    bytes.extend(LOCKDOWN_PORT.to_be_bytes());
    bytes.extend(address.octets());
    bytes.resize(16, 0);
    bytes
}

fn attached(found: &Found) -> Value {
    let text = |text: &str| Value::String(text.to_owned());
    let properties = Value::Dict(vec![
        ("ConnectionType".to_owned(), text("Network")),
        ("DeviceID".to_owned(), Value::Int(found.id)),
        (
            "NetworkAddress".to_owned(),
            Value::Data(sockaddr(found.address)),
        ),
        ("SerialNumber".to_owned(), text(&found.udid)),
    ]);
    Value::Dict(vec![
        ("DeviceID".to_owned(), Value::Int(found.id)),
        ("MessageType".to_owned(), text("Attached")),
        ("Properties".to_owned(), properties),
    ])
}

fn detached(id: i64) -> Value {
    Value::Dict(vec![
        ("DeviceID".to_owned(), Value::Int(id)),
        (
            "MessageType".to_owned(),
            Value::String("Detached".to_owned()),
        ),
    ])
}

// usbmuxd's framing: length, version 1, plist message 8 and tag, little-endian, then the plist.
fn read_message(stream: &mut impl Read) -> io::Result<(u32, Vec<u8>)> {
    let mut header = [0u8; 16];
    stream.read_exact(&mut header)?;
    let word = |at: usize| {
        u32::from_le_bytes([header[at], header[at + 1], header[at + 2], header[at + 3]])
    };
    let mut body = vec![0u8; (word(0) as usize).saturating_sub(16)];
    stream.read_exact(&mut body)?;
    Ok((word(12), body))
}

fn write_message(stream: &mut impl Write, tag: u32, body: &[u8]) -> io::Result<()> {
    let mut message = Vec::with_capacity(16 + body.len());
    for word in [16 + body.len() as u32, 1, 8, tag] {
        message.extend(word.to_le_bytes());
    }
    message.extend(body);
    stream.write_all(&message)
}

#[derive(Default)]
struct Shared {
    found: Vec<Found>,
    listeners: Vec<Arc<Mutex<UnixStream>>>,
}

// Tells every listening client what changed; a client that went away is dropped.
fn publish(shared: &Mutex<Shared>, now: Vec<Found>) {
    let mut shared = lock(shared);
    let events: Vec<Vec<u8>> = shared
        .found
        .iter()
        .filter(|found| !now.contains(found))
        .map(|found| detached(found.id))
        .chain(
            now.iter()
                .filter(|found| !shared.found.contains(found))
                .map(attached),
        )
        .map(|event| plist::to_xml(&event))
        .collect();
    shared.listeners.retain(|listener| {
        events
            .iter()
            .all(|event| write_message(&mut *lock(listener), 0, event).is_ok())
    });
    shared.found = now;
}

// One libusbmuxd request: ListDevices and Listen get the Wi-Fi devices added, anything else goes to usbmuxd as is.
fn client(mut stream: UnixStream, upstream: &Path, shared: &Mutex<Shared>) -> io::Result<()> {
    let (tag, body) = read_message(&mut stream)?;
    let request = plist::parse(&body);
    let kind = request
        .as_ref()
        .and_then(|request| request.str("MessageType"))
        .unwrap_or_default();
    let mut real = UnixStream::connect(upstream)?;
    write_message(&mut real, tag, &body)?;
    match kind {
        "ListDevices" => {
            let (tag, reply) = read_message(&mut real)?;
            let mut reply = plist::parse(&reply).ok_or(io::ErrorKind::InvalidData)?;
            if let Value::Dict(pairs) = &mut reply
                && let Some((_, Value::Array(devices))) =
                    pairs.iter_mut().find(|(key, _)| key == "DeviceList")
            {
                devices.retain(|device| !on_network(device));
                devices.extend(lock(shared).found.iter().map(attached));
            }
            write_message(&mut stream, tag, &plist::to_xml(&reply))
        }
        "Listen" => {
            // usbmuxd's Result comes first; the devices on Wi-Fi follow it, as its own Attached events do.
            let (tag, result) = read_message(&mut real)?;
            write_message(&mut stream, tag, &result)?;
            let listener = Arc::new(Mutex::new(stream));
            {
                let mut shared = lock(shared);
                for found in &shared.found {
                    write_message(&mut *lock(&listener), 0, &plist::to_xml(&attached(found)))?;
                }
                shared.listeners.push(listener.clone());
            }
            // The real usbmuxd's own network devices are left out, so one source says when a device leaves Wi-Fi.
            let mut networked = Vec::new();
            loop {
                let (tag, body) = read_message(&mut real)?;
                let event = plist::parse(&body);
                let id = event
                    .as_ref()
                    .and_then(|event| event.get("DeviceID"))
                    .cloned();
                match event.as_ref().and_then(|event| event.str("MessageType")) {
                    Some("Attached") if event.as_ref().is_some_and(on_network) => {
                        networked.extend(id);
                        continue;
                    }
                    Some("Detached") if id.as_ref().is_some_and(|id| networked.contains(id)) => {
                        continue;
                    }
                    _ => {}
                }
                write_message(&mut *lock(&listener), tag, &body)?;
            }
        }
        _ => {
            let (mut to_real, mut from_client) = (real.try_clone()?, stream.try_clone()?);
            std::thread::spawn(move || {
                let _ = io::copy(&mut from_client, &mut to_real);
                let _ = to_real.shutdown(std::net::Shutdown::Write);
            });
            io::copy(&mut real, &mut stream).map(drop)
        }
    }
}

fn on_network(device: &Value) -> bool {
    let properties = device.get("Properties");
    properties.and_then(|properties| properties.str("ConnectionType")) == Some("Network")
}

fn serve(listener: UnixListener, upstream: PathBuf, shared: Arc<Mutex<Shared>>) {
    for stream in listener.incoming().flatten() {
        let (upstream, shared) = (upstream.clone(), shared.clone());
        std::thread::spawn(move || client(stream, &upstream, &shared));
    }
}

// The Wi-Fi addresses of the devices seen on USB, kept as `<address> <udid>` lines.
fn known_path() -> PathBuf {
    super::backups_root().with_file_name("wifi-devices")
}

fn known(path: &Path) -> HashMap<String, String> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.split_once(' '))
        .map(|(mac, udid)| (mac.to_owned(), udid.to_owned()))
        .collect()
}

/// Keeps the Wi-Fi address a device gave over USB, so it is known when it answers on Wi-Fi alone.
pub fn remember(mac: &str, udid: &str) {
    let (path, mac) = (known_path(), mac.to_ascii_lowercase());
    if mac.is_empty() || known(&path).contains_key(&mac) {
        return;
    }
    let _ = fs::create_dir_all(path.parent().unwrap_or(Path::new(".")));
    let _ = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut file| writeln!(file, "{mac} {udid}"));
}

fn id_of(mac: &str) -> i64 {
    let bits = mac.split(':').fold(0i64, |id, byte| {
        id << 8 | i64::from_str_radix(byte, 16).unwrap_or(0)
    });
    0x4000_0000 | (bits & 0x3fff_ffff)
}

fn browse(shared: &Mutex<Shared>, target: SocketAddr, known_at: &Path) -> io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    let mut seen: HashMap<String, (Ipv4Addr, Instant)> = HashMap::new();
    loop {
        for (mac, address) in browse_once(&socket, target)? {
            seen.insert(mac, (address, Instant::now()));
        }
        seen.retain(|_, (_, at)| at.elapsed() < GONE_AFTER);
        let known = known(known_at);
        let mut now: Vec<Found> = seen
            .iter()
            .filter_map(|(mac, (address, _))| {
                Some(Found {
                    id: id_of(mac),
                    udid: known.get(mac)?.clone(),
                    address: *address,
                })
            })
            .collect();
        now.sort_by_key(|found| found.id);
        publish(shared, now);
        std::thread::sleep(Duration::from_secs(3));
    }
}

/// Puts Fushi's usbmuxd between libusbmuxd and the real one; called before libimobiledevice first asks for devices.
pub fn start() -> io::Result<()> {
    let upstream = match std::env::var("USBMUXD_SOCKET_ADDRESS") {
        Ok(address) if address.starts_with("UNIX:") => PathBuf::from(&address[5..]),
        _ => PathBuf::from("/var/run/usbmuxd"),
    };
    let path = std::env::temp_dir().join(format!("fushi-usbmuxd-{}", std::process::id()));
    let _ = fs::remove_file(&path);
    // shortcut: the socket file stays in the temporary folder after Fushi quits, one per run; remove it on quit if
    // they pile up.
    let listener = UnixListener::bind(&path)?;
    let shared = Arc::new(Mutex::new(Shared::default()));
    let served = shared.clone();
    std::thread::spawn(move || serve(listener, upstream, served));
    std::thread::spawn(move || {
        if let Err(error) = browse(&shared, MDNS, &known_path()) {
            eprintln!("fushi: devices on Wi-Fi are not shown: {error}");
        }
    });
    // SAFETY: set once, before libusbmuxd's first connection reads it; Fushi reads no other variable while it runs.
    unsafe { std::env::set_var("USBMUXD_SOCKET_ADDRESS", format!("UNIX:{}", path.display())) };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // An answer as a phone sends it: the question echoed, the PTR with a compressed owner, the instance name.
    fn answer(mac: &str) -> Vec<u8> {
        let mut packet = query();
        packet[2] = 0x84;
        packet[7] = 1;
        packet.extend([0xc0, 12, 0, 12, 0, 1, 0, 0, 0x11, 0x94]);
        let instance = format!("{mac}@fe80::1");
        packet.extend(((instance.len() + 3) as u16).to_be_bytes());
        packet.push(instance.len() as u8);
        packet.extend(instance.as_bytes());
        packet.extend([0xc0, 12]);
        packet
    }

    /// Opt-in, read-only, with the device on USB and Wi-Fi: Fushi's own browse finds it, its usbmuxd lists it as a
    /// network device, and its lockdownd answers at that address: `FUSHI_BACKUP_DIR=<folder> cargo test
    /// live_own_wifi -- --ignored --nocapture`. Keeps the Wi-Fi address in `<folder>/../wifi-devices`.
    #[test]
    #[ignore]
    fn live_own_wifi() {
        assert!(
            std::env::var_os("FUSHI_BACKUP_DIR").is_some(),
            "set FUSHI_BACKUP_DIR"
        );
        start().unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        let _watch = crate::idevice::watch(move |phones| {
            let _ = sender.send(phones);
        });
        receiver
            .iter()
            .flatten()
            .find(|phone| !phone.model.is_empty())
            .unwrap();
        let ours = std::env::temp_dir().join(format!("fushi-usbmuxd-{}", std::process::id()));
        let started = Instant::now();
        let found = loop {
            assert!(
                started.elapsed() < Duration::from_secs(120),
                "not found on Wi-Fi"
            );
            let Some(Value::Array(devices)) = next(&mut ask(&ours, "ListDevices"))
                .get("DeviceList")
                .cloned()
            else {
                panic!()
            };
            if let Some(Value::Data(address)) = devices
                .iter()
                .filter(|device| matches!(device.get("DeviceID"), Some(Value::Int(id)) if id & 0x4000_0000 != 0))
                .find_map(|device| device.get("Properties")?.get("NetworkAddress"))
            {
                break Ipv4Addr::new(address[4], address[5], address[6], address[7]);
            }
            std::thread::sleep(Duration::from_secs(3));
        };
        println!(
            "found on Wi-Fi by Fushi's browse after {:?}",
            started.elapsed()
        );
        let mut lockdown = std::net::TcpStream::connect((found, LOCKDOWN_PORT)).unwrap();
        let request = plist::to_xml(&Value::Dict(vec![
            ("Label".to_owned(), Value::String("fushi".to_owned())),
            ("Request".to_owned(), Value::String("QueryType".to_owned())),
        ]));
        lockdown
            .write_all(&(request.len() as u32).to_be_bytes())
            .unwrap();
        lockdown.write_all(&request).unwrap();
        let mut length = [0u8; 4];
        lockdown.read_exact(&mut length).unwrap();
        let mut reply = vec![0u8; u32::from_be_bytes(length) as usize];
        lockdown.read_exact(&mut reply).unwrap();
        println!(
            "lockdownd over Wi-Fi: {:?}",
            plist::parse(&reply).unwrap().str("Type")
        );
    }

    #[test]
    fn answers_name_the_wifi_address() {
        assert_eq!(macs(&answer("AA:BB:CC:00:11:22")), ["aa:bb:cc:00:11:22"]);
        assert!(macs(&answer("x")[..30]).is_empty());
        assert!(macs(&query()).is_empty());
        let address = sockaddr(Ipv4Addr::new(192, 168, 1, 9));
        assert_eq!(
            address,
            [16, 2, 0xf2, 0x7e, 192, 168, 1, 9, 0, 0, 0, 0, 0, 0, 0, 0]
        );
    }

    #[test]
    fn a_fake_phone_answers_the_browse() {
        let phone = UdpSocket::bind("127.0.0.1:0").unwrap();
        let at = phone.local_addr().unwrap();
        std::thread::spawn(move || {
            let mut buffer = [0u8; 512];
            let (_, from) = phone.recv_from(&mut buffer).unwrap();
            phone.send_to(&answer("aa:bb:cc:00:11:22"), from).unwrap();
        });
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let found = browse_once(&socket, at).unwrap();
        assert_eq!(
            found,
            [("aa:bb:cc:00:11:22".to_owned(), Ipv4Addr::LOCALHOST)]
        );
    }

    fn scratch(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("fushi-wifi-{name}-{}", std::process::id()));
        let _ = fs::remove_file(&path);
        path
    }

    fn ask(path: &Path, kind: &str) -> UnixStream {
        let mut stream = UnixStream::connect(path).unwrap();
        let request = Value::Dict(vec![(
            "MessageType".to_owned(),
            Value::String(kind.to_owned()),
        )]);
        write_message(&mut stream, 7, &plist::to_xml(&request)).unwrap();
        stream
    }

    fn next(stream: &mut UnixStream) -> Value {
        plist::parse(&read_message(stream).unwrap().1).unwrap()
    }

    // The real usbmuxd played: one USB device, a Result then its Attached for Listen, an echo for anything else.
    fn real_usbmuxd(path: &Path) {
        let listener = UnixListener::bind(path).unwrap();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let (tag, body) = read_message(&mut stream).unwrap();
                let usb = Value::Dict(vec![("DeviceID".to_owned(), Value::Int(3))]);
                let network = Value::Dict(vec![
                    ("DeviceID".to_owned(), Value::Int(4)),
                    (
                        "MessageType".to_owned(),
                        Value::String("Attached".to_owned()),
                    ),
                    (
                        "Properties".to_owned(),
                        Value::Dict(vec![(
                            "ConnectionType".to_owned(),
                            Value::String("Network".to_owned()),
                        )]),
                    ),
                ]);
                match plist::parse(&body).unwrap().str("MessageType") {
                    Some("ListDevices") => {
                        let reply = Value::Dict(vec![(
                            "DeviceList".to_owned(),
                            Value::Array(vec![usb, network]),
                        )]);
                        write_message(&mut stream, tag, &plist::to_xml(&reply)).unwrap();
                    }
                    Some("Listen") => {
                        let result = Value::Dict(vec![("Number".to_owned(), Value::Int(0))]);
                        write_message(&mut stream, tag, &plist::to_xml(&result)).unwrap();
                        write_message(&mut stream, 0, &plist::to_xml(&network)).unwrap();
                        write_message(&mut stream, 0, &plist::to_xml(&usb)).unwrap();
                        let gone = Value::Dict(vec![
                            ("DeviceID".to_owned(), Value::Int(4)),
                            (
                                "MessageType".to_owned(),
                                Value::String("Detached".to_owned()),
                            ),
                        ]);
                        write_message(&mut stream, 0, &plist::to_xml(&gone)).unwrap();
                        std::thread::sleep(Duration::from_secs(5));
                    }
                    _ => stream.write_all(b"echo").unwrap(),
                }
            }
        });
    }

    #[test]
    fn libusbmuxd_sees_usb_devices_and_fushis_wifi_ones_which_leave() {
        let (real, ours) = (scratch("real"), scratch("ours"));
        real_usbmuxd(&real);
        let shared = Arc::new(Mutex::new(Shared::default()));
        let phone = Found {
            id: id_of("aa:bb:cc:00:11:22"),
            udid: "UDID".to_owned(),
            address: Ipv4Addr::new(192, 168, 1, 9),
        };
        publish(&shared, vec![phone.clone()]);
        let listener = UnixListener::bind(&ours).unwrap();
        let (upstream, served) = (real.clone(), shared.clone());
        std::thread::spawn(move || serve(listener, upstream, served));

        let mut list = ask(&ours, "ListDevices");
        let Some(Value::Array(devices)) = next(&mut list).get("DeviceList").cloned() else {
            panic!()
        };
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[1], attached(&phone));

        let mut listen = ask(&ours, "Listen");
        assert_eq!(next(&mut listen).get("Number"), Some(&Value::Int(0)));
        assert_eq!(next(&mut listen), attached(&phone));
        assert_eq!(next(&mut listen).get("DeviceID"), Some(&Value::Int(3)));
        publish(&shared, Vec::new());
        assert_eq!(next(&mut listen), detached(phone.id));

        let mut other = ask(&ours, "ReadPairRecord");
        let mut echo = [0u8; 4];
        other.read_exact(&mut echo).unwrap();
        assert_eq!(&echo, b"echo");
        let _ = (fs::remove_file(real), fs::remove_file(ours));
    }
}
