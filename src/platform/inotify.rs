//! Live updates on Linux: one inotify watch per folder (inotify(7)), whose events gather into bursts.

use std::io::{self, PipeWriter};
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use nix::errno::Errno;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::inotify::{AddWatchFlags, InitFlags, Inotify, InotifyEvent};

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

/// Blocks until `ready`, asked now and a moment after each time `path` is made or takes its name: a socket shows
/// before its program listens on it.
pub fn wait_for(path: &Path, ready: impl Fn() -> bool) -> io::Result<()> {
    let folder = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let inotify = Inotify::init(InitFlags::IN_CLOEXEC)?;
    inotify.add_watch(
        folder,
        AddWatchFlags::IN_CREATE | AddWatchFlags::IN_MOVED_TO,
    )?;
    while !ready() {
        let made = |event: &InotifyEvent| event.name.as_deref() == path.file_name();
        while !inotify.read_events()?.iter().any(made) {}
        std::thread::sleep(Duration::from_secs(1));
    }
    Ok(())
}

/// Calls `changed` on its own thread with the folders whose entries changed, a burst at a time; a full queue
/// (`IN_Q_OVERFLOW`) counts as a change of every folder. A folder that is not there yet is looked for each second, as
/// GLib does every four; one that cannot be watched for another reason is left out.
pub fn watch(
    folders: Vec<PathBuf>,
    changed: impl Fn(Vec<PathBuf>) + Send + 'static,
) -> io::Result<Watcher> {
    let inotify = Inotify::init(InitFlags::IN_NONBLOCK | InitFlags::IN_CLOEXEC)?;
    let add = |inotify: &Inotify, folders: Vec<PathBuf>| -> Vec<_> {
        (folders.into_iter())
            .filter_map(|folder| match inotify.add_watch(&folder, EVENTS) {
                Ok(descriptor) => Some((Some(descriptor), folder)),
                Err(Errno::ENOENT) => Some((None, folder)),
                Err(_) => None,
            })
            .collect()
    };
    // Watching a folder on a share asks its server, which the caller, the UI thread, does not wait for.
    let (far, near) = folders
        .into_iter()
        .partition(|folder| crate::platform::on_share(folder));
    let mut watched = add(&inotify, near);
    let (stopped, stop) = io::pipe()?;
    std::thread::spawn(move || {
        watched.extend(add(&inotify, far));
        let mut burst = Burst::default();
        loop {
            let idle = match watched.iter().any(|(descriptor, _)| descriptor.is_none()) {
                true => PollTimeout::from(1000u16),
                false => PollTimeout::NONE,
            };
            let timeout = burst.wait(Instant::now()).map_or(idle, |wait| {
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
                for (descriptor, folder) in &mut watched {
                    if overflow || *descriptor == Some(event.wd) {
                        burst.add(folder.clone(), now);
                    }
                    if event.mask.contains(AddWatchFlags::IN_IGNORED)
                        && *descriptor == Some(event.wd)
                    {
                        *descriptor = None;
                    }
                }
            }
            // A folder made after its watch, or deleted and made again under its path (`rm -rf build && mkdir build`),
            // counts as changed.
            for (descriptor, folder) in &mut watched {
                if descriptor.is_none()
                    && let Ok(new) = inotify.add_watch(folder.as_path(), EVENTS)
                {
                    *descriptor = Some(new);
                    burst.add(folder.clone(), Instant::now());
                }
            }
            if let Some(folders) = burst.take_due(Instant::now()) {
                changed(folders);
            }
        }
    });
    Ok(Watcher::new(stop))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_socket_left_behind_is_waited_for_until_its_program_is_back() {
        use std::os::unix::net::{UnixListener, UnixStream};
        let dir = std::env::temp_dir().join(format!("fushi-socket-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("usbmuxd");
        drop(UnixListener::bind(&socket).unwrap());
        let (sender, back) = std::sync::mpsc::channel();
        let path = socket.clone();
        std::thread::spawn(move || {
            wait_for(&path, || UnixStream::connect(&path).is_ok()).unwrap();
            sender.send(()).unwrap();
        });
        assert!(back.recv_timeout(Duration::from_millis(1500)).is_err());
        std::fs::remove_file(&socket).unwrap();
        let _listener = UnixListener::bind(&socket).unwrap();
        assert!(back.recv_timeout(Duration::from_secs(5)).is_ok());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_folder_made_after_its_watch_is_watched() {
        let dir = std::env::temp_dir().join(format!("fushi-late-{}", std::process::id()));
        let (sender, changes) = std::sync::mpsc::channel();
        let _watcher = watch(vec![dir.clone()], move |folders| {
            let _ = sender.send(folders);
        })
        .unwrap();
        std::fs::create_dir(&dir).unwrap();
        assert_eq!(
            changes.recv_timeout(Duration::from_secs(5)).unwrap(),
            std::slice::from_ref(&dir)
        );
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn a_folder_made_again_later_is_watched_again() {
        let dir = std::env::temp_dir().join(format!("fushi-rewatch-{}", std::process::id()));
        let build = dir.join("build");
        std::fs::create_dir_all(&build).unwrap();
        let (sender, changes) = std::sync::mpsc::channel();
        let _watcher = watch(vec![build.clone()], move |folders| {
            let _ = sender.send(folders);
        })
        .unwrap();
        std::fs::remove_dir(&build).unwrap();
        assert_eq!(
            changes.recv_timeout(Duration::from_secs(5)).unwrap(),
            std::slice::from_ref(&build)
        );
        // Well past the burst that reported the deletion.
        std::thread::sleep(Duration::from_millis(1500));
        std::fs::create_dir(&build).unwrap();
        assert_eq!(
            changes.recv_timeout(Duration::from_secs(5)).unwrap(),
            std::slice::from_ref(&build)
        );
        std::fs::write(build.join("a.o"), "").unwrap();
        assert_eq!(
            changes.recv_timeout(Duration::from_secs(5)).unwrap(),
            [build]
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
