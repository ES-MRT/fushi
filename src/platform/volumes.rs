//! GLib's rule for which mounts a file manager shows (`g_unix_mount_entry_guess_should_display` in
//! gio/gunixmounts.c).

use std::path::Path;

use ctappearance::mounts::Mount;

const INTERNAL_TYPES: &[&str] = &[
    "adfs",
    "afs",
    "auto",
    "autofs",
    "autofs4",
    "cgroup",
    "cgroup2",
    "configfs",
    "cxfs",
    "debugfs",
    "devfs",
    "devpts",
    "devtmpfs",
    "ecryptfs",
    "fdescfs",
    "fuse.gvfsd-fuse",
    "fuse.portal",
    "fusectl",
    "gfs",
    "gfs2",
    "gpfs",
    "hugetlbfs",
    "kernfs",
    "linprocfs",
    "linsysfs",
    "lustre",
    "lustre_lite",
    "mfs",
    "mqueue",
    "ncpfs",
    "nfsd",
    "nullfs",
    "ocfs2",
    "overlay",
    "proc",
    "procfs",
    "pstore",
    "ptyfs",
    "rootfs",
    "rpc_pipefs",
    "securityfs",
    "selinuxfs",
    "sysfs",
    "tmpfs",
    "usbfs",
];

const INTERNAL_SOURCES: &[&str] = &["/dev/loop", "/dev/vn", "devpts", "nfsd", "none", "sunrpc"];

// GLib's system mount paths, with LOCALSTATEDIR and RUNSTATEDIR as `/var` and `/run`.
const INTERNAL_PATHS: &[&str] = &[
    "/",
    "/bin",
    "/boot",
    "/compat/linux/proc",
    "/compat/linux/sys",
    "/dev",
    "/etc",
    "/home",
    "/lib",
    "/lib64",
    "/libexec",
    "/live/cow",
    "/live/image",
    "/media",
    "/mnt",
    "/net",
    "/opt",
    "/proc",
    "/rescue",
    "/root",
    "/run",
    "/sbin",
    "/srv",
    "/sys",
    "/tmp",
    "/usr",
    "/usr/X11R6",
    "/usr/local",
    "/usr/obj",
    "/usr/ports",
    "/usr/src",
    "/usr/xobj",
    "/var",
    "/var/crash",
    "/var/local",
    "/var/log",
    "/var/log/audit",
    "/var/mail",
    "/var/run",
    "/var/tmp",
];

/// GLib's system-internal test: kernel and virtual file systems, system paths, and binds of a sub-tree (root not `/`).
fn internal(mount: &Mount) -> bool {
    let path = mount.path.to_string_lossy();
    INTERNAL_TYPES.contains(&mount.fs_type.as_str())
        || INTERNAL_SOURCES.contains(&mount.source.as_str())
        || INTERNAL_PATHS.contains(&path.as_ref())
        || ["/dev/", "/proc/", "/sys/"]
            .iter()
            .any(|prefix| path.starts_with(prefix))
        || path.ends_with("/.gvfs")
        || mount.root != Path::new("/")
}

/// Whether a file manager shows the mount: not internal, no `/.` in its path, and under `/run/media/$USER/`
/// (any `/run/media/` for root), `/media/` or `$HOME/`. `accessible` is `access(R_OK|X_OK)`; `block` says the
/// source is a block device.
pub fn user_visible(
    mount: &Mount,
    home: &Path,
    user: &str,
    is_root: bool,
    accessible: impl Fn(&Path) -> bool,
    block: impl Fn(&str) -> bool,
) -> bool {
    let path = mount.path.to_string_lossy();
    if internal(mount) || path.contains("/.") {
        return false;
    }
    let runtime = if is_root {
        path.starts_with("/run/media/")
    } else {
        path.starts_with(&format!("/run/media/{user}/"))
    };
    if runtime || path.starts_with("/media/") {
        // GLib compares strings: `/media/disk` has the parent `/media`, which is not under `/media/`.
        let parent = mount.path.parent().unwrap_or(Path::new("/"));
        if parent.to_string_lossy().starts_with("/media/") && !accessible(parent) {
            return false;
        }
        return !(mount.source.starts_with('/')
            && block(&mount.source)
            && !accessible(&mount.path));
    }
    // GLib compares strings here too: the home path, then a `/`.
    path.strip_prefix(home.to_string_lossy().as_ref())
        .is_some_and(|rest| rest.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use ctappearance::mounts::mountinfo;

    use super::*;

    const MOUNTINFO: &str = "22 1 0:21 / /proc rw,nosuid shared:5 - proc proc rw\n\
        30 1 8:2 / / rw,relatime shared:1 - ext4 /dev/sda2 rw\n\
        90 30 8:17 / /run/media/ana/My\\040Stick rw,nosuid shared:50 - vfat /dev/sdb1 rw,uid=1000\n\
        91 30 8:18 / /run/media/bob/Theirs rw shared:51 - ext4 /dev/sdb2 rw\n\
        92 30 0:50 / /home/ana/remote rw - fuse.sshfs ana@host:/srv rw\n\
        93 30 0:51 / /run/user/1000/gvfs rw - fuse.gvfsd-fuse gvfsd-fuse rw\n\
        94 30 8:2 /srv /home/ana/bind rw - ext4 /dev/sda2 rw\n\
        95 30 8:19 / /media/disk rw - ext4 /dev/sdc1 rw\n\
        96 30 0:52 / /home/ana/.cache/doc rw - fuse.portal portal rw\n\
        97 30 0:53 / /home/ana/.hidden/mnt rw - ext4 /dev/sdd1 rw\n";

    #[test]
    fn user_visible_follows_glibs_rule() {
        let visible = |is_root: bool, accessible: fn(&Path) -> bool| -> Vec<String> {
            mountinfo(MOUNTINFO.as_bytes())
                .iter()
                .filter(|mount| {
                    user_visible(
                        mount,
                        Path::new("/home/ana"),
                        "ana",
                        is_root,
                        accessible,
                        |_| true,
                    )
                })
                .map(|mount| mount.path.to_string_lossy().into_owned())
                .collect()
        };
        assert_eq!(
            visible(false, |_| true),
            ["/run/media/ana/My Stick", "/home/ana/remote", "/media/disk"]
        );
        assert_eq!(visible(true, |_| true).len(), 4);
        assert_eq!(
            visible(false, |path| !path.starts_with("/media/disk")),
            ["/run/media/ana/My Stick", "/home/ana/remote"]
        );
        let boot = &mountinfo(b"40 30 8:1 / /boot rw - ext4 /dev/sda1 rw\n")[0];
        assert!(!user_visible(
            boot,
            Path::new("/"),
            "root",
            true,
            |_| true,
            |_| true
        ));
    }
}
