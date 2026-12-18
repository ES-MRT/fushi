//! UDisks2 on the system bus: the file systems a user mounts and ejects.
//! https://storaged.org/doc/udisks2-api/latest/

use std::collections::HashMap;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use zbus::blocking::Connection;
use zbus::blocking::fdo::ObjectManagerProxy;
use zbus::fdo::ManagedObjects;
use zbus::names::OwnedInterfaceName;

use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use crate::platform::Volume;

const BUS: &str = "org.freedesktop.UDisks2";
const BLOCK: &str = "org.freedesktop.UDisks2.Block";
const FILESYSTEM: &str = "org.freedesktop.UDisks2.Filesystem";
const DRIVE: &str = "org.freedesktop.UDisks2.Drive";

type Interfaces = HashMap<OwnedInterfaceName, HashMap<String, OwnedValue>>;

fn get<T: TryFrom<OwnedValue>>(interfaces: &Interfaces, interface: &str, key: &str) -> Option<T> {
    let (_, properties) = interfaces
        .iter()
        .find(|(name, _)| name.as_str() == interface)?;
    T::try_from(properties.get(key)?.try_clone().ok()?).ok()
}

fn objects(connection: &Connection) -> zbus::Result<ManagedObjects> {
    let manager = ObjectManagerProxy::builder(connection)
        .destination(BUS)?
        .path("/org/freedesktop/UDisks2")?
        .build()?;
    Ok(manager.get_managed_objects()?)
}

/// `Filesystem.MountPoints` (`aay`); the daemon ends each path with a NUL.
fn mount_points(interfaces: &Interfaces) -> Option<Vec<PathBuf>> {
    let points: Vec<Vec<u8>> = get(interfaces, FILESYSTEM, "MountPoints")?;
    Some(
        points
            .into_iter()
            .map(|mut bytes| {
                if bytes.last() == Some(&0) {
                    bytes.pop();
                }
                PathBuf::from(std::ffi::OsString::from_vec(bytes))
            })
            .collect(),
    )
}

/// One connection for every call: opening one per call made each mountinfo event and each listener pay the
/// D-Bus handshake again.
fn system() -> zbus::Result<Connection> {
    static OPEN: LazyLock<Mutex<Option<Connection>>> = LazyLock::new(Mutex::default);
    let mut open = crate::platform::lock(&OPEN);
    if let Some(opened) = open.as_ref() {
        return Ok(opened.clone());
    }
    let opened = Connection::system()?;
    *open = Some(opened.clone());
    Ok(opened)
}

/// Every block with a file system, unless `HintIgnore`; a `HintSystem` one (an internal disk) only when it is
/// mounted where `shown` accepts. `name` names a volume from its mount point, `unnamed` from its size.
pub fn volumes(
    shown: impl Fn(&Path) -> bool,
    name: impl Fn(&Path) -> String,
    unnamed: impl Fn(u64) -> String,
) -> zbus::Result<Vec<Volume>> {
    let objects = objects(&system()?)?;
    Ok(objects
        .iter()
        .filter_map(|(object, interfaces)| {
            let points = mount_points(interfaces)?;
            let flag = |key| get(interfaces, BLOCK, key).unwrap_or(false);
            if flag("HintIgnore")
                || (flag("HintSystem") && !points.iter().any(|point| shown(point)))
            {
                return None;
            }
            let drive = get::<OwnedObjectPath>(interfaces, BLOCK, "Drive")
                .and_then(|drive| objects.get(&drive));
            let drive_flag = |key| {
                drive
                    .and_then(|drive| get(drive, DRIVE, key))
                    .unwrap_or(false)
            };
            let label = ["HintName", "IdLabel"]
                .into_iter()
                .filter_map(|key| get::<String>(interfaces, BLOCK, key))
                .find(|label| !label.is_empty());
            Some(Volume {
                name: label
                    .or_else(|| points.first().map(|point| name(point)))
                    .unwrap_or_else(|| unnamed(get(interfaces, BLOCK, "Size").unwrap_or(0))),
                path: points.first().cloned(),
                ejectable: drive_flag("Ejectable") || drive_flag("CanPowerOff"),
                id: object.to_string(),
            })
        })
        .collect())
}

fn drive_of(interfaces: &Interfaces) -> Option<OwnedObjectPath> {
    get::<OwnedObjectPath>(interfaces, BLOCK, "Drive").filter(|drive| drive.as_str() != "/")
}

fn mounted(interfaces: &Interfaces) -> bool {
    mount_points(interfaces).is_some_and(|points| !points.is_empty())
}

/// How many mounted file systems share the drive of the file system `id`, for Finder's Eject / Eject All question.
pub fn disk_volumes(id: &str) -> zbus::Result<usize> {
    let objects = objects(&system()?)?;
    let drive = objects
        .iter()
        .find(|(object, _)| object.as_str() == id)
        .and_then(|(_, interfaces)| drive_of(interfaces));
    Ok(objects
        .values()
        .filter(|interfaces| {
            mounted(interfaces) && drive.is_some() && drive_of(interfaces) == drive
        })
        .count())
}

/// Unmounts every file system of the volume's drive, then powers the drive off (a USB stick) or ejects it (a disc);
/// `only` unmounts just the file system `id` (Finder's Eject Only). `force` unmounts a busy file system too (UDisks2's
/// `force` option).
pub fn eject(id: &str, force: bool, only: bool) -> zbus::Result<()> {
    let connection = system()?;
    let objects = objects(&connection)?;
    let drive = objects
        .iter()
        .find(|(object, _)| object.as_str() == id)
        .and_then(|(_, interfaces)| drive_of(interfaces))
        .ok_or_else(|| zbus::Error::Failure(format!("{id} has no drive")))?;
    let options: HashMap<&str, Value> = [("force", Value::from(force))]
        .into_iter()
        .filter(|_| force)
        .collect();
    for (object, interfaces) in &objects {
        let chosen = !only || object.as_str() == id;
        if chosen && mounted(interfaces) && drive_of(interfaces).as_ref() == Some(&drive) {
            connection.call_method(
                Some(BUS),
                object.as_str(),
                Some(FILESYSTEM),
                "Unmount",
                &(&options,),
            )?;
        }
    }
    if only {
        return Ok(());
    }
    let flag = |key| {
        objects
            .get(&drive)
            .and_then(|drive| get(drive, DRIVE, key))
            .unwrap_or(false)
    };
    let method = match (flag("CanPowerOff"), flag("Ejectable")) {
        (true, _) => "PowerOff",
        (false, true) => "Eject",
        (false, false) => return Ok(()),
    };
    connection.call_method(Some(BUS), drive.as_str(), Some(DRIVE), method, &(&options,))?;
    Ok(())
}

/// Mounts each file system UDisks2 adds that asks to be (`HintAuto`, not `HintIgnore`), as a desktop without GVfs
/// must, and calls `changed` after each object UDisks2 adds or removes. It runs for the app's life, once per app.
pub fn follow(changed: impl Fn()) -> zbus::Result<()> {
    let connection = system()?;
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(BUS)?
        .interface("org.freedesktop.DBus.ObjectManager")?
        .build();
    for message in zbus::blocking::MessageIterator::for_match_rule(rule, &connection, None)? {
        let added = message.as_ref().ok().filter(|message| {
            message
                .header()
                .member()
                .is_some_and(|member| member.as_str() == "InterfacesAdded")
        });
        if let Some((object, interfaces)) = added.and_then(|message| {
            message
                .body()
                .deserialize::<(OwnedObjectPath, Interfaces)>()
                .ok()
        }) && interfaces.keys().any(|name| name.as_str() == FILESYSTEM)
        {
            mount_if_asked(&connection, &object);
        }
        changed();
    }
    Ok(())
}

// The Block hints may come in an earlier signal than the Filesystem interface, so they are read from the daemon.
fn mount_if_asked(connection: &Connection, object: &OwnedObjectPath) {
    let Ok(objects) = objects(connection) else {
        return;
    };
    let Some(interfaces) = objects.get(object) else {
        return;
    };
    let flag = |key| get(interfaces, BLOCK, key).unwrap_or(false);
    let unmounted = mount_points(interfaces).is_some_and(|points| points.is_empty());
    if unmounted && flag("HintAuto") && !flag("HintIgnore") {
        let options: HashMap<&str, Value> = HashMap::new();
        let _ = connection.call_method(
            Some(BUS),
            object.as_str(),
            Some(FILESYSTEM),
            "Mount",
            &(options,),
        );
    }
}
