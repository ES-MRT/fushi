//! Fushi's own index of file names, for search and tags (docs/indexing.md).
//!
//! An engine thread owns the work. Two workers at idle priority read folders and hand their entries back; the
//! engine applies them to the volume's table, queues the subfolders, marks each folder for live updates, and saves
//! each volume once the work settles. Searches read the tables under a read lock from any thread.

mod fold;
mod format;
mod volume;

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, Metadata};
use std::io::{self, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use crate::platform::{self, lock};
use volume::{Child, Prepared, ROOT, Volume};
pub use volume::{Hit, Kind, Match, Query};

/// The command-line switch of `locate`.
pub const LOCATE: &str = "--locate";

const WORKERS: usize = 2;
// Folders handed to the workers at once: enough to keep both busy, few enough that live events go first.
const IN_FLIGHT: usize = 16;
const SEARCH_THREADS: usize = 4;
// Live events gather this long, so a copy of many files reads its folder once (as `platform::burst`).
const GATHER: Duration = Duration::from_millis(100);
const BATTERY_CHECK: Duration = Duration::from_secs(30);
const SAVE_AFTER: Duration = Duration::from_secs(10);
// How often a folder without a live mark is checked for changes.
const RESCAN: Duration = Duration::from_secs(15 * 60);
// An index file no run has opened for this long belongs to a volume gone for good.
const STALE_FILE: Duration = Duration::from_secs(90 * 24 * 60 * 60);
const FIRST_BATCH: usize = 100;
const BATCH: usize = 2000;

/// How a file system is crawled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FsClass {
    /// On a local disk: crawled, watched and saved.
    Local,
    /// In memory (tmpfs, ramfs): crawled and watched, never saved, as it is empty after a reboot.
    Volatile,
    /// Network or FUSE: never crawled, as each read may wait on a server.
    Remote,
    /// Kernel views (proc, sysfs, cgroup, autofs …): never crawled.
    Pseudo,
    /// A Btrfs snapshot or another read-only copy of a tree: never crawled.
    Snapshot,
}

/// A file system as the index keys it: `id` is its `f_fsid` and its Btrfs subvolume (0 elsewhere), never
/// `st_dev`, which Btrfs renumbers at each mount.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fs {
    pub id: (u64, u64),
    pub class: FsClass,
    /// Where it is mounted.
    pub mount: PathBuf,
}

struct Root {
    path: PathBuf,
    id: (u64, u64),
    /// None for a volatile file system.
    file: Option<PathBuf>,
    /// The root's `st_dev`, only to stay on its file system while crawling.
    device: u64,
    volume: RwLock<Volume>,
    /// Its first crawl ended, or it came from a valid file.
    ready: AtomicBool,
    /// It reached `volume::MAX_ENTRIES`.
    full: AtomicBool,
    /// Its folder went away (an unmounted disk).
    gone: AtomicBool,
    /// Bumped when compaction renumbers the entries, so a search between batches knows its ids went stale.
    epoch: AtomicU64,
}

#[derive(Default)]
struct Counters {
    read: AtomicU64,
    checked: AtomicU64,
    saved: AtomicU64,
}

/// Whether the engine has nothing to do now, and how many roots it has taken.
#[derive(Default)]
struct Idle {
    state: Mutex<(bool, u64)>,
    changed: Condvar,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Job {
    /// List the folder; `verify` checks its existing subfolders too.
    Read { verify: bool },
    /// Compare the folder's stamp and list it only when it changed; `descend` checks its subfolders too.
    Check { descend: bool },
}

impl Job {
    fn deep(self) -> bool {
        match self {
            Job::Read { verify } => verify,
            Job::Check { descend } => descend,
        }
    }

    fn merge(self, other: Job) -> Job {
        match (self, other) {
            (Job::Check { .. }, Job::Check { .. }) => Job::Check {
                descend: self.deep() || other.deep(),
            },
            _ => Job::Read {
                verify: self.deep() || other.deep(),
            },
        }
    }
}

struct Work {
    root: usize,
    folder: u32,
    path: PathBuf,
    device: u64,
    /// The stored stamp, for a check.
    check: Option<i64>,
    job: Job,
}

enum Outcome {
    Same,
    /// The folder's stamp, its entries, and its own tags (they change its ctime, so its stamp, not its parent's).
    Listed(i64, Vec<Child>, Vec<String>),
    Gone,
}

enum Message {
    /// A root and its file system as a test gives them.
    #[cfg(test)]
    Add(PathBuf, Fs),
    /// A folder the user opened: its volume is classified and added.
    Open(PathBuf),
    /// A folder whose entries Fushi itself changed: read again now.
    Refresh(PathBuf),
    /// A live mark's token and whether the folder itself changed, or None when events were lost.
    Watch(Option<(u64, bool)>),
    Done(Work, io::Result<Outcome>),
    Flush(Sender<()>),
    Stop,
}

#[derive(Clone, Copy)]
struct Config {
    save_after: Duration,
    rescan: Duration,
}

/// The handle searches go through; dropping it saves what changed and stops the engine.
pub struct Index {
    roots: Arc<RwLock<Vec<Arc<Root>>>>,
    engine: Sender<Message>,
    counters: Arc<Counters>,
    idle: Arc<Idle>,
    adds: AtomicU64,
    /// The last folder `add_root` sent, so a window that renders often sends it once.
    last_opened: Mutex<PathBuf>,
    thread: Option<JoinHandle<()>>,
}

fn read<T>(lock: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    lock.read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn write<T>(lock: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    lock.write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
}

/// `$XDG_CACHE_HOME/fushi/index`, as the Base Directory spec places caches.
fn cache_dir() -> Option<PathBuf> {
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| Some(home()?.join(".cache")))?;
    Some(cache.join("fushi").join("index"))
}

fn nanoseconds(seconds: i64, nanoseconds: i64) -> i64 {
    seconds
        .saturating_mul(1_000_000_000)
        .saturating_add(nanoseconds)
}

/// A file's mtime; for a folder `max(mtime, ctime)`, which changes when an entry is added, removed or renamed.
fn stamp(metadata: &Metadata) -> i64 {
    let modified = nanoseconds(metadata.mtime(), metadata.mtime_nsec());
    match metadata.is_dir() {
        true => modified.max(nanoseconds(metadata.ctime(), metadata.ctime_nsec())),
        false => modified,
    }
}

/// The entries of `dir` the index keeps. Hidden ones are left out as the listing hides them (a dot name, a name
/// in the folder's `.hidden`, the platform's hidden flag); a folder on another device than `device` is a mount
/// point or another subvolume, listed and never entered.
fn list(dir: &Path, device: u64) -> io::Result<Vec<Child>> {
    let hidden = fs::read_to_string(dir.join(".hidden")).unwrap_or_default();
    let hidden = crate::folder::hidden_names(&hidden);
    let mut children = Vec::new();
    for entry in fs::read_dir(dir)? {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name();
        if name.as_bytes().starts_with(b".")
            || name.to_str().is_some_and(|name| hidden.contains(name))
        {
            continue;
        }
        // Relative to the folder and without following a link: one fstatat.
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if platform::hidden_flag(&metadata) {
            continue;
        }
        let file_type = metadata.file_type();
        let kind = if file_type.is_dir() {
            Kind::Folder
        } else if file_type.is_file() {
            Kind::File
        } else if file_type.is_symlink() {
            Kind::Link
        } else {
            Kind::Other
        };
        let mount = kind == Kind::Folder && metadata.dev() != device;
        children.push(Child {
            // The attribute calls follow links and enter mounts, which may lead to a dead network share.
            tags: match kind == Kind::Link || mount {
                true => Vec::new(),
                false => platform::tags(&entry.path()),
            },
            name: name.into_vec(),
            kind,
            mount,
            size: metadata.len(),
            blocks: metadata.blocks(),
            stamp: stamp(&metadata),
        });
    }
    Ok(children)
}

fn visit(work: &Work) -> io::Result<Outcome> {
    let metadata = match fs::symlink_metadata(&work.path) {
        Ok(metadata) if metadata.is_dir() => metadata,
        Ok(_) => return Ok(Outcome::Gone),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(Outcome::Gone);
        }
        Err(error) => return Err(error),
    };
    // Taken before the read, so a change during the read shows at the next check.
    let stamp = stamp(&metadata);
    if work.check == Some(stamp) {
        return Ok(Outcome::Same);
    }
    let children = list(&work.path, work.device)?;
    Ok(Outcome::Listed(stamp, children, platform::tags(&work.path)))
}

fn worker(jobs: Arc<Mutex<Receiver<Work>>>, engine: Sender<Message>) {
    platform::idle_priority();
    loop {
        let Ok(work) = lock(&jobs).recv() else { return };
        let outcome = visit(&work);
        if engine.send(Message::Done(work, outcome)).is_err() {
            return;
        }
    }
}

/// Writes `bytes` over `file` so a crash leaves the old file or the new one, never a mix: a private temporary
/// file, fsync, rename, fsync of the folder.
fn write_atomic(file: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = file.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    let mut temporary = file.as_os_str().to_owned();
    temporary.push(format!(".tmp{}", std::process::id()));
    let temporary = PathBuf::from(temporary);
    let written = (|| {
        let mut out = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)?;
        out.write_all(bytes)?;
        out.sync_all()?;
        fs::rename(&temporary, file)?;
        fs::File::open(dir)?.sync_all()
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

/// Deletes index files of volumes not seen for `STALE_FILE` and temporary files a crash left behind.
fn prune(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name();
        let age = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| SystemTime::now().duration_since(modified).ok())
            .unwrap_or_default();
        let temporary = name.to_string_lossy().contains(".idx.tmp");
        if (temporary && age > Duration::from_secs(24 * 60 * 60))
            || (!temporary && age > STALE_FILE)
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// The folder the index crawls for a volume: the home folder on the home's file system (never other users'
/// homes, nor the rest of a system volume), else the volume's mount point. `home` is the home folder and its
/// file system's id; the id, not the path, decides, as macOS mounts the home under /System/Volumes/Data.
fn crawl_root(fs: &Fs, home: Option<&(PathBuf, (u64, u64))>) -> PathBuf {
    match home {
        Some((home, id)) if *id == fs.id => home.clone(),
        _ => fs.mount.clone(),
    }
}

impl Index {
    fn new(cache: Option<PathBuf>, config: Config) -> Self {
        let (engine, inbox) = mpsc::channel();
        let (work, jobs) = mpsc::channel();
        let jobs = Arc::new(Mutex::new(jobs));
        for _ in 0..WORKERS {
            let (jobs, engine) = (jobs.clone(), engine.clone());
            std::thread::spawn(move || worker(jobs, engine));
        }
        let watch_inbox = engine.clone();
        let watch = platform::IndexWatch::new(move |token| {
            let _ = watch_inbox.send(Message::Watch(token));
        })
        .ok();
        let (roots, counters, idle) = (Arc::default(), Arc::default(), Arc::default());
        let state = Engine {
            roots: Arc::clone(&roots),
            counters: Arc::clone(&counters),
            idle: Arc::clone(&idle),
            config,
            cache,
            work,
            jobs: HashMap::new(),
            live: VecDeque::new(),
            crawl: VecDeque::new(),
            pending: Vec::new(),
            generation: Vec::new(),
            dirty: Vec::new(),
            in_flight: 0,
            gathered: HashSet::new(),
            gathered_since: None,
            watch,
            marked: HashSet::new(),
            unwatched: HashSet::new(),
            changed_at: Instant::now(),
            battery: (false, None),
            rescan_at: Instant::now() + config.rescan,
            added: 0,
            home: None,
            opened: HashSet::new(),
        };
        Self {
            roots,
            engine,
            counters,
            idle,
            adds: AtomicU64::new(0),
            last_opened: Mutex::default(),
            thread: Some(std::thread::spawn(move || state.run(inbox))),
        }
    }

    #[cfg(test)]
    fn add(&self, root: PathBuf, fs: Fs) {
        self.adds.fetch_add(1, Ordering::SeqCst);
        let _ = self.engine.send(Message::Add(root, fs));
    }

    /// Indexes the volume that holds `path` (docs/indexing.md, «What is indexed»), once; a network, FUSE, kernel or
    /// snapshot file system is left out. It only sends `path` to the engine, so a window may call it on each render.
    pub fn add_root(&self, path: &Path) {
        let mut last = lock(&self.last_opened);
        if *last != path {
            path.clone_into(&mut last);
            self.adds.fetch_add(1, Ordering::SeqCst);
            let _ = self.engine.send(Message::Open(path.to_path_buf()));
        }
    }

    /// Reads the folder that holds `path` again now, after Fushi changed `path` (its tags, say), without waiting
    /// for a live event or a periodic check.
    pub fn refresh(&self, path: &Path) {
        let _ = self.engine.send(Message::Refresh(path.to_path_buf()));
    }

    /// The ready root that covers `path` and the entry `path` is in it; None when the index cannot answer for it.
    fn covering(&self, path: &Path) -> Option<(Arc<Root>, u32)> {
        let roots = read(&self.roots);
        roots.iter().find_map(|root| {
            let relative = path.strip_prefix(&root.path).ok()?;
            let usable = root.ready.load(Ordering::Relaxed)
                && !root.full.load(Ordering::Relaxed)
                && !root.gone.load(Ordering::Relaxed);
            let id = usable
                .then(|| read(&root.volume).lookup(relative))
                .flatten()?;
            Some((root.clone(), id))
        })
    }

    /// Bytes, bytes on disk and items of the indexed `path` and all it holds (`Volume::measure`). Hidden items are
    /// not indexed and a file's size is that of its folder's last read, so Get Info shows this first and the
    /// walk's exact count after it.
    pub fn measure(&self, path: &Path) -> Option<(u64, u64, u64)> {
        let (root, id) = self.covering(path)?;
        Some(read(&root.volume).measure(id))
    }

    /// The tags of the items inside `scope`, or None when the index does not cover it.
    pub fn tags_within(&self, scope: &Path) -> Option<Vec<String>> {
        let (root, id) = self.covering(scope)?;
        let volume = read(&root.volume);
        Some(
            volume
                .tags_within(id)
                .into_iter()
                .map(str::to_owned)
                .collect(),
        )
    }

    /// The roots the index answers for completely, which a walk may skip.
    pub fn covered(&self) -> Vec<PathBuf> {
        read(&self.roots)
            .iter()
            .filter(|root| {
                root.ready.load(Ordering::Relaxed)
                    && !root.full.load(Ordering::Relaxed)
                    && !root.gone.load(Ordering::Relaxed)
            })
            .map(|root| root.path.clone())
            .collect()
    }

    /// Blocks until every root added so far has been crawled or checked, or the crawl waits for mains power.
    fn wait_idle(&self) {
        let wanted = self.adds.load(Ordering::SeqCst);
        let mut state = lock(&self.idle.state);
        while !(state.0 && state.1 >= wanted) {
            state = self
                .idle
                .changed
                .wait(state)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    /// Saves every volume that changed, and returns once it is on disk.
    fn flush(&self) {
        let (done, wait) = mpsc::channel();
        if self.engine.send(Message::Flush(done)).is_ok() {
            let _ = wait.recv();
        }
    }

    /// Streams the items that match `query` to `found` in batches (100 first, then 2,000), shallow ones first,
    /// until `found` returns false; `found` runs with no lock held. Returns whether the index covers all of
    /// `query.scope`; when false the caller walks the disk as well.
    pub fn search(&self, query: &Query, mut found: impl FnMut(Vec<Hit>) -> bool) -> bool {
        let prepared = Prepared::new(query);
        let roots: Vec<Arc<Root>> = read(&self.roots)
            .iter()
            .filter(|root| !root.gone.load(Ordering::Relaxed))
            .cloned()
            .collect();
        let mut complete = false;
        let mut batch = FIRST_BATCH;
        for root in roots {
            let volume = read(&root.volume);
            let epoch = root.epoch.load(Ordering::Relaxed);
            let scope = match &query.scope {
                None => Some(ROOT),
                Some(scope) => match scope.strip_prefix(&root.path) {
                    Ok(relative) => {
                        let found = volume.lookup(relative);
                        complete |= found.is_some()
                            && root.ready.load(Ordering::Relaxed)
                            && !root.full.load(Ordering::Relaxed);
                        found
                    }
                    Err(_) => root.path.starts_with(scope).then_some(ROOT),
                },
            };
            let Some(scope) = scope else { continue };
            let ids = volume.find(&prepared, scope, SEARCH_THREADS);
            drop(volume);
            let mut rest = &ids[..];
            while !rest.is_empty() {
                let (now, later) = rest.split_at(batch.min(rest.len()));
                batch = BATCH;
                let hits: Vec<Hit> = {
                    let volume = read(&root.volume);
                    if root.epoch.load(Ordering::Relaxed) != epoch {
                        // Compacted meanwhile: what is left comes from the caller's walk.
                        return false;
                    }
                    now.iter()
                        .filter(|&&id| volume.alive(id))
                        .map(|&id| volume.hit(&root.path, id))
                        .collect()
                };
                if !found(hits) {
                    return complete;
                }
                rest = later;
            }
        }
        complete
    }

    /// Every tag some indexed item carries.
    pub fn known_tags(&self) -> Vec<String> {
        let mut tags: Vec<String> = Vec::new();
        for root in read(&self.roots).iter() {
            for tag in read(&root.volume).tags_in_use() {
                if !tags.iter().any(|known| known == tag) {
                    tags.push(tag.to_owned());
                }
            }
        }
        tags
    }
}

impl Drop for Index {
    fn drop(&mut self) {
        let _ = self.engine.send(Message::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Engine {
    roots: Arc<RwLock<Vec<Arc<Root>>>>,
    counters: Arc<Counters>,
    idle: Arc<Idle>,
    config: Config,
    cache: Option<PathBuf>,
    work: Sender<Work>,
    /// Each queued folder once, with its merged job.
    jobs: HashMap<(usize, u32), Job>,
    /// Live events go before the crawl; both may hold a folder whose job already ran.
    live: VecDeque<(usize, u32)>,
    crawl: VecDeque<(usize, u32)>,
    /// Per root: jobs queued or in flight.
    pending: Vec<usize>,
    /// Per root: bumped when its ids change, so tokens of older marks are known.
    generation: Vec<u32>,
    dirty: Vec<bool>,
    in_flight: usize,
    gathered: HashSet<(usize, u32)>,
    gathered_since: Option<Instant>,
    watch: Option<platform::IndexWatch>,
    marked: HashSet<u64>,
    /// Folders without a live mark, checked every `Config::rescan`.
    unwatched: HashSet<(usize, u32)>,
    changed_at: Instant,
    battery: (bool, Option<Instant>),
    rescan_at: Instant,
    added: u64,
    /// The folders `Open` classified; cleared when a volume goes, so opening it again adds it back.
    opened: HashSet<PathBuf>,
    /// The home folder and its file system's id, read on the first `Open`.
    home: Option<Option<(PathBuf, (u64, u64))>>,
}

// A token packs the root (8 bits), its generation (24 bits) and the folder id.
fn token(root: usize, generation: u32, folder: u32) -> u64 {
    (root as u64) << 56 | u64::from(generation & 0xff_ffff) << 32 | u64::from(folder)
}

impl Engine {
    fn run(mut self, inbox: Receiver<Message>) {
        loop {
            self.dispatch();
            self.publish_idle();
            let wait = match self.gathered_since {
                Some(since) => GATHER.saturating_sub(since.elapsed()),
                None => Duration::from_secs(1),
            };
            match inbox.recv_timeout(wait) {
                #[cfg(test)]
                Ok(Message::Add(path, fs)) => {
                    self.add(path, fs);
                    self.added += 1;
                }
                Ok(Message::Open(path)) => {
                    if self.opened.insert(path.clone())
                        && let Some(fs) = platform::index_volume(&path)
                        && matches!(fs.class, FsClass::Local | FsClass::Volatile)
                    {
                        let home = self.home.get_or_insert_with(|| {
                            let home = home()?;
                            let id = platform::index_volume(&home)?.id;
                            Some((home, id))
                        });
                        let root = crawl_root(&fs, home.as_ref());
                        self.add(root, fs);
                    }
                    self.added += 1;
                }
                Ok(Message::Refresh(path)) => self.refresh(&path),
                Ok(Message::Watch(token)) => self.changed(token),
                Ok(Message::Done(work, outcome)) => self.done(work, outcome),
                Ok(Message::Flush(done)) => {
                    self.save(true);
                    let _ = done.send(());
                }
                Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {}
            }
            self.tick();
        }
        self.save(true);
    }

    fn root(&self, index: usize) -> Arc<Root> {
        read(&self.roots)[index].clone()
    }

    fn on_battery(&mut self) -> bool {
        if self
            .battery
            .1
            .is_none_or(|at| at.elapsed() >= BATTERY_CHECK)
        {
            self.battery = (platform::on_battery(), Some(Instant::now()));
        }
        self.battery.0
    }

    /// Nothing runs and nothing would start now.
    fn quiet(&mut self) -> bool {
        self.in_flight == 0
            && self.gathered.is_empty()
            && self.live.is_empty()
            && (self.jobs.is_empty() || self.on_battery())
    }

    fn publish_idle(&mut self) {
        let idle = self.quiet();
        let mut state = lock(&self.idle.state);
        if *state != (idle, self.added) {
            *state = (idle, self.added);
            self.idle.changed.notify_all();
        }
    }

    fn queue(&mut self, root: usize, folder: u32, job: Job, live: bool) {
        match self.jobs.entry((root, folder)) {
            Entry::Occupied(mut queued) => {
                let merged = queued.get().merge(job);
                queued.insert(merged);
                if !live {
                    return;
                }
            }
            Entry::Vacant(slot) => {
                slot.insert(job);
                self.pending[root] += 1;
            }
        }
        match live {
            true => self.live.push_back((root, folder)),
            false => self.crawl.push_back((root, folder)),
        }
    }

    fn finish(&mut self, root: usize) {
        self.pending[root] -= 1;
        if self.pending[root] == 0 {
            self.root(root).ready.store(true, Ordering::Relaxed);
        }
    }

    fn dispatch(&mut self) {
        while self.in_flight < IN_FLIGHT {
            let key = match self.live.pop_front() {
                Some(key) => key,
                None if self.crawl.is_empty() || self.on_battery() => break,
                None => match self.crawl.pop_front() {
                    Some(key) => key,
                    None => break,
                },
            };
            let Some(job) = self.jobs.remove(&key) else {
                continue;
            };
            let (index, folder) = key;
            let root = self.root(index);
            let target = {
                let volume = read(&root.volume);
                (!root.gone.load(Ordering::Relaxed) && volume.entered(folder)).then(|| {
                    let check = matches!(job, Job::Check { .. }).then(|| volume.stamp(folder));
                    (volume.path(&root.path, folder), check)
                })
            };
            let Some((path, check)) = target else {
                self.finish(index);
                continue;
            };
            self.mark(index, folder, &path);
            let work = Work {
                root: index,
                folder,
                path,
                device: root.device,
                check,
                job,
            };
            if self.work.send(work).is_err() {
                return;
            }
            self.in_flight += 1;
        }
    }

    fn done(&mut self, work: Work, outcome: io::Result<Outcome>) {
        self.in_flight -= 1;
        let root = self.root(work.root);
        match outcome {
            // Unreadable now (permissions, an I/O error): the entry stays as it was.
            Err(_) => {}
            Ok(Outcome::Gone) if work.folder == ROOT => self.lose(work.root),
            Ok(Outcome::Gone) => {
                let removed = write(&root.volume).forget(work.folder);
                self.unmark(work.root, &removed);
                self.touch(work.root);
            }
            Ok(Outcome::Same) => {
                self.counters.checked.fetch_add(1, Ordering::Relaxed);
                if work.job.deep() {
                    let subfolders = read(&root.volume).subfolders(work.folder);
                    for folder in subfolders {
                        self.queue(work.root, folder, Job::Check { descend: true }, false);
                    }
                }
            }
            Ok(Outcome::Listed(stamp, children, own_tags)) => {
                if work.check.is_some() {
                    self.counters.checked.fetch_add(1, Ordering::Relaxed);
                }
                self.counters.read.fetch_add(1, Ordering::Relaxed);
                let applied = {
                    let mut volume = write(&root.volume);
                    if work.folder != ROOT {
                        volume.set_tags(work.folder, &own_tags);
                    }
                    volume.apply(work.folder, stamp, children)
                };
                if applied.truncated {
                    root.full.store(true, Ordering::Relaxed);
                }
                self.unmark(work.root, &applied.removed);
                for (folder, changed) in applied.subfolders {
                    match changed {
                        true => self.queue(work.root, folder, Job::Read { verify: true }, false),
                        false if work.job.deep() => {
                            self.queue(work.root, folder, Job::Check { descend: true }, false)
                        }
                        false => {}
                    }
                }
                self.touch(work.root);
            }
        }
        self.finish(work.root);
    }

    /// The root's folder went away: save it, free its table and stop watching it until it comes back.
    fn lose(&mut self, index: usize) {
        let root = self.root(index);
        self.save_root(index);
        root.gone.store(true, Ordering::Relaxed);
        root.ready.store(false, Ordering::Relaxed);
        *write(&root.volume) = Volume::default();
        self.forget_marks(index);
        self.opened.clear();
    }

    fn touch(&mut self, root: usize) {
        self.dirty[root] = true;
        self.changed_at = Instant::now();
    }

    fn mark(&mut self, root: usize, folder: u32, path: &Path) {
        let token = token(root, self.generation[root], folder);
        if self.marked.contains(&token) || self.unwatched.contains(&(root, folder)) {
            return;
        }
        match &self.watch {
            Some(watch) if watch.add(path, token) => self.marked.insert(token),
            _ => self.unwatched.insert((root, folder)),
        };
    }

    fn unmark(&mut self, root: usize, folders: &[u32]) {
        for &folder in folders {
            let token = token(root, self.generation[root], folder);
            if self.marked.remove(&token)
                && let Some(watch) = &self.watch
            {
                watch.remove(token);
            }
            self.unwatched.remove(&(root, folder));
        }
    }

    fn forget_marks(&mut self, root: usize) {
        let mine: Vec<u64> = self
            .marked
            .iter()
            .copied()
            .filter(|token| (token >> 56) as usize == root)
            .collect();
        for token in mine {
            self.marked.remove(&token);
            if let Some(watch) = &self.watch {
                watch.remove(token);
            }
        }
        self.unwatched.retain(|&(index, _)| index != root);
    }

    fn refresh(&mut self, path: &Path) {
        let Some(folder) = path.parent() else { return };
        let roots: Vec<Arc<Root>> = read(&self.roots).clone();
        for (index, root) in roots.iter().enumerate() {
            let Ok(relative) = folder.strip_prefix(&root.path) else {
                continue;
            };
            let found = read(&root.volume).lookup(relative);
            if let Some(id) = found.filter(|_| !root.gone.load(Ordering::Relaxed)) {
                self.queue(index, id, Job::Read { verify: false }, true);
            }
        }
    }

    fn changed(&mut self, token: Option<(u64, bool)>) {
        let Some((token, own)) = token else {
            // Events were lost: every folder's stamp is checked again.
            for root in 0..self.pending.len() {
                self.queue(root, ROOT, Job::Check { descend: true }, true);
            }
            return;
        };
        let (root, generation, folder) = (
            (token >> 56) as usize,
            (token >> 32) as u32 & 0xff_ffff,
            token as u32,
        );
        if root >= self.generation.len() {
            return;
        }
        if generation != self.generation[root] & 0xff_ffff {
            self.queue(root, ROOT, Job::Check { descend: true }, true);
            return;
        }
        self.gathered.insert((root, folder));
        if own && folder != ROOT {
            // Its own attributes (tags) or place changed: the entry lives in its parent's listing.
            let parent = read(&read(&self.roots)[root].volume).parent[folder as usize];
            self.gathered.insert((root, parent));
        }
        self.gathered_since.get_or_insert_with(Instant::now);
    }

    fn tick(&mut self) {
        let now = Instant::now();
        if self
            .gathered_since
            .is_some_and(|since| now.duration_since(since) >= GATHER)
        {
            self.gathered_since = None;
            for (root, folder) in std::mem::take(&mut self.gathered) {
                self.queue(root, folder, Job::Read { verify: false }, true);
            }
        }
        if now >= self.rescan_at {
            self.rescan_at = now + self.config.rescan;
            let unwatched: Vec<(usize, u32)> = self.unwatched.iter().copied().collect();
            for (root, folder) in unwatched {
                self.queue(root, folder, Job::Check { descend: false }, false);
            }
        }
        if self.dirty.contains(&true)
            && self.quiet()
            && now.duration_since(self.changed_at) >= self.config.save_after
        {
            self.save(false);
        }
    }

    fn add(&mut self, path: PathBuf, fs: Fs) {
        let existing = read(&self.roots).iter().position(|root| root.id == fs.id);
        if existing.is_some_and(|index| !self.root(index).gone.load(Ordering::Relaxed)) {
            return;
        }
        let Ok(metadata) = fs::metadata(&path) else {
            return;
        };
        let file = match (fs.class, &self.cache) {
            (FsClass::Local, Some(cache)) => {
                Some(cache.join(format!("{:016x}-{:016x}.idx", fs.id.0, fs.id.1)))
            }
            _ => None,
        };
        let saved = file.as_ref().and_then(|file| {
            let bytes = fs::read(file).ok()?;
            let saved =
                format::decode(&bytes).filter(|saved| saved.id == fs.id && saved.root == path);
            match &saved {
                // Damaged, of another version or of another folder: rebuilt from the disk.
                None => _ = fs::remove_file(file),
                // Its mtime says when the volume was last seen (`prune`).
                Some(_) => {
                    let opened = fs::File::options().append(true).open(file);
                    let _ = opened.and_then(|opened| opened.set_modified(SystemTime::now()));
                }
            }
            saved
        });
        let root = Arc::new(Root {
            ready: AtomicBool::new(saved.is_some()),
            volume: RwLock::new(saved.map_or_else(Volume::default, |saved| saved.volume)),
            path,
            id: fs.id,
            file,
            device: metadata.dev(),
            full: AtomicBool::new(false),
            gone: AtomicBool::new(false),
            epoch: AtomicU64::new(0),
        });
        let index = match existing {
            Some(index) => {
                self.forget_marks(index);
                write(&self.roots)[index] = root;
                self.generation[index] = self.generation[index].wrapping_add(1);
                index
            }
            None => {
                let mut roots = write(&self.roots);
                if roots.len() > usize::from(u8::MAX) {
                    return;
                }
                roots.push(root);
                self.pending.push(0);
                self.generation.push(0);
                self.dirty.push(false);
                roots.len() - 1
            }
        };
        self.queue(index, ROOT, Job::Check { descend: true }, false);
    }

    fn save_root(&mut self, index: usize) {
        if !self.dirty[index] {
            return;
        }
        let root = self.root(index);
        // Compaction: the saved form leaves dead entries and old names out. Only with no job queued, as jobs
        // hold ids.
        let wasteful = {
            let volume = read(&root.volume);
            volume.slots() - volume.live() > volume.live() / 4
        } && self.jobs.is_empty()
            && self.in_flight == 0;
        if root.file.is_none() && !wasteful {
            self.dirty[index] = false;
            return;
        }
        let bytes = format::encode(root.id, &root.path, &read(&root.volume));
        if let Some(file) = &root.file {
            if write_atomic(file, &bytes).is_err() {
                // Kept dirty: the next quiet moment tries again; the old file stays whole.
                self.changed_at = Instant::now();
                return;
            }
            self.counters.saved.fetch_add(1, Ordering::Relaxed);
        }
        self.dirty[index] = false;
        if wasteful {
            let Some(saved) = format::decode(&bytes) else {
                return;
            };
            {
                let mut volume = write(&root.volume);
                *volume = saved.volume;
                root.epoch.fetch_add(1, Ordering::Relaxed);
            }
            self.forget_marks(index);
            self.generation[index] = self.generation[index].wrapping_add(1);
            let folders: Vec<(u32, PathBuf)> = {
                let volume = read(&root.volume);
                volume
                    .folders()
                    .into_iter()
                    .map(|id| (id, volume.path(&root.path, id)))
                    .collect()
            };
            for (folder, path) in folders {
                self.mark(index, folder, &path);
            }
        }
    }

    /// Saves each changed volume; `always` also during a crawl (a flush or the end).
    fn save(&mut self, always: bool) {
        if !always && !self.quiet() {
            return;
        }
        for index in 0..self.dirty.len() {
            self.save_root(index);
        }
    }
}

static INDEX: OnceLock<Index> = OnceLock::new();

/// Starts the index once for this process and adds the home folder's volume.
pub fn start() {
    INDEX.get_or_init(|| {
        let cache = cache_dir();
        if let Some(cache) = &cache {
            prune(cache);
        }
        let index = Index::new(
            cache,
            Config {
                save_after: SAVE_AFTER,
                rescan: RESCAN,
            },
        );
        if let Some(home) = home() {
            index.add_root(&home);
        }
        index
    });
}

/// Indexes the volume that holds `path`, when the index runs; see `Index::add_root`.
pub fn add_root(path: &Path) {
    if let Some(index) = INDEX.get() {
        index.add_root(path);
    }
}

/// See `Index::search`; false when the index does not run.
pub fn search(query: &Query, found: impl FnMut(Vec<Hit>) -> bool) -> bool {
    INDEX.get().is_some_and(|index| index.search(query, found))
}

/// See `Index::known_tags`.
pub fn known_tags() -> Vec<String> {
    INDEX.get().map_or_else(Vec::new, Index::known_tags)
}

/// See `Index::refresh`.
pub fn refresh(path: &Path) {
    if let Some(index) = INDEX.get() {
        index.refresh(path);
    }
}

/// See `Index::measure`.
pub fn measure(path: &Path) -> Option<(u64, u64, u64)> {
    INDEX.get()?.measure(path)
}

/// See `Index::tags_within`.
pub fn tags_within(scope: &Path) -> Option<Vec<String>> {
    INDEX.get()?.tags_within(scope)
}

/// See `Index::covered`.
pub fn covered() -> Vec<PathBuf> {
    INDEX.get().map_or_else(Vec::new, Index::covered)
}

/// Saves every changed volume now, as before the app quits.
pub fn flush() {
    if let Some(index) = INDEX.get() {
        index.flush();
    }
}

/// `fushi --locate [--prefix] [--files] [--folders] [--tag TAG] [--in FOLDER] [--tags] [WORDS…]`: brings the index
/// up to date, prints each match's path, or every known tag with `--tags`, and a line of numbers on stderr. A
/// diagnostic and benchmark entry for the index (docs/indexing.md, «Checking it»).
pub fn locate(arguments: &[String]) -> i32 {
    let mut query = Query::default();
    let mut words = Vec::new();
    let mut tags = false;
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--prefix" => query.mode = Match::Prefix,
            "--files" => query.kinds |= Kind::File.bit(),
            "--folders" => query.kinds |= Kind::Folder.bit(),
            "--tag" => query.tag = arguments.next().cloned(),
            "--in" => query.scope = arguments.next().map(PathBuf::from),
            "--tags" => tags = true,
            word => words.push(word.to_owned()),
        }
    }
    query.text = words.join(" ");
    start();
    let Some(index) = INDEX.get() else { return 1 };
    if let Some(scope) = &query.scope {
        add_root(scope);
    }
    let begun = Instant::now();
    index.wait_idle();
    let updated = begun.elapsed();
    let begun = Instant::now();
    let mut out = io::stdout().lock();
    let mut count = 0;
    let complete = match tags {
        true => {
            for tag in known_tags() {
                count += 1;
                let _ = writeln!(out, "{tag}");
            }
            true
        }
        false => search(&query, |hits| {
            count += hits.len();
            hits.iter()
                .all(|hit| writeln!(out, "{}", hit.path.display()).is_ok())
        }),
    };
    let searched = begun.elapsed();
    flush();
    let roots = read(&index.roots);
    let (names, bytes) = roots.iter().fold((0, 0), |(names, bytes), root| {
        let volume = read(&root.volume);
        (names + volume.live(), bytes + volume.bytes())
    });
    eprintln!(
        "found={count} complete={complete} search_ms={:.2} update_ms={} volumes={} names={names} ram_bytes={bytes} \
         folders_read={} folders_checked={} saves={}",
        searched.as_secs_f64() * 1000.0,
        updated.as_millis(),
        roots.len(),
        index.counters.read.load(Ordering::Relaxed),
        index.counters.checked.load(Ordering::Relaxed),
        index.counters.saved.load(Ordering::Relaxed),
    );
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch folder deleted when the test ends, pass or fail.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("fushi-index-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn index(cache: &Path) -> Index {
        Index::new(
            Some(cache.to_path_buf()),
            Config {
                save_after: Duration::ZERO,
                rescan: Duration::from_secs(3600),
            },
        )
    }

    fn local(root: &Path) -> Fs {
        Fs {
            id: (7, 1),
            class: FsClass::Local,
            mount: root.to_path_buf(),
        }
    }

    fn names(index: &Index, query: Query) -> Vec<String> {
        let mut names = Vec::new();
        index.search(&query, |hits| {
            names.extend(
                hits.into_iter()
                    .map(|hit| hit.path.file_name().unwrap().to_string_lossy().into_owned()),
            );
            true
        });
        names.sort();
        names
    }

    fn text(text: &str) -> Query {
        Query {
            text: text.into(),
            ..Query::default()
        }
    }

    /// root/{Docs/{Ünïcode.txt, Deep/report.pdf, Secret.txt}, readme.md, .git/config} with Docs/.hidden naming
    /// Secret.txt.
    fn tree(root: &Path) {
        fs::create_dir_all(root.join("Docs/Deep")).unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        for file in [
            "Docs/Ünïcode.txt",
            "Docs/Deep/report.pdf",
            "Docs/Secret.txt",
            "readme.md",
            ".git/config",
        ] {
            fs::write(root.join(file), file).unwrap();
        }
        fs::write(root.join("Docs/.hidden"), "Secret.txt\n").unwrap();
    }

    #[test]
    fn a_crawl_indexes_names_and_leaves_hidden_items_out() {
        let scratch = Scratch::new("crawl");
        let root = scratch.0.join("root");
        tree(&root);
        let index = index(&scratch.0.join("cache"));
        index.add(root.clone(), local(&root));
        index.wait_idle();
        assert_eq!(names(&index, text("unicode")), ["Ünïcode.txt"]);
        assert_eq!(
            names(&index, text("")),
            ["Deep", "Docs", "readme.md", "report.pdf", "Ünïcode.txt"]
        );
        assert!(
            names(&index, text("secret")).is_empty() && names(&index, text("config")).is_empty()
        );
        let scoped = |folder: &str| Query {
            scope: Some(root.join(folder)),
            ..text("")
        };
        assert_eq!(names(&index, scoped("Docs/Deep")), ["report.pdf"]);
        assert!(index.search(&scoped("Docs/Deep"), |_| true));
        assert!(
            !index.search(&scoped(".git"), |_| true),
            "a hidden folder is not covered"
        );
        assert!(
            !index.search(&text("readme"), |_| true),
            "no scope: not everything is indexed"
        );
        let mut first = Vec::new();
        index.search(&text(""), |hits| {
            first = hits;
            false
        });
        assert_eq!(first.len(), 5);
    }

    #[test]
    fn a_restart_reads_only_folders_whose_stamp_changed() {
        let scratch = Scratch::new("resume");
        let root = scratch.0.join("root");
        let cache = scratch.0.join("cache");
        tree(&root);
        let first = index(&cache);
        first.add(root.clone(), local(&root));
        first.wait_idle();
        assert_eq!(first.counters.read.load(Ordering::Relaxed), 3);
        drop(first);
        let file = cache.join(format!("{:016x}-{:016x}.idx", 7, 1));
        let mode = fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(
            (
                mode & 0o777,
                fs::metadata(&cache).unwrap().permissions().mode() & 0o777
            ),
            (0o600, 0o700)
        );

        // Unchanged: every folder is checked, none is read.
        let second = index(&cache);
        assert!(
            names(&second, text("")).is_empty(),
            "nothing before the root is added"
        );
        second.add(root.clone(), local(&root));
        second.wait_idle();
        assert_eq!(second.counters.read.load(Ordering::Relaxed), 0);
        assert_eq!(second.counters.checked.load(Ordering::Relaxed), 3);
        assert_eq!(names(&second, text("report")), ["report.pdf"]);
        drop(second);

        // A file added in Docs/Deep reads Deep alone; Deep removed reads Docs alone.
        fs::write(root.join("Docs/Deep/new.txt"), "").unwrap();
        let third = index(&cache);
        third.add(root.clone(), local(&root));
        third.wait_idle();
        assert_eq!(third.counters.read.load(Ordering::Relaxed), 1);
        assert_eq!(names(&third, text("new")), ["new.txt"]);
        drop(third);
        fs::remove_dir_all(root.join("Docs/Deep")).unwrap();
        let fourth = index(&cache);
        fourth.add(root.clone(), local(&root));
        fourth.wait_idle();
        assert_eq!(fourth.counters.read.load(Ordering::Relaxed), 1);
        assert!(names(&fourth, text("report")).is_empty());
    }

    #[test]
    fn a_damaged_file_is_rebuilt_from_the_disk() {
        let scratch = Scratch::new("damaged");
        let root = scratch.0.join("root");
        let cache = scratch.0.join("cache");
        tree(&root);
        fs::create_dir_all(&cache).unwrap();
        let file = cache.join(format!("{:016x}-{:016x}.idx", 7, 1));
        fs::write(&file, b"FUSHIIDX garbage").unwrap();
        let index = index(&cache);
        index.add(root.clone(), local(&root));
        index.wait_idle();
        assert_eq!(index.counters.read.load(Ordering::Relaxed), 3);
        index.flush();
        let saved = format::decode(&fs::read(&file).unwrap()).unwrap();
        assert_eq!((saved.id, saved.root), ((7, 1), root));
    }

    #[test]
    fn live_changes_reach_the_index() {
        let scratch = Scratch::new("live");
        let root = scratch.0.join("root");
        tree(&root);
        let index = index(&scratch.0.join("cache"));
        index.add(root.clone(), local(&root));
        index.wait_idle();
        let live = !read(&index.roots).is_empty() && platform::IndexWatch::new(|_| {}).is_ok();
        if !live {
            // macOS has no live marks (docs/indexing.md): its folders are checked every `RESCAN`.
            return;
        }
        fs::write(root.join("Docs/arrived.txt"), "").unwrap();
        fs::remove_file(root.join("readme.md")).unwrap();
        let begun = Instant::now();
        while names(&index, text("arrived")).is_empty() || !names(&index, text("readme")).is_empty()
        {
            assert!(begun.elapsed() < Duration::from_secs(5), "no live update");
            std::thread::sleep(Duration::from_millis(20));
        }
        // A tag on a watched folder changes its parent's listing (fanotify reports it on the folder itself).
        if platform::set_tags(&root.join("Docs/Deep"), &["Green".into()]).is_ok() {
            let begun = Instant::now();
            while index.tags_within(&root) != Some(vec!["Green".into()]) {
                assert!(begun.elapsed() < Duration::from_secs(5), "no live tag");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    #[test]
    fn tags_are_indexed_when_the_file_system_keeps_them() {
        let scratch = Scratch::new("tags");
        let root = scratch.0.join("root");
        tree(&root);
        if platform::set_tags(&root.join("readme.md"), &["Red".into(), "Work".into()]).is_err() {
            return;
        }
        let index = index(&scratch.0.join("cache"));
        index.add(root.clone(), local(&root));
        index.wait_idle();
        assert_eq!(index.known_tags(), ["Red", "Work"]);
        let tagged = Query {
            tag: Some("Work".into()),
            scope: Some(root.clone()),
            ..Query::default()
        };
        assert_eq!(names(&index, tagged), ["readme.md"]);
    }

    #[test]
    fn lost_events_recheck_every_folder_and_a_wasteful_table_is_compacted() {
        let scratch = Scratch::new("compact");
        let root = scratch.0.join("root");
        tree(&root);
        for n in 0..40 {
            fs::write(root.join(format!("Docs/file{n}.txt")), "").unwrap();
        }
        let index = index(&scratch.0.join("cache"));
        index.add(root.clone(), local(&root));
        index.wait_idle();
        for n in 0..30 {
            fs::remove_file(root.join(format!("Docs/file{n}.txt"))).unwrap();
        }
        let _ = index.engine.send(Message::Watch(None));
        let begun = Instant::now();
        while names(&index, text("file")).len() != 10 {
            assert!(begun.elapsed() < Duration::from_secs(5), "no re-check");
            std::thread::sleep(Duration::from_millis(20));
        }
        index.flush();
        let volume = read(&read(&index.roots)[0].volume).slots();
        assert_eq!(volume, 16, "compacted to the live entries");
        assert_eq!(names(&index, text("deep")), ["Deep"]);
    }

    #[test]
    fn measure_tags_and_refresh_answer_for_covered_folders() {
        let scratch = Scratch::new("measure");
        let root = scratch.0.join("root");
        tree(&root);
        let index = index(&scratch.0.join("cache"));
        index.add(root.clone(), local(&root));
        index.wait_idle();
        let bytes = ("Docs/Ünïcode.txt".len() + "Docs/Deep/report.pdf".len()) as u64;
        let (counted, disk, items) = index.measure(&root.join("Docs")).unwrap();
        assert_eq!(
            (counted, items),
            (bytes, 4),
            "hidden Secret.txt is not counted"
        );
        assert!(disk >= bytes || disk == 0);
        assert_eq!(index.measure(&root.join(".git")), None);
        assert_eq!(index.measure(Path::new("/elsewhere")), None);
        assert_eq!(index.tags_within(&root), Some(Vec::new()));
        // Fushi's own change shows without a live event, as on macOS.
        let tagged =
            platform::set_tags(&root.join("Docs/Deep/report.pdf"), &["Blue".into()]).is_ok();
        fs::write(root.join("Docs/added.txt"), "").unwrap();
        index.refresh(&root.join("Docs/added.txt"));
        index.refresh(&root.join("Docs/Deep/report.pdf"));
        let begun = Instant::now();
        while names(&index, text("added")).is_empty()
            || (tagged && index.tags_within(&root.join("Docs")) != Some(vec!["Blue".into()]))
        {
            assert!(begun.elapsed() < Duration::from_secs(5), "no refresh");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(
            index
                .tags_within(&root.join("Docs/Deep/report.pdf"))
                .map(|tags| tags.len()),
            Some(0)
        );
    }

    #[test]
    fn a_folder_on_another_device_is_listed_but_not_entered() {
        let scratch = Scratch::new("mount");
        tree(&scratch.0);
        let device = fs::metadata(&scratch.0).unwrap().dev();
        let same = list(&scratch.0, device).unwrap();
        assert!(same.iter().all(|child| !child.mount));
        let other = list(&scratch.0, device.wrapping_add(1)).unwrap();
        let docs = other.iter().find(|child| child.name == b"Docs").unwrap();
        assert!(docs.mount && docs.kind == Kind::Folder);
        assert!(other.iter().all(|child| child.name != b".git"));
    }

    #[test]
    fn the_home_volume_is_crawled_from_home_only() {
        let fs = |mount: &str| Fs {
            id: (1, 0),
            class: FsClass::Local,
            mount: mount.into(),
        };
        let home = (PathBuf::from("/home/ana"), (1, 0));
        assert_eq!(crawl_root(&fs("/"), Some(&home)), home.0);
        assert_eq!(crawl_root(&fs("/System/Volumes/Data"), Some(&home)), home.0);
        let usb = Fs {
            id: (2, 0),
            ..fs("/run/media/ana/USB")
        };
        assert_eq!(crawl_root(&usb, Some(&home)), usb.mount);
        assert_eq!(crawl_root(&fs("/"), None), Path::new("/"));
    }

    #[test]
    fn jobs_merge_into_the_deepest_one() {
        let read = |verify| Job::Read { verify };
        let check = |descend| Job::Check { descend };
        assert_eq!(check(false).merge(check(true)), check(true));
        assert_eq!(check(true).merge(read(false)), read(true));
        assert_eq!(read(false).merge(read(false)), read(false));
        assert_eq!(token(3, 0x1ff_ffff, 9) >> 56, 3);
    }
}
