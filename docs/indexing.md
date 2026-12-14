# The name index

## Goal and scope

Fushi keeps its own index of file names, so search and tags answer from RAM
instead of walking the disk. This document says what the index holds, where it
lives, how it is built and kept current, and how to check or delete it. It
covers names only; file contents stay with LocalSearch
(`docs/linux-integration.md`). The design and its sources are in the research
note `fushi-lab/research/indexing.md` (R4); the numbers come from
`fushi-lab/research/bench/index/results.md`.

## Reader

An engineer or agent who changes `src/index/`, the platform bodies in
`src/platform/linux_index.rs` and `src/platform/macos/index.rs`, or the search
and tag code that calls the index.

## Inputs and outputs

- **Inputs:** the home folder, each local volume the user opens, the mount
  table (`/proc/self/mountinfo`), power supplies (`/sys/class/power_supply`).
- **Outputs:** one file per volume in `$XDG_CACHE_HOME/fushi/index/`
  (`~/.cache/fushi/index/` by default, per the XDG Base Directory spec), and
  the API in `src/index/mod.rs`: `start`, `add_root`, `refresh`, `search`,
  `tags_within`, `known_tags`, `measure`, `covered`, `flush`.

## What is indexed

1. `index::start()` runs once at app start (`src/main.rs`). It adds the volume
   that holds `$HOME`. It does not run when Malaysia's search service
   (`org.malaysia.Search1`) owns its bus name or is activatable
   (`platform::search_service`): that service runs this same index, and two
   copies would split the user's fanotify and inotify limits. Search, tags and
   Get Info then walk the disk, as they do for a volume the index lacks.
2. Each folder a window shows calls `index::add_root(folder)`
   (`src/window.rs`), which adds the volume that holds it. The call only sends
   the folder to the engine, once per folder. On the home's file system (same
   `f_fsid` and subvolume) the crawl starts at `$HOME`, so other users' homes
   and the rest of a system volume are never read. Elsewhere it starts at the
   mount point.
3. The volume's class comes from the mount table, by file system type
   (`src/platform/index_rules.rs`, `class`). Reading the table never touches
   the mount, so a hung network share cannot block the index.

| Class | Types | Treatment |
|---|---|---|
| Local | ext4, Btrfs, XFS, vfat, `fuseblk` (ntfs-3g, exFAT) … | crawled, watched, saved |
| Volatile | tmpfs, ramfs | crawled and watched, never saved |
| Remote | NFS, CIFS/SMB, 9p, virtiofs, sshfs and every other `fuse.*` … | never crawled |
| Pseudo | proc, sysfs, cgroup, autofs … | never crawled |
| Snapshot | Btrfs under `.snapshots` (Snapper) or `timeshift-btrfs`, or a read-only subvolume (`BTRFS_IOC_SUBVOL_GETFLAGS`) | never crawled |

4. Inside a volume the crawl skips what the listing hides: names that start
   with a dot (`.git`, `.cache`, `.snapshots`), names in the folder's `.hidden`
   file, and the platform's hidden flag. It never follows a link.
5. A folder on another device (a mount point or another Btrfs subvolume) is
   listed but not entered.

## The crawl

1. The engine thread owns the work. Two worker threads read folders. Each
   worker runs in the idle I/O class (`ioprio_set`, `IOPRIO_CLASS_IDLE`) and
   the idle CPU policy (`SCHED_IDLE`); neither needs a privilege
   (ioprio_set(2), sched(7)).
2. A worker reads a folder with `read_dir` and one `fstatat` per entry,
   relative to the folder. It reads each entry's tags (`user.xdg.tags`).
3. The engine applies the listing: unchanged entries keep their id, gone ones
   are dropped with their subtree, new folders are queued.
4. On battery, no new crawl starts. "On battery" means no mains or USB supply
   is online and a battery is discharging (sysfs-class-power). Live updates
   keep running. The state is read every 30 seconds.
5. A volume stops growing at 2,000,000 entries (`volume::MAX_ENTRIES`). Its
   searches then report that the index does not cover the scope.

## Resume after a restart

1. The engine loads the volume's file and serves searches from it at once.
2. It compares each folder's stored stamp, `max(mtime, ctime)` in
   nanoseconds, with the folder on disk. That stamp changes when an entry is
   added, removed or renamed. It is plocate's method.
3. A folder with the same stamp is not read; its subfolders are checked.
   A changed folder is read again. A folder that was never read (stamp 0) is
   always read.

A file's size and mtime are those of the last read of its folder. Writing a
file does not change its folder's stamp, so a caller that shows them should
stat the hits it draws.

Tags follow the same rule. A folder's own tags change its ctime, so a resume
reads them again. A file's tags set by another app while Fushi was closed show
once its folder is read again; while Fushi runs, live updates and
`tags::set_tags` keep them current.

## Live updates

1. Each folder gets a mark when it is read or checked.
2. fanotify comes first: an inode mark per folder with `FAN_REPORT_DFID_NAME`
   and `FAN_RENAME` (unprivileged since Linux 5.13; `FAN_RENAME` since 5.17)
   (fanotify_init(2), fanotify_mark(2)). Events carry the folder's file
   handle, matched with `name_to_handle_at` (`AT_HANDLE_FID` since 6.5).
3. A folder fanotify refuses (an older kernel, FUSE, a Btrfs subvolume with its
   own fsid, no file handle) gets an inotify watch instead (inotify(7)).
4. Each mechanism uses at most 80 % of the user's limit
   (`/proc/sys/fs/fanotify/max_user_marks`,
   `/proc/sys/fs/inotify/max_user_watches`). A folder past both limits is
   checked by stamp every 15 minutes.
5. Events gather for 100 ms; then each changed folder is read again.
6. A lost event queue (`FAN_Q_OVERFLOW`, `IN_Q_OVERFLOW`) checks every folder's
   stamp again.
7. On macOS there are no live marks: every folder is checked by stamp every 15
   minutes.

## File format

`src/index/format.rs`, version 2 (version 1 had no blocks). All integers are little-endian; "varint" is
LEB128.

| Part | Layout |
|---|---|
| Header, 40 bytes | `FUSHIIDX`, version u32, `f_fsid` u64, Btrfs subvolume u64 (0 elsewhere), body length u64, CRC-32 of the body u32 |
| Root | varint length, the crawl root's path |
| Tags | varint count; each a varint length and UTF-8 bytes |
| Entries | varint count; each: varint distance back to its parent, flags byte (kind in bits 0–1, mount point in bit 2), varint bytes shared with the previous name, varint suffix length, suffix, varint size, varint 512-byte blocks on disk, zigzag varint of the stamp minus the previous stamp |
| Tagged | varint count; each: varint entry delta, varint tag index |

1. Entries run breadth-first from the root, each folder's entries sorted by
   name bytes. Writing compacts the table: dead entries are left out.
2. The file name is `<f_fsid>-<subvolume>.idx` in hex. The key is never
   `st_dev`, which Btrfs renumbers at each mount (KDE bug 402154).
3. A save writes a temporary file with mode 0600, fsyncs it, renames it over
   the old one and fsyncs the folder. A crash leaves the old file or the new
   one.
4. A load checks the magic, version, length and CRC, then every count against
   the bytes left, every parent link (earlier, a folder, breadth-first order),
   every name (not empty, no `/` or NUL, not `.` or `..`, no name twice in a
   folder), every flag and every tag index, and that no byte is left over.
   A file that fails any check is deleted and the volume is crawled again.

## Memory and speed

Measured in the Linux box on synthetic trees (results in
`fushi-lab/research/bench/index/results.md`):

| | 100k names | 1M names |
|---|---|---|
| RAM | 7 MB | 66–71 MB |
| File | 3.6 MB | 35.8 MB |
| Load | 17 ms | 178 ms |
| Search, usual word, 4 threads | under 1 ms | about 5 ms |
| Search, one letter, 4 threads | 3 ms | 18 ms |

`fushi --locate` on a scratch home of 200,000 files on XFS, warm cache: the
first crawl took 156 ms, a resume with nothing changed 42 ms (2,021 folders
checked, none read), a resume after one new file 49 ms (one folder read).

The cap of 2,000,000 entries bounds the RAM at about 140 MB per volume.

## Search

`index::search(query, found)` streams hits to `found` in batches: 100 first,
then 2,000, shallow ones first after a load. `found` returns false to stop.
The result says whether the index covers all of `query.scope`; when it does
not (no scope, a hidden folder, a volume not indexed, still crawling, full),
the caller walks the disk as well.

1. Names are folded once when they enter the index: lowercase, without
   accents (precomposed letters by their NFD base letter, combining marks
   dropped). The query is folded the same way (`src/index/fold.rs`).
2. `Match::Contains` keeps names that hold every word; `Match::Prefix` keeps
   names that start with the whole text.
3. `kinds` keeps only some kinds (`Kind::bit`), `tag` only items with a tag,
   `scope` only items inside a folder (not the folder itself).
4. The scan runs on up to 4 threads over one buffer of folded names.

## Who asks it

1. **Search** (`platform::search` on Linux): the index streams the name
   matches first, each checked against the search's criteria
   (`walk::meets`); `kind:folder` and a tag the index spells one way narrow
   the scan itself (`walk::index_query`). LocalSearch then adds content
   matches. The walk runs only when the index does not cover the scope, and
   it skips the folders the index covers (`index::covered`). This Mac is the
   home folder on Linux, which the index covers. macOS keeps Spotlight
   (`mdfind`).
2. **Tags** (`tags::tagged`, `tags::known`): the sidebar's tag places, All
   Tags and Settings ▸ Tags read the index; a walk answers where it does not
   reach. `tags::set_tags` calls `index::refresh`, so Fushi's own tag changes
   show at once, without a live event.
3. **Get Info** (`info::measure`): `index::measure` sums the folder's subtree
   at once; the walk then replaces it with the exact count, which includes
   hidden items and sizes written since the folder was last read.
4. **Quit**: `index::flush()` saves after the app's run loop ends. Between
   saves at most 10 seconds of changes wait, and a resume repairs them.

## Privacy

1. The index lives only in the user's cache: the folder has mode 0700, each
   file 0600.
2. It holds names, sizes, dates and tags, never contents.
3. It never reads other users' homes, network shares or snapshots.

## Checking it

`fushi --locate [--prefix] [--files] [--folders] [--tag TAG] [--in FOLDER]
[--tags] [WORDS…]` brings the index up to date, prints each match's path (or
every known tag with `--tags`), and prints one line of numbers on stderr:
hits, whether the scope is covered, search and update times, names, RAM, and
folders read and checked.

## Deleting it

Quit Fushi, then delete the folder: `rm -r ~/.cache/fushi/index`. The next
start crawls again. Files of volumes not opened for 90 days are deleted at
start.
