//! Live updates on Linux: one inotify watch per folder (inotify(7)), whose events gather into bursts.

use std::io::{self, PipeWriter};
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use nix::errno::Errno;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::inotify::{AddWatchFlags, InitFlags, Inotify};

use crate::platform::burst::Burst;

/// Watches until it drops: dropping it closes the pipe that ends the watcher thread.
pub struct Watcher {
    _stop: PipeWriter,
}

impl Watcher {
    pub(crate) fn new(stop: PipeWriter) -> Self {
        Self { _stop: stop }
    }
}

const EVENTS: AddWatchFlags = AddWatchFlags::IN_CREATE
    .union(AddWatchFlags::IN_DELETE)
    .union(AddWatchFlags::IN_MOVED_FROM)
    .union(AddWatchFlags::IN_MOVED_TO)
    .union(AddWatchFlags::IN_ATTRIB)
    .union(AddWatchFlags::IN_CLOSE_WRITE)
    .union(AddWatchFlags::IN_DELETE_SELF)
    .union(AddWatchFlags::IN_MOVE_SELF)
    .union(AddWatchFlags::IN_ONLYDIR);

/// Blocks until `path` exists, woken by its folder's create and rename events.
pub fn wait_for(path: &Path) -> io::Result<()> {
    let folder = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let inotify = Inotify::init(InitFlags::IN_CLOEXEC)?;
    inotify.add_watch(
        folder,
        AddWatchFlags::IN_CREATE | AddWatchFlags::IN_MOVED_TO,
    )?;
    while !path.exists() {
        inotify.read_events()?;
    }
    Ok(())
}

/// Calls `changed` on its own thread with the folders whose entries changed, a burst at a time; a full queue
/// (`IN_Q_OVERFLOW`) counts as a change of every folder. A folder that cannot be watched is left out.
pub fn watch(
    folders: Vec<PathBuf>,
    changed: impl Fn(Vec<PathBuf>) + Send + 'static,
) -> io::Result<Watcher> {
    let inotify = Inotify::init(InitFlags::IN_NONBLOCK | InitFlags::IN_CLOEXEC)?;
    let mut watched: Vec<_> = folders
        .into_iter()
        .filter_map(|folder| Some((inotify.add_watch(&folder, EVENTS).ok()?, folder)))
        .collect();
    let (stopped, stop) = io::pipe()?;
    std::thread::spawn(move || {
        let mut burst = Burst::default();
        let mut lost = Vec::new();
        loop {
            let timeout = burst
                .wait(Instant::now())
                .map_or(PollTimeout::NONE, |wait| {
                    // Whole milliseconds, rounded up: a wait under one would poll at 0 in a loop until the burst is due.
                    PollTimeout::try_from(wait + Duration::from_micros(999))
                        .unwrap_or(PollTimeout::ZERO)
                });
            let mut fds = [
                PollFd::new(inotify.as_fd(), PollFlags::POLLIN),
                PollFd::new(stopped.as_fd(), PollFlags::POLLIN),
            ];
            match poll(&mut fds, timeout) {
                Ok(_) | Err(Errno::EINTR) => {}
                Err(_) => return,
            }
            if fds[1].revents().is_some_and(|events| !events.is_empty()) {
                return;
            }
            for event in inotify.read_events().unwrap_or_default() {
                let now = Instant::now();
                let overflow = event.mask.contains(AddWatchFlags::IN_Q_OVERFLOW);
                if event.mask.contains(AddWatchFlags::IN_IGNORED) {
                    lost.push(event.wd);
                }
                watched
                    .iter()
                    .filter(|(descriptor, _)| overflow || *descriptor == event.wd)
                    .for_each(|(_, folder)| burst.add(folder.clone(), now));
            }
            if let Some(folders) = burst.take_due(Instant::now()) {
                // A folder deleted and made again under its path (`rm -rf build && mkdir build`) is watched again.
                for (descriptor, folder) in &mut watched {
                    if lost.contains(descriptor)
                        && let Ok(new) = inotify.add_watch(folder.as_path(), EVENTS)
                    {
                        lost.retain(|old| old != descriptor);
                        *descriptor = new;
                    }
                }
                changed(folders);
            }
        }
    });
    Ok(Watcher::new(stop))
}
