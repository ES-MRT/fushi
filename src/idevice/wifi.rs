//! Devices on Wi-Fi (docs/ios-devices.md). Linux's usbmuxd lists USB ones only, and macOS's misses an iPhone 4 on
//! Wi-Fi alone, so Fushi asks Bonjour for `_apple-mobdev2._tcp` itself; lockdownd is then reached over TCP at the
//! address that answered, and the real usbmuxd still keeps the pair records. A device found on Wi-Fi is known by the
//! Wi-Fi address it gave over USB.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use super::lockdown::{self, Attachment, Link, Route};

const SERVICE: [&str; 3] = ["_apple-mobdev2", "_tcp", "local"];
const MDNS: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::new(224, 0, 0, 251)), 5353);
// A locked iPhone's Wi-Fi sleeps and wakes about once a minute to announce itself for some seconds (measured on an
// iPhone 4, iOS 7.1.2); it counts as gone only after missing two of those.
const GONE_AFTER: Duration = Duration::from_secs(150);
// The wait between questions doubles, as RFC 6762 §5.2 asks, up to one that still asks an awake phone, which announces
// itself only when it joins, twice before it counts as gone.
const FIRST_WAIT: Duration = Duration::from_secs(5);
const LONGEST_WAIT: Duration = Duration::from_secs(60);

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
    // Another computer's question lists the devices it knows as answers, and comes from that computer's address.
    if packet.get(2).is_none_or(|flags| flags & 0x80 == 0) {
        return found;
    }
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
        // A record with no time to live is a goodbye: the device going to sleep, which says nothing new.
        let goodbye = packet.get(after + 4..after + 8) == Some(&[0, 0, 0, 0]);
        let service = owner.len() == 3
            && owner
                .iter()
                .zip(SERVICE)
                .all(|(a, b)| a.eq_ignore_ascii_case(b));
        if kind == 12
            && service
            && !goodbye
            && let Some((instance, _)) = name(packet, after + 10)
            && let Some(mac) = instance.first().and_then(|label| label.split_once('@'))
        {
            found.push(mac.0.to_ascii_lowercase());
        }
        at = after + 10 + length;
    }
    found
}

/// The devices the next answer or announcement names, each with its Wi-Fi address and the address it came from; none
/// when `until` passes.
fn hear(socket: &UdpSocket, until: Instant) -> io::Result<Vec<(String, Ipv4Addr)>> {
    let mut buffer = [0u8; 9000];
    while let Some(left) = until.checked_duration_since(Instant::now()) {
        socket.set_read_timeout(Some(left.max(Duration::from_millis(1))))?;
        match socket.recv_from(&mut buffer) {
            Ok((size, SocketAddr::V4(from))) => {
                let named = macs(&buffer[..size]);
                if !named.is_empty() {
                    return Ok(named.into_iter().map(|mac| (mac, *from.ip())).collect());
                }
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
    Ok(Vec::new())
}

// Devices seen on USB, as `<address> <udid>` lines; tests keep their own list, so `cargo test` browses for none.
fn known_path() -> PathBuf {
    if cfg!(test) && std::env::var_os("FUSHI_BACKUP_DIR").is_none() {
        return std::env::temp_dir().join(format!("fushi-wifi-devices-{}", std::process::id()));
    }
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
    let _waiting = crate::platform::lock(&WAITING);
    REMEMBERED.notify_all();
}

// Woken when a device's Wi-Fi address is kept: until one is, the browse sends no query.
static REMEMBERED: Condvar = Condvar::new();
static WAITING: Mutex<()> = Mutex::new(());

// A device on Wi-Fi: its UDID and the address it answered from.
#[derive(Clone, Debug, PartialEq)]
struct Found {
    udid: String,
    address: Ipv4Addr,
}

// What changed from `before` to `now`: the devices that left, then those that came; a new address is both.
fn changes(before: &[Found], now: &[Found]) -> Vec<(Found, bool)> {
    let left = before.iter().filter(|found| !now.contains(found));
    let came = now.iter().filter(|found| !before.contains(found));
    left.map(|found| (found.clone(), false))
        .chain(came.map(|found| (found.clone(), true)))
        .collect()
}

// The mDNS port shared with the system's responder (Avahi, mDNSResponder), in the group, so a device's own
// announcements when it wakes arrive too; a one-shot port when the port cannot be shared.
fn listener() -> io::Result<UdpSocket> {
    // SAFETY: a new socket owned by the UdpSocket made from it; setsockopt reads an int that lives across the call.
    let shared = unsafe {
        let socket = libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0);
        if socket < 0 {
            return Err(io::Error::last_os_error());
        }
        let socket = <UdpSocket as std::os::fd::FromRawFd>::from_raw_fd(socket);
        let on: libc::c_int = 1;
        for option in [libc::SO_REUSEADDR, libc::SO_REUSEPORT] {
            libc::setsockopt(
                std::os::fd::AsRawFd::as_raw_fd(&socket),
                libc::SOL_SOCKET,
                option,
                (&raw const on).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
        }
        socket
    };
    let address = any_address(MDNS.port());
    // SAFETY: `address` is a valid sockaddr_in for the call.
    let bound = unsafe {
        libc::bind(
            std::os::fd::AsRawFd::as_raw_fd(&shared),
            (&raw const address).cast(),
            std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
        )
    };
    if bound != 0 {
        return UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0));
    }
    shared.join_multicast_v4(&Ipv4Addr::new(224, 0, 0, 251), &Ipv4Addr::UNSPECIFIED)?;
    Ok(shared)
}

fn any_address(port: u16) -> libc::sockaddr_in {
    // SAFETY: sockaddr_in is plain data; all zero is a valid value before its fields are set.
    let mut address: libc::sockaddr_in = unsafe { std::mem::zeroed() };
    address.sin_family = libc::AF_INET as libc::sa_family_t;
    address.sin_port = port.to_be();
    address
}

fn browse(heard: fn(Attachment), known_at: &Path) -> ! {
    let mut open: Option<UdpSocket> = None;
    let mut told = false;
    let mut seen: HashMap<String, (Ipv4Addr, Instant)> = HashMap::new();
    let mut shown: Vec<Found> = Vec::new();
    let (mut due, mut wait) = (Instant::now(), FIRST_WAIT);
    loop {
        let mut waiting = crate::platform::lock(&WAITING);
        while shown.is_empty() && known(known_at).is_empty() {
            waiting = REMEMBERED
                .wait(waiting)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        drop(waiting);
        let answered = (|| {
            let socket = match &mut open {
                Some(socket) => socket,
                closed => closed.insert(listener()?),
            };
            if due <= Instant::now() {
                socket.send_to(&query(), MDNS)?;
                due = Instant::now() + wait;
                wait = (wait * 2).min(LONGEST_WAIT);
            }
            hear(socket, due)
        })();
        match answered {
            Ok(found) => {
                for (mac, address) in found {
                    seen.insert(mac, (address, Instant::now()));
                }
            }
            Err(error) => {
                if !std::mem::replace(&mut told, true) {
                    eprintln!(
                        "fushi: devices on Wi-Fi are not shown until the network is back: {error}"
                    );
                }
                std::thread::sleep(LONGEST_WAIT);
                // The group is joined on the network there is, so the next one needs a new socket.
                (open, wait) = (None, FIRST_WAIT);
            }
        }
        seen.retain(|_, (_, at)| at.elapsed() < GONE_AFTER);
        let known = known(known_at);
        let now: Vec<Found> = seen
            .iter()
            .filter_map(|(mac, (address, _))| {
                Some(Found {
                    udid: known.get(mac)?.clone(),
                    address: *address,
                })
            })
            .collect();
        for (found, up) in changes(&shown, &now) {
            lockdown::reach(&found.udid, Route::Wifi(found.address), up);
            heard(match up {
                true => Attachment::Attached(found.udid, Link::Wifi),
                false => Attachment::Detached(found.udid, Link::Wifi),
            });
        }
        shown = now;
    }
}

/// Browses for devices on Wi-Fi on a thread of its own and calls `heard` as they come and go.
pub fn start(heard: fn(Attachment)) {
    std::thread::spawn(move || browse(heard, &known_path()));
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

    /// Opt-in, read-only, with the device on USB and Wi-Fi: Fushi's own browse finds it, the registry shows it on
    /// Wi-Fi too, and its lockdownd answers at that address: `FUSHI_BACKUP_DIR=<folder>
    /// USBMUXD_SOCKET_ADDRESS=UNIX:/var/run/usbmuxd cargo test live_own_wifi -- --ignored --nocapture`.
    /// Keeps the Wi-Fi address in `<folder>/../wifi-devices`.
    #[test]
    #[ignore]
    fn live_own_wifi() {
        assert!(
            std::env::var_os("FUSHI_BACKUP_DIR").is_some(),
            "set FUSHI_BACKUP_DIR"
        );
        let (sender, receiver) = std::sync::mpsc::channel();
        let _watch = crate::idevice::watch(move |phones| {
            let _ = sender.send(phones);
        });
        let started = Instant::now();
        let phone = receiver
            .iter()
            .take_while(|_| started.elapsed() < Duration::from_secs(120))
            .flatten()
            .find(|phone| phone.links.contains(&Link::Wifi))
            .expect("found on Wi-Fi");
        println!(
            "found on Wi-Fi by Fushi's browse after {:?}, links {:?}",
            started.elapsed(),
            phone.links
        );
        // The USB route is set aside so lockdownd, its TLS session and a read take the Wi-Fi one.
        let usb: Vec<Route> = lockdown::routes_to(&phone.udid)
            .into_iter()
            .filter(|route| matches!(route, Route::Usb(_)))
            .collect();
        usb.iter()
            .for_each(|route| lockdown::reach(&phone.udid, *route, false));
        let read = lockdown::Lockdown::connect(&phone.udid).and_then(|mut lockdown| {
            lockdown.start_session()?;
            lockdown.value(None, Some("ProductType"))
        });
        usb.iter()
            .for_each(|route| lockdown::reach(&phone.udid, *route, true));
        println!("lockdownd's session over Wi-Fi: {:?}", read.unwrap());
    }

    #[test]
    fn tests_keep_a_list_of_their_own() {
        assert!(
            std::env::var_os("FUSHI_BACKUP_DIR").is_some()
                || known_path().starts_with(std::env::temp_dir())
        );
    }

    #[test]
    fn answers_name_the_wifi_address() {
        assert_eq!(macs(&answer("AA:BB:CC:00:11:22")), ["aa:bb:cc:00:11:22"]);
        assert!(macs(&answer("x")[..30]).is_empty());
        assert!(macs(&query()).is_empty());
        let mut asked = answer("aa:bb:cc:00:11:22");
        asked[2] = 0;
        assert!(macs(&asked).is_empty());
        let mut goodbye = answer("aa:bb:cc:00:11:22");
        let ttl = query().len() + 6;
        goodbye[ttl..ttl + 4].fill(0);
        assert!(macs(&goodbye).is_empty());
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
        socket.send_to(&query(), at).unwrap();
        let found = hear(&socket, Instant::now() + Duration::from_secs(2)).unwrap();
        assert_eq!(
            found,
            [("aa:bb:cc:00:11:22".to_owned(), Ipv4Addr::LOCALHOST)]
        );
    }

    #[test]
    fn a_device_that_moves_or_leaves_is_detached() {
        let at = |udid: &str, last: u8| Found {
            udid: udid.to_owned(),
            address: Ipv4Addr::new(192, 0, 2, last),
        };
        let before = [at("fake-a", 1), at("fake-b", 2)];
        let now = [at("fake-a", 1), at("fake-b", 3), at("fake-c", 4)];
        assert_eq!(
            changes(&before, &now),
            [
                (at("fake-b", 2), false),
                (at("fake-b", 3), true),
                (at("fake-c", 4), true)
            ]
        );
        assert!(changes(&now, &now).is_empty());
    }
}
