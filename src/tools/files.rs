use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::{Value, json};

use super::windows::{Command, located};
use super::{Args, Failure, Reply, about, about_item, changeable, movable, reached};
use crate::folder::{self, Item};
use crate::localize::tr;
use crate::ops::{self, Change, Step};
use crate::{info, platform, tags, window};

const PAGE: u64 = 200;
const MOST: u64 = 1000;
const READ: u64 = 65_536;
const READ_MOST: u64 = 1 << 20;
const SNIFF: u64 = 8192;

/// A time as RFC 3339 with the local offset, as the user's clock reads it.
fn stamp(time: Option<SystemTime>) -> Value {
    let Some(local) = time.and_then(ctappearance::local_time) else {
        return Value::Null;
    };
    let offset = local.tm_gmtoff / 60;
    let sign = if offset < 0 { '-' } else { '+' };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{sign}{:02}:{:02}",
        local.tm_year + 1900,
        local.tm_mon + 1,
        local.tm_mday,
        local.tm_hour,
        local.tm_min,
        local.tm_sec,
        offset.abs() / 60,
        offset.abs() % 60
    )
    .into()
}

fn mime(path: &Path, is_dir: bool) -> String {
    match is_dir {
        true => "inode/directory".to_owned(),
        false => platform::content_types(path)
            .into_iter()
            .next()
            .unwrap_or_default(),
    }
}

fn described(item: &Item) -> Value {
    json!({
        "name": item.name,
        "path": located(&item.path),
        "kind": item.kind,
        "mime": mime(&item.path, item.is_dir),
        "is_folder": item.is_dir,
        "is_alias": item.path.is_symlink(),
        "size": item.size,
        "modified": stamp(item.modified),
        "created": stamp(item.created),
        "tags": item.tags,
    })
}

fn folder_at(path: &Path) -> Result<&Path, Failure> {
    match path.is_dir() {
        true => Ok(path),
        false => Err(about("not-folder", path.display())),
    }
}

fn file_name_of(path: &Path) -> Result<&OsStr, Failure> {
    path.file_name()
        .ok_or_else(|| about("protected", path.display()))
}

fn name_of(path: &Path) -> Result<String, Failure> {
    file_name_of(path).map(|name| name.to_string_lossy().into_owned())
}

fn checked_name(name: &str) -> Result<&str, Failure> {
    match name.is_empty() || ops::refusal(name).is_some() {
        true => Err(about("bad-name", name)),
        false => Ok(name),
    }
}

/// What the Undo of a Fushi window reverts: the change goes to a window as if one of its own operations made it.
fn record(action: &'static str, first: &Path, changes: Vec<Change>) {
    if !changes.is_empty() {
        window::record_from_thread(Step {
            action,
            name: platform::display_name(first),
            count: changes.len(),
            changes,
        });
    }
}

pub fn list_folder(args: &Args) -> Reply {
    let path = args.path("path")?;
    let hidden = args.flag("show_hidden");
    let named = folder::names(folder_at(&path)?, hidden)?;
    let offset = args.number("offset").unwrap_or(0) as usize;
    let limit = args.number("limit").unwrap_or(PAGE).clamp(1, MOST) as usize;
    let total = named.len();
    let next = Some(offset.saturating_add(limit)).filter(|next| *next < total);
    let page = named.into_iter().skip(offset).take(limit);
    let items: Vec<Value> = page
        .filter_map(|(item, entry)| folder::fill(item, &entry, hidden))
        .map(|item| described(&folder::complete(item)))
        .collect();
    Ok(json!({
        "path": path,
        "total": total,
        "items": items,
        "next_offset": next,
    }))
}

pub fn get_info(args: &Args) -> Reply {
    let path = args.path("path")?;
    let own = fs::symlink_metadata(&path)?;
    let shown = fs::metadata(&path).unwrap_or_else(|_| own.clone());
    let is_dir = shown.is_dir();
    let (bytes, on_disk, count) = info::measure(&path);
    let mode = own.mode();
    let rwx: String = (0..9)
        .map(|bit| match mode & (0o400 >> bit) != 0 {
            true => ['r', 'w', 'x'][bit % 3],
            false => '-',
        })
        .collect();
    let default_app = match is_dir {
        true => None,
        false => platform::open_with_apps(&path)
            .into_iter()
            .find(|app| app.is_default),
    };
    let volume = path.parent().filter(|_| !is_dir).unwrap_or(&path);
    Ok(json!({
        "path": path,
        "name": platform::display_name(&path),
        "kind": platform::kind(&path, is_dir),
        "mime": mime(&path, is_dir),
        "where": path.parent(),
        "is_folder": is_dir,
        "is_alias": own.is_symlink(),
        "alias_target": fs::read_link(&path).ok().as_deref().map(located),
        "size": bytes,
        "size_on_disk": on_disk,
        "items": is_dir.then(|| count.saturating_sub(1)),
        "created": stamp(shown.created().ok()),
        "modified": stamp(shown.modified().ok()),
        "last_opened": stamp(platform::last_opened(&path)),
        "permissions": rwx,
        "mode": format!("{:o}", mode & 0o7777),
        "owner": info::user_name(own.uid()),
        "group": info::group_name(own.gid()),
        "tags": tags::tags(&path),
        "comment": tags::comment(&path),
        "default_app": default_app.map(|app| json!({ "id": app.id, "name": app.name })),
        "volume_free_bytes": folder::available_space(volume),
    }))
}

pub fn search(args: &Args) -> Reply {
    let scope = match args.optional_text("folder") {
        Some(text) => super::resolve(text)?,
        None => window::home(),
    };
    folder_at(&scope)?;
    let mut text = args.optional_text("query").unwrap_or_default().to_owned();
    let keyword = |key: &str, value: Option<&str>| {
        value.map(|value| match value.contains(' ') {
            true => format!(" {key}:\"{value}\""),
            false => format!(" {key}:{value}"),
        })
    };
    let added = [
        keyword("name", args.optional_text("name")),
        keyword("kind", args.optional_text("kind")),
        keyword("tag", args.optional_text("tag")),
        keyword(
            "modified",
            args.optional_text("modified_after")
                .map(|day| format!(">={day}"))
                .as_deref(),
        ),
        keyword(
            "modified",
            args.optional_text("modified_before")
                .map(|day| format!("<={day}"))
                .as_deref(),
        ),
    ];
    text.extend(added.into_iter().flatten());
    let query = crate::search::parse(&text, crate::search::day_of(SystemTime::now()));
    let limit = args.number("limit").unwrap_or(100).clamp(1, MOST) as usize;
    let (found, truncated) = platform::find(&query, &scope, limit);
    let results: Vec<Value> = found
        .into_iter()
        .map(folder::complete)
        .map(|item| described(&item))
        .collect();
    Ok(json!({ "results": results, "truncated": truncated }))
}

/// Whether `bytes`, the start of a file, read as text: no NUL, and UTF-8 save a character the cut split.
fn is_text(bytes: &[u8]) -> bool {
    if bytes.contains(&0) {
        return false;
    }
    match std::str::from_utf8(bytes) {
        Ok(_) => true,
        Err(error) => error.error_len().is_none() && bytes.len() - error.valid_up_to() < 4,
    }
}

fn text_file(path: &Path) -> Result<(), Failure> {
    let head = folder::head(path, SNIFF).ok_or_else(|| about("not-text", path.display()))?;
    match is_text(&head) {
        true => Ok(()),
        false => Err(about("not-text", path.display())),
    }
}

pub fn read_text(args: &Args) -> Reply {
    let path = args.path("path")?;
    text_file(&path)?;
    let offset = args.number("offset").unwrap_or(0);
    let most = args.number("max_bytes").unwrap_or(READ).clamp(4, READ_MOST);
    let mut file = fs::File::open(&path)?;
    let size = file.metadata()?.len();
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = Vec::new();
    file.take(most).read_to_end(&mut bytes)?;
    if bytes.contains(&0) {
        return Err(about("not-text", path.display()));
    }
    let whole = match std::str::from_utf8(&bytes) {
        Ok(_) => bytes.len(),
        Err(error) if error.error_len().is_none() => error.valid_up_to(),
        Err(_) => return Err(about("not-text", path.display())),
    };
    let text = String::from_utf8_lossy(&bytes[..whole]).into_owned();
    let end = offset + whole as u64;
    Ok(json!({
        "path": path,
        "text": text,
        "size": size,
        "next_offset": (end < size && whole > 0).then_some(end),
    }))
}

pub fn new_folder(args: &Args) -> Reply {
    let parent = args.path("parent")?;
    reached(folder_at(&parent)?)?;
    let made = match args.optional_text("name") {
        Some(name) => {
            let path = parent.join(checked_name(name)?);
            fs::create_dir(&path).map_err(|error| refused(error, &path))?;
            path
        }
        None => ops::create_free(
            &parent,
            |n| ops::numbered(tr!("untitled-folder"), n),
            |path| fs::create_dir(path),
        )?,
    };
    record("new-folder", &made, vec![Change::Created(made.clone())]);
    Ok(json!({ "path": made }))
}

fn refused(error: io::Error, path: &Path) -> Failure {
    match error.kind() {
        io::ErrorKind::AlreadyExists => about("exists", path.display()),
        _ => error.into(),
    }
}

pub fn new_file(args: &Args) -> Reply {
    let parent = args.path("parent")?;
    reached(folder_at(&parent)?)?;
    let path = parent.join(checked_name(args.text("name")?)?);
    let text = args.optional_text("text").unwrap_or_default();
    ops::make_item(&path, |path| {
        let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
        let written = file
            .write_all(text.as_bytes())
            .and_then(|()| file.sync_all());
        written.inspect_err(|_| {
            let _ = fs::remove_file(path);
        })
    })
    .map_err(|error| refused(error, &path))?;
    Ok(json!({ "path": path }))
}

pub fn write_text(args: &Args) -> Reply {
    let path = args.path("path")?;
    let text = args.text("text")?;
    let real = reached(&path)?;
    text_file(&real)?;
    match args.optional_text("mode").unwrap_or("replace") {
        "append" => append(&real, text)?,
        "replace" => replace_text(&real, text)?,
        other => return Err(about("bad-arguments", other)),
    }
    Ok(json!({ "path": path, "size": fs::metadata(&real)?.len() }))
}

fn append(path: &Path, text: &str) -> io::Result<()> {
    let mut file = OpenOptions::new().append(true).open(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

/// Writes `text` over the file at `path`, a real path: on a staged file beside it, which takes its permissions,
/// owner, tags and comment and is flushed before one rename swaps it in, so a failure leaves the file as it was.
pub fn replace_text(path: &Path, text: &str) -> io::Result<()> {
    if !writable(path) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let staged = ops::staged_name(path, "writing")?;
    let written = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staged)?;
        // Before the text: a private file's staged copy is never open to others.
        let before = fs::metadata(path)?;
        file.set_permissions(fs::Permissions::from_mode(before.mode() & 0o7777))?;
        file.write_all(text.as_bytes())?;
        let _ = ops::keep_owner(path, &staged);
        platform::copy_attributes(path, &staged)?;
        file.sync_all()?;
        fs::rename(&staged, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&staged);
    }
    written
}

/// Whether the user may write the file or folder at `path`, by its owner, group and mode, as an editor's save would.
pub fn writable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    // SAFETY: `path` is NUL-terminated and access(2) only reads it.
    std::ffi::CString::new(path.as_os_str().as_bytes())
        .is_ok_and(|path| unsafe { libc::access(path.as_ptr(), libc::W_OK) } == 0)
}

pub fn rename(args: &Args) -> Reply {
    let path = args.path("path")?;
    movable(&path)?;
    let name = checked_name(args.text("new_name")?)?;
    let to = path.with_file_name(name);
    ops::rename_item(&path, &to).map_err(|error| refused(error, &to))?;
    record("rename", &to, vec![Change::Moved(path.clone(), to.clone())]);
    Ok(json!({ "path": path, "new_path": to }))
}

pub fn duplicate(args: &Args) -> Reply {
    let paths = args.paths("paths")?;
    let mut created = Vec::new();
    let mut failure = None;
    for from in &paths {
        let copied = duplicate_one(from);
        match copied {
            Ok(to) => created.push(to),
            Err(error) => {
                failure = Some(about_item(from, error));
                break;
            }
        }
    }
    let changes = created.iter().cloned().map(Change::Created).collect();
    record("duplicate", &paths[0], changes);
    partial(json!({ "created": created }), failure)
}

fn duplicate_one(from: &Path) -> Result<PathBuf, Failure> {
    let parent = from
        .parent()
        .ok_or_else(|| about("protected", from.display()))?;
    changeable(from)?;
    let (name, is_dir) = (name_of(from)?, fs::symlink_metadata(from)?.is_dir());
    Ok(ops::create_free(
        parent,
        |n| ops::renamed(&name, is_dir, n, window::copy_stem),
        |to| ops::copy_item_counted(from, to, &|_| true),
    )?)
}

/// The result so far, with the failure that stopped it as an error that still carries what was done.
fn partial(done: Value, failure: Option<Failure>) -> Reply {
    match failure {
        None => Ok(done),
        Some(Failure(text)) => Err(Failure(format!("{text}\n{done}"))),
    }
}

enum Outcome {
    Skipped,
    Placed(PathBuf),
    /// The item, and where the one it replaced lies in the Trash; a share has none.
    Replaced(PathBuf, Option<PathBuf>),
}

pub fn transfer(args: &Args, moving: bool) -> Reply {
    let sources = args.paths("paths")?;
    let destination = args.path("destination")?;
    reached(folder_at(&destination)?)?;
    let choice = args.optional_text("on_conflict").unwrap_or("stop");
    let mut clashes = Vec::new();
    for from in &sources {
        fs::symlink_metadata(from).map_err(|error| about_item(from, error.into()))?;
        if moving {
            movable(from)?;
        }
        if ops::inside(&destination, from) {
            return Err(about("into-itself", from.display()));
        }
        let target = destination.join(file_name_of(from)?);
        changeable(&target)?;
        let here = from
            .parent()
            .is_some_and(|parent| ops::same_file(parent, &destination));
        if !here && target.symlink_metadata().is_ok() {
            clashes.push(target);
        }
    }
    if choice == "stop" && !clashes.is_empty() {
        let names: Vec<String> = clashes
            .iter()
            .map(|path| path.display().to_string())
            .collect();
        return Err(about("conflict", names.join(", ")));
    }
    let (mut placed, mut replaced, mut skipped) = (Vec::new(), Vec::new(), Vec::new());
    let mut changes = Vec::new();
    let mut failure = None;
    for from in &sources {
        match place(from, &destination, moving, choice) {
            Ok(Outcome::Skipped) => skipped.push(from.clone()),
            Ok(Outcome::Placed(to)) => {
                changes.push(change(from, &to, moving));
                placed.push(json!({ "from": from, "to": to }));
            }
            Ok(Outcome::Replaced(to, trashed)) => {
                changes.extend(trashed.clone().map(|trashed| Change::Trashed {
                    original: to.clone(),
                    trashed,
                }));
                changes.push(change(from, &to, moving));
                placed.push(json!({ "from": from, "to": to }));
                replaced.push(match trashed {
                    Some(trashed) => json!({ "path": to, "trashed": trashed }),
                    None => json!({ "path": to }),
                });
            }
            Err(error) => {
                failure = Some(about_item(from, error));
                break;
            }
        }
    }
    record(if moving { "move" } else { "copy" }, &sources[0], changes);
    let done = json!({ "placed": placed, "replaced": replaced, "skipped": skipped });
    partial(done, failure)
}

fn change(from: &Path, to: &Path, moving: bool) -> Change {
    match moving {
        true => Change::Moved(from.to_path_buf(), to.to_path_buf()),
        false => Change::Created(to.to_path_buf()),
    }
}

/// Puts `from` in `folder` as Fushi's Paste does, `choice` answering a taken name.
fn place(from: &Path, folder: &Path, moving: bool, choice: &str) -> Result<Outcome, Failure> {
    let name = file_name_of(from)?;
    let is_dir = fs::symlink_metadata(from)?.is_dir();
    let target = folder.join(name);
    let here = from
        .parent()
        .is_some_and(|parent| ops::same_file(parent, folder));
    let taken = !here && target.symlink_metadata().is_ok();
    let put = |to: &Path| match moving {
        true => ops::move_item(from, to, &|_| true),
        false => ops::copy_item_counted(from, to, &|_| true),
    };
    match (moving && here, taken, choice) {
        (true, _, _) | (_, true, "skip") => Ok(Outcome::Skipped),
        (_, true, "replace") => {
            let (trashed, placing) =
                ops::replace_item(from, &target, moving, put, bk::trash::trash_item)?;
            placing.map_err(|error| match &trashed {
                Some(trashed) => Failure(format!(
                    "{error}; {} is in the Trash at {}",
                    target.display(),
                    trashed.display()
                )),
                None => error.into(),
            })?;
            Ok(Outcome::Replaced(target, trashed))
        }
        _ => Ok(Outcome::Placed(ops::create_free(
            folder,
            |n| match here {
                true => ops::renamed(&name.to_string_lossy(), is_dir, n, window::copy_stem).into(),
                false => ops::placed_name(name, is_dir, n),
            },
            put,
        )?)),
    }
}

pub fn compress(args: &Args) -> Reply {
    let paths = args.paths("paths")?;
    let folder = paths[0]
        .parent()
        .ok_or_else(|| about("protected", paths[0].display()))?;
    let (name, whole) = match args.optional_text("name") {
        Some(name) => (checked_name(name)?.to_owned(), true),
        None if paths.len() == 1 => (name_of(&paths[0])?, paths[0].is_dir()),
        None => (tr!("archive-name").to_owned(), true),
    };
    changeable(&folder.join(&name))?;
    let archive = ops::create_free(
        folder,
        |n| window::archive_name(&name, whole, n),
        |archive| crate::zip::compress(&paths, archive, &|_| true),
    )?;
    // As the window's Compress, which leaves Undo with nothing to undo.
    record(
        "compress",
        &paths[0],
        vec![Change::Created(archive.clone())],
    );
    Ok(json!({ "archive": archive }))
}

pub fn expand(args: &Args) -> Reply {
    let path = args.path("path")?;
    if !ops::expandable(&path) || !path.is_file() {
        return Err(about("not-archive", path.display()));
    }
    changeable(&path)?;
    let placed = ops::expand(&path, &|| true)?;
    Ok(json!({ "path": located(&placed) }))
}

pub fn set_tags(args: &Args) -> Reply {
    let paths = args.paths("paths")?;
    let chosen = args.texts("tags")?;
    let mode = args.optional_text("mode").unwrap_or("replace");
    if !["replace", "add", "remove"].contains(&mode) {
        return Err(about("bad-arguments", mode));
    }
    let mut items = Vec::new();
    let mut changes = Vec::new();
    let mut failure = None;
    for path in &paths {
        let before = tags::tags(path);
        let after: Vec<String> = match mode {
            "add" => before
                .iter()
                .chain(chosen.iter().filter(|tag| !before.contains(tag)))
                .cloned()
                .collect(),
            "remove" => before
                .iter()
                .filter(|tag| !chosen.contains(tag))
                .cloned()
                .collect(),
            _ => chosen.clone(),
        };
        if let Err(error) = reached(path).and_then(|_| Ok(tags::set_tags(path, &after)?)) {
            failure = Some(about_item(path, error));
            break;
        }
        items.push(json!({ "path": path, "tags": after }));
        changes.push(Change::Tagged {
            path: path.clone(),
            before,
            after,
        });
    }
    if !items.is_empty() {
        window::command(0, Command::Restyle(paths[..items.len()].to_vec()));
    }
    record("tags-edit", &paths[0], changes);
    partial(json!({ "items": items }), failure)
}

pub fn open(args: &Args) -> Reply {
    let paths = args.paths("paths")?;
    for path in &paths {
        fs::symlink_metadata(path).map_err(|error| about_item(path, error.into()))?;
    }
    let app = match args.optional_text("app") {
        Some(id) => Some(
            platform::open_with_apps(&paths[0])
                .into_iter()
                .find(|app| app.id == id)
                .ok_or_else(|| about("no-app", id))?,
        ),
        None => None,
    };
    let (folders, files): (Vec<PathBuf>, Vec<PathBuf>) = paths
        .into_iter()
        .partition(|path| path.is_dir() && app.is_none());
    if !folders.is_empty() {
        super::windows::show_folders(&folders)?;
    }
    let unopened = files.iter().find(|file| {
        app.is_none()
            && file.extension().is_none_or(|kind| kind != "desktop")
            && platform::open_with_apps(file).is_empty()
    });
    if let Some(file) = unopened {
        return Err(about("no-opener", file.display()));
    }
    if !files.is_empty() {
        let window = super::windows::some_window()?;
        window::command(window, Command::Open(files.clone(), app));
    }
    Ok(json!({ "opened": folders.iter().chain(&files).collect::<Vec<_>>() }))
}

pub fn open_with_apps(args: &Args) -> Reply {
    let path = args.path("path")?;
    fs::symlink_metadata(&path)?;
    let apps: Vec<Value> = platform::open_with_apps(&path)
        .into_iter()
        .map(|app| json!({ "id": app.id, "name": app.name, "default": app.is_default }))
        .collect();
    Ok(json!({ "apps": apps }))
}

pub fn move_to_trash(args: &Args) -> Reply {
    let paths = args.paths("paths")?;
    let (mut trashed, mut failed, mut changes) = (Vec::new(), Vec::new(), Vec::new());
    for path in &paths {
        let outcome = movable(path).and_then(|_| Ok(bk::trash::trash_item(path)?));
        match outcome {
            Ok(into) => {
                trashed.push(json!({ "original": path, "trashed": into }));
                changes.push(Change::Trashed {
                    original: path.clone(),
                    trashed: into,
                });
            }
            Err(Failure(error)) => failed.push(json!({ "path": path, "error": error })),
        }
    }
    record("move", &paths[0], changes);
    Ok(json!({ "trashed": trashed, "failed": failed }))
}

fn trashes() -> Vec<PathBuf> {
    window::all_trashes(&platform::volumes())
}

pub fn trashed_count() -> usize {
    trashes()
        .iter()
        .filter_map(|folder| fs::read_dir(folder).ok())
        .map(Iterator::count)
        .sum()
}

pub fn list_trash() -> Reply {
    let items: Vec<Value> = trashes()
        .iter()
        .filter_map(|folder| fs::read_dir(folder).ok())
        .flatten()
        .flatten()
        .map(|entry| {
            let path = entry.path();
            json!({
                "trashed": located(&path),
                "original": bk::trash::original_path(&path).as_deref().map(located),
                "is_folder": entry.file_type().is_ok_and(|kind| kind.is_dir()),
            })
        })
        .collect();
    Ok(json!({ "items": items }))
}

pub fn restore_from_trash(args: &Args) -> Reply {
    let paths = args.paths("paths")?;
    let folders = trashes();
    let (mut restored, mut failed, mut changes) = (Vec::new(), Vec::new(), Vec::new());
    for trashed in &paths {
        let outcome = (|| {
            if !folders
                .iter()
                .any(|folder| trashed.parent() == Some(folder.as_path()))
            {
                return Err(about("not-in-trash", trashed.display()));
            }
            let original = bk::trash::original_path(trashed)
                .ok_or_else(|| about("not-in-trash", trashed.display()))?;
            changeable(&original)?;
            bk::trash::put_back(trashed, &original).map_err(|error| refused(error, &original))?;
            Ok(original)
        })();
        match outcome {
            Ok(original) => {
                restored.push(json!({ "trashed": trashed, "original": located(&original) }));
                changes.push(Change::Created(original));
            }
            Err(Failure(error)) => failed.push(json!({ "path": trashed, "error": error })),
        }
    }
    record("move", &paths[0], changes);
    Ok(json!({ "restored": restored, "failed": failed }))
}

pub fn list_devices() -> Reply {
    let devices: Vec<Value> = platform::volumes()
        .into_iter()
        .map(|volume| json!({ "name": volume.name, "path": volume.path.as_deref().map(located), "ejectable": volume.ejectable }))
        .collect();
    Ok(json!({ "devices": devices }))
}

pub fn eject(args: &Args) -> Reply {
    let wanted = args.text("device")?;
    let path = super::resolve(wanted).ok();
    let volume = platform::volumes()
        .into_iter()
        .find(|volume| volume.name == wanted || (path.is_some() && volume.path == path))
        .filter(|volume| volume.ejectable)
        .ok_or_else(|| about("no-device", wanted))?;
    platform::eject(&volume, false, args.flag("only"))?;
    Ok(json!({ "ejected": volume.name }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fushi-tools-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn args(value: Value) -> Args {
        match value {
            Value::Object(map) => Args(map),
            _ => unreachable!(),
        }
    }

    #[test]
    fn text_is_utf8_without_nul_and_a_cut_character_still_counts() {
        assert!(is_text("añil".as_bytes()));
        assert!(is_text(&"añ".as_bytes()[..2]));
        assert!(!is_text(b"a\0b"));
        assert!(!is_text(&[0xff, 0xfe, 0x41]));
    }

    #[test]
    fn a_failed_write_keeps_the_old_text_and_binaries_are_refused() {
        let dir = scratch("write");
        let file = dir.join("nota.txt");
        fs::write(&file, "old").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
        replace_text(&file, "new").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "new");
        assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o640);
        assert!(!dir.join(".nota.txt.writing").exists());
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
        let failed = replace_text(&file, "lost");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        if failed.is_err() {
            assert_eq!(fs::read_to_string(&file).unwrap(), "new");
        }
        fs::set_permissions(&file, fs::Permissions::from_mode(0o440)).unwrap();
        assert!(replace_text(&file, "locked").is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "new");
        fs::write(dir.join("bin"), [0u8, 1, 2]).unwrap();
        let refused = write_text(&args(json!({ "path": dir.join("bin"), "text": "x" })));
        assert!(refused.is_err());
        assert_eq!(fs::read(dir.join("bin")).unwrap(), [0u8, 1, 2]);
        fs::write(dir.join("left"), "left").unwrap();
        let typo = write_text(&args(
            json!({ "path": dir.join("left"), "text": "x", "mode": "prepend" }),
        ));
        assert!(typo.is_err());
        assert_eq!(fs::read_to_string(dir.join("left")).unwrap(), "left");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn copy_stops_on_a_taken_name_unless_told_and_never_overwrites() {
        let dir = scratch("copy");
        fs::create_dir_all(dir.join("into")).unwrap();
        fs::write(dir.join("a.txt"), "new").unwrap();
        fs::write(dir.join("into/a.txt"), "old").unwrap();
        let call = |choice: &str| {
            transfer(
                &args(
                    json!({ "paths": [dir.join("a.txt")], "destination": dir.join("into"), "on_conflict": choice }),
                ),
                false,
            )
        };
        assert!(call("stop").is_err());
        assert_eq!(fs::read_to_string(dir.join("into/a.txt")).unwrap(), "old");
        let skipped = call("skip").unwrap();
        assert_eq!(skipped["skipped"][0], json!(dir.join("a.txt")));
        let kept = call("keep_both").unwrap();
        assert_eq!(kept["placed"][0]["to"], json!(dir.join("into/a 2.txt")));
        let page = list_folder(&args(json!({ "path": dir.join("into"), "limit": 1 }))).unwrap();
        assert_eq!(
            (&page["total"], &page["next_offset"]),
            (&json!(2), &json!(1))
        );
        assert_eq!(page["items"][0]["size"], 3);
        assert_eq!(fs::read_to_string(dir.join("into/a.txt")).unwrap(), "old");
        let into_itself = transfer(
            &args(json!({ "paths": [dir.join("into")], "destination": dir.join("into") })),
            true,
        );
        assert!(into_itself.is_err());
        assert!(dir.join("into/a.txt").exists());
        fs::write(dir.join(".profile"), "new").unwrap();
        let hidden = transfer(
            &args(json!({ "paths": [dir.join(".profile")], "destination": dir.join("into") })),
            false,
        );
        assert!(hidden.is_err());
        assert!(!dir.join("into/.profile").exists());
        let hidden = args(json!({ "paths": [dir.join(".profile")] }));
        assert!(duplicate(&hidden).is_err() && compress(&hidden).is_err());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn new_items_never_take_a_taken_name_and_names_are_checked() {
        let dir = scratch("new");
        let made = new_file(&args(
            json!({ "parent": dir, "name": "a.txt", "text": "hola" }),
        ))
        .unwrap();
        assert_eq!(made["path"], json!(dir.join("a.txt")));
        assert!(
            new_file(&args(
                json!({ "parent": dir, "name": "a.txt", "text": "x" })
            ))
            .is_err()
        );
        assert_eq!(fs::read_to_string(dir.join("a.txt")).unwrap(), "hola");
        assert!(new_folder(&args(json!({ "parent": dir, "name": "a.txt" }))).is_err());
        assert!(new_folder(&args(json!({ "parent": dir, "name": ".hidden" }))).is_err());
        assert!(
            rename(&args(
                json!({ "path": dir.join("a.txt"), "new_name": "b/c" })
            ))
            .is_err()
        );
        fs::write(dir.join("b.txt"), "b").unwrap();
        assert!(
            rename(&args(
                json!({ "path": dir.join("a.txt"), "new_name": "b.txt" })
            ))
            .is_err()
        );
        assert_eq!(fs::read_to_string(dir.join("b.txt")).unwrap(), "b");
        fs::write(dir.join("c.txt"), "ñu ok").unwrap();
        let read = read_text(&args(json!({ "path": dir.join("c.txt"), "max_bytes": 1 }))).unwrap();
        assert_eq!(
            (read["text"].as_str(), read["next_offset"].as_u64()),
            (Some("ñu "), Some(4))
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
