use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Path, PathBuf};

use bk::prelude::{Callback, State};

use crate::platform;

/// The inline name editor the views draw over item `index`; `stem` chars start selected.
pub struct Rename {
    pub index: usize,
    pub name: State<String>,
    pub stem: usize,
    /// Settings ▸ General «Suggest file names»: what the field's drop-down offers.
    pub suggestions: Vec<String>,
    pub commit: Callback<(), ()>,
    pub cancel: Callback<(), ()>,
}

/// Splits `name` where Finder keeps the extension: the last dot, unless it starts or ends the name or a space follows it; a folder keeps its whole name.
pub fn split_extension(name: &str, is_dir: bool) -> (&str, &str) {
    match name.rfind('.') {
        Some(dot) if !is_dir && dot > 0 && dot + 1 < name.len() && !name[dot..].contains(' ') => {
            name.split_at(dot)
        }
        _ => (name, ""),
    }
}

pub fn stem_len(name: &str, is_dir: bool) -> usize {
    split_extension(name, is_dir).0.chars().count()
}

/// `name` with its stem rewritten by `stem(stem, n)` and its extension kept.
pub fn renamed(name: &str, is_dir: bool, n: u32, stem: impl Fn(&str, u32) -> String) -> String {
    let (base, extension) = split_extension(name, is_dir);
    format!("{}{extension}", stem(base, n))
}

/// Finder's numbering of a taken name: "name", then "name 2", "name 3"…
pub fn numbered(stem: &str, n: u32) -> String {
    if n == 1 {
        stem.to_owned()
    } else {
        format!("{stem} {n}")
    }
}

/// The names an item called `name` tries in a folder: its own, byte for byte, as a name need not be UTF-8, then
/// Finder's numbers.
pub fn placed_name(name: &OsStr, is_dir: bool, n: u32) -> OsString {
    match n {
        1 => name.to_owned(),
        _ => renamed(&name.to_string_lossy(), is_dir, n, numbered).into(),
    }
}

/// Creates the first name `name(n)` gives that is free in `dir`, counting from 1; `create` fails with `AlreadyExists` on a taken one.
pub fn create_free<N: AsRef<Path>>(
    dir: &Path,
    name: impl Fn(u32) -> N,
    create: impl Fn(&Path) -> io::Result<()>,
) -> io::Result<PathBuf> {
    // A place with no folder of its own (Recents, a tag) gives no path, and the name alone is the working directory's.
    if dir.as_os_str().is_empty() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut n = 1;
    loop {
        let path = dir.join(name(n));
        match create(&path) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => n += 1,
            result => return result.map(|()| path),
        }
    }
}

/// Whether `folder` is `item` or lies inside it, through symlinks too.
pub fn inside(folder: &Path, item: &Path) -> bool {
    match (fs::canonicalize(folder), fs::canonicalize(item)) {
        (Ok(folder), Ok(item)) => folder.starts_with(item),
        _ => false,
    }
}

/// Whether `a` and `b` name one file or folder, links followed: a folder reached through a link or a bind mount.
pub fn same_file(a: &Path, b: &Path) -> bool {
    match (fs::metadata(a), fs::metadata(b)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

/// What a counted copy or archive ends with when its `keep_going` answers false: Stop was pressed.
#[derive(Debug)]
pub struct Stopped;

impl std::fmt::Display for Stopped {
    fn fmt(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        formatter.write_str("stopped")
    }
}

impl std::error::Error for Stopped {}

pub fn stopped() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, Stopped)
}

pub fn is_stopped(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|inner| inner.is::<Stopped>())
}

/// Copies `from` to the new path `to`: a folder with its contents, a symlink as a link; it never replaces an item.
/// Only a taken `to` fails with `AlreadyExists`, so `create_free` never loops on a clash deeper inside. It hands
/// `keep_going` the size of each file it copies; when that answers false the copy stops with `Stopped`. A copy that
/// stops or fails removes what it made of `to`, so no half item stays under the real name.
pub fn copy_item_counted(
    from: &Path,
    to: &Path,
    keep_going: &dyn Fn(u64) -> bool,
) -> io::Result<()> {
    copy_or_clean(from, to, keep_going, false)
}

/// `copy_item_counted` that keeps what it made of `to` when stopped, for a resumable copy.
pub fn copy_item_resumable(
    from: &Path,
    to: &Path,
    keep_going: &dyn Fn(u64) -> bool,
) -> io::Result<()> {
    copy_or_clean(from, to, keep_going, true)
}

fn copy_or_clean(
    from: &Path,
    to: &Path,
    keep_going: &dyn Fn(u64) -> bool,
    keep_stopped: bool,
) -> io::Result<()> {
    let taken = fs::symlink_metadata(to).is_ok();
    let copied = copy_tree(from, to, keep_going);
    if let Err(error) = &copied {
        // A `to` that was there, or that appeared before the copy made it, is someone else's item.
        let ours = !taken && error.kind() != io::ErrorKind::AlreadyExists;
        if ours && !(keep_stopped && is_stopped(error)) {
            let _ = remove_item(to);
        }
    }
    copied
}

fn copy_tree(from: &Path, to: &Path, keep_going: &dyn Fn(u64) -> bool) -> io::Result<()> {
    let metadata = fs::symlink_metadata(from)?;
    // A share keeps no modes, tags or owners, and refuses them all.
    let shared = platform::on_share(from) || platform::on_share(to);
    if metadata.is_symlink() {
        symlink(fs::read_link(from)?, to)
    } else if metadata.is_dir() {
        if inside(to.parent().ok_or(io::ErrorKind::InvalidInput)?, from) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        fs::create_dir(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_tree(&entry.path(), &to.join(entry.file_name()), keep_going).map_err(|error| {
                match error.kind() {
                    io::ErrorKind::AlreadyExists => io::Error::other(error),
                    _ => error,
                }
            })?;
        }
        if shared {
            return Ok(());
        }
        // On macOS the attributes carry Locked, after which the folder's mode can no longer change.
        fs::set_permissions(to, metadata.permissions())?;
        platform::copy_attributes(from, to)
    } else if metadata.is_file() {
        let counted = match shared {
            true => platform::copy_on_share(from, to, keep_going)?,
            false => {
                OpenOptions::new().write(true).create_new(true).open(to)?;
                let counted = copy_file(from, to, metadata.len(), keep_going)?;
                platform::copy_attributes(from, to)?;
                let times = fs::FileTimes::new()
                    .set_accessed(metadata.accessed()?)
                    .set_modified(metadata.modified()?);
                // The copy may be read-only already; the owner sets times without write access.
                fs::File::open(to)?.set_times(times)?;
                counted
            }
        };
        whole(to, metadata.len())?;
        match keep_going(metadata.len().saturating_sub(counted)) {
            true => Ok(()),
            false => Err(stopped()),
        }
    } else {
        // Sockets, FIFOs and devices are refused, so a move across devices never deletes one it did not copy.
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Fails when the copy `to` holds less than the `size` bytes of its source. A server that goes away midway reads as the
/// end of the file, with no error, and a move would then delete the only whole one.
fn whole(to: &Path, size: u64) -> io::Result<()> {
    match fs::metadata(to)?.len() < size {
        true => Err(io::ErrorKind::UnexpectedEof.into()),
        false => Ok(()),
    }
}

/// Makes the new item `to` with `make`, which writes at the path it is given. On a share that is a file of this disk,
/// copied there once whole: a file written straight to a share can be lost with no error (`platform::copy_on_share`).
pub fn make_item(to: &Path, make: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
    if !platform::on_share(to) {
        return make(to);
    }
    if to.symlink_metadata().is_ok() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    let staging = staging_folder()?;
    let staged = staging.join(to.file_name().ok_or(io::ErrorKind::InvalidInput)?);
    let made = make(&staged).and_then(|()| copy_item_counted(&staged, to, &|_| true));
    let _ = fs::remove_dir_all(&staging);
    made
}

// A new folder on this disk, only for its owner, for an item on its way to a share.
fn staging_folder() -> io::Result<PathBuf> {
    let root = platform::opened_dir();
    fs::create_dir_all(&root)?;
    create_free(
        &root,
        |n| format!("share-{}-{n}", std::process::id()),
        |path| {
            std::os::unix::fs::DirBuilderExt::mode(&mut fs::DirBuilder::new(), 0o700).create(path)
        },
    )
}

// A file this big shows its bytes as they land; smaller ones count once copied.
const WATCHED: u64 = 8 << 20;
const WATCH_EVERY: std::time::Duration = std::time::Duration::from_millis(100);

/// Copies a file, telling `keep_going` the bytes of a big one as they land so the progress window moves, as Finder's;
/// the bytes it told. Across disks a big file goes in chunks, so Stop ends it mid-file as Finder's.
fn copy_file(
    from: &Path,
    to: &Path,
    size: u64,
    keep_going: &dyn Fn(u64) -> bool,
) -> io::Result<u64> {
    if size < WATCHED {
        return fs::copy(from, to).map(|_| 0);
    }
    let source = fs::metadata(from)?;
    let folder = fs::metadata(to.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    if folder.dev() != source.dev() {
        let target = OpenOptions::new().write(true).truncate(true).open(to)?;
        let copied = copy_chunks(&mut fs::File::open(from)?, target, keep_going)?;
        fs::set_permissions(to, source.permissions())?;
        return Ok(copied);
    }
    // On one disk fs::copy may clone the file at once (APFS, Btrfs), so its size is watched instead.
    std::thread::scope(|scope| {
        let copy = scope.spawn(|| fs::copy(from, to));
        let (mut told, mut going) = (0, true);
        // shortcut: on one disk Stop takes effect when the file is done, as fs::copy cannot be cut; a disk that cannot
        // clone (ext4) would need chunks here too.
        while !copy.is_finished() {
            std::thread::sleep(WATCH_EVERY);
            let landed = fs::metadata(to).map_or(told, |metadata| metadata.len().min(size));
            if going && landed > told {
                going = keep_going(landed - told);
                told = landed;
            }
        }
        copy.join()
            .unwrap_or_else(|_| Err(io::Error::other("copy thread panicked")))?;
        Ok(told)
    })
}

const CHUNK: usize = 8 << 20;

/// Copies `from` into `to` a chunk at a time, telling `keep_going` each chunk; the bytes copied, or Stop.
fn copy_chunks(
    from: &mut impl io::Read,
    mut to: impl io::Write,
    keep_going: &dyn Fn(u64) -> bool,
) -> io::Result<u64> {
    let mut buffer = vec![0; CHUNK];
    let mut copied = 0;
    loop {
        let read = match from.read(&mut buffer) {
            Ok(0) => return Ok(copied),
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        to.write_all(&buffer[..read])?;
        copied += read as u64;
        if !keep_going(read as u64) {
            return Err(stopped());
        }
    }
}

/// Gives the copy `to`, and all it holds, the owner and group of `from`, as Finder's Duplicate and Paste Exactly; where
/// the system refuses the owner (only root may give a file away) the group is kept if the user belongs to it.
// shortcut: Finder asks for an administrator to keep another owner; ask polkit (pkexec chown) when that matters.
pub fn keep_owner(from: &Path, to: &Path) -> io::Result<()> {
    let source = fs::symlink_metadata(from)?;
    let owned = std::os::unix::fs::lchown(to, Some(source.uid()), Some(source.gid()));
    if owned.is_err() {
        let _ = std::os::unix::fs::lchown(to, None, Some(source.gid()));
    }
    if source.is_dir() {
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            keep_owner(&entry.path(), &to.join(entry.file_name()))?;
        }
    }
    Ok(())
}

/// What a Finder merge of folder `from` into folder `into` copies: the items `into` lacks, looking inside the folders
/// both hold; `None` when a file both hold differs in size or date, where Finder offers only Stop or Replace
/// (https://support.apple.com/guide/mac-help/organize-files-with-folders-mh26885/mac).
pub fn merge_plan(from: &Path, into: &Path) -> Option<Vec<(PathBuf, PathBuf)>> {
    let mut plan = Vec::new();
    for entry in fs::read_dir(from).ok()? {
        let entry = entry.ok()?;
        let (source, target) = (entry.path(), into.join(entry.file_name()));
        let theirs = fs::symlink_metadata(&source).ok()?;
        match fs::symlink_metadata(&target) {
            Err(_) => plan.push((source, target)),
            Ok(ours) if ours.is_dir() && theirs.is_dir() && !ours.is_symlink() => {
                plan.extend(merge_plan(&source, &target)?)
            }
            Ok(ours)
                if ours.is_dir() == theirs.is_dir()
                    && ours.len() == theirs.len()
                    && ours.modified().ok() == theirs.modified().ok() => {}
            Ok(_) => return None,
        }
    }
    Some(plan)
}

/// The archive suffixes opening expands: ZIP in-process, tar ones through the system `tar`, which both platforms
/// ship and which reads each compression by itself.
const ARCHIVES: [&str; 8] = [
    ".zip", ".tar", ".tar.gz", ".tgz", ".tar.bz2", ".tbz2", ".tar.xz", ".txz",
];

/// Whether opening `path` expands it, by its name.
pub fn expandable(path: &Path) -> bool {
    archive_stem(path).is_some()
}

/// The archive's name without its archive suffix, the double one too: «fotos» for «fotos.tar.gz».
fn archive_stem(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_string_lossy().into_owned();
    let lower = name.to_lowercase();
    ARCHIVES
        .iter()
        .filter(|suffix| lower.ends_with(*suffix) && lower.len() > suffix.len())
        .max_by_key(|suffix| suffix.len())
        .map(|suffix| name[..name.len() - suffix.len()].to_owned())
}

/// Expands the archive `archive` beside itself as Finder's Archive Utility does: its one top item under a free name,
/// or a folder named after the archive for several or for one hidden item. A failure, or `keep_going` answering false, leaves nothing but the
/// archive.
pub fn expand(archive: &Path, keep_going: &dyn Fn() -> bool) -> io::Result<PathBuf> {
    let folder = archive.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let stem = archive_stem(archive).ok_or(io::ErrorKind::InvalidInput)?;
    let staging = match platform::on_share(folder) {
        true => staging_folder()?,
        false => create_free(
            folder,
            |n| numbered(&format!(".{stem} expanding"), n),
            |path| fs::create_dir(path),
        )?,
    };
    let zipped = archive
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"));
    let extracted = match zipped {
        true => crate::zip::extract(archive, &staging, keep_going),
        false => untar(archive, &staging, keep_going),
    };
    let placed = extracted.and_then(|()| place_expanded(&staging, folder, &stem));
    if placed.is_err() {
        // Only the staging folder this call made, with what it extracted.
        let _ = fs::remove_dir_all(&staging);
    }
    placed
}

// GNU tar and bsdtar both refuse members that climb out with `..` or start at `/` unless told otherwise.
fn untar(archive: &Path, staging: &Path, keep_going: &dyn Fn() -> bool) -> io::Result<()> {
    let mut child = std::process::Command::new("tar")
        .arg("-xf")
        .arg(archive)
        .arg("--no-same-owner")
        .arg("-C")
        .arg(staging)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    // On its own thread, so a chatty stderr never fills its pipe while this one waits for tar.
    let errors = child.stderr.take().map(|mut stderr| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = io::Read::read_to_end(&mut stderr, &mut bytes);
            bytes
        })
    });
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if !keep_going() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(stopped());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    match status.success() {
        true => Ok(()),
        false => Err(io::Error::other(
            errors
                .and_then(|thread| thread.join().ok())
                .map(|bytes| String::from_utf8_lossy(&bytes).trim().to_owned())
                .unwrap_or_default(),
        )),
    }
}

fn place_expanded(staging: &Path, folder: &Path, stem: &str) -> io::Result<PathBuf> {
    let top: Vec<PathBuf> = fs::read_dir(staging)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<io::Result<_>>()?;
    let hidden = |path: &PathBuf| {
        path.file_name()
            .is_some_and(|name| name.as_encoded_bytes().starts_with(b"."))
    };
    match top.as_slice() {
        // A lone hidden item would land unseen beside the archive, where a `.profile` runs code: it gets the folder.
        [only] if !hidden(only) => {
            let name = only.file_name().ok_or(io::ErrorKind::InvalidInput)?;
            let is_dir = fs::symlink_metadata(only)?.is_dir();
            let placed = create_free(
                folder,
                |n| placed_name(name, is_dir, n),
                |to| move_item(only, to, &|_| true),
            )?;
            let _ = fs::remove_dir(staging);
            Ok(placed)
        }
        _ => create_free(
            folder,
            |n| numbered(stem, n),
            |to| move_item(staging, to, &|_| true),
        ),
    }
}

/// Removes `path` and all it holds, asking `keep_going` before each entry, so Stop ends a large folder midway; a stop
/// is `Interrupted`.
pub fn remove_item_until(path: &Path, keep_going: &dyn Fn() -> bool) -> io::Result<()> {
    if !keep_going() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    absolute(path)?;
    if is_mount_point(path) {
        return Err(io::ErrorKind::ResourceBusy.into());
    }
    if fs::symlink_metadata(path)?.is_dir() {
        for entry in fs::read_dir(path)? {
            remove_item_until(&entry?.path(), keep_going)?;
        }
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    }
}

/// Whether `path` is the root of a mounted file system (`/`, a disk, a share or cloud account): deleting or trashing it
/// would empty the whole volume, so the desktop's and Computer's disk items are never removed.
pub fn is_mount_point(path: &Path) -> bool {
    if platform::is_share(path) || platform::is_account_drive(path) {
        return true;
    }
    match (fs::symlink_metadata(path), path.parent()) {
        (Ok(item), Some(parent)) => {
            item.is_dir() && fs::metadata(parent).is_ok_and(|parent| parent.dev() != item.dev())
        }
        (Ok(_), None) => true,
        _ => false,
    }
}

/// `remove_item_until` to the end: a disk mounted inside is never emptied.
pub fn remove_item(path: &Path) -> io::Result<()> {
    remove_item_until(path, &|| true)
}

// A relative path is never a listed file: an iOS device's `afc://` item would resolve against the working folder.
fn absolute(path: &Path) -> io::Result<()> {
    match path.is_absolute() {
        true => Ok(()),
        false => Err(io::ErrorKind::InvalidInput.into()),
    }
}

/// Points the symbolic link `link` at `target`, replacing it in one rename so the link never goes missing.
pub fn relink(link: &Path, target: &Path) -> io::Result<()> {
    let name = link.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let staged = link.with_file_name(format!(".{}.relink", name.to_string_lossy()));
    std::os::unix::fs::symlink(target, &staged)?;
    fs::rename(&staged, link).inspect_err(|_| {
        let _ = fs::remove_file(&staged);
    })
}

/// Moves `from` to the new path `to`; across devices it copies, telling `keep_going` as `copy_item_counted` does,
/// then deletes from `from` only what the copy holds.
pub fn move_item(from: &Path, to: &Path, keep_going: &dyn Fn(u64) -> bool) -> io::Result<()> {
    match rename_item(from, to) {
        Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
            copy_item_counted(from, to, keep_going)?;
            // The copy is on the destination's disk before the source goes: a disk pulled mid-writeback would lose both.
            platform::sync_file_system(to.parent().unwrap_or(to))?;
            remove_moved(from, to)
        }
        result => result,
    }
}

// A file made in `from` during the copy, or a disk mounted inside it, is not in `to`: it stays, and so does its folder.
fn remove_moved(from: &Path, to: &Path) -> io::Result<()> {
    if is_mount_point(from) {
        return Err(io::ErrorKind::ResourceBusy.into());
    }
    if !fs::symlink_metadata(to)?.is_dir() {
        return fs::remove_file(from);
    }
    for entry in fs::read_dir(to)? {
        let name = entry?.file_name();
        remove_moved(&from.join(&name), &to.join(&name))?;
    }
    fs::remove_dir(from)
}

/// Puts `from` in place of the taken `target` with `put` (a copy or a move), as Finder's Replace: the item lands on a
/// free staged name first, and only a complete one sends `target` to the Trash with `trash` and takes its name, so a
/// full disk or a failed copy leaves the original where it was. When the Trash or the last rename fails, a moved item
/// goes back to `from` and a copy is dropped. It refuses a `target` that is `from`, or holds it, reached any way. The
/// Ok holds where `trash` put `target`, and the final rename's outcome: once `target` is trashed, a name another item
/// took meanwhile is a clash, not an overwrite. A share has no Trash: `target` is deleted there, as Finder does on a
/// server, once the new item has its name.
pub fn replace_item(
    from: &Path,
    target: &Path,
    moving: bool,
    put: impl Fn(&Path) -> io::Result<()>,
    trash: impl Fn(&Path) -> io::Result<PathBuf>,
) -> io::Result<(Option<PathBuf>, io::Result<()>)> {
    if from.starts_with(target) || same_file(from, target) || inside(from, target) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let staged = staged_name(target, "placing")?;
    // A move that copied and then could not clear its source leaves the whole copy here, hidden: the error names it.
    put(&staged).map_err(|error| match staged.symlink_metadata() {
        Ok(_) => io::Error::new(error.kind(), format!("{error}: {}", staged.display())),
        Err(_) => error,
    })?;
    let undo = |error: io::Error| {
        let back = match moving {
            true => move_item(&staged, from, &|_| true),
            false => remove_item(&staged),
        };
        match back {
            Ok(()) => error,
            Err(_) => io::Error::new(error.kind(), format!("{error}: {}", staged.display())),
        }
    };
    // A move only renamed `staged` or synced its copy; a copy too must be on the disk before the original leaves.
    if !moving {
        platform::sync_file_system(target.parent().unwrap_or(target)).map_err(undo)?;
    }
    if platform::on_share(target) {
        let aside = staged_name(target, "replaced")?;
        platform::rename_new(target, &aside).map_err(undo)?;
        if let Err(error) = platform::rename_new(&staged, target) {
            let _ = platform::rename_new(&aside, target);
            return Err(undo(error));
        }
        return Ok((None, remove_item(&aside)));
    }
    let trashed = trash(target).map_err(undo)?;
    let placed = platform::rename_new(&staged, target).map_err(undo);
    Ok((Some(trashed), placed))
}

/// A free hidden name beside `target` for an item that takes its place once whole: `.name.suffix`, then
/// `.name.suffix-2` and on, so a leftover of an earlier attempt, which may hold the user's only copy, is never reused.
pub fn staged_name(target: &Path, suffix: &str) -> io::Result<PathBuf> {
    let name = target.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    (1..)
        .map(|n| {
            let tail = if n == 1 {
                String::new()
            } else {
                format!("-{n}")
            };
            target.with_file_name(format!(".{}.{suffix}{tail}", name.to_string_lossy()))
        })
        .find(|staged| staged.symlink_metadata().is_err())
        .ok_or_else(|| io::ErrorKind::AlreadyExists.into())
}

/// Renames `from` to `to` in place; only a change of case of the same item may reuse its taken name.
pub fn rename_item(from: &Path, to: &Path) -> io::Result<()> {
    absolute(from)?;
    let same = |a: &fs::Metadata, b: &fs::Metadata| a.dev() == b.dev() && a.ino() == b.ino();
    match (fs::symlink_metadata(from), fs::symlink_metadata(to)) {
        (Ok(source), Ok(target)) if same(&source, &target) => fs::rename(from, to),
        _ => platform::rename_new(from, to),
    }
}

/// Why Finder refuses a typed name before it touches the disk.
#[derive(Debug, PartialEq)]
pub enum Refusal {
    Dot,
    Unusable,
}

pub fn refusal(name: &str) -> Option<Refusal> {
    if name.starts_with('.') {
        Some(Refusal::Dot)
    } else if name.contains(platform::FORBIDDEN_IN_NAMES) {
        Some(Refusal::Unusable)
    } else {
        None
    }
}

/// One file system change an undo step reverts.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    Created(PathBuf),
    Moved(PathBuf, PathBuf),
    Trashed {
        original: PathBuf,
        trashed: PathBuf,
    },
    /// A picture turned a quarter turn, clockwise or not.
    Rotated {
        path: PathBuf,
        clockwise: bool,
    },
    /// An item's tags went from `before` to `after`.
    Tagged {
        path: PathBuf,
        before: Vec<String>,
        after: Vec<String>,
    },
}

impl Change {
    /// Reverts the change on disk and returns the change that redoes it; created items go to the Trash. A move back
    /// across disks copies, and tells `keep_going` as `move_item` does.
    fn revert(&self, keep_going: &dyn Fn(u64) -> bool) -> io::Result<Change> {
        Ok(match self {
            Change::Created(path) => Change::Trashed {
                original: path.clone(),
                trashed: bk::trash::trash_item(path)?,
            },
            Change::Trashed { original, trashed } => {
                bk::trash::put_back(trashed, original)?;
                Change::Created(original.clone())
            }
            Change::Moved(from, to) => {
                move_item(to, from, keep_going)?;
                Change::Moved(to.clone(), from.clone())
            }
            Change::Rotated { path, clockwise } => {
                crate::rotate::rotate(path, !clockwise)?;
                Change::Rotated {
                    path: path.clone(),
                    clockwise: !clockwise,
                }
            }
            Change::Tagged {
                path,
                before,
                after,
            } => {
                crate::tags::set_tags(path, before)?;
                crate::icons::restyle(std::slice::from_ref(path));
                Change::Tagged {
                    path: path.clone(),
                    before: after.clone(),
                    after: before.clone(),
                }
            }
        })
    }

    pub fn path(&self) -> &Path {
        match self {
            Change::Created(path)
            | Change::Moved(_, path)
            | Change::Rotated { path, .. }
            | Change::Tagged { path, .. } => path,
            Change::Trashed { trashed, .. } => trashed,
        }
    }
}

/// An undoable operation: `action` names it in the Edit menu, with its first item's name and its count.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Step {
    pub action: &'static str,
    pub name: String,
    pub count: usize,
    pub changes: Vec<Change>,
}

impl Step {
    /// Reverts the changes in reverse order: the step that redoes what was reverted and, if a change fails, the step still to revert with the error.
    pub fn revert(&self, keep_going: &dyn Fn(u64) -> bool) -> (Step, Option<(Step, io::Error)>) {
        let mut inverse = Vec::new();
        for (index, change) in self.changes.iter().enumerate().rev() {
            match change.revert(keep_going) {
                Ok(done) => inverse.push(done),
                Err(error) => {
                    let left = self.with(self.changes[..=index].to_vec());
                    return (self.with(inverse), Some((left, error)));
                }
            }
        }
        (self.with(inverse), None)
    }

    fn with(&self, changes: Vec<Change>) -> Step {
        Step {
            changes,
            ..self.clone()
        }
    }

    /// The items a revert copies whole, as they moved from another disk.
    pub fn moved_across_disks(&self) -> Vec<PathBuf> {
        let device = |path: &Path| fs::symlink_metadata(path).ok().map(|found| found.dev());
        self.changes
            .iter()
            .filter_map(|change| match change {
                Change::Moved(from, to) if device(from.parent()?)? != device(to)? => {
                    Some(to.clone())
                }
                _ => None,
            })
            .collect()
    }

    pub fn trashes(&self) -> bool {
        self.changes
            .iter()
            .any(|change| matches!(change, Change::Trashed { .. }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_volume_root_is_never_removed() {
        assert!(is_mount_point(Path::new("/")));
        assert!(remove_item(Path::new("/")).is_err());
        let dir = scratch("mount");
        assert!(!is_mount_point(&dir));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_copy_cut_short_is_no_copy() {
        let dir = scratch("whole");
        fs::write(dir.join("copy"), "half").unwrap();
        assert!(whole(&dir.join("copy"), 4).is_ok());
        let cut = whole(&dir.join("copy"), 8).unwrap_err();
        assert_eq!(cut.kind(), io::ErrorKind::UnexpectedEof);
        fs::remove_dir_all(dir).unwrap();
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fushi-ops-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_copy_that_fails_midway_leaves_nothing_and_never_removes_a_taken_name() {
        let dir = scratch("midway");
        let from = dir.join("from");
        fs::create_dir(&from).unwrap();
        fs::write(from.join("a"), "a").unwrap();
        // A socket is refused, so the folder's copy fails after it began.
        std::os::unix::net::UnixListener::bind(from.join("s")).unwrap();
        for copy in [copy_item_counted, copy_item_resumable] {
            let failed = copy(&from, &dir.join("to"), &|_| true).unwrap_err();
            assert_eq!(failed.kind(), io::ErrorKind::Unsupported);
            assert!(!dir.join("to").exists());
        }
        fs::write(dir.join("taken"), "keep").unwrap();
        for source in [from.as_path(), &dir.join("missing")] {
            assert!(copy_item_counted(source, &dir.join("taken"), &|_| true).is_err());
            assert_eq!(fs::read_to_string(dir.join("taken")).unwrap(), "keep");
        }
        fs::create_dir(dir.join("big")).unwrap();
        fs::write(dir.join("big/a"), "a").unwrap();
        let stop = |_: u64| false;
        assert!(is_stopped(
            &copy_item_resumable(&dir.join("big"), &dir.join("kept"), &stop).unwrap_err()
        ));
        assert!(dir.join("kept").is_dir());
        assert!(copy_item_counted(&dir.join("big"), &dir.join("gone"), &stop).is_err());
        assert!(!dir.join("gone").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn split_extension_keeps_finder_extensions_only() {
        assert_eq!(split_extension("nota.txt", false), ("nota", ".txt"));
        assert_eq!(
            split_extension("v1.2 informe.pdf", false),
            ("v1.2 informe", ".pdf")
        );
        assert_eq!(split_extension("mi.carpeta", true), ("mi.carpeta", ""));
        assert_eq!(split_extension(".oculto", false), (".oculto", ""));
        assert_eq!(split_extension("final.", false), ("final.", ""));
        assert_eq!(split_extension("a.b c", false), ("a.b c", ""));
        assert_eq!(stem_len("canción.mp3", false), 7);
    }

    #[test]
    fn renamed_numbers_before_the_extension() {
        let copy = |stem: &str, n: u32| numbered(&format!("Copia de {stem}"), n);
        assert_eq!(renamed("nota.txt", false, 1, copy), "Copia de nota.txt");
        assert_eq!(renamed("nota.txt", false, 2, copy), "Copia de nota 2.txt");
        assert_eq!(
            renamed("carpeta sin título", true, 3, numbered),
            "carpeta sin título 3"
        );
    }

    #[test]
    fn create_free_takes_the_first_free_name_and_never_replaces() {
        let dir = scratch("free");
        fs::create_dir(dir.join("carpeta sin título")).unwrap();
        fs::write(dir.join("carpeta sin título 3"), "keep").unwrap();
        let name = |n| renamed("carpeta sin título", true, n, numbered);
        let first = create_free(&dir, name, |path| fs::create_dir(path)).unwrap();
        let second = create_free(&dir, name, |path| fs::create_dir(path)).unwrap();
        assert_eq!(first, dir.join("carpeta sin título 2"));
        assert_eq!(second, dir.join("carpeta sin título 4"));
        assert_eq!(
            fs::read_to_string(dir.join("carpeta sin título 3")).unwrap(),
            "keep"
        );
        assert!(create_free(Path::new(""), name, |_| Ok(())).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn copy_item_copies_trees_links_and_refuses_itself() {
        let dir = scratch("copy");
        let source = dir.join("src");
        fs::create_dir_all(source.join("inner")).unwrap();
        fs::write(source.join("inner/a.txt"), "a").unwrap();
        symlink("inner/a.txt", source.join("link")).unwrap();
        copy_item_counted(&source, &dir.join("dst"), &|_| true).unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("dst/inner/a.txt")).unwrap(),
            "a"
        );
        assert_eq!(
            fs::read_link(dir.join("dst/link")).unwrap(),
            Path::new("inner/a.txt")
        );
        assert!(copy_item_counted(&source, &source.join("inner/again"), &|_| true).is_err());
        symlink(&source, dir.join("alias")).unwrap();
        assert!(copy_item_counted(&source, &dir.join("alias/again"), &|_| true).is_err());
        fs::set_permissions(
            source.join("inner/a.txt"),
            fs::Permissions::from_mode(0o444),
        )
        .unwrap();
        copy_item_counted(&source.join("inner"), &dir.join("read-only"), &|_| true).unwrap();
        fs::write(dir.join("taken"), "keep").unwrap();
        assert!(
            copy_item_counted(&source.join("inner/a.txt"), &dir.join("taken"), &|_| true).is_err()
        );
        assert_eq!(fs::read_to_string(dir.join("taken")).unwrap(), "keep");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rename_item_refuses_a_taken_name_but_allows_a_case_change() {
        let dir = scratch("rename");
        fs::write(dir.join("a"), "a").unwrap();
        fs::write(dir.join("b"), "b").unwrap();
        let taken = rename_item(&dir.join("a"), &dir.join("b")).unwrap_err();
        assert_eq!(taken.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(dir.join("b")).unwrap(), "b");
        rename_item(&dir.join("a"), &dir.join("A")).unwrap();
        assert_eq!(fs::read_to_string(dir.join("A")).unwrap(), "a");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_tag_change_reverts_to_the_tags_before_and_back() {
        let file = std::env::temp_dir().join(format!("fushi-tagged-{}", std::process::id()));
        fs::write(&file, "x").unwrap();
        let (before, after) = (
            vec!["Rojo".to_owned()],
            vec!["Rojo".to_owned(), "Azul".to_owned()],
        );
        crate::tags::set_tags(&file, &after).unwrap();
        let change = Change::Tagged {
            path: file.clone(),
            before: before.clone(),
            after: after.clone(),
        };
        let redo = change.revert(&|_| true).unwrap();
        assert_eq!(crate::tags::tags(&file), before);
        redo.revert(&|_| true).unwrap();
        assert_eq!(crate::tags::tags(&file), after);
        fs::remove_file(file).unwrap();
    }

    #[test]
    fn a_copy_keeps_the_tags_of_its_folder_and_of_a_read_only_file() {
        let dir = scratch("copy-tags");
        let (folder, file) = (dir.join("a"), dir.join("a/f"));
        fs::create_dir(&folder).unwrap();
        fs::write(&file, "x").unwrap();
        let tags = vec!["Rojo".to_owned()];
        for path in [&folder, &file] {
            crate::tags::set_tags(path, &tags).unwrap();
        }
        fs::set_permissions(&file, fs::Permissions::from_mode(0o444)).unwrap();
        copy_item_counted(&folder, &dir.join("b"), &|_| true).unwrap();
        assert_eq!(crate::tags::tags(&dir.join("b")), tags);
        assert_eq!(crate::tags::tags(&dir.join("b/f")), tags);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_locked_folder_copies_and_its_copy_stays_removable() {
        let dir = scratch("copy-locked");
        let folder = dir.join("a");
        fs::create_dir(&folder).unwrap();
        let lockable = platform::set_locked(&folder, true).is_ok();
        copy_item_counted(&folder, &dir.join("b"), &|_| true).unwrap();
        if lockable {
            assert_eq!(platform::locked(&dir.join("b")), Some(true));
            platform::set_locked(&folder, false).unwrap();
            platform::set_locked(&dir.join("b"), false).unwrap();
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn relink_points_a_broken_link_at_the_new_target() {
        let dir = std::env::temp_dir().join(format!("fushi-relink-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("new"), "n").unwrap();
        std::os::unix::fs::symlink(dir.join("gone"), dir.join("alias")).unwrap();
        relink(&dir.join("alias"), &dir.join("new")).unwrap();
        assert_eq!(fs::read_link(dir.join("alias")).unwrap(), dir.join("new"));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn remove_item_until_stops_inside_a_folder() {
        let dir = std::env::temp_dir().join(format!("fushi-remove-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        (0..10).for_each(|n| fs::write(dir.join(n.to_string()), "x").unwrap());
        let asked = std::cell::Cell::new(0);
        let stopped = remove_item_until(&dir, &|| {
            asked.set(asked.get() + 1);
            asked.get() <= 4
        });
        assert_eq!(stopped.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 7);
        remove_item_until(&dir, &|| true).unwrap();
        assert!(!dir.exists());
    }

    #[test]
    fn copy_tree_keeps_the_partial_item_when_stopped() {
        let dir = std::env::temp_dir().join(format!("fushi-partial-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("from")).unwrap();
        fs::write(dir.join("from/a"), "a").unwrap();
        let copied = copy_tree(&dir.join("from"), &dir.join("to"), &|_| false);
        assert!(copied.is_err_and(|error| is_stopped(&error)));
        assert!(dir.join("to").is_dir());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn keep_owner_walks_a_copied_folder() {
        let dir = std::env::temp_dir().join(format!("fushi-exact-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("from/inner")).unwrap();
        fs::write(dir.join("from/inner/a"), "a").unwrap();
        copy_item_counted(&dir.join("from"), &dir.join("to"), &|_| true).unwrap();
        keep_owner(&dir.join("from"), &dir.join("to")).unwrap();
        let (from, to) = (
            fs::metadata(dir.join("from/inner/a")).unwrap(),
            fs::metadata(dir.join("to/inner/a")).unwrap(),
        );
        assert_eq!((from.uid(), from.gid()), (to.uid(), to.gid()));
        assert_eq!(from.permissions(), to.permissions());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn refusal_matches_finder_rules() {
        assert_eq!(refusal(".env"), Some(Refusal::Dot));
        assert_eq!(refusal("a/b"), Some(Refusal::Unusable));
        // A colon is refused where the platform refuses it (macOS, as Finder), and is a plain character on Linux.
        assert_eq!(
            refusal("fx:dos.txt").is_some(),
            platform::FORBIDDEN_IN_NAMES.contains(&':')
        );
        assert_eq!(refusal("nota.txt"), None);
    }

    #[test]
    fn a_move_across_devices_removes_only_what_it_copied() {
        let dir = scratch("moved");
        fs::create_dir_all(dir.join("from/sub")).unwrap();
        fs::write(dir.join("from/sub/a"), "a").unwrap();
        copy_item_counted(&dir.join("from"), &dir.join("to"), &|_| true).unwrap();
        fs::write(dir.join("from/sub/new"), "made during the copy").unwrap();
        assert!(remove_moved(&dir.join("from"), &dir.join("to")).is_err());
        assert!(dir.join("from/sub/new").exists());
        assert!(!dir.join("from/sub/a").exists());
        assert!(dir.join("to/sub/a").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_moved_step_reverts_and_redoes() {
        let dir = scratch("undo");
        fs::write(dir.join("a"), "a").unwrap();
        fs::create_dir(dir.join("box")).unwrap();
        move_item(&dir.join("a"), &dir.join("box/a"), &|_| true).unwrap();
        let step = Step {
            action: "move",
            name: "a".into(),
            count: 1,
            changes: vec![Change::Moved(dir.join("a"), dir.join("box/a"))],
        };
        let (redo, failed) = step.revert(&|_| true);
        assert!(failed.is_none() && dir.join("a").exists() && !dir.join("box/a").exists());
        assert!(redo.revert(&|_| true).1.is_none());
        assert!(!dir.join("a").exists() && dir.join("box/a").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_revert_keeps_what_is_left_to_undo() {
        let dir = scratch("partial");
        fs::write(dir.join("b"), "b").unwrap();
        let step = Step {
            action: "move",
            name: "a".into(),
            count: 2,
            changes: vec![
                Change::Moved(dir.join("gone"), dir.join("missing")),
                Change::Moved(dir.join("a"), dir.join("b")),
            ],
        };
        let (redo, failed) = step.revert(&|_| true);
        assert_eq!(
            redo.changes,
            vec![Change::Moved(dir.join("b"), dir.join("a"))]
        );
        let (left, _) = failed.unwrap();
        assert_eq!(left.changes, step.changes[..1]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn merge_plan_copies_what_is_missing_and_refuses_different_files() {
        let dir = scratch("merge");
        fs::create_dir_all(dir.join("from/sub")).unwrap();
        fs::create_dir_all(dir.join("into/sub")).unwrap();
        fs::write(dir.join("from/sub/new.txt"), "n").unwrap();
        fs::write(dir.join("from/same.txt"), "s").unwrap();
        copy_item_counted(
            &dir.join("from/same.txt"),
            &dir.join("into/same.txt"),
            &|_| true,
        )
        .unwrap();
        assert_eq!(
            merge_plan(&dir.join("from"), &dir.join("into")).unwrap(),
            vec![(dir.join("from/sub/new.txt"), dir.join("into/sub/new.txt"))]
        );
        fs::write(dir.join("into/same.txt"), "changed").unwrap();
        assert_eq!(merge_plan(&dir.join("from"), &dir.join("into")), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_tar_archive_expands_beside_itself_without_its_suffixes() {
        let dir = std::env::temp_dir().join(format!("fushi-untar-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src/fotos")).unwrap();
        fs::write(dir.join("src/fotos/a.txt"), "a").unwrap();
        let archive = dir.join("fotos.tar.gz");
        let made = std::process::Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(dir.join("src"))
            .arg("fotos")
            .status()
            .unwrap();
        assert!(made.success());
        fs::remove_dir_all(dir.join("src")).unwrap();
        assert!(
            expandable(&archive)
                && expandable(Path::new("x.TGZ"))
                && !expandable(Path::new(".tar"))
        );
        assert_eq!(
            archive_stem(Path::new("a.b.tar.xz")).as_deref(),
            Some("a.b")
        );
        let placed = expand(&archive, &|| true).unwrap();
        assert_eq!(placed, dir.join("fotos"));
        assert_eq!(fs::read_to_string(dir.join("fotos/a.txt")).unwrap(), "a");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn expand_places_one_item_or_a_folder_under_free_names() {
        let dir = scratch("expand");
        fs::write(dir.join("nota.txt"), "n").unwrap();
        fs::write(dir.join("otra.txt"), "o").unwrap();
        crate::zip::compress(&[dir.join("nota.txt")], &dir.join("nota.txt.zip"), &|_| {
            true
        })
        .unwrap();
        crate::zip::compress(
            &[dir.join("nota.txt"), dir.join("otra.txt")],
            &dir.join("Archivo.zip"),
            &|_| true,
        )
        .unwrap();
        assert_eq!(
            expand(&dir.join("nota.txt.zip"), &|| true).unwrap(),
            dir.join("nota 2.txt")
        );
        assert_eq!(
            expand(&dir.join("Archivo.zip"), &|| true).unwrap(),
            dir.join("Archivo")
        );
        assert_eq!(
            fs::read_to_string(dir.join("Archivo/otra.txt")).unwrap(),
            "o"
        );
        fs::create_dir(dir.join("de")).unwrap();
        fs::write(dir.join("de/.profile"), "p").unwrap();
        crate::zip::compress(&[dir.join("de/.profile")], &dir.join("Oculto.zip"), &|_| {
            true
        })
        .unwrap();
        assert_eq!(
            expand(&dir.join("Oculto.zip"), &|| true).unwrap(),
            dir.join("Oculto")
        );
        assert!(dir.join("Oculto/.profile").exists());
        let names: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert!(
            !names
                .iter()
                .any(|name| name.to_string_lossy().starts_with('.'))
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_case_only_rename_undoes() {
        let dir = scratch("case");
        fs::write(dir.join("a"), "a").unwrap();
        rename_item(&dir.join("a"), &dir.join("A")).unwrap();
        move_item(&dir.join("A"), &dir.join("a"), &|_| true).unwrap();
        assert_eq!(fs::read_to_string(dir.join("a")).unwrap(), "a");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn replace_keeps_the_original_until_the_new_item_is_whole() {
        let dir = scratch("replace");
        fs::create_dir_all(dir.join("trash")).unwrap();
        let bin = dir.join("trash");
        let trash = |path: &Path| {
            let to = bin.join(path.file_name().unwrap());
            fs::rename(path, &to).map(|()| to)
        };
        let target = dir.join("item");
        fs::write(&target, "old").unwrap();
        fs::create_dir(dir.join("broken")).unwrap();
        std::os::unix::net::UnixListener::bind(dir.join("broken/s")).unwrap();
        let copy = |from: PathBuf| move |to: &Path| copy_item_counted(&from, to, &|_| true);
        assert!(
            replace_item(
                &dir.join("broken"),
                &target,
                false,
                copy(dir.join("broken")),
                trash
            )
            .is_err()
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), "old");
        assert!(!dir.join(".item.placing").exists());
        let refused = |_: &Path| Err(io::ErrorKind::PermissionDenied.into());
        fs::write(dir.join("new"), "new").unwrap();
        assert!(
            replace_item(
                &dir.join("new"),
                &target,
                false,
                copy(dir.join("new")),
                refused
            )
            .is_err()
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), "old");
        assert!(!dir.join(".item.placing").exists());
        let (trashed, placed) = replace_item(
            &dir.join("new"),
            &target,
            false,
            copy(dir.join("new")),
            trash,
        )
        .unwrap();
        placed.unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "new");
        assert_eq!(fs::read_to_string(trashed.unwrap()).unwrap(), "old");
        assert!(dir.join("new").exists());
        fs::write(dir.join("moved"), "moved").unwrap();
        let moving = |to: &Path| move_item(&dir.join("moved"), to, &|_| true);
        let (_, placed) = replace_item(&dir.join("moved"), &target, true, moving, trash).unwrap();
        placed.unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "moved");
        assert!(!dir.join("moved").exists());
        fs::write(dir.join(".item.placing"), "left").unwrap();
        fs::write(dir.join("kept"), "kept").unwrap();
        let moving = |to: &Path| move_item(&dir.join("kept"), to, &|_| true);
        assert!(replace_item(&dir.join("kept"), &target, true, moving, refused).is_err());
        assert_eq!(fs::read_to_string(dir.join("kept")).unwrap(), "kept");
        assert_eq!(fs::read_to_string(&target).unwrap(), "moved");
        assert_eq!(
            fs::read_to_string(dir.join(".item.placing")).unwrap(),
            "left"
        );
        assert!(!dir.join(".item.placing-2").exists());
        let stuck = |to: &Path| -> io::Result<()> {
            fs::write(to, "whole")?;
            Err(io::ErrorKind::PermissionDenied.into())
        };
        let failed = replace_item(&dir.join("kept"), &target, true, stuck, trash).unwrap_err();
        assert!(failed.to_string().contains(".item.placing-2"));
        assert!(dir.join(".item.placing-2").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_move_across_disks_that_fails_keeps_the_source_whole() {
        let dir = scratch("across");
        let other = Path::new("/dev/shm").join(format!("fushi-across-{}", std::process::id()));
        let devices =
            |a: &Path, b: &Path| Some(fs::metadata(a).ok()?.dev() != fs::metadata(b).ok()?.dev());
        if fs::create_dir_all(&other).is_err() || devices(&dir, &other) != Some(true) {
            let _ = fs::remove_dir_all(&other);
            return fs::remove_dir_all(dir).unwrap();
        }
        fs::create_dir(dir.join("from")).unwrap();
        fs::write(dir.join("from/a"), "a").unwrap();
        std::os::unix::net::UnixListener::bind(dir.join("from/s")).unwrap();
        assert!(move_item(&dir.join("from"), &other.join("from"), &|_| true).is_err());
        assert_eq!(fs::read_to_string(dir.join("from/a")).unwrap(), "a");
        assert!(!other.join("from").exists());
        fs::remove_file(dir.join("from/s")).unwrap();
        move_item(&dir.join("from"), &other.join("from"), &|_| true).unwrap();
        assert_eq!(fs::read_to_string(other.join("from/a")).unwrap(), "a");
        assert!(!dir.join("from").exists());
        let step = Step {
            action: "move",
            name: "from".to_owned(),
            count: 1,
            changes: vec![Change::Moved(dir.join("from"), other.join("from"))],
        };
        assert_eq!(step.moved_across_disks(), [other.join("from")]);
        let (undone, stopped) = step.revert(&|_| false);
        let (left, error) = stopped.unwrap();
        assert!(undone.changes.is_empty() && is_stopped(&error));
        assert!(other.join("from/a").exists() && !dir.join("from").exists());
        assert!(left.revert(&|_| true).1.is_none());
        assert_eq!(fs::read_to_string(dir.join("from/a")).unwrap(), "a");
        fs::remove_dir_all(other).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn replace_refuses_the_item_itself_and_a_folder_that_holds_it() {
        let dir = scratch("replace-self");
        fs::create_dir_all(dir.join("box/inner")).unwrap();
        let never = |_: &Path| -> io::Result<PathBuf> { panic!("trashed") };
        let put = |_: &Path| Ok(());
        for (from, target) in [("box", "box"), ("box/inner", "box")] {
            let refused = replace_item(&dir.join(from), &dir.join(target), true, put, never);
            assert_eq!(refused.unwrap_err().kind(), io::ErrorKind::InvalidInput);
        }
        assert!(dir.join("box/inner").is_dir());
        fs::remove_dir_all(dir).unwrap();
    }
}
