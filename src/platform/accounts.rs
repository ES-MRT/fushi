//! The files of GNOME Online Accounts (OneDrive, Nextcloud, WebDAV; docs/linux-integration.md §11): GVfs mounts each
//! account that offers them, so it shows among the sidebar's Locations as a connected server does.

use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError};

use zbus::blocking::{Connection, MessageIterator};
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

const GOA: &str = "org.gnome.OnlineAccounts";
const GOA_PATH: &str = "/org/gnome/OnlineAccounts";
const FILES: &str = "org.gnome.OnlineAccounts.Files";
const OBJECT_MANAGER: &str = "org.freedesktop.DBus.ObjectManager";

type Objects = HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>>;

// The accounts this run mounted: one the user ejected stays ejected until Fushi starts again.
static MOUNTED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Mounts the accounts that are not mounted yet and unmounts those whose account or Files switch is gone. An account
/// that cannot be reached is tried again with the next window. It waits for the network: run it off the UI thread.
pub fn mount() {
    let mut mounted = MOUNTED.lock().unwrap_or_else(PoisonError::into_inner);
    let Ok(offered) = Connection::session().and_then(|bus| offered(&bus)) else {
        return;
    };
    mounted.retain(|uri| {
        let kept = offered.contains(uri);
        if !kept {
            gio_mount(&["-u", "--", uri]);
        }
        kept
    });
    for uri in offered {
        if !mounted.contains(&uri) && gio_mount(&["--", &uri]) {
            mounted.push(uri);
        }
    }
}

/// Follows the accounts for the app's life: one added, removed or switched in the system's settings.
pub fn follow() -> zbus::Result<()> {
    let bus = Connection::session()?;
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(GOA)?
        .interface(OBJECT_MANAGER)?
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
        .filter_map(|mut interfaces| interfaces.remove(FILES)?.remove("Uri"))
        .filter_map(|uri| String::try_from(uri).ok())
        .collect())
}

// GVfs takes the credentials from the account, so nothing is asked: a prompt reads the end of stdin and fails.
fn gio_mount(arguments: &[&str]) -> bool {
    Command::new("gio")
        .arg("mount")
        .args(arguments)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .is_ok_and(|output| {
            output.status.success()
                || String::from_utf8_lossy(&output.stderr).contains("already mounted")
        })
}
