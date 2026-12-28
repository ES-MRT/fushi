//! The copy of `fushi --bring`: folders merge, a file already there is left, a different one asks, and what cannot be
//! read is named instead of ending the copy. It only reads its source.

use std::cell::RefCell;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::{folder, idevice, ops, platform};

// The one name a file has while it is copied, in the folder it goes to: a cut leaves at most this file behind, and the
// copy that goes on there removes it.
const COMING: &str = ".fushi-bringing";
const NIX_STORE: &str = "/nix/store";
// What a small file takes on the disk, for the room a copy needs.
const BLOCK: u64 = 4096;
const PHOTOS_AND_VIDEOS: [&str; 16] = [
    "jpg", "jpeg", "heic", "heif", "png", "gif", "tif", "tiff", "webp", "bmp", "dng", "mov", "mp4",
    "m4v", "avi", "3gp",
];

/// Why a copy ended before its last file.
#[derive(Debug)]
pub enum Halt {
    Stopped,
    /// The disk or the iPhone it reads is not there any more.
    Gone,
    /// The iPhone is locked or does not trust this computer.
    Locked,
    /// The bytes missing on the disk, found before the first file.
    NoRoom(u64),
    Full,
    Failed(io::Error),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Choice {
    KeepBoth,
    Replace,
    Skip,
    Stop,
}

#[derive(Clone, Debug, PartialEq)]
enum Kind {
    Folder,
    File,
    Link(PathBuf),
    /// A socket, a FIFO or a device: it holds nothing to bring.
    Special,
}

/// An item of the source.
#[derive(Clone, Debug)]
pub struct Found {
    pub path: PathBuf,
    name: OsString,
    kind: Kind,
    size: u64,
    pub modified: Option<SystemTime>,
    mode: u32,
}

/// Where the files are read from.
pub enum Source {
    /// A file system mounted at `root`, a path without links; `present` says whether it still is.
    Disk {
        root: PathBuf,
        present: Box<dyn Fn() -> bool>,
    },
    Phone(RefCell<idevice::Files>),
}

impl Source {
    /// What a plan's `from` names, its links followed. On a disk they must stay on it: an absolute one would name an
    /// item of this computer.
    fn item(&self, from: &str) -> io::Result<Found> {
        match self {
            Source::Disk { root, .. } => {
                let path = fs::canonicalize(root.join(from))?;
                match path.starts_with(root) {
                    true => Ok(found_at(path)),
                    false => Err(io::ErrorKind::NotFound.into()),
                }
            }
            Source::Phone(files) => {
                let path = idevice::join("/", from);
                let info = files.borrow_mut().info(&path)?;
                Ok(on_phone(PathBuf::from(path), &info))
            }
        }
    }

    /// What `folder` holds that a copy brings: no socket, no link into the Nix store, which opens nothing on another
    /// computer, and from an iPhone only photos and videos.
    fn list(&self, folder: &Path) -> io::Result<Vec<Found>> {
        match self {
            Source::Disk { .. } => Ok(fs::read_dir(folder)?
                .map(|entry| Ok(entry?.path()))
                .collect::<io::Result<Vec<_>>>()?
                .into_iter()
                .map(found_at)
                .filter(|found| match &found.kind {
                    Kind::Folder => true,
                    Kind::File => found.name != COMING,
                    Kind::Link(to) => !to.starts_with(NIX_STORE),
                    Kind::Special => false,
                })
                .collect()),
            Source::Phone(files) => Ok(files
                .borrow_mut()
                .list(&folder.to_string_lossy())?
                .into_iter()
                .filter(|entry| !entry.info.is_link)
                .filter(|entry| entry.info.is_dir || is_photo_or_video(Path::new(&entry.name)))
                .map(|entry| on_phone(folder.join(&entry.name), &entry.info))
                .collect()),
        }
    }

    fn copy(&self, found: &Found, to: &Path, going: &dyn Fn(u64) -> bool) -> io::Result<()> {
        match self {
            Source::Disk { .. } => {
                ops::copy_item_counted(&found.path, to, going)?;
                if found.kind == Kind::File {
                    // The copy is the user's own: it runs as nobody else (setuid), and no other user writes to it, as
                    // the modes a Windows disk shows would let them.
                    fs::set_permissions(to, fs::Permissions::from_mode(found.mode & 0o755))?;
                }
                Ok(())
            }
            Source::Phone(files) => {
                let mut told = 0;
                files
                    .borrow_mut()
                    .copy(&found.path.to_string_lossy(), to, &mut |copied: u64| {
                        let landed = copied - std::mem::replace(&mut told, copied);
                        going(landed)
                    })
            }
        }
    }

    // A file closed to the user says nothing about the disk, and asking UDisks2 for each of thousands would crawl.
    fn is_gone(&self, error: &io::Error) -> bool {
        match self {
            Source::Disk { present, .. } => {
                error.kind() != io::ErrorKind::PermissionDenied && !present()
            }
            Source::Phone(_) => {
                use io::ErrorKind::{InvalidData, TimedOut, WouldBlock};
                idevice::connection_lost(error)
                    || matches!(error.kind(), InvalidData | TimedOut | WouldBlock)
            }
        }
    }
}

// An item whose details cannot be read stays a file, so the copy tries it and names it.
fn found_at(path: PathBuf) -> Found {
    let item = path.symlink_metadata().ok();
    Found {
        name: path.file_name().unwrap_or_default().to_owned(),
        kind: match &item {
            Some(item) if item.is_dir() => Kind::Folder,
            Some(item) if item.is_symlink() => Kind::Link(fs::read_link(&path).unwrap_or_default()),
            Some(item) if !item.is_file() => Kind::Special,
            _ => Kind::File,
        },
        size: (item.as_ref())
            .filter(|item| item.is_file())
            .map_or(0, |item| item.len()),
        modified: item.as_ref().and_then(|item| item.modified().ok()),
        mode: item.map_or(0o644, |item| item.mode()),
        path,
    }
}

fn on_phone(path: PathBuf, info: &idevice::Info) -> Found {
    Found {
        name: path.file_name().unwrap_or_default().to_owned(),
        kind: match info.is_dir {
            true => Kind::Folder,
            false => Kind::File,
        },
        size: if info.is_dir { 0 } else { info.size },
        modified: info
            .modified
            .map(|nanos| UNIX_EPOCH + Duration::from_nanos(nanos)),
        mode: 0o755,
        path,
    }
}

pub fn is_photo_or_video(name: &Path) -> bool {
    name.extension().is_some_and(|extension| {
        PHOTOS_AND_VIDEOS
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

/// What stands where an item goes.
#[derive(Debug, PartialEq)]
enum Spot {
    Free,
    /// The item itself, under its name or one an earlier Keep Both gave it: a copy that goes on leaves it.
    There,
    Taken,
}

fn spot(into: &Path, found: &Found) -> Spot {
    for n in 1.. {
        let target = into.join(ops::placed_name(&found.name, false, n));
        match target.symlink_metadata() {
            Ok(ours) if is_copy(&ours, &target, found) => return Spot::There,
            Ok(_) => {}
            Err(_) if n == 1 => return Spot::Free,
            Err(_) => break,
        }
    }
    Spot::Taken
}

fn is_copy(ours: &fs::Metadata, target: &Path, found: &Found) -> bool {
    match &found.kind {
        Kind::Folder | Kind::Special => false,
        Kind::Link(to) => fs::read_link(target).is_ok_and(|ours| ours == *to),
        Kind::File => {
            let same_time = |ours: SystemTime, theirs: SystemTime| {
                let (ours, theirs) = (since_1970(ours), since_1970(theirs));
                let whole = |time: Duration| time.subsec_nanos() == 0;
                // Some file systems keep whole seconds, so a copy there loses the rest.
                ours == theirs
                    || (ours.as_secs() == theirs.as_secs() && (whole(ours) || whole(theirs)))
            };
            ours.is_file()
                && ours.len() == found.size
                && (ours.modified().ok())
                    .zip(found.modified)
                    .is_some_and(|(ours, theirs)| same_time(ours, theirs))
        }
    }
}

fn since_1970(time: SystemTime) -> Duration {
    time.duration_since(UNIX_EPOCH).unwrap_or_default()
}

/// Where a folder goes: into the folder of its name, or beside a file that has it («name 2»), which a copy that goes on
/// finds again.
fn folder_spot(into: &Path, found: &Found) -> PathBuf {
    (1..)
        .map(|n| into.join(ops::placed_name(&found.name, true, n)))
        .find(|target| target.symlink_metadata().map_or(true, |ours| ours.is_dir()))
        .unwrap_or_else(|| into.join(&found.name))
}

/// What is still to copy.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Left {
    pub files: usize,
    pub bytes: u64,
    /// The room it takes on the disk.
    pub room: u64,
}

impl std::ops::AddAssign for Left {
    fn add_assign(&mut self, more: Left) {
        self.files += more.files;
        self.bytes += more.bytes;
        self.room += more.room;
    }
}

/// Counts what of `from` is not in `into` yet; `going` answering false stops it. What cannot be read counts nothing:
/// the copy names it.
pub fn measure(
    source: &Source,
    from: &str,
    into: &Path,
    going: &dyn Fn() -> bool,
) -> Result<Left, Halt> {
    let mut left = Left::default();
    match source.item(from) {
        Ok(found) if found.kind == Kind::Folder => {
            count(source, &found.path, into, going, &mut left)?
        }
        Ok(found) => count_one(source, &found, into, going, &mut left)?,
        Err(error) if source.is_gone(&error) => return Err(Halt::Gone),
        Err(_) => {}
    }
    Ok(left)
}

fn count(
    source: &Source,
    from: &Path,
    into: &Path,
    going: &dyn Fn() -> bool,
    left: &mut Left,
) -> Result<(), Halt> {
    match source.list(from) {
        Ok(items) => items
            .iter()
            .try_for_each(|found| count_one(source, found, into, going, left)),
        Err(error) if source.is_gone(&error) => Err(Halt::Gone),
        Err(_) => Ok(()),
    }
}

fn count_one(
    source: &Source,
    found: &Found,
    into: &Path,
    going: &dyn Fn() -> bool,
    left: &mut Left,
) -> Result<(), Halt> {
    if !going() {
        return Err(Halt::Stopped);
    }
    if found.kind == Kind::Folder {
        return count(source, &found.path, &folder_spot(into, found), going, left);
    }
    if spot(into, found) != Spot::There {
        left.files += 1;
        left.bytes += found.size;
        left.room += found.size.next_multiple_of(BLOCK);
    }
    Ok(())
}

/// The bytes missing on the disks the copies go to, each a folder and the room it takes; 0 when all fit.
pub fn missing<'a>(copies: impl IntoIterator<Item = (&'a Path, u64)>) -> u64 {
    let mut disks: Vec<(u64, u64, u64)> = Vec::new();
    for (into, room) in copies {
        let there = existing(into);
        let (Ok(disk), Some(free)) = (there.metadata(), folder::available_space(there)) else {
            continue;
        };
        match disks.iter_mut().find(|(device, ..)| *device == disk.dev()) {
            Some((_, _, taken)) => *taken += room,
            None => disks.push((disk.dev(), free, room)),
        }
    }
    disks
        .iter()
        .map(|(_, free, taken)| taken.saturating_sub(*free))
        .sum()
}

/// The nearest folder of `path` that exists.
pub fn existing(path: &Path) -> &Path {
    path.ancestors()
        .find(|folder| folder.exists())
        .unwrap_or(path)
}

/// A copy under way, and what it did so far.
pub struct Copying<'a> {
    pub source: &'a Source,
    /// Asks about a file whose name another one has: the answer, and whether it holds for all.
    pub ask: &'a dyn Fn(&Found, &Path) -> (Choice, bool),
    pub trash: &'a dyn Fn(&Path) -> io::Result<PathBuf>,
    /// Takes the bytes of each file as they land; false stops the copy.
    pub going: &'a dyn Fn(u64) -> bool,
    pub all: Option<Choice>,
    pub copied: u64,
    /// What could not be read.
    pub unread: Vec<PathBuf>,
}

impl Copying<'_> {
    /// Copies what `from` holds into the folder `into`, or `from` itself when it is a file.
    pub fn bring(&mut self, from: &str, into: &Path) -> Result<(), Halt> {
        let found = match self.source.item(from) {
            Ok(found) => found,
            Err(error) => return self.failed(Path::new(from), error),
        };
        if matches!(self.source, Source::Disk { .. })
            && found.kind == Kind::Folder
            && ops::inside(existing(into), &found.path)
            && !ops::same_file(into, &found.path)
        {
            // Its own copies would be copied again without end.
            return Err(Halt::Failed(io::ErrorKind::InvalidInput.into()));
        }
        fs::create_dir_all(into).map_err(Halt::Failed)?;
        match found.kind {
            Kind::Folder => self.folder(&found, into),
            _ => self.place(&found, into),
        }
    }

    fn folder(&mut self, from: &Found, into: &Path) -> Result<(), Halt> {
        let items = match self.source.list(&from.path) {
            Ok(items) => items,
            Err(error) => return self.failed(&from.path, error),
        };
        if !into.is_dir() {
            // Closed to others as it was, and always open to its new owner.
            let made = fs::DirBuilder::new()
                .mode(from.mode & 0o755 | 0o700)
                .create(into);
            if let Err(error) = made {
                return self.failed(&from.path, error);
            }
            if matches!(self.source, Source::Disk { .. }) {
                let _ = platform::copy_attributes(&from.path, into);
            }
        }
        items.iter().try_for_each(|item| match item.kind {
            Kind::Folder => self.folder(item, &folder_spot(into, item)),
            _ => self.place(item, into),
        })
    }

    fn place(&mut self, found: &Found, into: &Path) -> Result<(), Halt> {
        let target = into.join(&found.name);
        let choice = match spot(into, found) {
            Spot::There => return Ok(()),
            // Only two files are asked about: a link, or a file whose name a folder has, stays beside it.
            Spot::Taken if found.kind == Kind::File && target.is_file() => {
                self.choose(found, &target)
            }
            Spot::Free | Spot::Taken => Choice::KeepBoth,
        };
        let replaced = match choice {
            Choice::Stop => return Err(Halt::Stopped),
            Choice::Skip => return Ok(()),
            Choice::Replace => Some(target),
            Choice::KeepBoth => None,
        };
        match self.put(found, into, replaced) {
            Ok(()) => {
                self.copied += found.size;
                Ok(())
            }
            Err(error) => self.failed(&found.path, error),
        }
    }

    fn choose(&mut self, found: &Found, target: &Path) -> Choice {
        if let Some(choice) = self.all {
            return choice;
        }
        let (choice, all) = (self.ask)(found, target);
        self.all = all.then_some(choice);
        choice
    }

    // The file takes its name once it is whole and on the disk, so a power cut leaves no short file under it.
    // shortcut: one fsync per file; sync a folder's files together if many small ones make a copy slow.
    fn put(&self, found: &Found, into: &Path, replaced: Option<PathBuf>) -> io::Result<()> {
        let coming = into.join(COMING);
        // What a cut left: its source is whole, so it is copied again.
        let _ = fs::remove_file(&coming);
        let placed = self
            .source
            .copy(found, &coming, self.going)
            .and_then(|()| match found.kind {
                Kind::File => fs::File::open(&coming)?.sync_all(),
                _ => Ok(()),
            })
            .and_then(|()| match &replaced {
                Some(target) => (self.trash)(target).map(drop),
                None => Ok(()),
            })
            .and_then(|()| {
                ops::create_free(
                    into,
                    |n| ops::placed_name(&found.name, false, n),
                    |to| platform::rename_new(&coming, to),
                )
            });
        if placed.is_err() {
            let _ = fs::remove_file(&coming);
        }
        placed.map(drop)
    }

    fn failed(&mut self, path: &Path, error: io::Error) -> Result<(), Halt> {
        use io::ErrorKind::{QuotaExceeded, ReadOnlyFilesystem, StorageFull};
        Err(match error.kind() {
            _ if ops::is_stopped(&error) => Halt::Stopped,
            StorageFull | QuotaExceeded => Halt::Full,
            ReadOnlyFilesystem => Halt::Failed(error),
            _ if self.source.is_gone(&error) => Halt::Gone,
            _ => {
                let root = match self.source {
                    Source::Disk { root, .. } => root.as_path(),
                    Source::Phone(_) => Path::new("/"),
                };
                self.unread
                    .push(path.strip_prefix(root).unwrap_or(path).to_path_buf());
                return Ok(());
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::os::unix::fs::symlink;

    use super::*;

    // A source disk and a home, in a temporary folder that goes with it.
    struct Rig {
        dir: PathBuf,
        present: std::rc::Rc<Cell<bool>>,
    }

    impl Rig {
        fn new(name: &str) -> Rig {
            let dir =
                std::env::temp_dir().join(format!("fushi-bring-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            for folder in ["disk/home/ana/Documentos", "home", "trash"] {
                fs::create_dir_all(dir.join(folder)).unwrap();
            }
            Rig {
                dir: fs::canonicalize(dir).unwrap(),
                present: std::rc::Rc::new(Cell::new(true)),
            }
        }

        fn source(&self) -> Source {
            let present = self.present.clone();
            Source::Disk {
                root: self.dir.join("disk"),
                present: Box::new(move || present.get()),
            }
        }

        fn theirs(&self, name: &str, text: &str, seconds: u64) -> PathBuf {
            self.write(&format!("disk/home/ana/Documentos/{name}"), text, seconds)
        }

        fn write(&self, name: &str, text: &str, seconds: u64) -> PathBuf {
            let path = self.dir.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            let file = fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(UNIX_EPOCH + Duration::new(seconds, 123_456_789))
                .unwrap();
            path
        }

        fn home(&self) -> PathBuf {
            self.dir.join("home/Documents")
        }

        fn text(&self, name: &str) -> String {
            fs::read_to_string(self.home().join(name)).unwrap()
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(self.home())
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }

        // Copies `from` answering `choice` to each question; what came of it, the bytes copied, the questions and what
        // could not be read.
        fn bring(
            &self,
            from: &str,
            choice: Choice,
            going: &dyn Fn(u64) -> bool,
        ) -> (Result<(), Halt>, u64, usize, Vec<PathBuf>) {
            let (source, asked) = (self.source(), Cell::new(0));
            let ask = |_: &Found, _: &Path| {
                asked.set(asked.get() + 1);
                (choice, false)
            };
            let trash = |item: &Path| {
                let to = self.dir.join("trash").join(item.file_name().unwrap());
                fs::rename(item, &to).map(|()| to)
            };
            let mut copying = Copying {
                source: &source,
                ask: &ask,
                trash: &trash,
                going,
                all: None,
                copied: 0,
                unread: Vec::new(),
            };
            let ended = copying.bring(from, &self.home());
            (ended, copying.copied, asked.get(), copying.unread)
        }

        fn left(&self) -> Left {
            measure(&self.source(), DOCUMENTS, &self.home(), &|| true).unwrap()
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    const DOCUMENTS: &str = "home/ana/Documentos";
    const GOING: &dyn Fn(u64) -> bool = &|_| true;

    #[test]
    fn folders_merge_and_a_second_copy_finds_everything_there() {
        let rig = Rig::new("merge");
        rig.theirs("carta.txt", "hola", 1_000);
        rig.theirs("Casa/plano.txt", "plano", 2_000);
        rig.write("home/Documents/Casa/mio.txt", "mio", 3_000);
        assert_eq!((rig.left().files, rig.left().bytes), (2, 9));

        let (ended, copied, asked, unread) = rig.bring(DOCUMENTS, Choice::Stop, GOING);
        assert!(ended.is_ok() && unread.is_empty());
        assert_eq!((copied, asked), (9, 0));
        assert_eq!(rig.names(), ["Casa", "carta.txt"]);
        assert_eq!(rig.text("Casa/plano.txt"), "plano");
        assert_eq!(rig.text("Casa/mio.txt"), "mio");
        let dated = rig.home().join("carta.txt").metadata().unwrap();
        assert_eq!(
            dated.modified().unwrap(),
            UNIX_EPOCH + Duration::new(1_000, 123_456_789)
        );

        assert_eq!(rig.left(), Left::default());
        let (ended, copied, asked, _) = rig.bring(DOCUMENTS, Choice::Stop, GOING);
        assert!(ended.is_ok());
        assert_eq!((copied, asked), (0, 0));
    }

    #[test]
    fn a_different_file_asks_and_keep_both_is_not_copied_again() {
        let rig = Rig::new("both");
        rig.theirs("notas.txt", "las suyas", 1_000);
        rig.write("home/Documents/notas.txt", "mias", 2_000);
        rig.write("home/Documents/notas 2.txt", "otras", 2_000);
        for (asks, bytes) in [(1, 9), (0, 0)] {
            let (ended, copied, asked, _) = rig.bring(DOCUMENTS, Choice::KeepBoth, GOING);
            assert!(ended.is_ok());
            assert_eq!((asked, copied), (asks, bytes));
            assert_eq!(rig.names(), ["notas 2.txt", "notas 3.txt", "notas.txt"]);
        }
        assert_eq!(rig.text("notas.txt"), "mias");
        assert_eq!(rig.text("notas 3.txt"), "las suyas");
        assert_eq!(rig.left(), Left::default());
    }

    #[test]
    fn skip_leaves_ours_replace_sends_it_to_the_trash_and_stop_ends_there() {
        let rig = Rig::new("answers");
        rig.theirs("notas.txt", "las suyas", 1_000);
        rig.write("home/Documents/notas.txt", "mias", 2_000);
        let (ended, copied, asked, _) = rig.bring(DOCUMENTS, Choice::Skip, GOING);
        assert!(ended.is_ok());
        assert_eq!((copied, asked), (0, 1));
        let (ended, ..) = rig.bring(DOCUMENTS, Choice::Stop, GOING);
        assert!(matches!(ended, Err(Halt::Stopped)));
        assert_eq!(rig.text("notas.txt"), "mias");
        assert_eq!(rig.names(), ["notas.txt"]);

        assert!(rig.bring(DOCUMENTS, Choice::Replace, GOING).0.is_ok());
        assert_eq!(rig.text("notas.txt"), "las suyas");
        assert_eq!(rig.names(), ["notas.txt"]);
        let trashed = rig.dir.join("trash/notas.txt");
        assert_eq!(fs::read_to_string(trashed).unwrap(), "mias");
    }

    #[test]
    fn an_answer_for_all_is_not_asked_again() {
        let rig = Rig::new("all");
        for name in ["a", "b", "c"] {
            rig.theirs(name, "suyo", 1_000);
            rig.write(&format!("home/Documents/{name}"), "mio", 2_000);
        }
        let (source, asked) = (rig.source(), Cell::new(0));
        let ask = |_: &Found, _: &Path| {
            asked.set(asked.get() + 1);
            (Choice::KeepBoth, true)
        };
        let mut copying = Copying {
            source: &source,
            ask: &ask,
            trash: &|_: &Path| panic!("nothing goes to the Trash"),
            going: GOING,
            all: None,
            copied: 0,
            unread: Vec::new(),
        };
        copying.bring(DOCUMENTS, &rig.home()).unwrap();
        assert_eq!(asked.get(), 1);
        assert_eq!(rig.names(), ["a", "a 2", "b", "b 2", "c", "c 2"]);
    }

    #[test]
    fn a_folder_and_a_file_of_one_name_stay_side_by_side_without_asking() {
        let rig = Rig::new("kinds");
        rig.theirs("Casa/plano.txt", "plano", 1_000);
        rig.theirs("lista", "una lista", 1_000);
        rig.write("home/Documents/Casa", "un archivo", 2_000);
        fs::create_dir_all(rig.home().join("lista")).unwrap();
        for _ in 0..2 {
            let (ended, _, asked, _) = rig.bring(DOCUMENTS, Choice::Stop, GOING);
            assert!(ended.is_ok());
            assert_eq!(asked, 0);
            assert_eq!(rig.names(), ["Casa", "Casa 2", "lista", "lista 2"]);
        }
        assert_eq!(rig.text("Casa 2/plano.txt"), "plano");
    }

    #[test]
    fn a_file_named_by_the_plan_goes_inside_the_folder() {
        let rig = Rig::new("file");
        rig.write("disk/etc/nixos/configuration.nix", "{ }", 1_000);
        rig.write("disk/etc/nixos/otro.nix", "{ }", 1_000);
        let from = "etc/nixos/configuration.nix";
        let left = measure(&rig.source(), from, &rig.home(), &|| true).unwrap();
        assert_eq!((left.files, left.bytes, left.room), (1, 3, BLOCK));
        assert!(rig.bring(from, Choice::Stop, GOING).0.is_ok());
        assert_eq!(rig.names(), ["configuration.nix"]);
    }

    #[test]
    fn a_cut_file_never_shows_under_its_name_and_is_copied_whole_later() {
        let rig = Rig::new("cut");
        rig.theirs("largo.bin", "todo el archivo", 1_000);
        let (ended, ..) = rig.bring(DOCUMENTS, Choice::Stop, &|_| false);
        assert!(matches!(ended, Err(Halt::Stopped)));
        assert!(rig.names().is_empty());

        // What a power cut leaves: the file half written under the name it has meanwhile.
        rig.write("home/Documents/.fushi-bringing", "todo el", 9_000);
        assert_eq!(rig.left().files, 1);
        let (ended, copied, ..) = rig.bring(DOCUMENTS, Choice::Stop, GOING);
        assert!(ended.is_ok());
        assert_eq!(copied, 15);
        assert_eq!(rig.names(), ["largo.bin"]);
        assert_eq!(rig.text("largo.bin"), "todo el archivo");
    }

    #[test]
    fn what_cannot_be_read_is_named_and_the_rest_arrives() {
        let rig = Rig::new("unread");
        let closed = rig.theirs("cerrado.txt", "secreto", 1_000);
        let folder = rig.theirs("Privado/algo.txt", "algo", 1_000);
        let folder = folder.parent().unwrap();
        rig.theirs("abierto.txt", "hola", 1_000);
        let mode = |path: &Path, mode| {
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap()
        };
        mode(&closed, 0);
        mode(folder, 0);
        // Root reads all.
        let root = fs::read(&closed).is_ok();
        let (ended, copied, _, mut unread) = rig.bring(DOCUMENTS, Choice::Stop, GOING);
        mode(folder, 0o755);
        assert!(ended.is_ok());
        assert_eq!(rig.text("abierto.txt"), "hola");
        if !root {
            unread.sort();
            assert_eq!(copied, 4);
            assert_eq!(
                unread,
                [
                    PathBuf::from("home/ana/Documentos/Privado"),
                    PathBuf::from("home/ana/Documentos/cerrado.txt")
                ]
            );
            assert_eq!(rig.names(), ["abierto.txt"]);
        }
        let (ended, _, _, unread) = rig.bring("home/ana/Fotos", Choice::Stop, GOING);
        assert!(ended.is_ok());
        assert_eq!(unread, [PathBuf::from("home/ana/Fotos")]);
    }

    #[test]
    fn a_disk_that_leaves_halts_the_copy_instead_of_naming_every_file() {
        let rig = Rig::new("gone");
        rig.theirs("a.txt", "a", 1_000);
        rig.present.set(false);
        fs::remove_dir_all(rig.dir.join("disk")).unwrap();
        let (ended, _, _, unread) = rig.bring(DOCUMENTS, Choice::Stop, GOING);
        assert!(matches!(ended, Err(Halt::Gone)) && unread.is_empty());
        let counted = measure(&rig.source(), DOCUMENTS, &rig.home(), &|| true);
        assert!(matches!(counted, Err(Halt::Gone)));
    }

    #[test]
    fn links_are_copied_as_links_but_not_those_into_the_nix_store() {
        let rig = Rig::new("links");
        let documents = rig.dir.join("disk").join(DOCUMENTS);
        let outside = rig.write("secreto/clave.txt", "clave", 1_000);
        symlink("/nix/store/abc-gtk.css", documents.join("gtk.css")).unwrap();
        symlink(outside.parent().unwrap(), documents.join("fuera")).unwrap();
        std::os::unix::net::UnixListener::bind(rig.dir.join("s")).unwrap();
        fs::rename(rig.dir.join("s"), documents.join("socket")).unwrap();
        for _ in 0..2 {
            assert!(rig.bring(DOCUMENTS, Choice::Stop, GOING).0.is_ok());
            assert_eq!(rig.names(), ["fuera"]);
        }
        let fuera = rig.home().join("fuera");
        assert!(fuera.symlink_metadata().unwrap().is_symlink());

        // A folder of the plan reached through a link that leaves the disk is another computer's.
        symlink(outside.parent().unwrap(), rig.dir.join("disk/salida")).unwrap();
        let (ended, copied, _, unread) = rig.bring("salida", Choice::Stop, GOING);
        assert!(ended.is_ok());
        assert_eq!((copied, unread), (0, vec![PathBuf::from("salida")]));
    }

    #[test]
    fn the_copies_are_their_new_owners_and_the_source_does_not_change() {
        let rig = Rig::new("owner");
        let program = rig.theirs("programa", "#!", 1_000);
        fs::set_permissions(&program, fs::Permissions::from_mode(0o6777)).unwrap();
        let before = program.metadata().unwrap();
        assert!(rig.bring(DOCUMENTS, Choice::Stop, GOING).0.is_ok());
        let copy = rig.home().join("programa").metadata().unwrap();
        assert_eq!(copy.mode() & 0o7777, 0o755);
        assert_eq!(copy.uid(), rig.dir.metadata().unwrap().uid());
        let after = program.metadata().unwrap();
        assert_eq!(
            (after.mode(), after.modified().unwrap(), after.ctime_nsec()),
            (
                before.mode(),
                before.modified().unwrap(),
                before.ctime_nsec()
            )
        );
        assert_eq!(fs::read_dir(program.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn a_folder_is_never_copied_into_itself() {
        let rig = Rig::new("itself");
        rig.theirs("a.txt", "a", 1_000);
        let source = rig.source();
        let mut copying = Copying {
            source: &source,
            ask: &|_: &Found, _: &Path| (Choice::Stop, false),
            trash: &|_: &Path| panic!("nothing goes to the Trash"),
            going: GOING,
            all: None,
            copied: 0,
            unread: Vec::new(),
        };
        let inner = rig.dir.join("disk/home/ana/Documentos/Copia");
        let ended = copying.bring(DOCUMENTS, &inner);
        assert!(matches!(ended, Err(Halt::Failed(_))) && !inner.exists());
        assert!(copying.bring(DOCUMENTS, inner.parent().unwrap()).is_ok());
        assert_eq!(copying.copied, 0);
    }

    #[test]
    fn the_room_missing_is_counted_over_all_the_copies_to_a_disk() {
        let home = std::env::temp_dir();
        let free = folder::available_space(&home).unwrap();
        let (one, other) = (home.join("no-such/one"), home.join("no-such/other"));
        assert_eq!(missing([(one.as_path(), 1), (&other, 1)]), 0);
        let half = free / 2 + (1 << 40);
        let short = missing([(one.as_path(), half), (&other, half)]);
        // Other programs take and free room meanwhile.
        assert!(short.abs_diff(2 << 40) < 1 << 34, "{short}");
    }

    #[test]
    fn only_photos_and_videos_leave_an_iphone() {
        for name in ["IMG_0001.JPG", "IMG_0002.HEIC", "IMG_0003.mov"] {
            assert!(is_photo_or_video(Path::new(name)), "{name}");
        }
        for name in ["IMG_0001.AAE", "PhotoData", "notas.txt"] {
            assert!(!is_photo_or_video(Path::new(name)), "{name}");
        }
    }
}
