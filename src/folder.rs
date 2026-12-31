use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Read};
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::SystemTime;

use crate::platform::lock;

/// A listed file, shared: a listing's stages, the window's sorted and grouped copies and the views hold one
/// `ItemData` per file. Eq lets a shared item, and a shared batch of them, compare by pointer first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item(Arc<ItemData>);

impl Deref for Item {
    type Target = ItemData;

    fn deref(&self) -> &ItemData {
        &self.0
    }
}

impl From<ItemData> for Item {
    fn from(data: ItemData) -> Self {
        Self(Arc::new(data))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemData {
    pub name: String,
    pub display: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// When the item was made, from the metadata a listing already fetched (`fill`): None until then.
    pub created: Option<SystemTime>,
    /// Its tags, read after its metadata (`tag`).
    pub tags: Vec<String>,
    /// The Kind column's text (`platform::kind`), empty until its metadata is read.
    pub kind: String,
    /// The files a pile on the desktop holds (`desktop::stacked`); empty for everything else.
    pub stack: Vec<Item>,
}

/// The items at `indexes`, each once, a pile giving the files it holds.
pub fn chosen(items: &[Item], indexes: &[usize]) -> Vec<Item> {
    let mut seen = HashSet::new();
    indexes
        .iter()
        .filter_map(|&index| items.get(index))
        .flat_map(|item| match item.stack.is_empty() {
            true => std::slice::from_ref(item),
            false => &item.stack,
        })
        .filter(|item| seen.insert(&item.path))
        .cloned()
        .collect()
}

/// The bytes free for this user on the file system that holds `dir` (POSIX `statvfs`).
pub fn available_space(dir: &Path) -> Option<u64> {
    let path = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes()).ok()?;
    let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `path` is NUL-terminated and `stats` is written by statvfs before it is read.
    let stats = unsafe {
        if libc::statvfs(path.as_ptr(), stats.as_mut_ptr()) != 0 {
            return None;
        }
        stats.assume_init()
    };
    Some((stats.f_bavail as u64).saturating_mul(stats.f_frsize as u64))
}

/// The item at `path`, described as `list` describes the entries of a folder.
pub fn item(path: &Path) -> Option<Item> {
    found_at(path).map(complete)
}

/// The item at `path` from what its finder already knows (a folder or not, its size and date), with no Kind or tags
/// until `complete` reads them.
pub fn found(
    path: &Path,
    is_dir: bool,
    size: u64,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
) -> Option<Item> {
    Some(Item::from(ItemData {
        name: path.file_name()?.to_string_lossy().into_owned(),
        display: crate::platform::display_name(path),
        is_dir,
        size,
        modified,
        created,
        tags: Vec::new(),
        kind: String::new(),
        stack: Vec::new(),
        path: path.to_path_buf(),
    }))
}

/// `found` from one stat of `path`, which follows a link.
pub fn found_at(path: &Path) -> Option<Item> {
    let metadata = fs::metadata(path).ok()?;
    found(
        path,
        metadata.is_dir(),
        metadata.len(),
        metadata.modified().ok(),
        metadata.created().ok(),
    )
}

/// An entry of a folder on an iOS device, its path the entry's `afc://` URI.
pub fn device_item(
    folder: &crate::location::Location,
    entry: crate::idevice::Entry,
) -> Option<Item> {
    let path = PathBuf::from(folder.remote_child(&entry.name)?.to_uri());
    let kind = match entry.info.is_dir {
        true => crate::localize::tr!("folder").to_owned(),
        false => String::new(),
    };
    Some(Item::from(ItemData {
        display: entry.name.clone(),
        name: entry.name,
        path,
        is_dir: entry.info.is_dir,
        size: entry.info.size,
        modified: entry
            .info
            .modified
            .map(|nanos| SystemTime::UNIX_EPOCH + std::time::Duration::from_nanos(nanos)),
        created: None,
        tags: Vec::new(),
        kind,
        stack: Vec::new(),
    }))
}

impl ItemData {
    /// The Kind column's text, read now for an item found without it.
    pub fn kind_text(&self) -> String {
        match self.kind.is_empty() {
            true => crate::platform::kind(&self.path, self.is_dir),
            false => self.kind.clone(),
        }
    }
}

/// The names a `.hidden` file lists, one per line, as Nautilus and Dolphin read it.
pub fn hidden_names(contents: &str) -> HashSet<&str> {
    contents
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect()
}

/// The entries of `dir` in Finder's order of shown names, every stage done; a dot file shows only with
/// `show_hidden`. A window lists in stages instead (`live::use_listing`).
pub fn list(dir: &Path, show_hidden: bool) -> io::Result<Vec<Item>> {
    let named = names(dir, show_hidden)?;
    Ok(named
        .into_iter()
        .filter_map(|(item, entry)| fill(item, &entry, show_hidden))
        .map(complete)
        .collect())
}

/// At most the first `limit` bytes of a regular file; None for anything else, as a FIFO or device would block the
/// reader or never end.
pub fn head(path: &Path, limit: u64) -> Option<Vec<u8>> {
    fs::metadata(path).ok().filter(fs::Metadata::is_file)?;
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(limit)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
}

const HIDDEN_BYTES: u64 = 1 << 20;

// Whether each item listed on a share is a folder, emptied whole at SHARED_KEPT.
static SHARED: LazyLock<Mutex<HashMap<PathBuf, bool>>> = LazyLock::new(Mutex::default);
const SHARED_KEPT: usize = 100_000;

/// `Path::is_dir` for the UI thread: on a share it is what the listing found, as each question there is a trip to the
/// server, and one that hangs would hold the window. On a volume that stopped answering, a path counts as one.
pub fn is_folder(path: &Path) -> bool {
    if crate::live::on_silent_volume(path) {
        return true;
    }
    match crate::platform::on_share(path) {
        true if crate::platform::is_share(path) => true,
        true => {
            let known = lock(&SHARED).get(path).copied();
            known.unwrap_or_else(|| path.is_dir())
        }
        false => path.is_dir(),
    }
}

/// The first stage: `dir`'s shown entries by name alone, in Finder's order of shown names, each with the directory
/// entry its metadata comes from. Nothing is stat'ed: `d_type` tells a folder (ext4, Btrfs, XFS with `ftype`,
/// tmpfs); where it cannot, std asks `lstat`. A link counts as a file until `fill`.
pub fn names(dir: &Path, show_hidden: bool) -> io::Result<Vec<(Item, fs::DirEntry)>> {
    if crate::live::on_silent_volume(dir) {
        return Err(io::ErrorKind::TimedOut.into());
    }
    let listed = head(&dir.join(".hidden"), HIDDEN_BYTES).unwrap_or_default();
    let listed = String::from_utf8_lossy(&listed);
    let listed = hidden_names(&listed);
    // An entry that fails to read, as one removed mid-listing, is left out.
    let mut named: Vec<(Item, fs::DirEntry)> = fs::read_dir(dir)?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            // A name that is not UTF-8 shows with U+FFFD; its path keeps the exact bytes.
            let name = entry.file_name().to_string_lossy().into_owned();
            if !show_hidden && (name.starts_with('.') || listed.contains(name.as_str())) {
                return None;
            }
            let path = entry.path();
            let item = Item::from(ItemData {
                display: crate::platform::display_name(&path),
                name,
                is_dir: entry.file_type().is_ok_and(|kind| kind.is_dir()),
                size: 0,
                modified: None,
                created: None,
                tags: Vec::new(),
                kind: String::new(),
                stack: Vec::new(),
                path,
            });
            Some((item, entry))
        })
        .collect();
    if crate::platform::on_share(dir) {
        let mut shared = lock(&SHARED);
        if shared.len() >= SHARED_KEPT {
            shared.clear();
        }
        shared.insert(dir.to_path_buf(), true);
        shared.extend((named.iter()).map(|(item, _)| (item.path.clone(), item.is_dir)));
    }
    named.sort_by(|(a, _), (b, _)| natural_order(&a.display, &b.display));
    Ok(named)
}

/// The second stage: `item`'s size, date and kind from one `fstatat` relative to its folder (`DirEntry::metadata`),
/// and a second, through the path, only for a link. None for an entry gone since `names`, or one the platform hides.
pub fn fill(mut item: Item, entry: &fs::DirEntry, show_hidden: bool) -> Option<Item> {
    let own = match entry.metadata() {
        Ok(own) => own,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        // A folder readable but not searchable (mode r--) names its entries and stats none of them.
        Err(_) => return Some(item),
    };
    if !show_hidden && crate::platform::hidden_flag(&own) {
        return None;
    }
    crate::icons::listed(&item.path, &own);
    // A link shows its target's type and date but its own size, as Finder's alias (8 bytes for «nota.txt»); a broken
    // one stays a file.
    let shown = match own.is_symlink() {
        true => fs::metadata(&item.path).unwrap_or_else(|_| own.clone()),
        false => own.clone(),
    };
    let filled = Arc::make_mut(&mut item.0);
    filled.is_dir = shown.is_dir();
    filled.size = own.len();
    filled.modified = shown.modified().ok();
    filled.created = shown.created().ok();
    filled.kind = crate::platform::kind(&filled.path, filled.is_dir);
    Some(item)
}

/// The last stage: `item`'s tags, one `getxattr`, after the rows show, and its Kind if it was found without it.
pub fn complete(mut item: Item) -> Item {
    let completed = Arc::make_mut(&mut item.0);
    completed.kind = completed.kind_text();
    completed.tags = crate::tags::tags(&completed.path);
    item
}

/// Finder's name order: case-insensitive, and runs of digits compare by value ("2" before "10").
pub fn natural_order(mut a: &str, mut b: &str) -> Ordering {
    loop {
        let (Some(x), Some(y)) = (a.chars().next(), b.chars().next()) else {
            return b.is_empty().cmp(&a.is_empty());
        };
        let order = match x.is_ascii_digit() && y.is_ascii_digit() {
            true => {
                let run = |text: &str| {
                    text.find(|c: char| !c.is_ascii_digit())
                        .unwrap_or(text.len())
                };
                let (i, j) = (run(a), run(b));
                let (x, y) = (
                    a[..i].trim_start_matches('0'),
                    b[..j].trim_start_matches('0'),
                );
                (a, b) = (&a[i..], &b[j..]);
                x.len().cmp(&y.len()).then_with(|| x.cmp(y))
            }
            false => {
                (a, b) = (&a[x.len_utf8()..], &b[y.len_utf8()..]);
                x.to_lowercase().cmp(y.to_lowercase())
            }
        };
        if order != Ordering::Equal {
            return order;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_names_skips_blank_lines_and_trims() {
        assert_eq!(
            hidden_names("snap\n\n  Templates \n"),
            HashSet::from(["snap", "Templates"])
        );
    }

    #[test]
    fn a_symlinks_size_is_the_links_own() {
        let dir = std::env::temp_dir().join(format!("fushi-link-size-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("nota.txt"),
            "a note fifty-five bytes long, padded to that exact size",
        )
        .unwrap();
        std::os::unix::fs::symlink("nota.txt", dir.join("enlace")).unwrap();
        let items = list(&dir, false).unwrap();
        let size = |name: &str| {
            items
                .iter()
                .find(|item| item.name == name)
                .map(|item| item.size)
        };
        assert_eq!(size("nota.txt"), Some(55));
        assert_eq!(size("enlace"), Some(8));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_listing_names_first_then_fills_links_and_drops_vanished_entries() {
        let dir = std::env::temp_dir().join(format!("fushi-stages-{}", std::process::id()));
        fs::create_dir_all(dir.join("carpeta")).unwrap();
        fs::write(dir.join("b.txt"), "12345").unwrap();
        fs::write(dir.join("gone.txt"), "").unwrap();
        fs::write(dir.join(".oculto"), "").unwrap();
        std::os::unix::fs::symlink("carpeta", dir.join("enlace")).unwrap();
        std::os::unix::fs::symlink("nada", dir.join("roto")).unwrap();
        let named = names(&dir, false).unwrap();
        let shown: Vec<&str> = named.iter().map(|(item, _)| item.name.as_str()).collect();
        assert_eq!(shown, ["b.txt", "carpeta", "enlace", "gone.txt", "roto"]);
        assert!(
            named
                .iter()
                .all(|(item, _)| item.size == 0 && item.modified.is_none())
        );
        fs::remove_file(dir.join("gone.txt")).unwrap();
        let filled: Vec<Item> = named
            .into_iter()
            .filter_map(|(item, entry)| fill(item, &entry, false))
            .collect();
        let at = |name: &str| filled.iter().find(|item| item.name == name).unwrap();
        assert!(filled.iter().all(|item| item.name != "gone.txt"));
        assert_eq!(at("b.txt").size, 5);
        assert!(at("enlace").is_dir);
        assert_eq!(at("enlace").size, "carpeta".len() as u64);
        assert!(!at("roto").is_dir);
        assert!(
            filled
                .iter()
                .all(|item| item.modified.is_some() && !item.kind.is_empty())
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn natural_order_ignores_case_and_compares_numbers_by_value() {
        let mut names = vec!["file10", "File2", "file1", "apple", "file02b", "Banana"];
        names.sort_by(|a, b| natural_order(a, b));
        assert_eq!(
            names,
            vec!["apple", "Banana", "file1", "File2", "file02b", "file10"]
        );
    }
}
