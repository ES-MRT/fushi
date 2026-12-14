//! macOS bodies of the name index (docs/indexing.md). macOS is a test platform: the volume comes from statfs(2),
//! the crawl thread runs in the Darwin background band, the battery comes from IOKit, and there are no live
//! marks: `IndexWatch::new` fails, so the engine checks every folder's stamp each `RESCAN`.

use std::ffi::{CStr, CString};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::index::{Fs, FsClass};

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    // IOPowerSources.h: -2.0 (kIOPSTimeRemainingUnlimited) while on AC power.
    fn IOPSGetTimeRemainingEstimate() -> f64;
}

/// The file system that holds `path`, from statfs(2): `MNT_LOCAL` unset or a FUSE type is remote, an APFS
/// snapshot (`MNT_SNAPSHOT`) is a snapshot.
pub fn index_volume(path: &Path) -> Option<Fs> {
    let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: all-zero is a valid statfs/statvfs for the calls to fill; `c_path` is NUL-terminated.
    let (mut sfs, mut vfs): (libc::statfs, libc::statvfs) = unsafe { std::mem::zeroed() };
    // SAFETY: as above.
    if unsafe { libc::statfs(c_path.as_ptr(), &mut sfs) | libc::statvfs(c_path.as_ptr(), &mut vfs) }
        != 0
    {
        return None;
    }
    // SAFETY: the kernel NUL-terminates both names inside their arrays.
    let (fstype, mount) = unsafe {
        (
            CStr::from_ptr(sfs.f_fstypename.as_ptr())
                .to_string_lossy()
                .into_owned(),
            PathBuf::from(std::ffi::OsStr::from_bytes(
                CStr::from_ptr(sfs.f_mntonname.as_ptr()).to_bytes(),
            )),
        )
    };
    let flags = sfs.f_flags as libc::c_int;
    let class = match fstype.as_str() {
        "devfs" | "autofs" => FsClass::Pseudo,
        "tmpfs" => FsClass::Volatile,
        fstype if fstype.contains("fuse") || flags & libc::MNT_LOCAL == 0 => FsClass::Remote,
        _ if flags & libc::MNT_SNAPSHOT != 0 => FsClass::Snapshot,
        _ => FsClass::Local,
    };
    Some(Fs {
        id: (vfs.f_fsid, 0),
        class,
        mount,
    })
}

/// Puts the calling thread in the Darwin background band, which lowers its CPU and I/O priority.
pub fn idle_priority() {
    // SAFETY: a plain call on the calling thread.
    unsafe { libc::setpriority(libc::PRIO_DARWIN_THREAD, 0, libc::PRIO_DARWIN_BG) };
}

/// macOS search is Spotlight's; Malaysia's search service never runs there.
pub fn search_service() -> bool {
    false
}

pub fn on_battery() -> bool {
    // SAFETY: a plain IOKit call with no arguments.
    let remaining = unsafe { IOPSGetTimeRemainingEstimate() };
    remaining != -2.0
}

/// No live marks on macOS (FSEvents would need CoreServices bindings): it cannot be made.
pub enum IndexWatch {}

impl IndexWatch {
    pub fn new(_changed: impl Fn(Option<(u64, bool)>) + Send + 'static) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub fn add(&self, _folder: &Path, _token: u64) -> bool {
        match *self {}
    }

    pub fn remove(&self, _token: u64) {
        match *self {}
    }
}
