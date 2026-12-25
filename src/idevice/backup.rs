//! A full backup of a device to this computer, over mobilebackup2, as idevicebackup2 and Finder make it
//! (docs/ios-devices.md): the host writes Info.plist, then serves the device's DeviceLink messages, which write the
//! backup's files into `<root>/<udid>/`. A backup writes only its folder: nothing on the device changes.

use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::plist::{self, Value};

/// What the DeviceLink loop needs of a connection; the device's in use, a script in the tests.
pub trait Link {
    /// The next message, or None while the device is not ready.
    fn receive(&mut self) -> io::Result<Option<Value>>;
    fn status(
        &mut self,
        code: i64,
        description: Option<&str>,
        value: Option<&Value>,
    ) -> io::Result<()>;
    fn send(&mut self, bytes: &[u8]) -> io::Result<()>;
    fn receive_exact(&mut self, buffer: &mut [u8]) -> io::Result<()>;
    /// A request ("Backup", "Restore") for `udid`, with `options`.
    fn request(&mut self, name: &str, udid: &str, options: Option<&Value>) -> io::Result<()>;
    /// A message with its options merged in ("ChangePassword").
    fn message(&mut self, name: &str, options: &Value) -> io::Result<()>;
}

impl Link for super::services::Backup2 {
    fn receive(&mut self) -> io::Result<Option<Value>> {
        super::services::Backup2::receive(self)
    }
    fn status(
        &mut self,
        code: i64,
        description: Option<&str>,
        value: Option<&Value>,
    ) -> io::Result<()> {
        super::services::Backup2::status(self, code, description, value)
    }
    fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        super::services::Backup2::send(self, bytes)
    }
    fn receive_exact(&mut self, buffer: &mut [u8]) -> io::Result<()> {
        super::services::Backup2::receive_exact(self, buffer)
    }
    fn request(&mut self, name: &str, udid: &str, options: Option<&Value>) -> io::Result<()> {
        super::services::Backup2::request(self, name, udid, options)
    }
    fn message(&mut self, name: &str, options: &Value) -> io::Result<()> {
        super::services::Backup2::message(self, name, options)
    }
}

const SUCCESS: u8 = 0x00;
const LOCAL_ERROR: u8 = 0x06;
const REMOTE_ERROR: u8 = 0x0b;
const DATA: u8 = super::services::RAW_DATA;
const CHUNK: usize = 32 * 1024;

/// Seconds from 1970 to Core Foundation's 2001.
const CF_EPOCH: f64 = 978_307_200.0;

// A path the device names, inside `root` only: no absolute part, no `..`, and never `root` itself, which holds every
// device's backup.
fn inside(root: &Path, relative: &str) -> io::Result<PathBuf> {
    let relative = Path::new(relative);
    let mut parts = relative.components().peekable();
    match parts.peek().is_some() && parts.all(|part| matches!(part, Component::Normal(_))) {
        true => Ok(root.join(relative)),
        false => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "a path outside the backup",
        )),
    }
}

// The device's number for an error (idevicebackup2's errno_to_device_error).
fn device_error(error: &io::Error) -> i64 {
    match error.kind() {
        io::ErrorKind::NotFound => -6,
        io::ErrorKind::AlreadyExists => -7,
        io::ErrorKind::NotADirectory => -8,
        io::ErrorKind::IsADirectory => -9,
        io::ErrorKind::StorageFull => -15,
        _ => -1,
    }
}

fn strings(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                Value::String(text) => Some(text.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn progress_of(message: &[Value], at: usize) -> Option<f64> {
    match message.get(at)? {
        Value::Real(percent) => Some(*percent),
        _ => None,
    }
}

fn empty() -> Value {
    Value::Dict(Vec::new())
}

fn be32(n: usize) -> [u8; 4] {
    (n as u32).to_be_bytes()
}

fn read_be32(link: &mut dyn Link) -> io::Result<usize> {
    let mut word = [0; 4];
    link.receive_exact(&mut word)?;
    Ok(u32::from_be_bytes(word) as usize)
}

// A name or an error text; the length comes off the wire, so it is bounded before it is allocated.
const MAX_TEXT: usize = 64 * 1024;

fn read_text(link: &mut dyn Link) -> io::Result<Option<String>> {
    match read_be32(link)? {
        0 => Ok(None),
        length => Ok(Some(
            String::from_utf8_lossy(&receive_text(link, length)?).into_owned(),
        )),
    }
}

fn receive_text(link: &mut dyn Link, length: usize) -> io::Result<Vec<u8>> {
    if length > MAX_TEXT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "a DeviceLink text is too long",
        ));
    }
    let mut bytes = vec![0; length];
    link.receive_exact(&mut bytes)?;
    Ok(bytes)
}

// The host sends files the device asks for: each as chunks of data, then a success or an error code.
fn download(link: &mut dyn Link, root: &Path, paths: &[String]) -> io::Result<()> {
    let mut errors = Vec::new();
    for path in paths {
        link.send(&be32(path.len()))?;
        link.send(path.as_bytes())?;
        let sent = (|| -> io::Result<()> {
            let mut file = fs::File::open(inside(root, path)?)?;
            let mut chunk = vec![0; CHUNK];
            loop {
                let read = file.read(&mut chunk)?;
                if read == 0 {
                    return Ok(());
                }
                link.send(&be32(read + 1))?;
                link.send(&[DATA])?;
                link.send(&chunk[..read])?;
            }
        })();
        match sent {
            Ok(()) => {
                link.send(&be32(1))?;
                link.send(&[SUCCESS])?;
            }
            Err(error) => {
                let message = error.to_string();
                link.send(&be32(message.len() + 1))?;
                link.send(&[LOCAL_ERROR])?;
                link.send(message.as_bytes())?;
                errors.push((
                    path.clone(),
                    Value::Dict(vec![
                        (
                            "DLFileErrorCode".to_owned(),
                            Value::Int(device_error(&error)),
                        ),
                        ("DLFileErrorString".to_owned(), Value::String(message)),
                    ]),
                ));
            }
        }
    }
    link.send(&be32(0))?;
    match errors.is_empty() {
        true => link.status(0, None, Some(&empty())),
        false => link.status(-13, Some("Multi status"), Some(&Value::Dict(errors))),
    }
}

// The device sends files to keep: a name pair, then frames of data until a zero length or another code.
fn upload(link: &mut dyn Link, root: &Path) -> io::Result<()> {
    let mut failure: Option<io::Error> = None;
    while let Some(_device_name) = read_text(link)? {
        let Some(name) = read_text(link)? else {
            break;
        };
        let mut file = inside(root, &name)
            .and_then(|path| {
                path.parent().map_or(Ok(()), fs::create_dir_all)?;
                fs::File::create(path)
            })
            .map_err(|error| failure.get_or_insert(error).kind());
        let mut length = read_be32(link)?;
        let mut code = [0u8];
        if length > 0 {
            link.receive_exact(&mut code)?;
        }
        while length > 0 && code[0] == DATA {
            let mut left = length - 1;
            let mut data = vec![0; left.min(CHUNK)];
            while left > 0 {
                let piece = &mut data[..left.min(CHUNK)];
                link.receive_exact(piece)?;
                left -= piece.len();
                if let Ok(file) = &mut file
                    && let Err(error) = file.write_all(piece)
                {
                    failure.get_or_insert(error);
                }
            }
            length = read_be32(link)?;
            if length > 0 {
                link.receive_exact(&mut code)?;
            }
        }
        // A zero length ends the whole upload; else a success code ends this file, a remote error carries its text.
        if length == 0 {
            break;
        }
        let rest = receive_text(link, length - 1)?;
        if code[0] == REMOTE_ERROR {
            failure.get_or_insert(io::Error::other(
                String::from_utf8_lossy(&rest).into_owned(),
            ));
        }
    }
    match failure {
        None => link.status(0, None, Some(&empty())),
        Some(error) => link.status(
            device_error(&error),
            Some(&error.to_string()),
            Some(&empty()),
        ),
    }
}

fn free_bytes(root: &Path) -> u64 {
    let Ok(path) = std::ffi::CString::new(root.as_os_str().as_encoded_bytes()) else {
        return 0;
    };
    // SAFETY: a C string and a zeroed statvfs the call fills.
    unsafe {
        let mut stats: libc::statvfs = std::mem::zeroed();
        match libc::statvfs(path.as_ptr(), &mut stats) {
            0 => stats.f_bavail as u64 * stats.f_frsize as u64,
            _ => 0,
        }
    }
}

fn contents(root: &Path, relative: &str) -> io::Result<Value> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(inside(root, relative)?)? {
        let entry = entry?;
        let metadata = entry.metadata()?;
        let kind = match (metadata.is_dir(), metadata.is_file()) {
            (true, _) => "DLFileTypeDirectory",
            (_, true) => "DLFileTypeRegular",
            _ => "DLFileTypeUnknown",
        };
        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map_or(0.0, |since| since.as_secs_f64() - CF_EPOCH);
        entries.push((
            entry.file_name().to_string_lossy().into_owned(),
            Value::Dict(vec![
                ("DLFileType".to_owned(), Value::String(kind.to_owned())),
                ("DLFileSize".to_owned(), Value::Int(metadata.len() as i64)),
                ("DLFileModificationDate".to_owned(), Value::Date(modified)),
            ]),
        ));
    }
    Ok(Value::Dict(entries))
}

fn remove(path: &Path) -> io::Result<()> {
    let removed = match path.is_dir() {
        true => fs::remove_dir_all(path),
        false => fs::remove_file(path),
    };
    match removed {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn copy(from: &Path, to: &Path) -> io::Result<()> {
    if to.starts_with(from) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    copy_tree(from, to)
}

fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    if from.is_dir() {
        fs::create_dir_all(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
        return Ok(());
    }
    fs::copy(from, to).map(drop)
}

fn reply(link: &mut dyn Link, done: io::Result<()>) -> io::Result<()> {
    match done {
        Ok(()) => link.status(0, None, Some(&empty())),
        Err(error) => link.status(
            device_error(&error),
            Some(&error.to_string()),
            Some(&empty()),
        ),
    }
}

/// Serves the device's messages until its final DLMessageProcessMessage; `progress` gets the percent the device
/// reports and stops the backup by returning false. The result is the device's own error, if any.
pub fn serve(
    link: &mut dyn Link,
    root: &Path,
    progress: &mut dyn FnMut(f64) -> bool,
) -> io::Result<()> {
    let mut last = 0.0;
    loop {
        // A device that says nothing for a while still lets Stop end the backup.
        let Some(message) = link.receive()? else {
            if !progress(last) {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"));
            }
            continue;
        };
        let Value::Array(message) = message else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "a DeviceLink message is not an array",
            ));
        };
        let name = match message.first() {
            Some(Value::String(name)) => name.clone(),
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "a DeviceLink message has no name",
                ));
            }
        };
        let argument = |at: usize| match message.get(at) {
            Some(Value::String(text)) => text.clone(),
            _ => String::new(),
        };
        let percent = match name.as_str() {
            "DLMessageUploadFiles" => progress_of(&message, 2),
            _ => progress_of(&message, 3),
        };
        last = percent.unwrap_or(last);
        if percent.is_some() && !progress(last) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"));
        }
        match name.as_str() {
            "DLMessageDownloadFiles" => download(link, root, &strings(message.get(1)))?,
            "DLMessageUploadFiles" => upload(link, root)?,
            "DLMessageGetFreeDiskSpace" => {
                link.status(0, None, Some(&Value::Int(free_bytes(root) as i64)))?
            }
            "DLMessagePurgeDiskSpace" => {
                link.status(-1, Some("Operation not supported"), Some(&empty()))?
            }
            "DLContentsOfDirectory" => match contents(root, &argument(1)) {
                Ok(listing) => link.status(0, None, Some(&listing))?,
                Err(error) => link.status(
                    device_error(&error),
                    Some(&error.to_string()),
                    Some(&empty()),
                )?,
            },
            "DLMessageCreateDirectory" => {
                let made = inside(root, &argument(1)).and_then(fs::create_dir_all);
                match made {
                    Ok(()) => link.status(0, None, None)?,
                    Err(error) => {
                        link.status(device_error(&error), Some(&error.to_string()), None)?
                    }
                }
            }
            "DLMessageMoveFiles" | "DLMessageMoveItems" => {
                let moves = match message.get(1) {
                    Some(Value::Dict(pairs)) => pairs.clone(),
                    _ => Vec::new(),
                };
                let moved = moves.iter().try_for_each(|(from, to)| {
                    let Value::String(to) = to else {
                        return Ok(());
                    };
                    let (from, to) = (inside(root, from)?, inside(root, to)?);
                    fs::symlink_metadata(&from)?;
                    remove(&to)?;
                    fs::rename(from, to)
                });
                reply(link, moved)?;
            }
            "DLMessageRemoveFiles" | "DLMessageRemoveItems" => {
                let removed = strings(message.get(1))
                    .iter()
                    .try_for_each(|path| remove(&inside(root, path)?));
                reply(link, removed)?;
            }
            "DLMessageCopyItem" => {
                let copied = inside(root, &argument(1))
                    .and_then(|from| copy(&from, &inside(root, &argument(2))?));
                reply(link, copied)?;
            }
            "DLMessageProcessMessage" => {
                let result = message.get(1);
                return match result.and_then(|result| result.get("ErrorCode")) {
                    Some(Value::Int(0)) | None => Ok(()),
                    Some(code) => Err(io::Error::other(format!(
                        "the device ended the backup: {code:?} {}",
                        result
                            .and_then(|result| result.str("ErrorDescription"))
                            .unwrap_or_default()
                    ))),
                };
            }
            "DLMessageDisconnect" => {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "the device left",
                ));
            }
            other => {
                return Err(io::Error::other(format!(
                    "unknown DeviceLink message {other}"
                )));
            }
        }
    }
}

/// The Info.plist a backup starts with, from lockdownd's values: what Finder and idevicebackup2 write that this
/// computer can read without more services.
pub fn info_plist(udid: &str, values: &Value) -> Value {
    let copy = |from: &str, to: &str| {
        values
            .get(from)
            .cloned()
            .map(|value| (to.to_owned(), value))
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |since| since.as_secs_f64() - CF_EPOCH);
    let mut pairs: Vec<(String, Value)> = [
        copy("BuildVersion", "Build Version"),
        copy("DeviceName", "Device Name"),
        copy("DeviceName", "Display Name"),
        copy("ProductType", "Product Type"),
        copy("ProductVersion", "Product Version"),
        copy("SerialNumber", "Serial Number"),
    ]
    .into_iter()
    .flatten()
    .collect();
    pairs.extend([
        ("Last Backup Date".to_owned(), Value::Date(now)),
        (
            "Target Identifier".to_owned(),
            Value::String(udid.to_owned()),
        ),
        ("Target Type".to_owned(), Value::String("Device".to_owned())),
        (
            "Unique Identifier".to_owned(),
            Value::String(udid.to_uppercase()),
        ),
    ]);
    Value::Dict(pairs)
}

/// Whether the backup at `folder` finished: its Status.plist says so (`SnapshotState` "finished").
pub fn finished(folder: &Path) -> bool {
    fs::read(folder.join("Status.plist"))
        .ok()
        .and_then(|bytes| plist::parse(&bytes))
        .is_some_and(|status| status.str("SnapshotState") == Some("finished"))
}

/// When the backup at `folder` was made, if it finished.
pub fn made(folder: &Path) -> Option<SystemTime> {
    if !finished(folder) {
        return None;
    }
    let status = plist::parse(&fs::read(folder.join("Status.plist")).ok()?)?;
    match status.get("Date")? {
        Value::Date(seconds) => UNIX_EPOCH.checked_add(
            std::time::Duration::try_from_secs_f64((seconds + CF_EPOCH).max(0.0)).ok()?,
        ),
        _ => None,
    }
}

/// Restore Backup…: the device takes back the backup in `root/<udid>`, reading its files from this computer, then
/// restarts. `password` opens an encrypted backup. Held in the window: it overwrites the device.
pub fn restore_from(
    link: &mut dyn Link,
    root: &Path,
    udid: &str,
    password: Option<&str>,
    progress: &mut dyn FnMut(f64) -> bool,
) -> io::Result<()> {
    if !finished(&root.join(udid)) {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "no finished backup of this device",
        ));
    }
    let mut options = vec![
        ("RestoreSystemFiles".to_owned(), Value::Bool(false)),
        ("RestoreDontCopyBackup".to_owned(), Value::Bool(true)),
        ("RestorePreserveSettings".to_owned(), Value::Bool(true)),
        ("RemoveItemsNotRestored".to_owned(), Value::Bool(false)),
    ];
    if let Some(password) = password {
        options.push(("Password".to_owned(), Value::String(password.to_owned())));
    }
    link.request("Restore", udid, Some(&Value::Dict(options)))?;
    serve(link, root, progress)
}

/// Encrypt local backup and Change Password…: `new` alone turns encryption on, `old` alone turns it off, both
/// change the password. The device checks `old`; a wrong one ends with its own error. Held in the window: it sets a
/// password on the device.
pub fn change_password(
    link: &mut dyn Link,
    root: &Path,
    udid: &str,
    old: Option<&str>,
    new: Option<&str>,
) -> io::Result<()> {
    let mut options = vec![(
        "TargetIdentifier".to_owned(),
        Value::String(udid.to_owned()),
    )];
    for (key, password) in [("OldPassword", old), ("NewPassword", new)] {
        if let Some(password) = password {
            options.push((key.to_owned(), Value::String(password.to_owned())));
        }
    }
    link.message("ChangePassword", &Value::Dict(options))?;
    serve(link, root, &mut |_| true)
}

// A backup holds the device's messages and photos: the folders made for it are its owner's alone, an older one too.
fn private_folder(folder: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    fs::set_permissions(folder, fs::Permissions::from_mode(0o700))
}

/// Backs up the device with `udid` into `root/<udid>`; `progress` gets the percent done.
pub fn run(udid: &str, root: &Path, progress: &mut dyn FnMut(f64) -> bool) -> io::Result<()> {
    let (mut connection, values) = super::services::Backup2::connect(udid)?;
    let folder = root.join(udid);
    private_folder(&folder)?;
    fs::write(
        folder.join("Info.plist"),
        plist::to_xml(&info_plist(udid, &values)),
    )?;
    connection.request("Backup", udid, None)?;
    serve(&mut connection, root, progress)?;
    match finished(&folder) {
        true => Ok(()),
        false => Err(io::Error::other("the backup did not finish")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    // A device played from a script: messages to hand out and raw bytes it sends; what the host sends is kept.
    #[derive(Default)]
    struct Script {
        messages: VecDeque<Value>,
        incoming: VecDeque<u8>,
        sent: Vec<u8>,
        statuses: Vec<(i64, Option<String>, Option<Value>)>,
        requests: Vec<(String, Value)>,
        // Replies the device leaves out before its messages, as it does while busy.
        idle: usize,
    }

    impl Link for Script {
        fn receive(&mut self) -> io::Result<Option<Value>> {
            if self.idle > 0 {
                self.idle -= 1;
                return Ok(None);
            }
            self.messages
                .pop_front()
                .map(Some)
                .ok_or_else(|| io::ErrorKind::UnexpectedEof.into())
        }
        fn status(
            &mut self,
            code: i64,
            description: Option<&str>,
            value: Option<&Value>,
        ) -> io::Result<()> {
            self.statuses
                .push((code, description.map(str::to_owned), value.cloned()));
            Ok(())
        }
        fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
            self.sent.extend_from_slice(bytes);
            Ok(())
        }
        fn receive_exact(&mut self, buffer: &mut [u8]) -> io::Result<()> {
            for byte in buffer {
                *byte = self
                    .incoming
                    .pop_front()
                    .ok_or(io::ErrorKind::UnexpectedEof)?;
            }
            Ok(())
        }
        fn request(&mut self, name: &str, udid: &str, options: Option<&Value>) -> io::Result<()> {
            let mut pairs = vec![("TargetIdentifier".to_owned(), text(udid))];
            pairs.extend(
                options
                    .cloned()
                    .map(|options| ("Options".to_owned(), options)),
            );
            self.requests.push((name.to_owned(), Value::Dict(pairs)));
            Ok(())
        }
        fn message(&mut self, name: &str, options: &Value) -> io::Result<()> {
            self.requests.push((name.to_owned(), options.clone()));
            Ok(())
        }
    }

    fn end(code: i64, description: &str) -> Value {
        message(vec![
            text("DLMessageProcessMessage"),
            Value::Dict(vec![
                ("ErrorCode".to_owned(), Value::Int(code)),
                ("ErrorDescription".to_owned(), text(description)),
            ]),
        ])
    }

    #[test]
    fn stop_ends_a_backup_while_the_device_is_silent() {
        let mut script = Script {
            idle: usize::MAX,
            ..Script::default()
        };
        let mut asked = 0;
        let stopped = serve(&mut script, Path::new("/nonexistent"), &mut |_| {
            asked += 1;
            asked < 3
        });
        assert_eq!(stopped.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(asked, 3);
    }

    #[test]
    fn a_backup_folder_is_its_owners_alone() {
        let root = scratch("private");
        let mode = |name: &str| {
            let folder = fs::metadata(root.join(name)).unwrap();
            folder.permissions().mode() & 0o777
        };
        fs::create_dir(root.join("old")).unwrap();
        fs::set_permissions(root.join("old"), fs::Permissions::from_mode(0o755)).unwrap();
        private_folder(&root.join("old")).unwrap();
        private_folder(&root.join("new/UDID")).unwrap();
        assert_eq!([mode("old"), mode("new"), mode("new/UDID")], [0o700; 3]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn restoring_a_backup_sends_its_files_to_the_device() {
        let root = scratch("restore");
        let folder = root.join("UDID");
        fs::create_dir_all(&folder).unwrap();
        let status = Value::Dict(vec![("SnapshotState".to_owned(), text("finished"))]);
        fs::write(folder.join("Status.plist"), plist::to_xml(&status)).unwrap();
        fs::write(folder.join("Manifest.plist"), b"manifest").unwrap();
        let mut script = Script::default();
        script.messages.extend([
            message(vec![
                text("DLMessageDownloadFiles"),
                Value::Array(vec![text("UDID/Manifest.plist")]),
                Value::Dict(vec![]),
                Value::Real(30.0),
            ]),
            message(vec![text("DLMessageGetFreeDiskSpace")]),
            end(0, ""),
        ]);
        let mut seen = Vec::new();
        restore_from(&mut script, &root, "UDID", Some("secret"), &mut |percent| {
            seen.push(percent);
            true
        })
        .unwrap();
        let (name, sent) = &script.requests[0];
        assert_eq!(name, "Restore");
        let options = sent.get("Options").unwrap();
        assert_eq!(options.get("Password"), Some(&text("secret")));
        assert_eq!(options.get("RestoreSystemFiles"), Some(&Value::Bool(false)));
        assert!(script.sent.windows(8).any(|window| window == b"manifest"));
        assert_eq!(seen, [30.0]);
        // No finished backup: nothing is asked of the device.
        let mut nothing = Script::default();
        assert!(restore_from(&mut nothing, &root, "OTHER", None, &mut |_| true).is_err());
        assert!(nothing.requests.is_empty());
        // The device unplugged mid-restore: the restore fails.
        let mut cut = Script::default();
        cut.messages
            .push_back(message(vec![text("DLMessageGetFreeDiskSpace")]));
        assert!(restore_from(&mut cut, &root, "UDID", None, &mut |_| true).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn encryption_goes_on_and_off_and_a_wrong_password_fails() {
        let root = scratch("password");
        let mut on = Script::default();
        on.messages.push_back(end(0, ""));
        change_password(&mut on, &root, "UDID", None, Some("new")).unwrap();
        assert_eq!(on.requests[0].0, "ChangePassword");
        assert_eq!(on.requests[0].1.get("NewPassword"), Some(&text("new")));
        assert_eq!(on.requests[0].1.get("OldPassword"), None);
        assert_eq!(
            on.requests[0].1.get("TargetIdentifier"),
            Some(&text("UDID"))
        );
        let mut off = Script::default();
        off.messages.push_back(end(0, ""));
        change_password(&mut off, &root, "UDID", Some("new"), None).unwrap();
        assert_eq!(off.requests[0].1.get("NewPassword"), None);
        let mut wrong = Script::default();
        wrong.messages.push_back(end(207, "Invalid password"));
        let error = change_password(&mut wrong, &root, "UDID", Some("guess"), None).unwrap_err();
        assert!(error.to_string().contains("Invalid password"));
        fs::remove_dir_all(root).unwrap();
    }

    fn message(parts: Vec<Value>) -> Value {
        Value::Array(parts)
    }

    fn text(value: &str) -> Value {
        Value::String(value.to_owned())
    }

    fn frame(bytes: &mut VecDeque<u8>, data: &[u8]) {
        bytes.extend(be32(data.len()));
        bytes.extend(data);
    }

    fn scratch(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("fushi-backup-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn uploads_land_inside_the_backup_and_the_end_message_ends_it() {
        let root = scratch("upload");
        let mut script = Script::default();
        frame(&mut script.incoming, b"device");
        frame(&mut script.incoming, b"UDID/Status.plist");
        let status = plist::to_xml(&Value::Dict(vec![(
            "SnapshotState".to_owned(),
            text("finished"),
        )]));
        script.incoming.extend(be32(status.len() + 1));
        script.incoming.push_back(DATA);
        script.incoming.extend(&status);
        script.incoming.extend(be32(1));
        script.incoming.push_back(SUCCESS);
        script.incoming.extend(be32(0));
        script.messages.extend([
            message(vec![text("DLMessageCreateDirectory"), text("UDID")]),
            message(vec![
                text("DLMessageUploadFiles"),
                Value::Dict(vec![]),
                Value::Real(50.0),
            ]),
            message(vec![
                text("DLMessageProcessMessage"),
                Value::Dict(vec![("ErrorCode".to_owned(), Value::Int(0))]),
            ]),
        ]);
        let mut seen = Vec::new();
        serve(&mut script, &root, &mut |percent| {
            seen.push(percent);
            true
        })
        .unwrap();
        assert!(finished(&root.join("UDID")));
        assert_eq!(seen, [50.0]);
        assert!(script.statuses.iter().all(|(code, _, _)| *code == 0));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn downloads_send_files_in_frames_and_report_missing_ones() {
        let root = scratch("download");
        fs::write(root.join("a"), b"hello").unwrap();
        let mut script = Script::default();
        script.messages.extend([
            message(vec![
                text("DLMessageDownloadFiles"),
                Value::Array(vec![text("a"), text("missing")]),
            ]),
            message(vec![text("DLMessageProcessMessage"), Value::Dict(vec![])]),
        ]);
        serve(&mut script, &root, &mut |_| true).unwrap();
        let mut expected = Vec::new();
        expected.extend(be32(1));
        expected.extend(b"a");
        expected.extend(be32(6));
        expected.push(DATA);
        expected.extend(b"hello");
        expected.extend(be32(1));
        expected.push(SUCCESS);
        assert!(script.sent.starts_with(&expected));
        assert!(script.sent.ends_with(&be32(0)));
        assert_eq!(script.statuses[0].0, -13);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn paths_outside_the_backup_are_refused() {
        let root = Path::new("/backups");
        assert!(inside(root, "UDID/Manifest.plist").is_ok());
        assert!(inside(root, "../etc/passwd").is_err());
        assert!(inside(root, "/etc/passwd").is_err());
        assert!(inside(root, "").is_err());
    }

    #[test]
    fn a_device_error_fails_the_backup() {
        let mut script = Script::default();
        script.messages.push_back(message(vec![
            text("DLMessageProcessMessage"),
            Value::Dict(vec![("ErrorCode".to_owned(), Value::Int(105))]),
        ]));
        assert!(serve(&mut script, Path::new("/nowhere"), &mut |_| true).is_err());
    }
}
