//! Live updates: Finder shows at once what other apps change in the folders on screen.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use bk::app::{Publisher, use_published};
use bk::prelude::*;

use crate::folder::{self, Item};
use crate::idevice::{self, Access, Phone};
use crate::location::Location;
use crate::platform::{self, Volume, Watcher, lock};
use crate::pool::{self, Priority};
use crate::{search, tags, views};

/// How long a volume has to answer a read before it shows as not responding.
const VOLUME_WAIT: Duration = Duration::from_secs(2);

thread_local! {
    // The volumes that did not answer, for reads that follow no State (icons, names).
    static SILENT: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
}

/// A count that goes up each time one of `folders` changes, a burst at a time, and the folders that changed since
/// they were last taken; the watch follows `folders`.
pub fn use_folder_changes(folders: Vec<PathBuf>) -> (State<u64>, Arc<Mutex<Vec<PathBuf>>>) {
    let publisher = use_hook(|| Rc::new(RefCell::new(None::<Arc<Publisher<u64>>>)));
    let slot = publisher.clone();
    let changes = use_published(0, move |sender| *slot.borrow_mut() = Some(Arc::new(sender)));
    let count = use_hook(|| Arc::new(AtomicU64::new(0)));
    // Kept until taken: the count publishes only its newest value, so two bursts before a render lose none.
    let changed = use_hook(|| Arc::new(Mutex::new(Vec::<PathBuf>::new())));
    let watching = use_hook(|| Rc::new(RefCell::new((Vec::<PathBuf>::new(), None::<Watcher>))));
    use_drop({
        let watching = watching.clone();
        move || {
            let left = &watching.borrow().0;
            views::outdate_listings(|folder| left.iter().any(|left| left == folder));
        }
    });
    // A watch that could not start, as when no inotify instance was left, is asked for again on the next render.
    let unwatched = !folders.is_empty()
        && matches!(&*watching.borrow(), (watched, None) if *watched == folders);
    if unwatched || watching.borrow().0 != folders {
        let (sender, count, pending) = (publisher.borrow().clone(), count.clone(), changed.clone());
        let report = move |folders: Vec<PathBuf>| {
            lock(&pending).extend(folders);
            if let Some(sender) = &sender {
                sender.send(count.fetch_add(1, Ordering::Relaxed) + 1);
            }
        };
        let left = watching.borrow().0.clone();
        views::outdate_listings(|folder| {
            left.iter().any(|left| left == folder) && !folders.iter().any(|kept| kept == folder)
        });
        let watcher = platform::watch(folders.clone(), report.clone()).ok();
        // What changed until then was missed.
        if unwatched && watcher.is_some() {
            report(folders.clone());
        }
        *watching.borrow_mut() = (folders, watcher);
    }
    (changes, changed)
}

/// Whether `folder` lists again after `changed` changed: its own entries, or the row of a disclosed folder in it,
/// whose date and size live in `folder`'s listing.
pub fn stale_after(changed: &[PathBuf], folder: &Path) -> bool {
    changed
        .iter()
        .any(|changed| changed == folder || changed.parent() == Some(folder))
}

/// The volumes, kept current by `platform::watch_volumes` while the component lives: a disk that comes or goes shows.
pub fn use_volumes() -> State<Vec<Volume>> {
    let watcher = use_hook(|| Rc::new(RefCell::new(None::<Watcher>)));
    let slot = watcher.clone();
    use_published(Vec::new(), move |publisher| {
        *slot.borrow_mut() = platform::watch_volumes(move |volumes| publisher.send(volumes)).ok();
    })
}

/// The mount points of `volumes` that do not answer a read within `VOLUME_WAIT`, probed off the UI thread each time the
/// list changes. A read that never returns holds only its own thread, which nothing joins, so neither the window nor
/// quitting waits for it.
pub fn use_silent_volumes(volumes: &[Volume]) -> State<Vec<PathBuf>> {
    let paths: Vec<PathBuf> = volumes
        .iter()
        .filter_map(|volume| volume.path.clone())
        .collect();
    let silent = use_task(paths, Vec::new(), |paths| {
        silent_among(paths, VOLUME_WAIT, |path| {
            folder::available_space(path);
        })
    });
    SILENT.with(|kept| kept.replace(silent.read().clone()));
    silent
}

/// The bytes free on `folder`'s file system, read off the UI thread when `folder` or `count` changes; none while it
/// does not answer within `VOLUME_WAIT`.
pub fn use_free_space(folder: Option<PathBuf>, count: usize) -> State<Option<u64>> {
    use_task((folder, count), None, |(folder, _)| {
        let folder = folder?;
        answer_within(VOLUME_WAIT, move || folder::available_space(&folder)).flatten()
    })
}

/// The places GVfs finds on the network, listed off the UI thread when `shown` turns on and each time `revision`
/// changes while it is; nothing while the window shows another place.
pub fn use_network_items(shown: bool, revision: u64) -> State<Vec<(String, String)>> {
    use_task((shown, revision), Vec::new(), |(shown, _)| match shown {
        true => platform::network_items(),
        false => Vec::new(),
    })
}

/// The installed apps' desktop entries, listed off the UI thread when `shown` turns on and each time `revision` changes
/// while it is, so a new app shows; nothing while the window shows another place.
pub fn use_applications(shown: bool, revision: u64) -> State<Vec<PathBuf>> {
    use_task((shown, revision), Vec::new(), |(shown, _)| match shown {
        true => platform::installed_apps(),
        false => Vec::new(),
    })
}

/// The iOS devices on USB, kept current by usbmuxd's attach and detach messages while the component lives and `shown`
/// holds; none while it does not, so Fushi talks to no device the person chose not to see.
pub fn use_phones(shown: bool) -> State<Vec<Phone>> {
    type Slot = (Option<Arc<Publisher<Vec<Phone>>>>, Option<idevice::Watch>);
    let handle = use_hook(|| Rc::new(RefCell::new(Slot::default())));
    let slot = handle.clone();
    let phones = use_published(Vec::new(), move |publisher| {
        slot.borrow_mut().0 = Some(Arc::new(publisher));
    });
    let mut held = handle.borrow_mut();
    let (publisher, watch) = &mut *held;
    match (shown, watch.is_some(), publisher) {
        (true, false, Some(publisher)) => {
            let publisher = publisher.clone();
            *watch = Some(idevice::watch(move |phones| publisher.send(phones)));
        }
        (false, true, Some(publisher)) => {
            *watch = None;
            publisher.send(Vec::new());
        }
        _ => {}
    }
    phones
}

/// A folder on an iOS device as a window shows it: its items, or why they cannot be read.
#[derive(Clone, Debug, PartialEq)]
pub enum DeviceFolder {
    Loading,
    Items(Location, Vec<Item>),
    Failed(Location, Access),
}

/// The items of `folder` on its device, listed off the UI thread when the folder, hidden items, `revision` or the
/// devices change: an eject or an unplug shows at once.
pub fn use_device_folder(
    folder: Option<Location>,
    hidden: bool,
    revision: (u64, Vec<Phone>),
) -> State<DeviceFolder> {
    use_task(
        (folder, hidden, revision),
        DeviceFolder::Loading,
        |(folder, hidden, _)| {
            let Some((udid, path)) = folder.as_ref().and_then(Location::on_device) else {
                return DeviceFolder::Loading;
            };
            let folder = folder.clone().unwrap();
            let Some(phone) = idevice::phone(udid) else {
                return DeviceFolder::Failed(folder, Access::Disconnected);
            };
            if phone.access != Access::Ready {
                return DeviceFolder::Failed(folder, phone.access);
            }
            match idevice::list(udid, &path) {
                Ok(entries) => {
                    let items = entries
                        .into_iter()
                        .filter(|entry| hidden || !entry.name.starts_with('.'))
                        .filter_map(|entry| folder::device_item(&folder, entry))
                        .collect();
                    DeviceFolder::Items(folder, items)
                }
                Err(error) => DeviceFolder::Failed(folder, idevice::access_of(&error)),
            }
        },
    )
}

/// The bytes free on the device with `udid`, read off the UI thread when it or `count` changes.
pub fn use_device_free_space(udid: Option<String>, count: usize) -> State<Option<u64>> {
    use_task((udid, count), None, |(udid, _)| idevice::free_space(&udid?))
}

/// Whether `path` lies on a volume that did not answer its last probe.
pub fn on_silent_volume(path: &Path) -> bool {
    SILENT.with(|silent| on_any(&silent.borrow(), path))
}

pub fn on_any(roots: &[PathBuf], path: &Path) -> bool {
    roots.iter().any(|root| path.starts_with(root))
}

/// Where a request's answers go: each `publish` lands while the request is still its hook's newest.
pub struct Answer<T> {
    sender: Option<Arc<Publisher<T>>>,
    // The newest ticket, locked across a publish: an answer checked before a newer request cannot land after it.
    latest: Arc<Mutex<u64>>,
    ticket: u64,
}

impl<T> Clone for Answer<T> {
    fn clone(&self) -> Self {
        Self {
            sender: self.sender.clone(),
            latest: self.latest.clone(),
            ticket: self.ticket,
        }
    }
}

impl<T> Answer<T> {
    /// False once the hook asked for a newer key: the work still running stops.
    pub fn wanted(&self) -> bool {
        *lock(&self.latest) == self.ticket
    }

    pub fn publish(&self, value: T) {
        let latest = lock(&self.latest);
        if let Some(sender) = self.sender.as_ref().filter(|_| *latest == self.ticket) {
            sender.send(value);
        }
    }
}

/// `start(key, answer)` each time `key` changes; `start` hands the work to other threads, which answer through
/// `answer`, once or in stages.
fn use_requests<K, T>(key: K, initial: T, start: impl FnOnce(K, Answer<T>)) -> State<T>
where
    K: Clone + PartialEq + 'static,
    T: Clone + PartialEq + Send + 'static,
{
    let publisher = use_hook(|| Rc::new(RefCell::new(None::<Arc<Publisher<T>>>)));
    let slot = publisher.clone();
    let answered = use_published(initial, move |sender| {
        *slot.borrow_mut() = Some(Arc::new(sender))
    });
    let asked = use_hook(|| Rc::new(RefCell::new(None::<K>)));
    let latest = use_hook(|| Arc::new(Mutex::new(0)));
    if asked.borrow().as_ref() != Some(&key) {
        *asked.borrow_mut() = Some(key.clone());
        let ticket = {
            let mut latest = lock(&latest);
            *latest += 1;
            *latest
        };
        let sender = publisher.borrow().clone();
        start(
            key,
            Answer {
                sender,
                latest: latest.clone(),
                ticket,
            },
        );
    }
    answered
}

/// A folder, whether it shows hidden items, and whether it could not be read, with its items.
pub type Listed = (PathBuf, bool, bool, Vec<Item>);

/// The folder of `key` (its path, hidden items shown, and what else asks for a new listing) listed in stages on the
/// pool: the sorted names first, then their metadata, then, when `tagged`, every item's tags, each stage published
/// in place of the one before as it lands. A view reads the tags of the rows it shows instead (`use_shown_details`). A
/// new key stops the stages of the old one; a None key lists nothing.
pub fn use_listing<K>(
    key: Option<(PathBuf, bool, K)>,
    tagged: bool,
    priority: Priority,
) -> State<Option<Listed>>
where
    K: Clone + PartialEq + Send + 'static,
{
    let shown = use_hook(|| Rc::new(RefCell::new(None::<(PathBuf, bool)>)));
    use_requests((key, tagged), None, move |(key, tagged), answer| {
        let Some((path, hidden, _)) = key else {
            shown.replace(None);
            return answer.publish(None);
        };
        // A folder listed again after a change keeps its filled items until the new ones are filled: its sizes and
        // dates do not blank, and a list sorted by them does not jump.
        let again = shown.replace(Some((path.clone(), hidden))) == Some((path.clone(), hidden));
        pool::run(priority, move || {
            if !answer.wanted() {
                return;
            }
            // A folder that is not there, such as a Trash never used, is empty and no failure.
            let (named, failed) = match folder::names(&path, hidden) {
                Ok(named) => (named, false),
                Err(error) => (Vec::new(), error.kind() != std::io::ErrorKind::NotFound),
            };
            if !again {
                let names = named.iter().map(|(item, _)| item.clone()).collect();
                answer.publish(Some((path.clone(), hidden, failed, names)));
            }
            let still = answer.clone();
            let wanted: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || still.wanted());
            let fill =
                move |(item, entry): (Item, std::fs::DirEntry)| folder::fill(item, &entry, hidden);
            pool::map(
                named,
                priority,
                wanted.clone(),
                fill,
                move |filled: Vec<Item>| {
                    if !tagged {
                        return answer.publish(Some((path, hidden, failed, filled)));
                    }
                    answer.publish(Some((path.clone(), hidden, failed, filled.clone())));
                    let tag = |item| Some(folder::complete(item));
                    pool::map(filled, Priority::Background, wanted, tag, move |tagged| {
                        answer.publish(Some((path, hidden, failed, tagged)))
                    });
                },
            );
        });
    })
}

/// The Kind and tags of the rows a view shows (`rows`, which the view writes) and as many again above and below, read
/// on the pool for the items listed or found without them, into a cache the view draws from. The cache keeps what it
/// read while `generation` (the folder's changes) stays; a read still queued for rows scrolled away is dropped.
#[derive(Clone, PartialEq)]
pub struct ShownDetails {
    pub rows: State<Range<usize>>,
    wanted: Range<usize>,
    read: State<Arc<HashMap<PathBuf, Details>>>,
}

type Details = (String, Vec<String>);

impl ShownDetails {
    /// `item`'s tags at `index`: those its listing read, else those read for the screen; none for a row far off it.
    pub fn tags(&self, index: usize, item: &Item) -> Vec<String> {
        match item.tags.is_empty() && self.wanted.contains(&index) {
            true => self
                .read_for(item)
                .map(|(_, tags)| tags)
                .unwrap_or_default(),
            false => item.tags.clone(),
        }
    }

    /// `item`'s Kind at `index`, as `tags`.
    pub fn kind(&self, index: usize, item: &Item) -> String {
        match item.kind.is_empty() && self.wanted.contains(&index) {
            true => self
                .read_for(item)
                .map(|(kind, _)| kind)
                .unwrap_or_default(),
            false => item.kind.clone(),
        }
    }

    fn read_for(&self, item: &Item) -> Option<Details> {
        self.read.read().get(&item.path).cloned()
    }
}

pub fn use_shown_details(items: &[Item], generation: u64) -> ShownDetails {
    let rows = use_state(|| 0..0);
    let shown = rows.read().clone();
    let wanted = with_overscan(&shown, items.len());
    let unread: Vec<Item> = items[wanted.clone()]
        .iter()
        .filter(|item| item.kind.is_empty() || item.tags.is_empty())
        .cloned()
        .collect();
    let cache = use_hook(|| Arc::new(Mutex::new((0, HashMap::<PathBuf, Details>::new()))));
    let read = use_requests(
        (unread, generation),
        Arc::default(),
        move |(unread, generation), answer| {
            pool::run(Priority::Visible, move || {
                let mut shown: HashMap<PathBuf, Details> = {
                    let (kept_generation, kept) = &*lock(&cache);
                    unread
                        .iter()
                        .filter(|_| *kept_generation == generation)
                        .filter_map(|item| kept.get_key_value(&item.path))
                        .map(|(path, details)| (path.clone(), details.clone()))
                        .collect()
                };
                for item in unread {
                    if !answer.wanted() {
                        return;
                    }
                    shown
                        .entry(item.path.clone())
                        .or_insert_with(|| (item.kind_text(), tags::tags(&item.path)));
                }
                *lock(&cache) = (generation, shown.clone());
                answer.publish(Arc::new(shown));
            });
        },
    );
    ShownDetails { rows, wanted, read }
}

// The rows on screen and as many again above and below, within `count`.
fn with_overscan(shown: &Range<usize>, count: usize) -> Range<usize> {
    let overscan = shown.len();
    shown.start.saturating_sub(overscan).min(count)..(shown.end + overscan).min(count)
}

/// The paths whose `read` does not return within `wait`, all read at once.
fn silent_among(
    paths: Vec<PathBuf>,
    wait: Duration,
    read: impl Fn(&Path) + Send + Sync + 'static,
) -> Vec<PathBuf> {
    let (sender, answered) = mpsc::channel();
    let read = Arc::new(read);
    for path in paths.iter().cloned() {
        let (sender, read) = (sender.clone(), read.clone());
        std::thread::spawn(move || {
            read(&path);
            let _ = sender.send(path);
        });
    }
    let deadline = Instant::now() + wait;
    let mut silent = paths;
    while let Ok(path) = answered.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        silent.retain(|kept| *kept != path);
        if silent.is_empty() {
            break;
        }
    }
    silent
}

/// `read` on a thread of its own, or none when it takes longer than `wait`.
fn answer_within<T: Send + 'static>(
    wait: Duration,
    read: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (sender, answer) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(read());
    });
    answer.recv_timeout(wait).ok()
}

/// The ejectable volume mounted at `item`: Finder's File ▸ Eject acts on a selected disk, not on what lies on it.
pub fn volume_at(volumes: &[Volume], item: &Path) -> Option<Volume> {
    volumes
        .iter()
        .filter(|volume| volume.ejectable)
        .find(|volume| volume.path.as_deref() == Some(item))
        .cloned()
}

/// What `platform::search` finds for `query` under `scope`, a batch at a time as it is found, and live after it, with
/// what is gone dropped; empty for an empty query. Its items come without Kind and tags, which a view reads for the
/// rows it shows (`use_shown_details`), unless `complete` asks for them on the search's thread, for a view that orders
/// by them. A new query, day, scope or `complete` starts it again.
pub fn use_search(
    query: String,
    today: i64,
    scope: PathBuf,
    complete: bool,
) -> State<Vec<Arc<[Item]>>> {
    let searching = use_hook(|| Rc::new(RefCell::new(None::<platform::Search>)));
    use_requests(
        (query, today, scope, complete),
        Vec::new(),
        move |(query, today, scope, complete), answer| {
            answer.publish(Vec::new());
            let results = Mutex::new(Vec::new());
            // Replacing the old search drops it, which stops it.
            *searching.borrow_mut() = (!query.is_empty()).then(|| {
                let parsed = search::parse(&query, today);
                platform::search(parsed, scope, move |batch, gone| {
                    let items: Arc<[Item]> = match complete {
                        true => batch.into_iter().map(folder::complete).collect(),
                        false => batch.into(),
                    };
                    let mut all = lock(&results);
                    forget(&mut all, &gone.into_iter().collect());
                    if !items.is_empty() {
                        all.push(items);
                    }
                    answer.publish(all.clone());
                })
            });
        },
    )
}

// Drops `gone` from the batches, rebuilding only a batch that held one of them.
fn forget(batches: &mut Vec<Arc<[Item]>>, gone: &HashSet<PathBuf>) {
    if gone.is_empty() {
        return;
    }
    for batch in batches.iter_mut() {
        if batch.iter().any(|item| gone.contains(&item.path)) {
            *batch = batch
                .iter()
                .filter(|item| !gone.contains(&item.path))
                .cloned()
                .collect();
        }
    }
    batches.retain(|batch| !batch.is_empty());
}

#[cfg(test)]
mod tests {
    use std::fs;

    use bk::testing::TestWindow;
    use torin::prelude::Size2D;

    use super::*;

    thread_local! {
        static WATCHED: RefCell<Option<State<Vec<PathBuf>>>> = const { RefCell::new(None) };
    }

    fn watching() -> impl IntoElement {
        let folders = use_state(Vec::new);
        WATCHED.set(Some(folders));
        use_folder_changes(folders.read().clone());
        rect()
    }

    #[test]
    fn a_folder_that_changed_while_nothing_watched_it_is_read_anew_when_it_shows_again() {
        let root = std::env::temp_dir().join(format!("fushi-unwatched-{}", std::process::id()));
        let folder = root.join("a");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("one"), "").unwrap();
        let items = std::rc::Rc::new(folder::list(&root, false).unwrap());
        // Shows the folder as a disclosed one until it lists `count` items.
        let shows = |count| {
            let started = Instant::now();
            while views::listed_len(&folder, false) != Some(count) {
                assert!(started.elapsed() < Duration::from_secs(20));
                views::column_folders(&items, &[0, 0], (None, false));
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let app = Application::new("com.example.live").window("Live", watching);
        let mut window = TestWindow::new(app, Size2D::new(100.0, 100.0));
        let mut watched = WATCHED.take().unwrap();
        let mut watch = |folders| {
            watched.set(folders);
            window.runner.sync_and_update();
            window.runner.sync_and_update();
        };
        watch(vec![folder.clone()]);
        shows(1);
        watch(Vec::new());
        fs::write(folder.join("two"), "").unwrap();
        shows(2);
        watch(vec![folder.clone()]);
        drop(window);
        fs::write(folder.join("three"), "").unwrap();
        shows(3);
        fs::remove_dir_all(root).unwrap();
    }

    const DEAD: &str = "/Volumes/Dead";

    // A fake volume that never answers, as a USB card that stopped responding.
    fn read_blocking_on_dead(path: &Path) {
        if path == Path::new(DEAD) {
            std::thread::sleep(Duration::from_secs(3600));
        }
    }

    #[test]
    fn a_change_lists_again_its_folder_and_the_parent_that_shows_its_row() {
        let changed = [PathBuf::from("/lab/a/b")];
        assert!(stale_after(&changed, Path::new("/lab/a/b")));
        assert!(stale_after(&changed, Path::new("/lab/a")));
        assert!(!stale_after(&changed, Path::new("/lab")));
        assert!(!stale_after(&changed, Path::new("/lab/a/b/c")));
        assert!(!stale_after(&changed, Path::new("/lab/other")));
        assert!(!stale_after(&[], Path::new("/lab/a")));
    }

    #[test]
    fn the_tags_read_cover_a_screen_above_and_below_within_the_folder() {
        assert_eq!(with_overscan(&(100..130), 1000), 70..160);
        assert_eq!(with_overscan(&(10..40), 1000), 0..70);
        assert_eq!(with_overscan(&(980..1000), 1000), 960..1000);
        assert_eq!(with_overscan(&(0..0), 0), 0..0);
    }

    #[test]
    fn a_volume_that_does_not_answer_shows_as_silent_without_holding_the_caller() {
        let started = Instant::now();
        let paths = vec![PathBuf::from("/Volumes/Live"), PathBuf::from(DEAD)];
        let silent = silent_among(paths, Duration::from_millis(200), read_blocking_on_dead);
        assert_eq!(silent, vec![PathBuf::from(DEAD)]);
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(on_any(&silent, Path::new("/Volumes/Dead/Fotos")));
        assert!(!on_any(&silent, Path::new("/Volumes/Live/Fotos")));
        assert!(!on_any(&silent, Path::new("/Volumes/Dead2")));
    }

    #[test]
    fn a_read_that_does_not_answer_in_time_gives_nothing_without_holding_the_caller() {
        assert_eq!(answer_within(Duration::from_millis(200), || 7), Some(7));
        let started = Instant::now();
        let blocked = answer_within(Duration::from_millis(200), || {
            read_blocking_on_dead(Path::new(DEAD));
            7
        });
        assert_eq!(blocked, None);
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
