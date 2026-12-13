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
    /// Its tags, read when it was listed.
    pub tags: Vec<String>,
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

/// The entries of `dir` in Finder's order of shown names; a dot file shows only with `show_hidden`.
pub fn list(dir: &Path, show_hidden: bool) -> io::Result<Vec<Item>> {
    if crate::live::on_silent_volume(dir) {
        return Err(io::ErrorKind::TimedOut.into());
    }
    let listed = fs::read_to_string(dir.join(".hidden")).unwrap_or_default();
    let listed = hidden_names(&listed);
    let mut items: Vec<Item> = fs::read_dir(dir)?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            let metadata = fs::metadata(&path).or_else(|_| entry.metadata()).ok()?;
            let hidden = name.starts_with('.')
                || listed.contains(&name.as_str())
                || crate::platform::hidden_flag(&metadata);
            if hidden && !show_hidden {
                return None;
            }
            crate::icons::listed(&path, &metadata);
            Some(Item {
                display: crate::platform::display_name(&path),
                name,
                is_dir: metadata.is_dir(),
                // A symlink's Size is the link's own, as Finder's (8 bytes for a link to «nota.txt»); the entry's
                // type tells a link without another lookup, which a folder of 259,000 items feels.
                size: match entry.file_type().is_ok_and(|kind| kind.is_symlink()) {
                    true => fs::symlink_metadata(&path).map_or(metadata.len(), |own| own.len()),
                    false => metadata.len(),
                },
                modified: metadata.modified().ok(),
                tags: crate::tags::tags(&path),
                path,
            })
        })
        .collect();
    items.sort_by(|a, b| natural_order(&a.display, &b.display));
    Ok(items)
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
    fn natural_order_ignores_case_and_compares_numbers_by_value() {
        let mut names = vec!["file10", "File2", "file1", "apple", "file02b", "Banana"];
        names.sort_by(|a, b| natural_order(a, b));
        assert_eq!(
            names,
            vec!["apple", "Banana", "file1", "File2", "file02b", "file10"]
        );
    }
}
