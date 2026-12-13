use std::cmp::Ordering;
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

// Eq lets a shared batch of items compare by pointer (`live::use_search`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    pub display: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// Its tags, read after its metadata (`tag`).
    pub tags: Vec<String>,
    /// The Kind column's text (`platform::kind`), empty until its metadata is read.
    pub kind: String,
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
    Some(stats.f_bavail as u64 * stats.f_frsize as u64)
}

/// The item at `path`, described as `list` describes the entries of a folder.
pub fn item(path: &Path) -> Option<Item> {
    let metadata = fs::metadata(path).ok()?;
    Some(Item {
        name: path.file_name()?.to_string_lossy().into_owned(),
        display: crate::platform::display_name(path),
        is_dir: metadata.is_dir(),
        size: metadata.len(),
        modified: metadata.modified().ok(),
        tags: crate::tags::tags(path),
        kind: crate::platform::kind(path, metadata.is_dir()),
        path: path.to_path_buf(),
    })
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
        .map(tag)
        .collect())
}

/// The first stage: `dir`'s shown entries by name alone, in Finder's order of shown names, each with the directory
/// entry its metadata comes from. Nothing is stat'ed: `d_type` tells a folder (ext4, Btrfs, XFS with `ftype`,
/// tmpfs); where it cannot, std asks `lstat`. A link counts as a file until `fill`.
pub fn names(dir: &Path, show_hidden: bool) -> io::Result<Vec<(Item, fs::DirEntry)>> {
    if crate::live::on_silent_volume(dir) {
        return Err(io::ErrorKind::TimedOut.into());
    }
    let listed = fs::read_to_string(dir.join(".hidden")).unwrap_or_default();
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
            let item = Item {
                display: crate::platform::display_name(&path),
                name,
                is_dir: entry.file_type().is_ok_and(|kind| kind.is_dir()),
                size: 0,
                modified: None,
                tags: Vec::new(),
                kind: String::new(),
                path,
            };
            Some((item, entry))
        })
        .collect();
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
    item.is_dir = shown.is_dir();
    item.size = own.len();
    item.modified = shown.modified().ok();
    item.kind = crate::platform::kind(&item.path, item.is_dir);
    Some(item)
}

/// The last stage: `item`'s tags, one `getxattr`, after the rows show.
pub fn tag(mut item: Item) -> Item {
    item.tags = crate::tags::tags(&item.path);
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
