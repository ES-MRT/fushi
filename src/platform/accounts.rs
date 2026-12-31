//! The files of GNOME Online Accounts (OneDrive, Nextcloud, WebDAV; docs/linux-integration.md §11): GVfs mounts each
//! account that offers them, so it shows among the sidebar's Locations as a connected server does.

use std::collections::HashMap;
use std::io;
use std::process::{Command, Output, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use zbus::blocking::{Connection, MessageIterator};
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

use crate::localize::tr;
use crate::platform::gvfs;

const GOA: &str = "org.gnome.OnlineAccounts";
const GOA_PATH: &str = "/org/gnome/OnlineAccounts";
const ACCOUNT: &str = "org.gnome.OnlineAccounts.Account";
const FILES: &str = "org.gnome.OnlineAccounts.Files";
const OBJECT_MANAGER: &str = "org.freedesktop.DBus.ObjectManager";

type Objects = HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>>;

// The accounts this run mounted or is mounting: one the user ejected stays ejected until Fushi starts again.
static MOUNTED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Mounts the accounts that are not mounted yet and unmounts those gone, switched off or with an expired password. An
/// account that cannot be reached is tried again with the next window. Each one waits for its server on a thread of its
/// own, so one that never answers holds no other.
pub fn mount() {
    let Ok(offered) = Connection::session().and_then(|bus| offered(&bus)) else {
        return;
    };
    let mut mounted = MOUNTED.lock().unwrap_or_else(PoisonError::into_inner);
    let (kept, gone): (Vec<_>, Vec<_>) = mounted.drain(..).partition(|uri| offered.contains(uri));
    *mounted = kept;
    for uri in gone {
        std::thread::spawn(move || gio(&["mount", "-u", "--", &uri]));
    }
    for uri in offered {
        if mounted.contains(&uri) {
            continue;
        }
        mounted.push(uri.clone());
        std::thread::spawn(move || {
            if !matches!(mount_one(&uri), Ok(true)) {
                let mut mounted = MOUNTED.lock().unwrap_or_else(PoisonError::into_inner);
                mounted.retain(|known| *known != uri);
            }
        });
    }
}

/// Mounts the account whose files are at `uri`, or finds it mounted; false when no account is. It mounts the volume GVfs
/// makes of each account, whose id is that URI: only this way GVfs asks the account for its password, where
/// `gio mount URI` asks the person (GVfs `monitor/goa/goavolume.c`). GVfs refuses a second mount while one runs, such as
/// the one a new window starts: it waits for that one's end, but not for ever, as its server may never answer.
pub fn mount_one(uri: &str) -> io::Result<bool> {
    let asked = Instant::now();
    loop {
        let output = gio(&["mount", "-d", uri])?;
        let message = String::from_utf8_lossy(&output.stderr);
        if output.status.success() {
            return Ok(true);
        }
        if message.contains("No volume for given ID") {
            return Ok(false);
        }
        if message.contains("already pending") && asked.elapsed() < Duration::from_secs(120) {
            std::thread::sleep(Duration::from_millis(200));
            continue;
        }
        // GVfs knows the account, and it is not one to mount: its password expired.
        return match Connection::session().and_then(|bus| offered(&bus)) {
            Ok(offered) if !offered.iter().any(|known| known == uri) => {
                Err(io::Error::other(tr!("account-expired")))
            }
            _ => Err(gvfs::copy_error(&message)),
        };
    }
}

/// Follows the accounts for the app's life: one added, removed, switched, or whose password was entered again in the
/// system's settings, which GOA tells as a property of the account.
pub fn follow() -> zbus::Result<()> {
    let bus = Connection::session()?;
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(GOA)?
        .path_namespace(GOA_PATH)?
        .build();
    for _ in MessageIterator::for_match_rule(rule, &bus, None)? {
        mount();
    }
    Ok(())
}

fn offered(bus: &Connection) -> zbus::Result<Vec<String>> {
    let reply = bus.call_method(
        Some(GOA),
        GOA_PATH,
        Some(OBJECT_MANAGER),
        "GetManagedObjects",
        &(),
    )?;
    let objects: Objects = reply.body().deserialize()?;
    Ok(objects
        .into_values()
        .filter(|interfaces| !expired(interfaces))
        .filter_map(|mut interfaces| interfaces.remove(FILES)?.remove("Uri"))
        .filter_map(|uri| String::try_from(uri).ok())
        .collect())
}

// GVfs unmounts an account whose password expired: it counts as gone, so it mounts again once the password is right.
fn expired(interfaces: &HashMap<String, HashMap<String, OwnedValue>>) -> bool {
    interfaces
        .get(ACCOUNT)
        .and_then(|account| account.get("AttentionNeeded"))
        .is_some_and(|needed| matches!(bool::try_from(needed), Ok(true)))
}

fn gio(arguments: &[&str]) -> io::Result<Output> {
    Command::new("gio")
        .args(arguments)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
}
