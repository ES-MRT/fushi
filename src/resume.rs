//! Finder's resumable copies: «Conservar copia reanudable» keeps a stopped copy's partial item and its plan, and
//! «Reanudar copia» on that item finishes the copy.

use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use bk::app::{load_defaults, set_default};
use serde::{Deserialize, Serialize};

use crate::ID;

const KEY: &str = "resumable_copies";

/// A stopped copy kept to finish later: its partial item, the folder it goes to, and the sources still to go, the
/// interrupted one first.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Resumable {
    pub partial: PathBuf,
    pub folder: PathBuf,
    pub left: Vec<PathBuf>,
    /// The partial item's device and inode when kept: a later item at the same path is not this copy's, and
    /// resuming deletes the partial item first.
    #[serde(default)]
    pub identity: Option<(u64, u64)>,
}

fn identity(path: &Path) -> Option<(u64, u64)> {
    let metadata = path.symlink_metadata().ok()?;
    Some((metadata.dev(), metadata.ino()))
}

impl Resumable {
    fn is_at(&self, partial: &Path, identity: Option<(u64, u64)>) -> bool {
        self.partial == partial && self.identity.is_some() && self.identity == identity
    }
}

#[derive(Default, Deserialize)]
struct Stored {
    #[serde(default)]
    resumable_copies: Vec<Resumable>,
}

fn kept() -> Vec<Resumable> {
    load_defaults::<Stored>(ID).resumable_copies
}

pub fn keep(mut copy: Resumable) -> io::Result<()> {
    copy.identity = identity(&copy.partial);
    let mut copies = kept();
    copies.retain(|kept| kept.partial != copy.partial);
    copies.push(copy);
    set_default(ID, KEY, &copies)
}

pub fn is_kept(partial: &Path) -> bool {
    let identity = identity(partial);
    kept().iter().any(|copy| copy.is_at(partial, identity))
}

/// Takes the kept copy whose partial item is `partial` out of the defaults.
pub fn take(partial: &Path) -> Option<Resumable> {
    let identity = identity(partial);
    let mut copies = kept();
    let index = copies
        .iter()
        .position(|copy| copy.is_at(partial, identity))?;
    let copy = copies.remove(index);
    set_default(ID, KEY, &copies).ok()?;
    Some(copy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_item_at_a_kept_path_is_not_the_kept_copy() {
        let copy = Resumable {
            partial: PathBuf::from("/b/Fotos"),
            folder: PathBuf::from("/b"),
            left: Vec::new(),
            identity: Some((1, 7)),
        };
        assert!(copy.is_at(Path::new("/b/Fotos"), Some((1, 7))));
        assert!(!copy.is_at(Path::new("/b/Fotos"), Some((1, 8))));
        assert!(!copy.is_at(Path::new("/b/Fotos"), None));
        let old = Resumable {
            identity: None,
            ..copy
        };
        assert!(!old.is_at(Path::new("/b/Fotos"), None));
    }
}
