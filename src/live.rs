//! Live updates: Finder shows at once what other apps change in the folders on screen.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use bk::app::{Publisher, use_published};
use bk::prelude::*;

use crate::folder::{self, Item};
use crate::platform::{self, Volume, Watcher};
use crate::pool::{self, Priority};
use crate::search;

/// How long a volume has to answer a read before it shows as not responding.
const VOLUME_WAIT: Duration = Duration::from_secs(2);

thread_local! {
    // The volumes that did not answer, for reads that follow no State (icons, names).
    static SILENT: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
}

/// A count that goes up each time one of `folders` changes, a burst at a time; the watch follows `folders`.
pub fn use_folder_changes(folders: Vec<PathBuf>) -> State<u64> {
    let publisher = use_hook(|| Rc::new(RefCell::new(None::<Arc<Publisher<u64>>>)));
    let slot = publisher.clone();
    let changes = use_published(0, move |sender| *slot.borrow_mut() = Some(Arc::new(sender)));
    let count = use_hook(|| Arc::new(AtomicU64::new(0)));
    let watching = use_hook(|| Rc::new(RefCell::new((Vec::new(), None::<Watcher>))));
    if watching.borrow().0 != folders {
        let (sender, count) = (publisher.borrow().clone(), count.clone());
        let watcher = platform::watch(folders.clone(), move |_| {
            if let Some(sender) = &sender {
                sender.send(count.fetch_add(1, Ordering::Relaxed) + 1);
            }
        });
        *watching.borrow_mut() = (folders, watcher.ok());
    }
    changes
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
    let silent = use_answer(paths, Vec::new(), |paths| {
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
    use_answer((folder, count), None, |(folder, _)| {
        let folder = folder?;
        answer_within(VOLUME_WAIT, move || folder::available_space(&folder)).flatten()
    })
}

/// The places GVfs finds on the network, listed off the UI thread when `shown` turns on and each time `revision`
/// changes while it is; nothing while the window shows another place.
pub fn use_network_items(shown: bool, revision: u64) -> State<Vec<(String, String)>> {
    use_answer((shown, revision), Vec::new(), |(shown, _)| match shown {
        true => platform::network_items(),
        false => Vec::new(),
    })
}

/// The installed apps' desktop entries, listed off the UI thread when `shown` turns on and each time `revision` changes
/// while it is, so a new app shows; nothing while the window shows another place.
pub fn use_applications(shown: bool, revision: u64) -> State<Vec<PathBuf>> {
    use_answer((shown, revision), Vec::new(), |(shown, _)| match shown {
        true => platform::installed_apps(),
        false => Vec::new(),
    })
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
    latest: Arc<AtomicU64>,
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
        self.latest.load(Ordering::Relaxed) == self.ticket
    }

    pub fn publish(&self, value: T) {
        if let Some(sender) = self.sender.as_ref().filter(|_| self.wanted()) {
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
    let latest = use_hook(|| Arc::new(AtomicU64::new(0)));
    if asked.borrow().as_ref() != Some(&key) {
        *asked.borrow_mut() = Some(key.clone());
        let ticket = latest.fetch_add(1, Ordering::Relaxed) + 1;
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

/// `answer(key)` on a thread of its own each time `key` changes; the answer to a key that changed since is dropped.
pub fn use_answer<K, T>(key: K, initial: T, answer: fn(K) -> T) -> State<T>
where
    K: Clone + PartialEq + Send + 'static,
    T: Clone + PartialEq + Send + 'static,
{
    use_requests(key, initial, move |key, sent| {
        std::thread::spawn(move || sent.publish(answer(key)));
    })
}

/// A folder and whether it shows hidden items, with its items.
pub type Listed = (PathBuf, bool, Vec<Item>);

/// The folder of `key` (its path, hidden items shown, and what else asks for a new listing) listed in stages on the
/// pool: the sorted names first, then their metadata, then their tags, each published as it lands. A new key stops
/// the stages of the old one; a None key lists nothing.
pub fn use_listing<K>(key: Option<(PathBuf, bool, K)>, priority: Priority) -> State<Option<Listed>>
where
    K: Clone + PartialEq + Send + 'static,
{
    use_requests(key, None, move |key, answer| {
        let Some((path, hidden, _)) = key else {
            return answer.publish(None);
        };
        pool::run(priority, move || {
            if !answer.wanted() {
                return;
            }
            let named = folder::names(&path, hidden).unwrap_or_default();
            let shown = named.iter().map(|(item, _)| item.clone()).collect();
            answer.publish(Some((path.clone(), hidden, shown)));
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
                    answer.publish(Some((path.clone(), hidden, filled.clone())));
                    let tag = |item| Some(folder::tag(item));
                    pool::map(filled, Priority::Background, wanted, tag, move |tagged| {
                        answer.publish(Some((path, hidden, tagged)))
                    });
                },
            );
        });
    })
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

/// What `platform::search` finds for `query` under `scope`, a batch at a time as it is found, its items made on the
/// search's thread; empty for an empty query. A new query or scope starts it again.
pub fn use_search(query: String, scope: PathBuf) -> State<Vec<Arc<[Item]>>> {
    let publisher = use_hook(|| Rc::new(RefCell::new(None::<Arc<Publisher<Vec<Arc<[Item]>>>>>)));
    let slot = publisher.clone();
    let found = use_published(Vec::new(), move |sender| {
        *slot.borrow_mut() = Some(Arc::new(sender))
    });
    let generation = use_hook(|| Arc::new(AtomicU64::new(0)));
    let searching = use_hook(|| {
        Rc::new(RefCell::new((
            (String::new(), PathBuf::new()),
            None::<platform::Search>,
        )))
    });
    if searching.borrow().0 != (query.clone(), scope.clone()) {
        // A batch from a search the user typed past must not land over the new one's.
        let current = generation.fetch_add(1, Ordering::Relaxed) + 1;
        let sender = publisher.borrow().clone();
        if let Some(sender) = &sender {
            sender.send(Vec::new());
        }
        let (generation, results) = (generation.clone(), Mutex::new(Vec::new()));
        let search = (!query.is_empty()).then(|| {
            let parsed = search::parse(&query, search::day_of(std::time::SystemTime::now()));
            platform::search(parsed, scope.clone(), move |batch, _ended| {
                let items: Arc<[Item]> =
                    batch.iter().filter_map(|path| folder::item(path)).collect();
                if let (Some(sender), Ok(mut all)) = (&sender, results.lock())
                    && generation.load(Ordering::Relaxed) == current
                {
                    all.push(items);
                    sender.send(all.clone());
                }
            })
        });
        *searching.borrow_mut() = ((query, scope), search);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEAD: &str = "/Volumes/Dead";

    // A fake volume that never answers, as a USB card that stopped responding.
    fn read_blocking_on_dead(path: &Path) {
        if path == Path::new(DEAD) {
            std::thread::sleep(Duration::from_secs(3600));
        }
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
