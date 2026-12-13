//! One volume's index in RAM: a table of entries linked to their parents, each name folded once for search.

use std::collections::{BTreeSet, HashMap};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

use super::fold::fold;

/// The volume's crawl root; every other entry descends from it.
pub const ROOT: u32 = 0;
/// The most entries one volume holds (docs/indexing.md, «Memory»): past it the crawl stops adding names.
pub const MAX_ENTRIES: usize = 2_000_000;
// Offsets into the name buffers are u32: a volume stops growing well before they could overflow.
const MAX_BYTES: usize = u32::MAX as usize - 4096;
// `name_at` for a name equal to its folded form, which then serves both.
const SAME: u32 = u32::MAX;

// The flags byte: the kind in its two low bits, then these.
pub(super) const KIND: u8 = 0b11;
/// A folder where another file system or subvolume starts: listed, never entered.
pub(super) const MOUNT: u8 = 1 << 2;
const DEAD: u8 = 1 << 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File = 0,
    Folder = 1,
    Link = 2,
    /// A socket, FIFO or device node.
    Other = 3,
}

impl Kind {
    /// The kind's bit in `Query::kinds`.
    pub const fn bit(self) -> u8 {
        1 << self as u8
    }

    pub(super) fn of(flags: u8) -> Self {
        [Kind::File, Kind::Folder, Kind::Link, Kind::Other][usize::from(flags & KIND)]
    }
}

/// One entry of a folder as the crawl read it.
#[derive(Clone, Debug, PartialEq)]
pub struct Child {
    pub name: Vec<u8>,
    pub kind: Kind,
    pub mount: bool,
    pub size: u64,
    /// The 512-byte blocks it takes on disk (`st_blocks`).
    pub blocks: u64,
    /// For a file its mtime; for a folder `max(mtime, ctime)`, both in nanoseconds since the epoch.
    pub stamp: i64,
    pub tags: Vec<String>,
}

/// What `Volume::apply` changed: the folders to visit next and the folders it dropped.
#[derive(Debug, Default, PartialEq)]
pub struct Applied {
    /// Each subfolder, and whether its stamp differs from the one stored (always for a new folder).
    pub subfolders: Vec<(u32, bool)>,
    pub removed: Vec<u32>,
    /// The volume reached `MAX_ENTRIES` and left names out.
    pub truncated: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Match {
    /// Every word appears somewhere in the name.
    #[default]
    Contains,
    /// The name starts with the whole text.
    Prefix,
}

/// A search of the index; every field narrows it.
#[derive(Clone, Debug, Default)]
pub struct Query {
    /// What the name holds, matched without case or accents; empty matches every name.
    pub text: String,
    pub mode: Match,
    /// The kinds to keep as `Kind::bit`s; 0 keeps every kind.
    pub kinds: u8,
    /// Keep only items with this tag.
    pub tag: Option<String>,
    /// Keep only items inside this folder.
    pub scope: Option<PathBuf>,
}

/// A query with its words folded once.
pub(super) struct Prepared {
    needle: String,
    others: Vec<String>,
    prefix: bool,
    kinds: u8,
    tag: Option<String>,
}

impl Prepared {
    pub fn new(query: &Query) -> Self {
        let text = fold(&query.text.replace('\0', ""));
        let (needle, others) = match query.mode {
            Match::Prefix => (text, Vec::new()),
            Match::Contains => {
                let mut words: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
                words.sort_by_key(|word| std::cmp::Reverse(word.len()));
                let needle = match words.is_empty() {
                    true => String::new(),
                    false => words.remove(0),
                };
                (needle, words)
            }
        };
        Self {
            needle,
            others,
            prefix: query.mode == Match::Prefix,
            kinds: query.kinds,
            tag: query.tag.clone(),
        }
    }
}

/// A search result.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub path: PathBuf,
    pub kind: Kind,
    /// As the crawl or the last live event read it; 0 for folders.
    pub size: u64,
    /// See `Child::stamp`; 0 for a folder not read yet.
    pub stamp: i64,
}

/// The entries in columns. Ids only grow until the volume is compacted (`format::decode(format::encode(…))`).
#[derive(Debug)]
pub struct Volume {
    pub(super) parent: Vec<u32>,
    pub(super) flags: Vec<u8>,
    pub(super) size: Vec<u64>,
    // 512-byte blocks on disk, up to 2 TiB per file.
    pub(super) blocks: Vec<u32>,
    pub(super) stamp: Vec<i64>,
    // Where each raw name starts in `names`, or SAME.
    name_at: Vec<u32>,
    // Where each folded name starts in `folded`: ascending, as entries only ever append.
    folded_at: Vec<u32>,
    // NUL-terminated names; a name never holds a NUL.
    names: Vec<u8>,
    folded: String,
    pub(super) kids: HashMap<u32, Vec<u32>>,
    pub(super) tag_names: Vec<String>,
    // (entry, tag) pairs; few items carry tags.
    pub(super) tagged: BTreeSet<(u32, u16)>,
    pub(super) dead: usize,
}

impl Default for Volume {
    fn default() -> Self {
        let mut volume = Self {
            parent: Vec::new(),
            flags: Vec::new(),
            size: Vec::new(),
            blocks: Vec::new(),
            stamp: Vec::new(),
            name_at: Vec::new(),
            folded_at: Vec::new(),
            names: Vec::new(),
            folded: String::new(),
            kids: HashMap::new(),
            tag_names: Vec::new(),
            tagged: BTreeSet::new(),
            dead: 0,
        };
        volume.push(ROOT, b"", Kind::Folder as u8, (0, 0), 0);
        volume
    }
}

impl Volume {
    /// Every slot, dead ones included.
    pub fn slots(&self) -> usize {
        self.parent.len()
    }

    pub fn live(&self) -> usize {
        self.slots() - self.dead
    }

    pub fn full(&self) -> bool {
        self.slots() >= MAX_ENTRIES || self.folded.len().max(self.names.len()) >= MAX_BYTES
    }

    /// The bytes the table takes in RAM, without the allocator's slack.
    pub fn bytes(&self) -> usize {
        self.slots() * (4 + 1 + 8 + 4 + 8 + 4 + 4)
            + self.names.len()
            + self.folded.len()
            + self.kids.len() * 48
            + self.kids.values().map(|kids| kids.len() * 4).sum::<usize>()
            + self.tagged.len() * 16
    }

    pub(super) fn push(
        &mut self,
        parent: u32,
        name: &[u8],
        flags: u8,
        (size, blocks): (u64, u64),
        stamp: i64,
    ) -> u32 {
        let id = self.parent.len() as u32;
        let folded = fold(&String::from_utf8_lossy(name));
        self.parent.push(parent);
        self.flags.push(flags);
        self.size.push(size);
        self.blocks.push(u32::try_from(blocks).unwrap_or(u32::MAX));
        self.stamp.push(stamp);
        self.folded_at.push(self.folded.len() as u32);
        match folded.as_bytes() == name {
            true => self.name_at.push(SAME),
            false => {
                self.name_at.push(self.names.len() as u32);
                self.names.extend_from_slice(name);
                self.names.push(0);
            }
        }
        self.folded.push_str(&folded);
        self.folded.push('\0');
        id
    }

    pub fn alive(&self, id: u32) -> bool {
        self.flags
            .get(id as usize)
            .is_some_and(|flags| flags & DEAD == 0)
    }

    pub fn kind(&self, id: u32) -> Kind {
        Kind::of(self.flags[id as usize])
    }

    pub fn stamp(&self, id: u32) -> i64 {
        self.stamp[id as usize]
    }

    pub fn name(&self, id: u32) -> &[u8] {
        let (bytes, at) = match self.name_at[id as usize] {
            SAME => (self.folded.as_bytes(), self.folded_at[id as usize]),
            at => (&self.names[..], at),
        };
        let rest = &bytes[at as usize..];
        &rest[..rest
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(rest.len())]
    }

    fn folded_name(&self, id: u32) -> &str {
        let rest = &self.folded[self.folded_at[id as usize] as usize..];
        &rest[..rest.find('\0').unwrap_or(rest.len())]
    }

    pub fn path(&self, root: &Path, id: u32) -> PathBuf {
        let mut chain = Vec::new();
        let mut at = id;
        while at != ROOT {
            chain.push(at);
            at = self.parent[at as usize];
        }
        let mut path = root.to_path_buf();
        path.extend(
            chain
                .iter()
                .rev()
                .map(|&id| OsStr::from_bytes(self.name(id))),
        );
        path
    }

    /// The entry at `relative` below the root, by its components.
    pub fn lookup(&self, relative: &Path) -> Option<u32> {
        relative
            .components()
            .try_fold(ROOT, |at, component| match component {
                Component::Normal(name) => self
                    .kids
                    .get(&at)?
                    .iter()
                    .copied()
                    .find(|&kid| self.alive(kid) && self.name(kid) == name.as_bytes()),
                Component::CurDir => Some(at),
                _ => None,
            })
    }

    /// Whether the crawl enters `id`: a live folder that is no mount point.
    pub fn entered(&self, id: u32) -> bool {
        self.flags
            .get(id as usize)
            .is_some_and(|&flags| flags & (KIND | MOUNT | DEAD) == Kind::Folder as u8)
    }

    /// The folders inside `folder` the crawl enters.
    pub fn subfolders(&self, folder: u32) -> Vec<u32> {
        self.kids.get(&folder).map_or_else(Vec::new, |kids| {
            kids.iter()
                .copied()
                .filter(|&kid| {
                    self.flags[kid as usize] & (KIND | MOUNT | DEAD) == Kind::Folder as u8
                })
                .collect()
        })
    }

    /// Every folder the crawl enters, the root included.
    pub fn folders(&self) -> Vec<u32> {
        (0..self.slots() as u32)
            .filter(|&id| self.flags[id as usize] & (KIND | MOUNT | DEAD) == Kind::Folder as u8)
            .collect()
    }

    /// Makes `folder` hold exactly `listing`, read when the folder's stamp was `stamp`. Entries that keep their
    /// name and kind keep their id; a folder's own stamp changes only when that folder is read.
    pub fn apply(&mut self, folder: u32, stamp: i64, listing: Vec<Child>) -> Applied {
        let mut applied = Applied::default();
        let old = self.kids.remove(&folder).unwrap_or_default();
        let mut by_name: HashMap<Vec<u8>, u32> = old
            .into_iter()
            .map(|id| (self.name(id).to_vec(), id))
            .collect();
        let mut kids = Vec::with_capacity(listing.len());
        for child in listing {
            let flags = child.kind as u8 | if child.mount { MOUNT } else { 0 };
            let (size, kept) = match child.kind {
                Kind::Folder => ((0, 0), 0),
                _ => ((child.size, child.blocks), child.stamp),
            };
            let id = match by_name.remove(&child.name) {
                Some(id) if self.flags[id as usize] == flags => {
                    self.size[id as usize] = size.0;
                    self.blocks[id as usize] = u32::try_from(size.1).unwrap_or(u32::MAX);
                    if child.kind != Kind::Folder {
                        self.stamp[id as usize] = kept;
                    }
                    id
                }
                found => {
                    if let Some(id) = found {
                        self.remove(id, &mut applied.removed);
                    }
                    if self.full() {
                        applied.truncated = true;
                        continue;
                    }
                    self.push(folder, &child.name, flags, size, kept)
                }
            };
            self.set_tags(id, &child.tags);
            if flags == Kind::Folder as u8 {
                applied.subfolders.push((id, self.stamp(id) != child.stamp));
            }
            kids.push(id);
        }
        for id in by_name.into_values() {
            self.remove(id, &mut applied.removed);
        }
        if !kids.is_empty() {
            self.kids.insert(folder, kids);
        }
        self.stamp[folder as usize] = stamp;
        applied
    }

    /// Drops `id` and everything below it from its parent; returns the folders dropped.
    pub fn forget(&mut self, id: u32) -> Vec<u32> {
        let mut removed = Vec::new();
        if id == ROOT || !self.alive(id) {
            return removed;
        }
        let parent = self.parent[id as usize];
        if let Some(kids) = self.kids.get_mut(&parent) {
            kids.retain(|&kid| kid != id);
        }
        self.remove(id, &mut removed);
        removed
    }

    fn remove(&mut self, id: u32, removed: &mut Vec<u32>) {
        let mut stack = vec![id];
        while let Some(id) = stack.pop() {
            if !self.alive(id) {
                continue;
            }
            self.flags[id as usize] |= DEAD;
            self.dead += 1;
            self.set_tags(id, &[]);
            if self.kind(id) == Kind::Folder {
                removed.push(id);
            }
            stack.extend(self.kids.remove(&id).unwrap_or_default());
        }
    }

    pub fn set_tags(&mut self, id: u32, tags: &[String]) {
        let old: Vec<(u32, u16)> = self
            .tagged
            .range((id, 0)..=(id, u16::MAX))
            .copied()
            .collect();
        for pair in old {
            self.tagged.remove(&pair);
        }
        for tag in tags {
            let index = match self.tag_names.iter().position(|name| name == tag) {
                Some(index) => index,
                None if self.tag_names.len() <= usize::from(u16::MAX) => {
                    self.tag_names.push(tag.clone());
                    self.tag_names.len() - 1
                }
                None => continue,
            };
            self.tagged.insert((id, index as u16));
        }
    }

    #[cfg(test)]
    pub fn tags(&self, id: u32) -> Vec<&str> {
        self.tagged
            .range((id, 0)..=(id, u16::MAX))
            .map(|&(_, tag)| self.tag_names[usize::from(tag)].as_str())
            .collect()
    }

    /// The tags some live item carries.
    pub fn tags_in_use(&self) -> Vec<&str> {
        let used: BTreeSet<u16> = self.tagged.iter().map(|&(_, tag)| tag).collect();
        used.into_iter()
            .map(|tag| self.tag_names[usize::from(tag)].as_str())
            .collect()
    }

    /// The tags of the items inside `scope`, in the order of their first item (shallow ones first after a load).
    pub fn tags_within(&self, scope: u32) -> Vec<&str> {
        let mut found: Vec<(u32, u16)> = self
            .tagged
            .iter()
            .copied()
            .filter(|&(id, _)| id != scope && self.within(id, scope))
            .collect();
        found.sort_unstable();
        let mut tags: Vec<&str> = Vec::new();
        for (_, tag) in found {
            let name = self.tag_names[usize::from(tag)].as_str();
            if !tags.contains(&name) {
                tags.push(name);
            }
        }
        tags
    }

    /// Bytes, bytes on disk and items of `id` and all it holds, the folder included, as Get Info counts them.
    pub fn measure(&self, id: u32) -> (u64, u64, u64) {
        let (mut bytes, mut disk, mut items) = (0u64, 0u64, 0u64);
        let mut stack = vec![id];
        while let Some(at) = stack.pop() {
            items += 1;
            if self.kind(at) != Kind::Folder {
                bytes += self.size[at as usize];
                disk += u64::from(self.blocks[at as usize]) * 512;
            }
            if let Some(kids) = self.kids.get(&at) {
                stack.extend(kids.iter().copied().filter(|&kid| self.alive(kid)));
            }
        }
        (bytes, disk, items)
    }

    pub fn hit(&self, root: &Path, id: u32) -> Hit {
        Hit {
            path: self.path(root, id),
            kind: self.kind(id),
            size: self.size[id as usize],
            stamp: self.stamp(id),
        }
    }

    fn within(&self, mut id: u32, scope: u32) -> bool {
        while id != scope {
            if id == ROOT {
                return false;
            }
            id = self.parent[id as usize];
        }
        true
    }

    fn keeps(&self, id: u32, query: &Prepared, tag: Option<u16>, scope: u32) -> bool {
        id != scope
            && self.alive(id)
            && (query.kinds == 0 || query.kinds & self.kind(id).bit() != 0)
            && tag.is_none_or(|tag| self.tagged.contains(&(id, tag)))
            && (query.others.is_empty() || {
                let name = self.folded_name(id);
                query.others.iter().all(|word| name.contains(word.as_str()))
            })
            && self.within(id, scope)
    }

    /// The ids that match `query` below `scope`, in id order (shallow ones first after a load); the scan of the
    /// folded names runs on up to `threads` threads.
    pub(super) fn find(&self, query: &Prepared, scope: u32, threads: usize) -> Vec<u32> {
        let tag = match &query.tag {
            None => None,
            Some(name) => match self.tag_names.iter().position(|kept| kept == name) {
                Some(index) => Some(index as u16),
                None => return Vec::new(),
            },
        };
        if query.needle.is_empty() {
            let candidates: Vec<u32> = match tag {
                Some(tag) => self
                    .tagged
                    .iter()
                    .filter(|pair| pair.1 == tag)
                    .map(|pair| pair.0)
                    .collect(),
                None => (0..self.slots() as u32).collect(),
            };
            return candidates
                .into_iter()
                .filter(|&id| self.keeps(id, query, tag, scope))
                .collect();
        }
        // Few names do not pay for threads.
        let threads = threads.clamp(1, 1 + self.slots() / 65_536);
        let bytes = self.folded.as_bytes();
        let mut bounds = vec![0];
        for part in 1..threads {
            let from = (bytes.len() * part / threads).max(*bounds.last().unwrap_or(&0));
            let at = bytes[from..]
                .iter()
                .position(|&byte| byte == 0)
                .map_or(bytes.len(), |at| from + at + 1);
            bounds.push(at);
        }
        bounds.push(bytes.len());
        std::thread::scope(|scope_threads| {
            let parts: Vec<_> = bounds
                .windows(2)
                .map(|range| {
                    let (start, end) = (range[0], range[1]);
                    scope_threads.spawn(move || self.scan(start, end, query, tag, scope))
                })
                .collect();
            parts
                .into_iter()
                .flat_map(|part| part.join().unwrap_or_default())
                .collect()
        })
    }

    fn scan(
        &self,
        start: usize,
        end: usize,
        query: &Prepared,
        tag: Option<u16>,
        scope: u32,
    ) -> Vec<u32> {
        let mut found = Vec::new();
        let haystack = &self.folded[..end];
        let mut from = start;
        while let Some(at) = haystack[from..].find(query.needle.as_str()) {
            let at = from + at;
            let id = self
                .folded_at
                .partition_point(|&start| start as usize <= at) as u32
                - 1;
            let name_start = self.folded_at[id as usize] as usize;
            from = name_start + self.folded_name(id).len() + 1;
            if (!query.prefix || at == name_start) && self.keeps(id, query, tag, scope) {
                found.push(id);
            }
            if from >= end {
                break;
            }
        }
        found
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub fn child(name: &str, kind: Kind, stamp: i64) -> Child {
        Child {
            name: name.as_bytes().to_vec(),
            kind,
            mount: false,
            size: name.len() as u64,
            blocks: 8,
            stamp,
            tags: Vec::new(),
        }
    }

    fn find(volume: &Volume, query: Query, threads: usize) -> Vec<String> {
        let scope = query
            .scope
            .as_deref()
            .map_or(Some(ROOT), |scope| volume.lookup(scope));
        let Some(scope) = scope else {
            return Vec::new();
        };
        volume
            .find(&Prepared::new(&query), scope, threads)
            .into_iter()
            .map(|id| volume.path(Path::new("/r"), id).display().to_string())
            .collect()
    }

    fn text(text: &str) -> Query {
        Query {
            text: text.into(),
            ..Query::default()
        }
    }

    /// /r/Docs/{Café.txt, Notes.md, Deep/report.pdf}, /r/README, /r/link
    pub fn sample() -> Volume {
        let mut volume = Volume::default();
        let applied = volume.apply(
            ROOT,
            10,
            vec![
                child("Docs", Kind::Folder, 11),
                child("README", Kind::File, 12),
                child("link", Kind::Link, 13),
            ],
        );
        let docs = applied.subfolders[0].0;
        let mut tagged = child("Notes.md", Kind::File, 15);
        tagged.tags = vec!["Red".into(), "Work".into()];
        let applied = volume.apply(
            docs,
            11,
            vec![
                child("Café.txt", Kind::File, 14),
                tagged,
                child("Deep", Kind::Folder, 16),
            ],
        );
        let deep = applied.subfolders[0].0;
        volume.apply(deep, 16, vec![child("report.pdf", Kind::File, 17)]);
        volume
    }

    #[test]
    fn apply_keeps_ids_and_reports_what_changed() {
        let mut volume = sample();
        let docs = volume.lookup(Path::new("Docs")).unwrap();
        let deep = volume.lookup(Path::new("Docs/Deep")).unwrap();
        let notes = volume.lookup(Path::new("Docs/Notes.md")).unwrap();
        assert_eq!(volume.tags(notes), ["Red", "Work"]);
        // Café.txt goes, Notes.md stays with new tags, Deep keeps its stamp, Deep2 is new.
        let mut notes_child = child("Notes.md", Kind::File, 20);
        notes_child.tags = vec!["Work".into()];
        let applied = volume.apply(
            docs,
            21,
            vec![
                notes_child,
                child("Deep", Kind::Folder, 16),
                child("Deep2", Kind::Folder, 22),
            ],
        );
        let deep2 = volume.lookup(Path::new("Docs/Deep2")).unwrap();
        assert_eq!(applied.subfolders, [(deep, false), (deep2, true)]);
        assert!(applied.removed.is_empty());
        assert_eq!(volume.lookup(Path::new("Docs/Notes.md")), Some(notes));
        assert_eq!(
            (volume.stamp(notes), volume.tags(notes)),
            (20, vec!["Work"])
        );
        assert_eq!(volume.lookup(Path::new("Docs/Café.txt")), None);
        assert_eq!(volume.stamp(docs), 21);
        assert_eq!(
            volume.stamp(deep2),
            0,
            "a folder's stamp waits for its own read"
        );
        // Deep turns into a file: its subtree goes.
        let applied = volume.apply(docs, 22, vec![child("Deep", Kind::File, 23)]);
        let mut removed = applied.removed.clone();
        removed.sort();
        assert_eq!(removed, [deep, deep2]);
        assert_eq!(find(&volume, text("report"), 1), Vec::<String>::new());
        assert_eq!(
            volume.kind(volume.lookup(Path::new("Docs/Deep")).unwrap()),
            Kind::File
        );
        assert_eq!(volume.tags_in_use(), Vec::<&str>::new());
        let removed = volume.forget(docs);
        assert_eq!(removed, [docs]);
        assert_eq!(volume.lookup(Path::new("Docs")), None);
        assert_eq!(volume.live(), 3);
    }

    #[test]
    fn measure_and_tags_within_sum_a_subtree() {
        let volume = sample();
        let docs = volume.lookup(Path::new("Docs")).unwrap();
        // Docs, Café.txt (9 bytes), Notes.md (8), Deep, report.pdf (10).
        assert_eq!(volume.measure(docs), (27, 3 * 8 * 512, 5));
        assert_eq!(volume.measure(ROOT).2, 8);
        assert_eq!(volume.tags_within(ROOT), ["Red", "Work"]);
        assert_eq!(
            volume.tags_within(volume.lookup(Path::new("Docs/Deep")).unwrap()),
            Vec::<&str>::new()
        );
    }

    #[test]
    fn find_matches_words_prefixes_kinds_tags_and_scope() {
        let volume = sample();
        assert_eq!(find(&volume, text("cafe"), 1), ["/r/Docs/Café.txt"]);
        assert_eq!(find(&volume, text("TXT CAF"), 1), ["/r/Docs/Café.txt"]);
        assert_eq!(find(&volume, text("e"), 1).len(), 5);
        let prefix = |text: &str| Query {
            text: text.into(),
            mode: Match::Prefix,
            ..Query::default()
        };
        assert_eq!(
            find(&volume, prefix("re"), 1),
            ["/r/README", "/r/Docs/Deep/report.pdf"]
        );
        assert_eq!(find(&volume, prefix("eport"), 1), Vec::<String>::new());
        let folders = Query {
            kinds: Kind::Folder.bit(),
            ..text("d")
        };
        assert_eq!(find(&volume, folders, 1), ["/r/Docs", "/r/Docs/Deep"]);
        let tagged = Query {
            tag: Some("Red".into()),
            ..Query::default()
        };
        assert_eq!(find(&volume, tagged.clone(), 1), ["/r/Docs/Notes.md"]);
        assert_eq!(
            find(
                &volume,
                Query {
                    text: "notes".into(),
                    ..tagged
                },
                1
            ),
            ["/r/Docs/Notes.md"]
        );
        let unknown = Query {
            tag: Some("Blue".into()),
            ..Query::default()
        };
        assert!(find(&volume, unknown, 1).is_empty());
        let scoped = Query {
            scope: Some("Docs/Deep".into()),
            ..text("r")
        };
        assert_eq!(find(&volume, scoped, 1), ["/r/Docs/Deep/report.pdf"]);
        assert_eq!(find(&volume, Query::default(), 1).len(), 7);
    }

    #[test]
    fn a_threaded_scan_finds_what_one_thread_finds() {
        let mut volume = Volume::default();
        let listing = (0..200_000)
            .map(|n| child(&format!("File {n} Ñ"), Kind::File, n))
            .collect();
        volume.apply(ROOT, 1, listing);
        for words in ["7", "file 19", "99 ñ", "Ñ", "zzz"] {
            let one = volume.find(&Prepared::new(&text(words)), ROOT, 1);
            assert_eq!(
                volume.find(&Prepared::new(&text(words)), ROOT, 4),
                one,
                "{words}"
            );
        }
        assert_eq!(
            volume.find(&Prepared::new(&text("ñ")), ROOT, 4).len(),
            200_000
        );
    }

    #[test]
    fn names_that_differ_from_their_folded_form_keep_their_bytes() {
        let mut volume = Volume::default();
        let raw = b"Bad\xffName".to_vec();
        volume.apply(
            ROOT,
            1,
            vec![
                Child {
                    name: raw.clone(),
                    ..child("x", Kind::File, 1)
                },
                child("lower.txt", Kind::File, 2),
            ],
        );
        assert_eq!(volume.name(1), &raw[..]);
        assert_eq!(volume.name(2), b"lower.txt");
        assert_eq!(volume.name_at[2], SAME);
        assert_eq!(find(&volume, text("bad\u{fffd}name"), 1).len(), 1);
    }
}
