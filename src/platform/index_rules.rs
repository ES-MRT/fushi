//! What the name index reads from the Linux kernel, as pure parsers tested on every OS (docs/indexing.md): the
//! mount table (proc_pid_mountinfo(5)), power supplies (sysfs-class-power), and the event buffers of fanotify(7)
//! and inotify(7).

use std::path::{Path, PathBuf};

use crate::index::FsClass;

// <linux/fanotify.h> and <linux/inotify.h>.
const FANOTIFY_METADATA_VERSION: u8 = 3;
const FAN_Q_OVERFLOW: u64 = 0x4000;
const IN_Q_OVERFLOW: u32 = 0x4000;
const IN_IGNORED: u32 = 0x8000;
// Info records that carry a file handle: FID, DFID_NAME, DFID, OLD_DFID_NAME and NEW_DFID_NAME.
const HANDLE_RECORDS: [u8; 5] = [1, 2, 3, 10, 12];

/// One row of the mount table.
#[derive(Clone, Debug, PartialEq)]
pub struct Mount {
    pub point: PathBuf,
    /// The folder of the file system mounted there; a Btrfs subvolume's path.
    pub root: String,
    pub fstype: String,
}

/// mountinfo escapes space, tab, newline and backslash as three octal digits.
fn unescape(field: &str) -> String {
    let bytes = field.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let octal = bytes
            .get(at + 1..at + 4)
            .filter(|digits| digits.iter().all(|d| (b'0'..=b'7').contains(d)));
        match (bytes[at], octal) {
            (b'\\', Some(digits)) => {
                out.push(
                    digits
                        .iter()
                        .fold(0u8, |value, d| value.wrapping_mul(8) + (d - b'0')),
                );
                at += 4;
            }
            (byte, _) => {
                out.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The mount that holds `path`: the longest mount point it lies under, the later row when two stack on one point.
pub fn mount_of(mountinfo: &str, path: &Path) -> Option<Mount> {
    let mut best: Option<Mount> = None;
    for line in mountinfo.lines() {
        let fields: Vec<&str> = line.split(' ').collect();
        let Some(dash) = fields.iter().position(|field| *field == "-") else {
            continue;
        };
        let (Some(root), Some(point), Some(fstype)) =
            (fields.get(3), fields.get(4), fields.get(dash + 1))
        else {
            continue;
        };
        let point = PathBuf::from(unescape(point));
        let longer = best
            .as_ref()
            .is_none_or(|best| point.components().count() >= best.point.components().count());
        if path.starts_with(&point) && longer {
            best = Some(Mount {
                point,
                root: unescape(root),
                fstype: (*fstype).to_owned(),
            });
        }
    }
    best
}

/// How the index treats a mount, by its file system type (the names /proc/filesystems lists).
pub fn class(mount: &Mount) -> FsClass {
    let snapshot = Path::new(&mount.root).components().any(|part| {
        matches!(
            part.as_os_str().to_str(),
            Some(".snapshots" | "timeshift-btrfs")
        )
    });
    match mount.fstype.as_str() {
        // ntfs-3g and exFAT through FUSE: a local disk.
        "fuseblk" => FsClass::Local,
        "fuse" | "nfs" | "nfs4" | "cifs" | "smb3" | "smbfs" | "9p" | "virtiofs" | "ceph"
        | "afs" | "coda" | "ncpfs" | "glusterfs" | "lustre" | "davfs" | "sshfs" => FsClass::Remote,
        fstype if fstype.starts_with("fuse.") => FsClass::Remote,
        "tmpfs" | "ramfs" => FsClass::Volatile,
        "proc" | "sysfs" | "devtmpfs" | "devpts" | "cgroup" | "cgroup2" | "debugfs" | "tracefs"
        | "securityfs" | "bpf" | "autofs" | "mqueue" | "hugetlbfs" | "pstore" | "configfs"
        | "fusectl" | "binfmt_misc" | "efivarfs" | "nsfs" | "rpc_pipefs" | "selinuxfs" => {
            FsClass::Pseudo
        }
        // Snapper keeps its snapshots under `.snapshots`, Timeshift under `timeshift-btrfs`.
        "btrfs" if snapshot => FsClass::Snapshot,
        _ => FsClass::Local,
    }
}

/// One `/sys/class/power_supply/*` entry: its `type`, `online` and `status`.
#[derive(Clone, Debug, PartialEq)]
pub struct Supply {
    pub kind: String,
    pub online: Option<bool>,
    pub status: String,
}

/// Whether the machine runs on battery: no mains or USB supply is online and a battery is discharging.
pub fn on_battery(supplies: &[Supply]) -> bool {
    let plugged = supplies.iter().any(|supply| {
        matches!(supply.kind.as_str(), "Mains" | "USB") && supply.online == Some(true)
    });
    !plugged
        && supplies
            .iter()
            .any(|supply| supply.kind == "Battery" && supply.status == "Discharging")
}

/// What one read of a watch descriptor said: the keys of the folders that changed, the keys the kernel dropped
/// (inotify's `IN_IGNORED`), and whether events were lost.
#[derive(Debug, Default, PartialEq)]
pub struct Events {
    pub changed: Vec<Vec<u8>>,
    /// Folders whose own attributes or place changed (fanotify's name "." or a record without a name): their
    /// parent's listing changed too.
    pub own: Vec<Vec<u8>>,
    pub ignored: Vec<Vec<u8>>,
    pub overflow: bool,
}

fn number<const N: usize>(buffer: &[u8], at: usize) -> Option<[u8; N]> {
    buffer.get(at..at.checked_add(N)?)?.try_into().ok()
}

/// The key of a file handle as `name_to_handle_at(2)` and fanotify give it: its type, then its bytes.
pub fn handle_key(handle_type: i32, handle: &[u8]) -> Vec<u8> {
    [&handle_type.to_ne_bytes()[..], handle].concat()
}

/// fanotify events reported with `FAN_REPORT_DFID_NAME`: each record's folder handle becomes a key. A record that
/// does not fit its event ends the parse.
pub fn fanotify_events(buffer: &[u8]) -> Events {
    let mut events = Events::default();
    let mut at = 0;
    while let (Some(length), Some(meta)) = (number::<4>(buffer, at), number::<2>(buffer, at + 6)) {
        let (length, meta) = (
            u32::from_ne_bytes(length) as usize,
            usize::from(u16::from_ne_bytes(meta)),
        );
        let Some(end) = at.checked_add(length).filter(|&end| end <= buffer.len()) else {
            break;
        };
        if buffer[at + 4] != FANOTIFY_METADATA_VERSION || meta < 24 || meta > length {
            break;
        }
        let mask = number::<8>(buffer, at + 8).map_or(0, u64::from_ne_bytes);
        events.overflow |= mask & FAN_Q_OVERFLOW != 0;
        let mut info = at + meta;
        while let Some(header) = number::<4>(buffer, info).filter(|_| info + 4 <= end) {
            let length = usize::from(u16::from_ne_bytes([header[2], header[3]]));
            if length < 4 || info + length > end {
                break;
            }
            // The header, the fsid, then `struct file_handle`: handle_bytes, handle_type, the handle.
            let bytes = number::<4>(buffer, info + 12).map(|n| u32::from_ne_bytes(n) as usize);
            let kind = number::<4>(buffer, info + 16).map(i32::from_ne_bytes);
            if let (true, Some(bytes), Some(kind)) =
                (HANDLE_RECORDS.contains(&header[0]), bytes, kind)
                && let Some(handle) = buffer
                    .get(info + 20..info + 20 + bytes)
                    .filter(|_| info + 20 + bytes <= info + length)
            {
                // DFID_NAME carries the entry's name after the handle; "." names the folder itself.
                let name = buffer
                    .get(info + 20 + bytes..info + length)
                    .unwrap_or_default();
                let name = &name[..name
                    .iter()
                    .position(|&byte| byte == 0)
                    .unwrap_or(name.len())];
                match header[0] == 3 || name == b"." {
                    true => events.own.push(handle_key(kind, handle)),
                    false => events.changed.push(handle_key(kind, handle)),
                }
            }
            info += length;
        }
        at = end;
    }
    events
}

/// inotify events: each watch descriptor becomes a key.
pub fn inotify_events(buffer: &[u8]) -> Events {
    let mut events = Events::default();
    let mut at = 0;
    while let (Some(wd), Some(mask), Some(length)) = (
        number::<4>(buffer, at),
        number::<4>(buffer, at + 4),
        number::<4>(buffer, at + 12),
    ) {
        let mask = u32::from_ne_bytes(mask);
        let Some(next) = (at + 16)
            .checked_add(u32::from_ne_bytes(length) as usize)
            .filter(|&n| n <= buffer.len())
        else {
            break;
        };
        match () {
            _ if mask & IN_Q_OVERFLOW != 0 => events.overflow = true,
            _ if mask & IN_IGNORED != 0 => events.ignored.push(wd.to_vec()),
            _ => events.changed.push(wd.to_vec()),
        }
        at = next;
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOUNTINFO: &str = "\
22 1 0:21 / / rw,relatime shared:1 - btrfs /dev/nvme0n1p3 rw,subvol=/@
23 22 0:22 /@home /home rw,relatime shared:2 - btrfs /dev/nvme0n1p3 rw,subvol=/@home
24 22 0:5 / /proc rw,nosuid - proc proc rw
25 22 0:30 / /tmp rw - tmpfs tmpfs rw
26 23 0:31 / /home/ana/My\\040Server rw - fuse.sshfs ana@host: rw
27 22 0:21 /@/.snapshots/12/snapshot /.snapshots/12/snapshot ro - btrfs /dev/nvme0n1p3 ro,subvol=/@/.snapshots/12/snapshot
28 22 8:17 / /run/media/ana/USB rw - fuseblk /dev/sdb1 rw
29 22 8:33 / /run/media/ana/USB rw - vfat /dev/sdc1 rw
30 22 0:40 / /mnt/nas rw - nfs4 nas:/export rw
";

    fn class_of(path: &str) -> (PathBuf, FsClass) {
        let mount = mount_of(MOUNTINFO, Path::new(path)).unwrap();
        (mount.point.clone(), class(&mount))
    }

    #[test]
    fn the_mount_table_classes_each_file_system() {
        assert_eq!(
            class_of("/home/ana/Documents"),
            ("/home".into(), FsClass::Local)
        );
        assert_eq!(class_of("/usr/share"), ("/".into(), FsClass::Local));
        assert_eq!(class_of("/proc/1"), ("/proc".into(), FsClass::Pseudo));
        assert_eq!(class_of("/tmp/x"), ("/tmp".into(), FsClass::Volatile));
        assert_eq!(
            class_of("/home/ana/My Server/a"),
            ("/home/ana/My Server".into(), FsClass::Remote)
        );
        assert_eq!(
            class_of("/.snapshots/12/snapshot/home"),
            ("/.snapshots/12/snapshot".into(), FsClass::Snapshot)
        );
        assert_eq!(
            class_of("/run/media/ana/USB/a"),
            ("/run/media/ana/USB".into(), FsClass::Local)
        );
        assert_eq!(
            mount_of(MOUNTINFO, Path::new("/run/media/ana/USB"))
                .unwrap()
                .fstype,
            "vfat"
        );
        assert_eq!(class_of("/mnt/nas"), ("/mnt/nas".into(), FsClass::Remote));
        assert_eq!(
            class_of("/procfs"),
            ("/".into(), FsClass::Local),
            "a prefix of a name is not a parent"
        );
        assert_eq!(mount_of("garbage\n\n1 2 3", Path::new("/")), None);
        assert_eq!(unescape("a\\040b\\134c\\9"), "a b\\c\\9");
    }

    #[test]
    fn battery_means_no_power_and_a_discharging_battery() {
        let supply = |kind: &str, online: Option<bool>, status: &str| Supply {
            kind: kind.into(),
            online,
            status: status.into(),
        };
        let battery = supply("Battery", None, "Discharging");
        assert!(on_battery(&[
            supply("Mains", Some(false), ""),
            battery.clone()
        ]));
        assert!(on_battery(std::slice::from_ref(&battery)));
        assert!(!on_battery(&[
            supply("Mains", Some(true), ""),
            battery.clone()
        ]));
        assert!(!on_battery(&[supply("USB", Some(true), ""), battery]));
        assert!(!on_battery(&[supply("Battery", None, "Charging")]));
        assert!(!on_battery(&[]), "a desktop has no battery");
    }

    fn fanotify_event(mask: u64, records: &[(u8, i32, &[u8])]) -> Vec<u8> {
        let mut info = Vec::new();
        for &(kind, handle_type, handle) in records {
            let length = 20 + handle.len() + 4;
            info.extend_from_slice(&[kind, 0]);
            info.extend_from_slice(&(length as u16).to_ne_bytes());
            info.extend_from_slice(&[0; 8]);
            info.extend_from_slice(&(handle.len() as u32).to_ne_bytes());
            info.extend_from_slice(&handle_type.to_ne_bytes());
            info.extend_from_slice(handle);
            info.extend_from_slice(b"ab\0\0");
        }
        let mut event = Vec::new();
        event.extend_from_slice(&((24 + info.len()) as u32).to_ne_bytes());
        event.extend_from_slice(&[FANOTIFY_METADATA_VERSION, 0]);
        event.extend_from_slice(&24u16.to_ne_bytes());
        event.extend_from_slice(&mask.to_ne_bytes());
        event.extend_from_slice(&(-1i32).to_ne_bytes());
        event.extend_from_slice(&0i32.to_ne_bytes());
        event.extend_from_slice(&info);
        event
    }

    #[test]
    fn fanotify_records_give_folder_handles() {
        let mut buffer = fanotify_event(0x100, &[(2, 1, &[1, 2, 3, 4, 5, 6, 7, 8])]);
        let mut own = fanotify_event(0x4, &[(2, 1, &[7; 8])]);
        let at = own.len() - 4;
        own[at..].copy_from_slice(b".\0\0\0");
        buffer.extend(own);
        buffer.extend(fanotify_event(
            0x1000_0000,
            &[(10, 1, &[9; 8]), (12, 1, &[10; 8])],
        ));
        buffer.extend(fanotify_event(FAN_Q_OVERFLOW, &[]));
        let events = fanotify_events(&buffer);
        assert_eq!(
            events.changed,
            [
                handle_key(1, &[1, 2, 3, 4, 5, 6, 7, 8]),
                handle_key(1, &[9; 8]),
                handle_key(1, &[10; 8])
            ]
        );
        assert_eq!(events.own, [handle_key(1, &[7; 8])]);
        assert!(events.overflow);
        for length in 0..buffer.len() {
            let parsed = fanotify_events(&buffer[..length]);
            assert!(parsed.changed.len() <= 3);
        }
        let mut lying = fanotify_event(0x100, &[(2, 1, &[1; 8])]);
        lying[24 + 12] = 200;
        assert!(
            fanotify_events(&lying).changed.is_empty(),
            "a handle longer than its record"
        );
    }

    #[test]
    fn inotify_events_give_watch_descriptors() {
        let event = |wd: i32, mask: u32, name: &[u8]| {
            let mut event = Vec::new();
            event.extend_from_slice(&wd.to_ne_bytes());
            event.extend_from_slice(&mask.to_ne_bytes());
            event.extend_from_slice(&0u32.to_ne_bytes());
            event.extend_from_slice(&(name.len() as u32).to_ne_bytes());
            event.extend_from_slice(name);
            event
        };
        let buffer = [
            event(3, 0x100, b"new\0"),
            event(4, IN_IGNORED, b""),
            event(-1, IN_Q_OVERFLOW, b""),
        ]
        .concat();
        let events = inotify_events(&buffer);
        assert_eq!(events.changed, [3i32.to_ne_bytes().to_vec()]);
        assert_eq!(events.ignored, [4i32.to_ne_bytes().to_vec()]);
        assert!(events.overflow);
        assert_eq!(inotify_events(&buffer[..18]).changed.len(), 0, "a cut name");
    }
}
