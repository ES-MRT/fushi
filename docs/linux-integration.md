# Linux integration

## Goal

This file names, for each Finder feature, the freedesktop spec or D-Bus
service a Linux file manager uses, what Nautilus, Dolphin and COSMIC Files do,
and the smallest way Fushi does it in Rust on BarrierKit (BK).

## Scope

It starts at the files and buses of a Linux session and ends at Fushi's
packaging. It covers Malaysia only: Wayland, a systemd user session, a session
bus, and an unsandboxed Fushi. The look of Finder is in `finder-window.md` and
`finder-menus.md`. macOS is a test platform and is out of scope.

## Reader

The engineer who writes Fushi. They know Rust and BK, not the Linux desktop
specs.

## Inputs and outputs

- **Inputs:** the freedesktop specs, the portal and UDisks2 docs, and the code of
  Nautilus, Dolphin/KIO, Thunar, Nemo, Caja, libfm-qt and COSMIC Files on
  their default branches, read on 2026-11-27. GPL code was read for behavior
  only. BK's `Cargo.toml`, `crates/bk/src/portal.rs`, `crates/bk/src/platform/linux/`
  and `docs/barrierkit/18-platform.md`. Malaysia's `README.md` and `ROADMAP.md`.
- **Outputs:** one decision per feature, and the files Fushi ships.

## Ground rules

- No GLib, GIO or GVfs. COSMIC Files links GIO only behind its `gvfs` feature
  and falls back to "not supported" without it ([C-trash-fallback]); Fushi
  reads the spec'd files and calls D-Bus itself.
- Crates: only those of `AGENTS.md` owner rule 3, all already in BK's tree.
  `nix` has no xattr calls; Fushi uses `libc::{lgetxattr, lsetxattr, llistxattr}`
  ([nix], [getxattr]).
- Malaysia facts used below: the session will export `XDG_CURRENT_DESKTOP=X-Malaysia`
  ([M-roadmap]); shell parts start as systemd user units by D-Bus name and
  call system services through `zbus` directly ([M-readme]); Malaysia writes its
  own portal ([M-readme]). Fushi's app id is `org.malaysia.Fushi` (`AGENTS.md`).
- Owner rule 2 of `AGENTS.md` holds. The pieces that move into BK are listed
  once, in [barrierkit-gaps.md](barrierkit-gaps.md).

## Summary

| # | Finder feature | Linux mechanism | Nautilus / Dolphin / COSMIC | Fushi |
|---|---|---|---|---|
| 1 | Sidebar: Favorites, Locations, Recents, Trash | `user-dirs.dirs`; GTK `bookmarks`; UDisks2; `/proc/self/mountinfo`; `recently-used.xbel` | GLib user dirs, GTK bookmarks, GIO volume monitor / KIO places in `user-places.xbel`, Solid / own config, GIO | Parse user dirs and GTK bookmarks; UDisks2 over `zbus`; mountinfo with GLib's display rule |
| 2 | Trash, Put Back, Empty Trash | Trash spec 1.0 | GIO + GVfs `trash:///` / KIO trash worker / GIO only | Write the spec: home trash, `.Trash-$uid`, `O_EXCL` info, `rename` |
| 3 | Kind and icons | shared-mime-info 0.21; Icon Theme 0.13; Icon Naming 0.8.90 | GIO content types / `QMimeDatabase` / `xdg-mime` crate | Read `globs2`, `aliases`, `subclasses`, `generic-icons`; theme lookup; BK symbols in the sidebar |
| 4 | Thumbnails, Quick Look | Thumbnail spec 0.9.0; `.thumbnailer` files; `Thumbnailer1`; `NautilusPreviewer2` | gnome-desktop factory in bwrap, Sushi / Thunar: tumbler / runs `.thumbnailer` itself | Cache per spec; images through Skia; `.thumbnailer` under bwrap; own Quick Look panel |
| 5 | Open, Open With, defaults | Desktop Entry 1.5; mimeapps 1.0.1; xdg-activation; OpenURI portal | `GDesktopAppInfo` / – / `cosmic-mime-apps` + own `Exec` | Parse `.desktop` and `mimeapps.list`; launch by D-Bus or `Exec` with a token |
| 6 | Reveal in Fushi | `org.freedesktop.FileManager1` | Served by Nautilus, Dolphin, Thunar; COSMIC spawns itself | Serve it on `zbus`; ship its D-Bus service file |
| 7 | Copy, move, rename, duplicate, new folder, compress, undo, live updates | syscalls; clipboard MIME conventions; FileTransfer portal; inotify | GIO jobs, autoar, one undo step / KIO jobs, Ark, undo stack / own jobs, `zip`, notify | `std` + `renameat2` + xattr copy; ZIP with `flate2`; command undo; one inotify watch per open folder |
| 8 | Tags, comments | `user.xdg.tags` (KDE), `user.xdg.comment` | Stars in a TinySPARQL DB / KFileMetaData xattrs / none | Tags in `user.xdg.tags`; colors in Fushi's config |
| 9 | Search | LocalSearch (`Tracker3.Endpoint`); Baloo (no D-Bus query) | LocalSearch + walk / Baloo / parallel walk | The desktop's search service (`bk::search`), LocalSearch for contents, then a walk of names |
| 10 | Get Info | `statx`, `chmod`, `chown`, POSIX ACL xattrs, `statvfs` | No ACLs / ACL editor | `std` + `libc`; ACLs not read |
| 11 | Connect to Server | GVfs, reachable only through GIO | GIO / KIO workers / GIO | `gio mount`; shares from GVfs's FUSE folder |
| 12 | AirDrop, iCloud, Share | none; Email portal | none | Omit AirDrop and iCloud; Share ▸ Mail through the Email portal |
| 13 | Eject, burn, Services | UDisks2 `Unmount`, `PowerOff`, `Eject`; no burn or Services standard | GIO eject; scripts / service menus | Eject via UDisks2; no burning; Services: Set Desktop Picture |
| 14 | Packaging | Desktop Entry, D-Bus activation, systemd unit, AppStream, hicolor | 1 desktop file, 2 D-Bus services, 1 unit, metainfo | Ship the files of `data/`; default through `x-malaysia-mimeapps.list` |
| 15 | Preferences (`com.apple.finder`) | Malaysia's `org.malaysia.Preferences1`; `$XDG_CONFIG_HOME/malaysia/<domain>.domain` | GSettings / KConfig `dolphinrc` / `cosmic-config` | BK's defaults (`ctappearance::preferences`), domain `org.malaysia.Fushi` |
| 16 | AppleScript and Shortcuts (Finder dictionary) | Malaysia's `org.malaysia.Tools1` for AI clients | `org.gnome.Nautilus.FileOperations2` (private) / `org.kde.dolphin.MainWindow` / none | Serve the tools on `org.malaysia.Fushi.Tools`; ship a `.provider` and a D-Bus service file |
| 17 | Open and save panels of other apps | `org.freedesktop.impl.portal.FileChooser` | Nautilus itself, since GNOME 47 ([N-repo]) / its own portal service ([K-portal]) / – | Serve the portal from `fushi --panel`; the desktop chooses it in its `portals.conf` |
| 18 | Migration Assistant's files | UDisks2 `Mount` with `ro`; usbmuxd | none | `fushi --bring` copies the plan Malaysia's Greetings writes |

## 1. Sidebar: Favorites, Locations, Recents, Trash

**Favorites.**

- **Spec.** `$XDG_CONFIG_HOME/user-dirs.dirs` holds lines `XDG_<NAME>_DIR="$HOME/Path"`
  or `"/Path"`; the man page lists DESKTOP, DOWNLOAD, TEMPLATES, PUBLICSHARE,
  DOCUMENTS, MUSIC, PICTURES and VIDEOS ([user-dirs.5]). A folder set to
  `$HOME` is disabled ([xdg-user-dirs]). Nautilus also maps a Projects folder
  ([N-icons]), so read every `XDG_*_DIR` key, not a fixed list.
- **Fushi.** `ctappearance::xdg::user_dirs()` parses the file;
  `src/platform/linux.rs` `places` keeps Desktop, Documents and Downloads.

**Applications.** Linux has no folder of apps, so Fushi lists them.

- **Spec.** Each `applications/` dir of `$XDG_DATA_HOME` and `$XDG_DATA_DIRS`
  holds desktop entries. The first file of a desktop file ID wins; `Hidden`
  deletes the entry and `NoDisplay` keeps it out of menus ([desktop-entry]).
- **Fushi.** `applications:///` is a place of its own, first in
  Favorites and in Go ▸ Applications. `desktop_entry::listed` keeps each ID's
  first entry that is not `Hidden` or `NoDisplay`, by name, and
  `src/platform/linux.rs` `installed_apps` drops the ones that cannot launch.
  An entry shows its app's `Name` and `Icon`, and opening it launches the app,
  as Finder opens an app bundle.

**Bookmarks.** Malaysia uses the GTK file.

- **Spec.** There is none. `$XDG_CONFIG_HOME/gtk-3.0/bookmarks` holds one URI
  per line with an optional space and label. GTK 4 still reads that path
  ([GTK-bookmarks]).
- **Readers.** Nautilus ([N-bookmarks]), Thunar ([T-util]), Nemo
  ([Nemo-bookmarks]), Caja ([Caja-bookmarks]), libfm-qt ([libfm-bookmarks]),
  and every GTK file chooser.
- **KDE.** KIO keeps its places in `$XDG_DATA_HOME/user-places.xbel`
  ([K-places]). Only Qt/KDE dialogs read it.
- **COSMIC.** It keeps favorites in its own config ([C-config]).
- **Why GTK's.** It has the most readers and the smallest format.
  `src/platform/bookmarks.rs` parses and rewrites it, and `src/sidebar.rs`
  writes it through a temporary file.

**Locations: volumes and drives.**

- **UDisks2** ([udisks]). The bus is `org.freedesktop.UDisks2`. Read
  `org.freedesktop.DBus.ObjectManager.GetManagedObjects` at
  `/org/freedesktop/UDisks2`, then follow `InterfacesAdded` and
  `InterfacesRemoved`.
  - Show a `Block` with a `Filesystem` interface unless `HintIgnore` is true.
    Use `HintName`, `IdLabel` and `HintSymbolicIconName` ([udisks-block]).
  - `Filesystem.Mount(a{sv})` returns the mount path; `MountPoints` is `aay`
    ([udisks-fs]).
  - UDisks2 checks authorization. `auth.no_user_interaction` false lets a
    polkit agent ask ([udisks-opts], [polkit]). Malaysia needs that agent.
- **Other mounts** (NFS, CIFS, sshfs, the GVfs FUSE bridge) are only in
  `/proc/self/mountinfo`. Its fields escape spaces as octal, and `poll` marks
  the file `POLLPRI` on every mount change ([mountinfo]).
- **Which to show.** GLib's rule: mounts under `/run/media/$USER/`, `/media/`
  or `$HOME/`, none inside a dot path, none of the system's own
  ([G-unixmounts]). Fushi uses the same rule.
- **Fushi.** BK's `ctappearance::mounts` parses mountinfo,
  `src/platform/volumes.rs` applies the rule, and BK's `simple::disks` lists,
  mounts and ejects. A `HintSystem` block
  shows only when it is mounted where the rule allows. `platform::watch_volumes`
  merges both and hands the list over again after each mount change (`poll` on
  mountinfo) and each disk UDisks2 adds or removes; it mounts a disk whose
  `HintAuto` asks for it, as a desktop without GVfs must.
- **A volume that does not answer.** A dead NFS server or a USB card that
  stopped responding blocks every read of its mount. `src/live.rs`
  `use_silent_volumes` reads each volume's `statvfs` off the UI thread each
  time the list changes; one that does not answer within 2 s shows dimmed in
  the sidebar and cannot be selected, and Fushi does not list, watch, name or
  draw the icons of what lies on it. A read that never returns holds only its
  own thread, which nothing joins; the kernel still waits for a read already
  sent to the disk before the process ends.
- **Connected servers.** A mount that only mountinfo lists (sshfs, NFS, CIFS,
  the GVfs FUSE folders) is a connected server with an eject button.
  `platform::eject` unmounts it with `fusermount3 -u` ([fusermount3]), then
  `umount` for a mount `fstab` marks `user` ([umount.8]); `-z` and `-l` force
  it after the busy alert.
- **Reference FMs.** Nautilus reads volumes through GIO's volume monitors,
  which GVfs implements ([gvfs]); COSMIC calls `gio::VolumeMonitor`
  ([C-gvfs]); Dolphin uses Solid inside KIO's places model ([K-places]).

**iOS devices.** GVfs's `afc` backend and Nautilus read an iPhone through
libimobiledevice. Fushi speaks the same protocols with its own client, on the
`/var/run/usbmuxd` socket the `usbmuxd` package serves, and keeps GVfs's
`afc://<udid>/` URIs: [ios-devices.md](ios-devices.md).

**Network.** Browsing `network:///` is a GVfs backend ([gvfs]). Fushi's Network
place (Go ▸ Network, the Computer view's Network item) lists it with
`gio list -a standard::display-name,standard::target-uri network:///` off the UI
thread (`platform::network_items`, parsed in `src/platform/gvfs.rs`); an entry
opens through Connect to Server's `gio mount` (section 11). Without GVfs the
place is empty.

**Recents.**

- **Spec.** The Desktop Bookmark spec 0.8.5 defines
  `$XDG_DATA_HOME/recently-used.xbel`: XBEL 1.0, one `bookmark` per URI with
  `added`, `modified` and `visited`, a mandatory `mime:mime-type` and
  `bookmark:applications` ([bookmark-spec]). GTK 4 writes that file
  ([GTK-recent]).
- **Writers.** Nautilus adds each file it opens ([N-program-choosing]).
- **COSMIC.** It reads it with the `recently-used-xbel` crate ([C-recents]).
- **Fushi.** BK's `simple::recents` reads and rewrites it as GLib's
  GBookmarkFile does, with GTK's 1000-item and 30-day limits. `platform::open`
  adds each file it opens; `platform::recents()` lists them. A window adds the
  folder it shows as `inode/directory`, as KIO does for Dolphin
  ([KRecentDocument](https://invent.kde.org/frameworks/kio/-/blob/master/src/core/krecentdocument.cpp)):
  the Dock lists those in Fushi's menu, as Finder's Dock menu lists its recent
  folders. The Trash is not added. Go ▸ Recent Folders ▸ Clear Menu takes them out, and the Recents
  place leaves folders out, as Finder's does.

**Trash item.** Count entries of every `info/` directory (section 2). The icon
is `user-trash` or `user-trash-full` ([icon-naming]), as COSMIC does
([C-trash]).

**Sidebar glyphs.** BK's `Symbol` already has `House`, `Folder`, `Document`,
`Clock`, `ArrowDownCircle`, `DesktopComputer`, `InternalDrive`,
`ExternalDrive`, `Network`, `Trash`, `Tag` and `Eject`
(`crates/bk/src/symbol.rs`). The sidebar draws those and needs no icon theme.

## 2. Trash

**Spec.** Trash spec 1.0 (2014) ([trash]).

- The home trash is `$XDG_DATA_HOME/Trash` with `files/` and `info/`.
- A file on another device goes to `$topdir/.Trash/$uid` if `$topdir/.Trash`
  has the sticky bit and is not a symlink; otherwise to `$topdir/.Trash-$uid`,
  created at once without a prompt.
- If neither works, the implementation trashes into the home trash or refuses.
  It **must** warn on refusal and **must not** delete without confirmation.
- The `.trashinfo` file is created first, atomically, with `O_EXCL`. It holds
  `[Trash Info]`, `Path=` (URL-escaped bytes; relative to `$topdir` under a
  top directory) and `DeletionDate=YYYY-MM-DDThh:mm:ss` in local time. The
  spec's own example drops the dashes, so read both.
- `directorysizes` (new in 1.0) caches `[size] [mtime of the .trashinfo] [escaped name]`
  per trashed directory. It is written to a temp file and renamed.

**Reference FMs.**

- Nautilus trashes through GIO and lists `trash:///`, a GVfs backend
  ([gvfs]).
- KIO has its own trash worker ([K-trash]).
- COSMIC uses `gio` `trash:///` behind its `gvfs` feature. Without it, every
  trash call returns "not supported" ([C-trash-gvfs], [C-trash-fallback]).
- The Trash portal is for sandboxed apps only ([P-trash]).

**Fushi.** BK's `bk::trash` (its Linux body is `platform/linux/trash.rs`), with tests, no crate:

1. Find the trash: same `st_dev` as `$HOME` → home trash; else walk up the
   ancestors while `st_dev` stays the same to find `$topdir`. Try
   `.Trash/$uid`, then `.Trash-$uid`.
2. Neither works (a read-only or FAT stick without rights) → ask "Delete
   immediately?", as Finder does.
3. `OpenOptions::create_new` the `info/<name>.trashinfo`, adding a counter to
   `name` on `EEXIST`. Then `rename(2)` the file into `files/<name>`. If that
   fails, remove the info file.
4. `Path=` reuses the escaping of BK's `portal::file_uri` without its
   `file://`. `DeletionDate` uses `libc::localtime_r`.
5. **Put Back** reads `Path`, renames back with `renameat2(RENAME_NOREPLACE)`
   ([rename.2]), opens the conflict dialog on `EEXIST`, then removes the info
   file.
6. **Empty Trash** removes `files/<name>` first and the info file last in each
   trash dir. A crash leaves only a stale info file, which listing skips.
7. Fushi does not write `directorysizes` (the spec says SHOULD); Empty Trash
   removes a stale one.
8. Delete Immediately takes Shift+Delete, the key of Nautilus and Dolphin
   (`platform::DELETE_IMMEDIATELY_SHORTCUT`). Finder's ⌥⌘⌫ would be
   Ctrl+Alt+Backspace, which Malaysia's compositor takes to end the session.
   macOS keeps ⌥⌘⌫. A focused text field keeps Backspace and Delete under any
   modifier (BK's Linux seat), so neither deletes a file while a name is edited.

## 3. File type and icons

**Spec.** shared-mime-info 0.21 (2018) ([smi]).

- **Files.** `update-mime-database` writes, under each `mime/` of
  `$XDG_DATA_HOME` and `$XDG_DATA_DIRS`: `globs2` (`weight:type:glob[:flags]`),
  `magic` (binary, starts with `MIME-Magic\0\n`), `subclasses`, `aliases`,
  `icons`, `generic-icons`, one `MEDIA/SUBTYPE.xml` per type with its
  translated `comment`, and `mime.cache`, a binary copy of all of them.
- **Order.** The `user.mime_type` xattr MAY set the type ([smi], [cea]). Then:
  the glob match with the biggest weight and longest pattern; magic only when
  no glob or conflicting globs match; with no magic, `text/plain` if the first
  128 bytes have no control characters, else `application/octet-stream`.
  Non-regular files are `inode/directory`, `inode/symlink` and so on.
- **Icon name.** The `icons` entry, or the type with `/` turned into `-`; then
  `generic-icons`, or the media type plus `-x-generic` (`video-x-generic`)
  ([smi]).

**Reference FMs.** Nautilus uses GIO content types ([gio-content-type]).
Dolphin uses Qt's `QMimeDatabase`, which reads the same database
([qmimedatabase]). COSMIC uses the `xdg-mime` crate and falls back to
`mime_guess` ([C-mime-icon]).

**Fushi.**

- BK's `simple::mime::Database` reads `globs2`, `magic`, `aliases`,
  `subclasses`, `icons` and `generic-icons`, with one test per rule;
  `platform::mime_type` keeps the types it found, and `platform::kind` uses them.
- The Get Info "Kind" is the `comment` of `MEDIA/SUBTYPE.xml`, read by
  `simple::mime::comment` in the user's language.
- Magic runs only when the globs fail or conflict, in the spec's checking
  order. The `magic` file parser is short, so Fushi needs no `xdg-mime`.

**Icon theme.** Icon Theme spec 0.13 and Icon Naming spec 0.8.90
([icon-theme], [icon-naming]).

- **Lookup.** Base dirs are `$HOME/.icons`, `$XDG_DATA_DIRS/icons` and
  `/usr/share/pixmaps`, in that order. `index.theme` lists directories with
  `Size`, `Scale`, `Type` (`Fixed`, `Scaled`, `Threshold`) and `Inherits`.
  `hicolor` is the last fallback.
- **Theme.** Malaysia's theme is `malaysia-icon-theme` (BK ADR 0081). Fushi
  reads its `index.theme`, follows `Inherits`, then `hicolor`.
- **Fushi.** BK's `ctappearance::icon_theme` does the lookup for `platform::icon`.
  The theme name is GTK's `gtk-icon-theme-name` in `settings.ini`, which
  Malaysia's settings and KDE Plasma write; else GNOME's GSettings key
  `org.gnome.desktop.interface icon-theme`, read with `gsettings`; else none,
  and the lookup starts at `hicolor`, as the spec asks ([gtk-settings]). The base dirs add
  `$XDG_DATA_HOME/icons` after `~/.icons`, as GTK does. XPM is skipped: BK decodes only PNG and SVG.
  BK's `use_artwork(path)` loads the chosen file off the main thread with a
  cache (`crates/bk/src/media.rs`).
- **BK.** `ctappearance::icon_theme` finds the file; drawing it stays in the app (BK ADR 0081).

**Special folders.**

- Nautilus maps the user dirs to `folder-documents`, `folder-download`,
  `folder-music`, `folder-pictures`, `folder-projects`, `folder-publicshare`,
  `folder-templates` and `folder-videos`, plus `-symbolic` forms; home is
  `user-home` ([N-file-utilities], [N-icons]).
- COSMIC adds `user-desktop` for the desktop ([C-item]).
- Fushi uses the same names, `folder` otherwise, `folder-remote` for network
  mounts, and UDisks2's `HintIconName` for drives.

## 4. Thumbnails and Quick Look

**Spec.** Thumbnail Managing Standard ([thumb]). Its history lists 0.9.0
(2020, x-large and xx-large); its header still says 0.8.0.

- **Dirs.** `$XDG_CACHE_HOME/thumbnails/{normal,large,x-large,xx-large}` hold
  128, 256, 512 and 1024 px PNGs ([thumb-dir]).
- **Name.** The MD5 of the canonical URI, in hex, plus `.png`.
- **Keys.** `Thumb::URI` and `Thumb::MTime` (seconds) are required tEXt keys. A
  thumbnail is valid only when `Thumb::MTime` equals the file's mtime.
- **Writes.** Write a temp file in the same dir and `rename` it. Dirs are 700,
  files 600 ([thumb-save]).
- **Failures.** An empty PNG with the same keys goes in
  `fail/<app>-<version>/` ([thumb-fail]).

**Thumbnailers.**

- **Files.** A `.thumbnailer` file in `$XDG_DATA_DIRS/thumbnailers` has a
  `[Thumbnailer Entry]` group with `TryExec`, `Exec` (`%u` URI, `%i` path,
  `%o` output, `%s` size) and `MimeType` ([G-thumbnail]).
- **Nautilus.** gnome-desktop runs them inside `bwrap` with seccomp
  ([G-thumbnail-script], [N-thumbnails]).
- **Thunar.** It asks tumbler on D-Bus: `org.freedesktop.thumbnails.Thumbnailer1`
  at `/org/freedesktop/thumbnails/Thumbnailer1`,
  `Queue(as uris, as mime_types, s flavor, s scheduler, u handle_to_unqueue) → u`,
  with `Ready`, `Error` and `Finished` signals ([tumbler], [T-thumbnailer]).
  Tumbler also runs `.thumbnailer` files ([tumbler-desktop]).
- **libfm-qt** runs `.thumbnailer` files itself ([libfm-thumbnailer]).
- **COSMIC.** It runs them itself without a sandbox, writes the cache with the
  `md-5` and `png` crates, and ships its own thumbnailer for `.exe` files
  ([C-thumbnailer], [C-thumbnail-cacher], [C-thumbnailer-file]).

**Fushi.** `platform::thumbnail` on Linux (`src/platform/linux.rs`), with the
pure rules in BK's `simple::thumbnailing` (`cache`, `thumbnailer`, `declared`),
tested there on every OS.

Finder shows a document's own content as its icon while View Options'
«Mostrar ícono de vista previa» is on (`icons::icon`); off, every file shows
its kind's icon (`icons::kind_icon`). Finder's rules, from
[icon-view.md](finder-behavior/icon-view.md#mostrar-ícono-de-vista-previa-show-icon-preview),
apply on Linux too (`linux.rs` `unbadged`, `thumbnail_minimum`): pictures,
video and audio show a thumbnail at any size, text types (`text/plain` and
its subclasses in shared-mime-info) from 33 pt, every other type from 17 pt.
A symlink shows its kind's icon with the alias badge, never its target's
thumbnail.

1. Look in the cache first, in the flavor at or above the pixels the grid needs
   at the window's scale. A thumbnail counts only when its `Thumb::URI` and
   `Thumb::MTime` both match the file (BK's `simple::thumbnailing::cache::current`).
2. On a miss, queue the file for BK's `simple::thumbnailing::queue`, two worker
   threads that each run one sandbox at a time, so the UI thread never decodes.
   The views draw the type icon meanwhile; `changed_icons` and the icon
   wakers redraw them when the thumbnail lands.
3. The worker skips a file that has a current failure record in any
   `fail/<app>/` dir, so neither Fushi nor another app's failure is retried
   until the file changes.
4. Pictures Skia reads (PNG, JPEG, WebP, GIF, BMP, ICO, SVG): Fushi runs itself
   as `fushi --render` (`sandbox::render_file`) in the sandbox of step 6, which
   decodes and scales them down; without a working `bwrap` Fushi decodes them,
   and draws the text of step 5, in its own process. `cache::write` writes `Thumb::URI` and `Thumb::MTime` as tEXt chunks
   right after the header.
5. Text with no thumbnailer: the same child draws the first 4 KiB, cut to 21
   lines of 36 characters, in dark ink on a white 3:4 page
   (`simple::thumbnailing::page`). The cache keeps the page flat, as every app
   that shares it draws it; Fushi folds its corner as in step 9.
6. Other types, other pictures included: the first `.thumbnailer` for the MIME type in
   `$XDG_DATA_HOME/thumbnailers`, then `$XDG_DATA_DIRS/thumbnailers` (a file
   name hides the same name later), whose `TryExec` is installed
   (`simple::thumbnailing::thumbnailer::installed`). `Thumbnailer::run` runs it in
   BK's `simple::thumbnailing::sandbox`: `bwrap` with `--unshare-all` (no network), no environment but `PATH`, a
   private `/proc`, the system
   dirs and the program read-only, the file at `/tmp/input.<extension>` and an
   output dir (made in `$XDG_CACHE_HOME`, never the shared `/tmp`), and is
   killed after 30 s. A probe runs `true` in the same
   sandbox first, so a `bwrap` that cannot build it marks no file as failed. A thumbnailer parses untrusted files, so it never runs unsandboxed:
   without a working `bwrap` the file keeps its type icon. Video the step
   below cannot read (ffmpegthumbnailer, Totem) and office files (GNOME's
   `gsf-office-thumbnailer`) get their thumbnails this way.
   PDFs skip the thumbnailers: BK's renderer (`simple::thumbnailing`, written
   from scratch on Skia, [BK-thumbnails]) draws them. Fushi runs itself as
   `fushi --render-pdf FILE PAGE PIXELS OUT` (`sandbox::render_pdf_page`) in
   the same sandbox, with 1 GiB of address space, with the same 30 s limit, so a hostile PDF can crash or
   hang only the child. The child prints the page count. BK also ships
   `bk-thumbnailer`, which reads PDFs only through the same sandbox, and its
   `.thumbnailer` entry for other file managers.
   Movies (`video/*`) and HEIF pictures (`image/heif`, `image/heic` and their
   `-sequence` types) try Fushi's own decoders first, the ones Malaysia's
   wallpaper ships ([ferricast], [libheif-rs]): Fushi runs itself as
   `fushi --media frame|heif FILE PIXELS OUT` (`platform::media`) in the same
   sandbox, with 2 GiB of address space and the same 30 s limit. A movie's
   thumbnail is its frame at 1 s, or a tenth into a shorter one. ferricast reads
   MP4, MOV, Matroska and WebM, and decodes H.264 (OpenH264), HEVC (8 and 10
   bit), VP8, VP9 and AV1 in software. A movie or picture they cannot read
   (MPEG-4 Part 2, MPEG-2, AVI, WMV) goes to its `.thumbnailer`, or keeps its
   type icon.
7. Writes follow the spec through `ctappearance::replace_file`: a new temp
   file synced and renamed in place, dirs 0700, files 0600.
   A failure writes a 1×1 PNG with the keys to `fail/bk-thumbnailer-<version>/`.
8. MD5: written from RFC 1321 in BK's `simple::thumbnailing::cache` and tested with the
   RFC's own vectors ([rfc1321]).
9. Finder's page arrows ([icon-view.md](finder-behavior/icon-view.md#page-arrows))
   need page N, which the spec has no parameter for. `platform::page` runs
   the `--render-pdf` child of step 6 for page N, on `application/pdf` only. Like every document thumbnail, the page is drawn
   as Finder's page ([icon-view.md](finder-behavior/icon-view.md#document-thumbnails-as-pages)):
   `unbadged` passes thumbnails of types other than pictures, video and audio
   through BK's `symbol::icon_mode`. Without `bwrap` it returns None, and
   the icon shows no arrows. `icons::page` renders off the UI thread and keeps
   the pages in memory only, never in the thumbnail cache. On macOS the
   same `--render-pdf` child draws the page, without `bwrap`.
10. The URI must match GLib's byte for byte, or GTK apps and Fushi keep two
   thumbnails per file. GLib's file URIs escape `;` ([G-gconvert]), and so does
   `ctappearance::file_uri` since BK's fix.

**Quick Look.**

- **Sushi.** Nautilus calls Sushi: bus `org.gnome.NautilusPreviewer`, path
  `/org/gnome/NautilusPreviewer`, interface `org.gnome.NautilusPreviewer2`
  ([N-previewer]). Its methods are
  `ShowFile(s uri, s windowHandle, b closeIfAlreadyShown, s activationToken)`
  and `Close()`, with `SelectionEvent`, `NavigateTo`, `Rename` and `Trash`
  signals ([sushi]).
- **Window handle.** It is an exported Wayland handle. BK does not bind
  xdg-foreign ([BK-platform]).
- **Fushi.** It draws its own panel; see [quick-look.md](finder-behavior/quick-look.md).
  A movie plays in the panel (`movie.rs`): `platform::play_video` runs
  `fushi --media play FILE PIXELS START` in the sandbox of step 6 without its
  timeout, and reads its frames, as RGBA at most 960 pixels wide or high, from
  its standard output (`sandbox::spawn`). A worker thread shows each frame at
  its time; play/pause stops it, and the playhead reopens the movie where it
  is let go. The sandbox dies with the panel. There is no sound: ferricast's
  player decodes no audio. A HEIF picture, which Skia cannot read, shows its
  thumbnail, then itself at full size from `fushi --media heif FILE 0 OUT`.
  On macOS QuickLook draws both, as before. A PDF opens in Fushi's reader
  ([quick-look.md](finder-behavior/quick-look.md#pdf)): BK's
  `simple::thumbnailing::reader` runs `fushi --serve-pdf FILE` in the same
  sandbox and serves page sizes, tiles and text layouts over its pipes,
  cancellable per page; a locked file takes its password over the same pipe.
  `bwrap --die-with-parent` follows the thread that starts it, so the thread
  that opens the reader waits until the panel closes.

## 5. Open, Open With, default apps

**Desktop entries.** Desktop Entry spec 1.5 ([desktop-entry]).

- **IDs.** The ID is the path under `applications/` with `/` as `-`. The first
  one found in `$XDG_DATA_HOME`, then `$XDG_DATA_DIRS`, wins ([de-naming]).
- **Keys.** `Type`, `Name`, `Exec`, `TryExec`, `Icon`, `MimeType`,
  `NoDisplay`, `Hidden`, `OnlyShowIn`/`NotShowIn`, `Terminal`,
  `DBusActivatable` and `Actions` ([de-keys]).
- **Exec, in order** ([de-exec]):
  1. Undo the string escapes (`\s`, `\n`, `\t`, `\r`, `\\`).
  2. Split on spaces, keeping double-quoted arguments and their `\"`, `` \` ``,
     `\$`, `\\` escapes.
  3. Expand the field codes. At most one of `%f %u %F %U` appears. `%F`,
     `%U` and `%i` stand alone. `%f` with several files launches one process
     per file.

**Associations.** mimeapps spec 1.0.1 ([mimeapps]).

- **Files.** The lookup order is `$XDG_CONFIG_HOME/$desktop-mimeapps.list`,
  `$XDG_CONFIG_HOME/mimeapps.list`, the same two in `$XDG_CONFIG_DIRS`, then
  the deprecated `$XDG_DATA_HOME/applications` ones, then `$XDG_DATA_DIRS/applications`
  ones ([mimeapps-file]). `$desktop` is each part of `XDG_CURRENT_DESKTOP` in
  lowercase: `x-malaysia` on Malaysia.
- **Groups.** `[Added Associations]`, `[Removed Associations]` and
  `[Default Applications]` ([mimeapps-assoc], [mimeapps-default]). Walk from
  the most specific type to the least, using `subclasses` and `aliases` from
  section 3.
- **Setting a default** writes `[Default Applications]` in
  `$XDG_CONFIG_HOME/mimeapps.list`. The app must also be associated with the
  type, so add it to `[Added Associations]` when its `MimeType` lacks it
  ([mimeapps-default]). Keep every other line; other tools share the file.

**Launching.**

- **D-Bus.** `DBusActivatable=true`: call `org.freedesktop.Application.Open(as uris, a{sv} platform_data)`
  on the bus name equal to the ID, at the path made from it (`.` to `/`, `-` to
  `_`) ([de-dbus]).
- **Exec.** Otherwise spawn the expanded `Exec`.
- **Focus.** Either way, pass an xdg-activation token: `activation-token` in
  `platform_data`, or `XDG_ACTIVATION_TOKEN` in the child's environment
  ([xdg-activation]). BK's `portal::activation_token(app_id)` asks for one
  tied to the latest key press or click. Fushi sets it as `activation-token`
  and `desktop-startup-id`, or `XDG_ACTIVATION_TOKEN` and `DESKTOP_STARTUP_ID`,
  as GLib's launch context does.
- **systemd.** Desktops should put each launched app in a unit of its own
  ([systemd-de]). BK's `simple::launch`, which starts every app, terminal and
  Quick Action, gives each process an `app-malaysia-<id>-<pid>.scope`; in
  Fushi's own unit it would end with Fushi.
- **Terminal apps.** `Terminal=true` needs a terminal. The Terminal Intent spec
  (draft 0.1) finds one through `Implements=org.freedesktop.Terminal1`
  ([terminal-intent], [intent-apps]). Fushi hides those apps from Open With.

**Reference FMs.**

- Nautilus launches with `g_app_info_launch` and a GDK launch context, and adds
  the file to recents ([N-program-choosing]).
- COSMIC splits `Exec` with `shlex`, expands the codes itself, and edits
  `mimeapps.list` through `cosmic-mime-apps` ([C-mime-app]).

**Portal and xdg-open.**

- **Portal.** The OpenURI portal (version 5) is the sandboxed path. `OpenURI`
  refuses `file://`; local files go through `OpenFile(s, h fd, a{sv})`
  ([P-openuri]). BK's `portal::open_file(path, ask)` calls `OpenFile`
  (`platform/linux/portal.rs`). Fushi itself is not sandboxed and launches
  directly; Open With ▸ Other… asks the desktop's chooser through `open_file`
  with `ask`.
- **xdg-open.** On an unknown desktop it runs its generic path,
  `xdg-mime query default`, which reads `mimeapps.list` ([xdg-open]). When
  Fushi writes that file, `xdg-open` agrees with it.
- **Fushi.** BK's `ctappearance::desktop_entry` (parsing, `Exec` argv,
  `is_authorized`) and `src/platform/mimeapps.rs` back `platform::open`, `open_with_apps`, `open_with` and Get Info's Change
  All… (`set_default_app`, which writes `[Default Applications]` in
  `$XDG_CONFIG_HOME/mimeapps.list`). A desktop-specific
  list only sets defaults. Terminal apps are hidden until the Terminal Intent
  spec settles.

## 6. org.freedesktop.FileManager1

**Spec.** Bus name and interface `org.freedesktop.FileManager1`, path
`/org/freedesktop/FileManager1` ([fm1]).

- `ShowFolders(as URIs, s StartupId)` opens each folder.
- `ShowItems(as URIs, s StartupId)` opens each parent and selects the item.
- `ShowItemProperties(as URIs, s StartupId)` opens a properties window.
- The OpenURI portal's `OpenDirectory` calls `ShowItems`, so every sandboxed
  app's "Show in folder" reaches it ([P-openuri]).

**Reference FMs.**

- **Nautilus** serves all three. `ShowItems` opens the parent with the file
  selected ([N-fdo-dbus], [N-fdo-xml]). It adds an `OpenLocations` property and
  `org.gnome.Nautilus.FileOperations2` for GNOME's own shell
  ([§16](#16-tools-for-ai-clients)).
- **Dolphin** queues for the name (`QueueService`) ([D-dbus]).
- **Thunar** serves it too ([T-dbus]).
- **COSMIC** serves it from its applet process and only spawns `cosmic-files`
  with the URIs, so nothing gets selected ([C-fm1]).

**Fushi.** `src/main.rs` serves the interface on `zbus`
(`src/platform/file_manager1.rs`) before any window opens. Each call goes
through BK's `Instance::open` to the window's `on_open_url`, as a second
`fushi` does; with no window open, the first one starts on the folder asked
for (`window::requested`). `data/org.freedesktop.FileManager1.service` starts
`fushi --gapplication-service` (section 14), so a call starts Fushi. The
server stays in Fushi. A folder whose window still shows it comes forward; a
window that has moved to another folder is left alone and a new one opens
(`window::Open`).

**Add to Dock.** No freedesktop spec adds to a dock. File ▸ Add to Dock
(⌃⇧⌘T) calls Malaysia's `org.malaysia.Dock.AddFolder(s path)` at
`/org/malaysia/Dock` on the session bus once per selected folder, on its own
thread (`platform::add_to_dock`). The Dock keeps the folder in
`persistent-others`. With no Dock on the bus the call fails and nothing
happens, so Fushi runs without Malaysia.

## 7. File operations and live updates

**Copy.**

- `std::fs::copy` uses `copy_file_range`, `sendfile` or `splice` and copies the
  permission bits only ([std-copy]).
- Fushi also copies the times with `File::set_times` ([std-file]) and the
  `user.*` xattrs (tags, comments) with `llistxattr`, `lgetxattr` and
  `lsetxattr` ([xattr.7]).
- Symlinks are copied as links. Directories are walked with `read_dir`.

**Move, rename, duplicate, new folder.**

- **Move.** `rename(2)`. On `EXDEV`, copy, then delete the source after the
  whole copy succeeds. Undo and Redo of such a move copy back on a thread, with
  the progress window and its Stop.
- **Rename.** `renameat2(RENAME_NOREPLACE)` never replaces a file. `EEXIST`
  opens the conflict dialog ([rename.2]). `libc` has `renameat2`. NFS and some
  FUSE disks refuse the flag (`EINVAL`), an old kernel the call (`ENOSYS`):
  there an empty file or folder takes the name first, which fails on a taken
  one, and `rename(2)` puts the item in its place.
- **Names** keep their bytes, as they need not be UTF-8. Only a name Fushi
  numbers is made from the text shown.
- **Duplicate** copies to "name copy". **New Folder** creates "untitled folder".
  Both are Finder's names and use `create_new` or `create_dir` in a counter
  loop.

**Compress and extract.**

- **Nautilus** uses gnome-autoar (libarchive) and offers ZIP, encrypted ZIP,
  `.tar.xz` and `.7z` ([N-compress], [autoar]).
- **Dolphin** gets Compress from Ark's file item action ([ark]).
- **COSMIC** links `zip`, `tar`, `flate2`, `bzip2` and `lzma-rust2`
  ([C-cargo], [C-archive]).
- **Fushi Compress** (`src/zip.rs`) writes a ZIP as Finder does: local
  headers, `deflate` from `flate2`, CRC-32 from `crc32fast`, the central
  directory, the UTF-8 name flag and Unix modes ([appnote]). It has no ZIP64,
  so it refuses inputs over 4 GiB (a `shortcut:` comment).
- **Fushi Extract** (`ops.rs`) expands a ZIP in process (`zip::extract`) and
  any other archive with `tar -xf`, into a staging folder first.

**Undo.**

- Nautilus keeps one undo step ([N-undo-manager]) for create, rename, batch
  rename, trash, permissions, extract, compress and copy/move
  ([N-undo-ops]).
- KIO keeps undo and redo stacks ([K-undo]).
- COSMIC undoes only a trash, from a toast ([C-app]).
- Finder undoes many steps. Fushi keeps a stack of inverse operations: copy →
  trash the copies; move and rename → move back; trash → put back; new folder
  → trash it (`src/ops.rs`). BK's `UndoManager<T>` stores value snapshots and
  cannot undo a file system, so Fushi only reuses its `UNDO` and `REDO`
  actions.

**Progress and conflicts.** Each job runs on a worker thread. The progress
window (`src/progress.rs`) shows BK's `ProgressView`; a conflict asks Replace,
Keep Both, Skip or Stop with "Apply to All".

**Clipboard and drag.**

- **Clipboard MIME types.** `text/uri-list` everywhere.
  `x-special/gnome-copied-files` holds `copy` or `cut`, then the URIs
  ([N-clipboard]). KDE marks a cut with `application/x-kde-cutselection`
  ([K-paste]).
- **Sandboxed receivers** get a key under `application/vnd.portal.filetransfer`
  from the FileTransfer portal: `StartTransfer`, `AddFiles(key, ah fds)`
  ([P-filetransfer]). KDE adds it in `KUrlMimeData::exportUrlsToPortal`
  ([K-urlmimedata]).
- **BK.** BK's Linux clipboard and drag offer `text/uri-list` and
  `x-special/gnome-copied-files` (`platform/linux/clipboard.rs`). The
  FileTransfer key is not offered yet.

**Live updates.**

- **Kernel.** inotify watches one directory, not its subtree. A full queue
  sends `IN_Q_OVERFLOW`, and `max_user_watches` limits the number of watches
  ([inotify.7]).
- **Reference FMs.** Nautilus monitors each open folder through GIO
  ([N-monitor]). COSMIC uses `notify-debouncer-full` ([C-cargo], [C-app]).
- **Fushi.** `platform::watch` (`src/platform/inotify.rs`; kqueue on macOS)
  watches the folders a window shows: the current one, expanded list rows,
  open columns and the split's other pane (`src/live.rs`). A burst of 100 ms
  (`src/platform/burst.rs`) lists again only the folders that changed and
  their parents, whose rows show their dates (`live::stale_after`); under
  steady changes each burst lasts twice the last, up to 2 s. It also
  watches GTK's settings folders, so an icon theme change shows at once.
  Mount changes come from `poll` on mountinfo (section 1).
  `user-dirs.dirs`, the bookmarks file, `mimeapps.list`, `Trash/info` and
  `recently-used.xbel` are not watched.

## 8. Tags and comments

**Spec.**

- The Common Extended Attributes page defines `user.xdg.comment`,
  `user.xdg.origin.url` and `user.mime_type`. It does not define tags ([cea]).
- KDE stores tags in `user.xdg.tags`, comma-separated, a rating in
  `user.baloo.rating` and the comment in `user.xdg.comment`
  ([K-usermetadata]).
- Nautilus has no tags. Its Starred list lives in its own TinySPARQL database
  at `$XDG_DATA_HOME/nautilus/tags` ([N-tag-manager]). COSMIC has none.

**Limits.** `user.*` attributes exist only on regular files and directories.
On ext4 all names and values of a file share one block. Not every file system
has them ([xattr.7]).

**Fushi.**

- Tags are names in `user.xdg.tags`, so Dolphin shows the same tags. The
  comment is `user.xdg.comment`.
- Linux has no tag color. Fushi keeps Finder's colors per tag name (Red,
  Orange, Yellow, Green, Blue, Purple, Gray) in its own config.
- Copies keep the attributes (section 7). On a file system without them, tags
  are lost; Fushi says so once.
- The sidebar's tag list and «All Tags» ask the search service (`bk::search`),
  and walk the folder like section 9 where it does not answer.
- Customize Folder keeps a folder's figure or emoji in `user.fushi.folder`; the
  color is its last color tag. For Dolphin, Nautilus and Nemo, Fushi also
  names the look in `.directory` `Icon=` and GVfs `metadata::custom-icon-name`
  (through `gio`), and a folder's own image is `.folder.png` named in both
  ([folder-customization.md](finder-behavior/folder-customization.md#6-proposal-for-fushi-and-bk)).

## 9. Search

**GNOME: LocalSearch.**

- Nautilus has four engines: LocalSearch, a simple walk, recents and the open
  folder ([N-search-engine]).
- It reaches LocalSearch through TinySPARQL on the bus name
  `org.freedesktop.Tracker3.Miner.Files` ([N-localsearch]).
- The endpoint is `org.freedesktop.Tracker3.Endpoint` at
  `/org/freedesktop/Tracker3/Endpoint` ([tinysparql-endpoint]).
  `Query(s query, h output_stream, a{sv} arguments) → as` writes rows to the
  pipe. Each row is host-endian: `i32` column count, `i32` types, `i32`
  offsets, then NUL-terminated strings ([tinysparql-src]).
- Nautilus queries with `fts:match` ([N-search-localsearch]).

**KDE: Baloo.** It has no D-Bus query API. Baloo's search store opens the index
in-process ([baloo-searchstore]). Fushi cannot use it without KDE's library.

**COSMIC.** A parallel walk with `ignore::WalkBuilder` and a regex
([C-search]).

**Fushi.**

- **Engines.** `platform::search` (`src/platform/search.rs`) waits 150 ms for
  the next letter, as GTK's search entry does, and runs on a worker
  thread from the current folder (or home for "This Mac") and streams its
  results. Names and contents come first from the desktop's search service
  through `bk::search` (Haibara, Malaysia's `org.malaysia.Haibara1`, which owns
  the name and word indexes;
  Spotlight's `NSMetadataQuery` on macOS); while the search is open, items
  that appear, are renamed, moved, retagged or deleted change in the results
  live, a changed item read and checked again. LocalSearch's `Endpoint.Query` then adds contents when
  `org.freedesktop.Tracker3.Miner.Files` runs: `search::fts_terms` turns each
  typed word into a prefix term, so no FTS operator reaches the index. When the
  service is absent, does not answer in time or does not yet cover the folder,
  a walk reads names from the disk, as Nautilus pairs its LocalSearch and
  simple engines, so a search never stays blank. Fushi keeps no index of its
  own. The window shows the results in place of the folder.
- **Keywords.** `search::parse` reads Finder's `kind:`, `tag:`, `name:`,
  `date:`/`modified:` and `created:` out of the typed text. LocalSearch gets
  the remaining words. The search service gets the words and criteria as a
  Spotlight predicate (`platform::search::spotlight_predicate`): on Linux the
  part Malaysia's index compares (names, tags, `kind:folder`, modified dates),
  on macOS all of it, with `kMDItemTextContent` for contents. Every result must
  still meet every criterion (`platform::search::meets`):
  the kind by the file's shared-mime-info type (on macOS, its uniform type),
  the tag by `user.xdg.tags`, the dates by `statx` times. `OR` between keywords
  and `-` before one make Any groups and negations, checked on every result as
  the other criteria.
- **Saved searches.** Finder's `.savedSearch` property list on both systems
  (`platform::search::save_search`): `RawQuery` and `RawQueryDict` with the
  whole Spotlight predicate (`kMDItemContentTypeTree`, `kMDItemUserTags`,
  `kMDItemFSName`, `kMDItemTextContent`, `kMDItemFSContentChangeDate`,
  `kMDItemFSCreationDate`), `SearchCriteria` with `FXScopeArrayOfPaths`, and
  Fushi's `FushiQuery` and `FushiScope` with the field's text, so it opens as
  typed and Finder opens it too. A day counted from today stays counted in
  both: `modified:>=today-7` or `thisweek` in the text, `$time.today(-7)` or
  `$time.this_week(0)` in the predicate ([File Metadata Query Expression
  Syntax](https://developer.apple.com/library/archive/documentation/Carbon/Conceptual/SpotlightQuery/Concepts/QueryFormat.html)).
  On Linux they live under `$XDG_DATA_HOME/fushi/saved-searches`. Fushi's own
  property list reader (`src/plist.rs`) reads them, XML or binary, on both
  systems. A file without Fushi's keys opens
  as the keywords its `RawQuery` can express (`predicate_keywords`, on
  `bk::search`'s parser): the `&&` clauses on a kind, a name, the contents, a
  tag or a modified or created date, an `||` group of them as `OR`, a negation
  as `-`; a clause with anything else is left out whole, so the search finds
  more than Finder's, never less. Nautilus
  dropped its saved searches and Dolphin keeps `baloosearch:` URLs in
  `user-places.xbel`, so there is no shared Linux format. The sidebar lists them from
  Fushi's settings (`saved_searches`), not GTK's bookmarks.

## 10. Get Info

- **Times and size.** `std::fs::Metadata` gives size, blocks, mode, uid, gid
  and times. `created()` is `statx`'s birth time on Linux 4.11 and later
  ([std-metadata], [statx.2]).
- **Owner and group.** `getpwuid_r` and `getgrgid_r` (`src/info.rs`)
  give names. Only root changes the owner. The owner may move a file to
  any group it belongs to ([chown.2]). Fushi shows the owner read-only and lets
  the group change.
- **Permissions.** `std::fs::set_permissions`.
- **ACLs.** They live in `system.posix_acl_access` and `system.posix_acl_default`
  ([acl.5], [xattr.7]); the binary layout is in the kernel header
  ([posix-acl-xattr]). Dolphin edits them with KIO's ACL widget
  ([K-acl]); Nautilus's properties window has no ACL code
  ([N-properties]). Fushi does not read them yet.
- **Kind** comes from section 3. **Tags and comments** from section 8.
- **Free space** comes from `statvfs` (`src/folder.rs` `available_space`),
  read off the UI thread (`src/live.rs` `use_free_space`).
- **Open with.** Linux has no per-file app association. "Change All…" sets the
  type's default as in section 5, as COSMIC's `set_default` does
  ([C-mime-app]). Fushi omits the per-file choice.
- **Omitted.** Hide extension has no Linux equivalent.
- **Disabled.** Locked and Stationery pad show in General, disabled. Stationery
  pad has no Linux equivalent. The nearest lock, `FS_IMMUTABLE_FL`
  (`chattr +i`), needs `CAP_LINUX_IMMUTABLE` ([ioctl_iflags.2]), which a file
  manager does not hold. On macOS they set FinderInfo's `kIsStationery` and
  BSD's `UF_IMMUTABLE`.

## 11. Connect to Server

- **GVfs.** It is the virtual file system of GIO, with SFTP, SMB, DAV and other
  backends. A FUSE daemon shows active mounts to non-GIO programs ([gvfs]),
  at `$XDG_RUNTIME_DIR/gvfs` ([gvfsd-fuse]).
- **Reference FMs.** Nautilus mounts through GIO and GVfs ([gvfs]). Dolphin
  uses the SMB and SFTP workers of kio-extras ([kio-extras]). COSMIC calls
  `mount_enclosing_volume` with a GIO mount operation for the password
  ([C-gvfs]).
- **What Fushi does.** Without GIO there is no supported client API, so Fushi
  runs GLib's `gio mount <uri>`, which asks for credentials on stdin
  ([gio-mount]). A Rust SMB or SFTP client is out of scope.

**Fushi.** `src/connect.rs` (the sheet), `platform::connect` and
`platform::can_connect` (`src/platform/linux.rs`), the prompt and share rules in
`src/platform/gvfs.rs`, tested on every OS.

1. **Enable.** Go ▸ Connect to Server (⌘K) and the toolbar palette's Connect
   item turn on when `gio` is installed and GVfs's FUSE folder exists.
2. **Sheet.** The Server Address field takes a URI (`smb://`, `sftp://`,
   `dav://`, `davs://`, `ftp://`); a bare name means `smb://`, as Finder
   assumes. Connect closes it and the window shows "Connecting to …".
3. **Mount.** A worker thread runs `gio mount <uri>` in the C locale with piped
   stdin. When gio waits for `User`, `Domain` or `Password`, the sheet asks for
   it: each time, in a secure field for the password. The answer goes to gio's
   stdin only, never to a file or a log. A question, such as an unknown host
   key, shows its choices as buttons. Cancel kills gio.
4. **Open.** On success the share is the new folder of
   `$XDG_RUNTIME_DIR/gvfs/` ([gvfsd-fuse]), such as
   `sftp:host=example.org,user=ana`. One mounted already is found by the URI's
   kind, host, port, user and path (`gvfs::share_for`). The window opens it.
5. **Show.** Each share folder is a volume: under Locations with an eject
   button, as the start of the path bar, and named as Finder names a server's
   volume, an SMB share by its share and the others by their host
   (`gvfs::share_label`). The volume watcher reads the FUSE dir every 2 s, as a
   GVfs mount adds no mountinfo line.
6. **Eject.** `gio mount -u <share folder>`. GVfs answers that it is busy while
   an upload runs; Force Eject adds `-f`.
7. **Online accounts.** `src/platform/accounts.rs` reads the accounts of GNOME
   Online Accounts on the session bus and mounts the `Uri` of each one that has
   the `org.gnome.OnlineAccounts.Files` interface ([goa-files]) with
   `gio mount -d <Uri>`. That mounts the volume GVfs makes of the account, so
   GVfs asks the account for the password; `gio mount <Uri>` would ask the
   person ([gvfs-goa-volume]). They show as step 5 says, OneDrive by that name
   and with a cloud. Fushi mounts them when a window opens and when an account
   changes, and unmounts one that is removed, whose Files switch is off, or
   whose password expired (`AttentionNeeded`); this last one mounts again when
   the password is right. One ejected stays so until Fushi starts again.
   Accounts are added in the system's settings.
   An account opened while it is still mounting waits for that mount, and one
   whose password expired says to sign in again (`accounts::mount_one`).

   | Service | Works | Does not |
   |---|---|---|
   | Nextcloud, WebDAV | browse, read, write, move, rename, delete, free space | Trash, modes, tags, links |
   | OneDrive (checked against a stand-in server, not with a real account) | browse, read, write, move, rename, delete | Trash, free space, modes, tags, links; GVfs keeps an upload in memory |
   | Google Drive | nothing | GNOME Online Accounts 3.58 turned its files off and GVfs 1.59 deprecated its backend ([goa-news], [gvfs-news]) |
   | iCloud Drive | nothing | Apple gives no public API or WebDAV for it |

   Nothing else decides what shows: no list of services, no account made by
   Fushi. An account with no Files interface, or one GVfs has no volume for,
   mounts nothing and so shows nothing.

   OneDrive differs from the others ([gvfs-onedrive-c], GVfs 1.62):
   - The top of the account holds its drives as folders, such as `OneDrive`,
     and takes no other item. Fushi never moves, renames or deletes a drive
     (`platform::is_account_drive`).
   - The backend renames by display name only, so Fushi renames there with
     `gio rename`; a `rename(2)` would upload the file again and fail on a
     folder.
   - GVfs remembers a deleted item until the next mount, as `remove_item`
     looks for it under another id than `insert_item` files it. So a folder
     that had items is not deleted ("Directory not empty"), though its items
     are, and a deleted name, or one whose upload failed, still counts as
     taken. Replacing a folder puts the new one in place and leaves the old one,
     empty, as `.NAME.replaced`.
   - A delete that the server refuses is told as done: libmsgraph 0.3.5 does
     not look at the answer.
8. **Open from outside.** `fushi <URI>` opens a window that connects to a server
   or an account and shows its folder: `fushi davs://ana@example.org/remote.php/webdav`,
   `fushi onedrive://ana@example.org/`. An account's `Uri` property is that URI.
   It takes the schemes in `SERVERS` (`src/platform/mod.rs`). The share's folder
   under `$XDG_RUNTIME_DIR/gvfs/` works too, once it is mounted.
9. **Copies.** A file goes to or from a share with `gio copy`
   (`platform::copy_on_share`), never through the FUSE dir: there GVfs sends the
   file after `close` and tells nobody when that fails ([gvfsd-fuse-c]). After
   any copy Fushi compares the sizes, as a server that goes away midway reads as
   the end of the file; a move deletes the source only then. New files (ZIP,
   rotated pictures) are made on this disk and copied there whole
   (`ops::make_item`).
10. **Delete.** A share has no Trash, so Move to Trash asks and deletes for
    good, as Finder does on a server. Replace deletes the old item once the new
    one has its name. The share's own folder is never moved, renamed or deleted
    (`ops::is_mount_point`): deleting it would empty the account.
11. **macOS.** The test platform hands the URI to `open`, so Finder's own sheet
    asks and mounts.

A folder that cannot be read, as one of a server that went away, says so in the
window instead of showing empty (`window::unreadable_folder`).

**Not yet.** A keyring for passwords; the URI's path inside the share (the
window opens the share's top); Undo of a copy to a share, which needs a Trash.
Stop ends `gio copy`, but GVfs may finish the upload it holds, and the whole
file then shows. The sheet keeps recent and favorite servers in
app storage (`recent_servers`, `favorite_servers`).

## 12. AirDrop, iCloud and Share

- **AirDrop.** Linux has none. KDE Connect and LocalSend are separate apps
  ([kdeconnect], [localsend]). Fushi omits it (`AGENTS.md` rule 6).
- **iCloud Drive.** Linux has none. Fushi omits it. OneDrive, Nextcloud and
  WebDAV come from the online accounts (section 11).
- **Share.** The desktop portals have no share sheet; their interfaces are
  listed in [P-index]. The Email portal (version 4) takes
  `ComposeEmail(s parent_window, a{sv} options)` with `attachment_fds`
  ([P-email]).
  - Fushi's Share menu has Mail, through BK's `portal::compose_email`.
  - Malaysia's own portal needs an Email backend for it.

## 13. Eject, burning and Services

**Eject.** Through UDisks2 ([udisks-fs], [udisks-drive]).

1. `Filesystem.Unmount(a{sv})` on every mounted filesystem whose `Block.Drive`
   is the drive. A busy one fails with `DeviceBusy`. Offer Force, which is the
   `force` option.
2. Then `Drive.PowerOff` when `CanPowerOff` (a USB stick, safe to remove), or
   `Drive.Eject` when `Ejectable` (an optical disc).
3. COSMIC does the same through GIO's `eject_with_operation` and
   `unmount_with_operation` ([C-gvfs]).
4. Fushi does not unlock LUKS drives (`Encrypted.Unlock`) yet ([udisks]).

**Burning.** Brasero and K3b are separate apps ([brasero], [k3b]). Fushi omits
burning.

**Services.** Linux has no system-wide Services menu.

- Nautilus runs scripts from `$XDG_DATA_HOME/nautilus/scripts`
  ([N-file-utilities]).
- Dolphin reads service menus: `Type=Service` desktop files with `MimeType`
  and `Actions` in `~/.local/share/kio/servicemenus`. A local one must be
  executable ([D-servicemenus]).
- Fushi's Services submenu has one item, for a single picture: Set Desktop
  Picture, which calls BK's `portal::set_desktop_image`, the Wallpaper portal's
  `SetWallpaperFile` with `set-on` `background` and no preview ([P-wallpaper]).
  KDE's service menus show under Quick Actions (section 5).
- **Open in Terminal**, in a path bar folder's menu, runs the terminal
  xdg-terminal-exec picks ([xdg-terminal-exec], a proposal; the Terminal
  Intent spec is a draft D-Bus interface, [terminal-intent]). The first
  installed entry named in `<desktop>-xdg-terminals.list` or
  `xdg-terminals.list` (config dirs, then each data dir's `xdg-terminal-exec/`)
  wins; else the first installed `TerminalEmulator` with `X-TerminalArgExec`.
  It opens at the folder through `X-TerminalArgDir`, or starts there without
  it (`src/platform/linux.rs` `open_in_terminal`).

## 14. Packaging

Nautilus ships a desktop file with `DBusActivatable=true` and
`MimeType=inode/directory;…`, two D-Bus service files (its id and
`org.freedesktop.FileManager1`), both with `SystemdService=`, a `Type=dbus`
user unit, metainfo, and hicolor icons ([N-desktop], [N-fm1-service],
[N-service], [N-unit], [N-data-meson]). COSMIC ships a desktop file without
D-Bus activation, metainfo, icons and a `.thumbnailer` ([C-desktop],
[C-justfile]).

Fushi ships these files from `data/`; each one names its installed path in a
comment, and the [README](../README.md#with-distro-packages) installs them into
a home:

1. `org.malaysia.Fushi.desktop` → `/usr/share/applications/`: `Exec=fushi %U`,
   `DBusActivatable=true`, `MimeType=inode/directory;`. Its `Actions` are
   Finder's Dock menu; each id is a menu action's, which `ActivateAction` runs,
   on the desktop when no window is open. `FileManager` requires
   `System` or `FileTools` ([menu-categories]). The file name is the app id, as
   D-Bus activation requires ([de-dbus]).
2. `org.malaysia.Fushi.service` → `/usr/share/dbus-1/services/`:
   `Exec=/usr/bin/fushi --gapplication-service`, `SystemdService=fushi.service`
   ([dbus-activation], [dbus-daemon]).
3. `org.freedesktop.FileManager1.service` → the same folder, the same with
   `Name=org.freedesktop.FileManager1`. Only one package can own that path;
   Malaysia installs Fushi's instead of Nautilus's.
4. `fushi.service` → `/usr/lib/systemd/user/`: `Type=dbus`,
   `BusName=org.malaysia.Fushi`, `PartOf=graphical-session.target`, as
   Nautilus's unit does ([N-unit]), plus `Restart=on-failure` and
   `WantedBy=graphical-session.target`. This matches Malaysia's "systemd user
   units started by D-Bus name" ([M-readme]).
5. `org.malaysia.Fushi.metainfo.xml` → `/usr/share/metainfo/`: a
   `desktop-application` component with `<launchable type="desktop-id">`
   ([appstream]).
6. `icons/hicolor/{scalable,symbolic}/apps/` → `/usr/share/icons/hicolor/`,
   Nautilus's layout ([N-data-meson], [icon-theme]).
7. `org.malaysia.Fushi.Tools.service` → `/usr/share/dbus-1/services/`, the
   same with `Name=org.malaysia.Fushi.Tools`, so a tool call starts Fushi
   (section 16).
8. `org.malaysia.Fushi.provider` → `/usr/share/malaysia/tool-providers/`:
   Malaysia's tool aggregator finds Fushi's tools there (section 16).
9. Malaysia, not Fushi, ships `/usr/share/applications/x-malaysia-mimeapps.list`
   with `[Default Applications]` and `inode/directory=org.malaysia.Fushi.desktop`.
   It is the distribution's desktop-specific default ([mimeapps-file]).
   It works once the session exports `X-Malaysia` ([M-roadmap],
   [onlyshowin]).

**Fonts.** Customize Folder's emoji glyphs need a colour emoji font that
fontconfig finds; without one they draw blank. A package depends on Noto Color
Emoji (nixpkgs `noto-fonts-color-emoji`, Debian `fonts-noto-color-emoji`,
Fedora `google-noto-color-emoji-fonts`), and Malaysia's image ships it among
its system fonts. BK's dev shell has it since barrierkit 7357a2e7.

**Disk.** A build from source of Fushi and BarrierKit needs about 6 GB for a
debug target with `CARGO_INCREMENTAL=0` (Skia's build included; measured
5.6 GB in the Linux box on 2026-12-01) and about 1.5 GB for a release one
(1.2 GB measured), plus the nix store of BK's dev shell. The box's
`check` keeps one such target per session and removes it past 8 GB
([testing.md](testing.md#in-the-linux-box), step 6).

**Start-up.** BK's `launch` (barrierkit 5dea78f7, `docs/barrierkit/13-app.md`,
single instance) covers both start-up needs.

- **Second run.** `src/main.rs` calls `launch`; a second `fushi ~/Downloads`
  sends `Open` with the folder, and the window shows it through `on_open_url`,
  as a FileManager1 `ShowFolders` does.
- **In the background, as Finder.** `src/main.rs` sets BK's
  `should_terminate_after_last_window_closed(false)`: closing the last window
  leaves the process running, with no idle expiry, and each `Activate` or
  `Open` (a second `fushi`, `gapplication launch org.malaysia.Fushi`, a
  `DBusActivatable` launch) opens a window again. Fushi has no Quit, as Finder.
- **Start without a window.** With `--gapplication-service`, as the unit and
  the D-Bus service files start it, `run` opens no window until a request
  asks. The unit (`data/fushi.service`) is `WantedBy=graphical-session.target`,
  so an enabled unit starts Fushi with the session.
- **End.** Stopping the unit or ending the session (`PartOf=`) sends SIGTERM,
  whose default action ends the process; systemd counts that a clean stop.
  Settings and folder views are written when they change, so nothing waits to
  be saved; a copy in progress stops where it is.

**Later.** Nautilus also serves `org.freedesktop.impl.portal.FileChooser` at
`/org/freedesktop/portal/desktop` on its own name ([N-portal]). Malaysia's own
portal can route FileChooser to Fushi the same way. Every BK `FileDialog` would
then show Fushi.

## 15. Preferences

Finder keeps its settings in one domain, `com.apple.finder`, written through
`cfprefsd` (`defaults read com.apple.finder`). Fushi's is
`org.malaysia.Fushi`, a TOML file at
`$XDG_CONFIG_HOME/malaysia/org.malaysia.Fushi.domain`.

1. **Read and write.** Every setting goes through BK's
   `use_defaults`, `load_defaults`, `set_default` and `use_app_storage`,
   which call `ctappearance::preferences`. On Malaysia the client talks to the
   daemon at `org.malaysia.Preferences1`, the one writer; elsewhere (macOS,
   other desktops, tests) it writes the file itself under a lock and watches
   it. Fushi has no settings file or watcher of its own.
2. **Appearance.** Fushi reads it only from `bk::theme::resolved()`, which
   BK builds from the daemon's resolved appearance; Fushi never parses
   `appearance.domain`.
3. **Migration.** An older `org.malaysia.Fushi.domain` in the app's own
   folder (`~/.config/org.malaysia.Fushi/` on Linux,
   `~/Library/Application Support/org.malaysia.Fushi/` on macOS) moves into
   the shared folder on first read, unchanged.
4. **Not preferences.** Sidebar favorites stay in GTK `bookmarks`
   (section 1), saved searches in `.savedSearch` files, recents in
   `recently-used.xbel`, tags in `user.xdg.tags` (section 8): other apps
   read them. Folder views and icon positions are keys of the domain, not
   files in the folders, so Fushi never writes a `.DS_Store` into a user's
   folder.
5. **The desktop's wallpaper.** Change Wallpaper… starts the entry
   `org.malaysia.Settings.desktop` with `x-malaysia-settings:wallpaper`, the
   argument Malaysia's own menus give it. No specification says how to open a
   desktop's wallpaper settings, so without that entry the item is left out.
6. **The desktop's widgets.** Edit Widgets… runs `malaysia-shell widgets
   --edit`, which opens the gallery of Malaysia's shell. Without that program
   the item is left out.

## 16. Tools for AI clients

**Finder.** AppleScript drives Finder through its dictionary ([F-h]):
`selection`, `insertion location`, each `Finder window`'s `target` and
`current view`, and the commands `open … using`, `reveal`,
`duplicate … replacing`, `move … replacing`, `delete` (to the Trash),
`empty`, `eject` and `make new folder`. A scripted `empty` still shows the
Empty Trash warning while the Trash's `warns before emptying` is on.

**Reference FMs.**

- **Nautilus** serves `org.gnome.Nautilus.FileOperations2` for GNOME's shell:
  `CopyURIs`, `MoveURIs`, `TrashURIs`, `DeleteURIs`, `CreateFolder`,
  `RenameURI`, `EmptyTrash(b ask_confirmation)`, `Undo`, `Redo`. Each method
  takes a `platform_data` map with `parent-handle` and `timestamp`. The
  interface is private ([N-ops2]). `EmptyTrash` asks only when the caller
  passes `true` ([N-dbus], [N-fops]).
- **Dolphin** serves `org.kde.dolphin.MainWindow` on `org.kde.dolphin-<pid>`:
  `openDirectories`, `openFiles` (selects the files), `isUrlOpen`,
  `activateWindow` ([D-mw], [D-global]).
- **Thunar** serves `org.xfce.FileManager` (`CopyTo`, `MoveInto`,
  `RenameFile`…) and `org.xfce.Trash` (`EmptyTrash`, `MoveToTrash`) ([T-xml]).

**Malaysia.** An app offers tools to AI clients through
`org.malaysia.Tools1`, version 1 ([mcp-tools], [mcp-schema]):

- `ListTools() → s` answers a JSON array of MCP Tool objects.
- `CallTool(s name, s arguments_json) → s` answers an MCP `CallToolResult`:
  `content`, `structuredContent` and `isError`.
- Signal `ToolsChanged()`.
- A keyfile `malaysia/tool-providers/<app-id>.provider` under
  `$XDG_DATA_HOME` or `$XDG_DATA_DIRS` registers the provider. Its group
  `[Tool Provider]` holds `DesktopId`, `BusName`, `ObjectPath` and
  `Version=1`. Malaysia's `malaysia-mcp` lists every provider's tools to the
  AI client, each name prefixed with the app's short name (`fushi_`).

**Fushi.** It serves the interface the way it serves FileManager1.

1. **Start.** `src/main.rs` owns `org.malaysia.Fushi.Tools` and serves
   `/org/malaysia/Fushi/Tools` (`src/platform/tools1.rs`) before any window
   opens. `data/org.malaysia.Fushi.Tools.service` starts
   `fushi --gapplication-service`, so a call starts Fushi with no window.
2. **Catalog.** `src/tools/catalog.json` holds the 28 tools: name,
   description, `inputSchema`, `outputSchema` and annotations. Read-only tools
   set `readOnlyHint`; the others set `destructiveHint`. Malaysia's aggregator
   asks the person before each call of a destructive tool. `empty_trash` sets
   it to false: the call deletes nothing, so the person sees only Fushi's
   alert. `new_file` and `open` set it to true although they replace nothing:
   a new `.desktop` file on the Desktop, once opened, runs any command, so
   the person allows each call. The catalog also holds the messages a failed
   call answers with.
3. **Calls.** `src/tools/mod.rs` reads the arguments and answers the result.
   Each call runs on a pool thread (`blocking::unblock`), so a long copy does
   not hold the bus. It answers once the operation ends, never as a stream.
   `CallTool` makes the checks of Malaysia's own providers first and answers
   `AccessDenied` when one fails. A caller in a Flatpak is refused.
   `malaysia-mcp` passes, as it asks the person itself: it owns the bus name
   `org.malaysia.Mcp.p<pid>` and, as any program may take that name, its
   program lies beside the running compositor's. Any other caller needs the
   Assistant on, Fushi allowed in it and, for a destructive tool, «Ask Before
   Changing Anything» off (`privacy.domain`: `agent-control`, `agent-apps`,
   `agent-changes-without-asking`). `ListTools` is open to all.
4. **Paths.** A tool takes an absolute path, `~`, `~/…` or a `file://` URI,
   and resolves `.` and `..` by name. It changes only what lies, as a real
   path, inside the home folder, the temporary folder, `/run/media`,
   `/media`, `/mnt` or GVfs's folder, and never under a hidden name there:
   launchers, autostart entries and settings run code. A folder it puts items
   in, and an item whose content or tags it changes, is checked with every
   link followed. It
   never moves, renames or trashes a disk's or a network share's root, the
   home folder or a trash folder.
5. **Files** (`src/tools/files.rs`). The tools call Fushi's own operations
   in `src/ops.rs`. Nothing replaces an item in place:
   - `copy` and `move` use `ops::replace_item`, which Paste's Replace also
     uses. The new item lands on a free staged name, and only a complete one,
     flushed with `syncfs` if it is a copy, sends the old item to the Trash and
     takes its name. When the Trash or the last rename fails, a moved item goes
     back where it was.
   - A move across disks is `ops::move_item`: copy, `syncfs`, then remove
     only what the copy holds.
   - `write_text` refuses a file the user may not write (`access(2)`).
     Otherwise it writes a staged file
     with the old one's permissions, owner and extended attributes, flushes
     it and renames it over the old one.
   - `new_folder`, `new_file` and `rename` refuse a taken name.
   - `set_tags` hands the folders' new look to a window, whose thread knows
     the tags that color folders.

   A change goes to the first open window as an Undo step
   (`window::record_from_thread`), or to the next window that opens, as the
   window's own does: Compress clears Undo, and Expand and New File leave it.
6. **Windows** (`src/tools/windows.rs`). Each browser window publishes its
   folder, view, selection and activation. The window the user activated last
   is the frontmost. A tool hands a window a `Command` through the queue that
   background operations already report on (`window::command`). It then
   waits, for up to 10 s, until the window shows the result. New windows open
   through BK's `Instance::open`, as FileManager1's do. `open` hands a file to
   a window too, because an app's launch waits for an activation token on the
   UI thread.
7. **Trash.** `move_to_trash` uses BK's trash and returns each item's place
   in `files/`. `restore_from_trash` uses Put Back, which never replaces.
   `empty_trash` shows the Empty Trash alert whatever the «Warn before
   emptying» setting. It answers `awaiting_confirmation` at once, and only the
   user's press deletes. The Trash spec forbids erasing without the user's
   confirmation ([trash]), and MCP calls annotations untrusted hints
   ([mcp-schema]). This is a deliberate difference from Finder and Nautilus,
   whose callers can skip the question.
8. **Search.** `search` builds a Finder query from its arguments and calls
   `platform::find`. That asks Haibara through `bk::search` where its index
   covers the folder, adds LocalSearch's content hits, and otherwise walks
   the folder.

**Left out.** MCP `resources` ([mcp-res]): version 1 of the interface has no
resource methods, so `read_text` returns the text as a tool result. A first
window that D-Bus activation opens shows the new-window folder (Recents)
beside the folder a tool asked for, as a FileManager1 call does.
Malaysia's aggregator gives up on a call after 60 s. A copy that runs longer
still finishes, but its result does not reach the client.

## 17. The open and save panels of other apps

**Spec.** The desktop portal hands an app's Open and Save dialogs to a backend:
a D-Bus service with `org.freedesktop.impl.portal.FileChooser` at
`/org/freedesktop/portal/desktop`. `OpenFile`, `SaveFile` and `SaveFiles` carry
the filters, the extra choices, the starting folder and the proposed names, and
return the chosen URIs. The app writes the files itself. While a call runs, an
`org.freedesktop.impl.portal.Request` at its handle lets the portal close it
([P-impl-filechooser]).

**Fushi.**

1. `fushi --panel` is a process of its own, app id `org.malaysia.Fushi.Panel`
   (`src/open_panel.rs`), so a failure in it never closes the desktop. It owns
   `org.freedesktop.impl.portal.desktop.fushi`
   (`src/platform/file_chooser.rs`).
2. Each call waits in `src/platform/file_requests.rs` and opens a window with
   the look of macOS 27.3's panels: Fushi's sidebar, icon and list views and
   search. The open panel has Show Options with the app's filters and choices.
3. A file the filter leaves out is gray and cannot be chosen; a folder always
   opens. An app that asks for folders gets the chosen one, or the one shown.
4. `SaveFile` starts compact, with the name, the tags, the format, the app's
   choices and the folder; the arrow beside the folder shows the browser, and
   the panel keeps that choice. The name starts selected without its extension,
   and another format changes the extension when it was one of the app's.
5. Save asks before it replaces a file, and says when the folder cannot be
   written. A name with `/` is never answered. The panel sets the tags
   (`user.xdg.tags`) once the app has written the file, for nine seconds.
6. `SaveFiles` chooses a folder and answers the app's names in it; a taken name
   gets a number, so nothing is replaced. A name that is not a plain file name
   is refused.
7. The buttons answer with the URIs, the choices and the filter. Cancel, Escape
   and a closed window answer "cancelled"; a request the app takes back closes
   its window.
8. The panel is a sheet of the window that asks (`parent_window`): centered on
   it, it moves with it, and the compositor dims that window and keeps clicks
   from it. Without a window, on X11, or without `xdg-foreign`, the panel is a
   window on its own. Settings ▸ View ▸ Linux Extras ▸ «Open and Save panels in a
   separate window», off, always leaves it on its own (`panels_float`); it
   applies from the next panel.
9. Started by D-Bus with `--gapplication-service`, the process ends about ten
   seconds after its last window closes.

**Installed files.** `data/fushi.portal` in
`share/xdg-desktop-portal/portals` and
`data/org.freedesktop.impl.portal.desktop.fushi.service` in
`share/dbus-1/services`. The desktop chooses the panel in its `portals.conf`
with `org.freedesktop.impl.portal.FileChooser=fushi`.

**Left out.** The columns view; the tags of a file that takes longer than nine
seconds to be written.

## 18. Files from another computer

Malaysia's Greetings lets a new account bring its files from another computer's
disk or an iPhone. Greetings asks; Fushi copies, as it already copies in a
progress window that outlives the first steps. The code is `src/bring/`: `mod.rs`
keeps the plan and asks, `copy.rs` copies.

**The plan.** `fushi --bring <plan.json>` takes one file:

```json
{ "name": "Disco de Ana",
  "from": { "disk": "<file system UUID>" },
  "items": [ { "from": "home/ana/Documentos", "into": "/home/ana/Documents" } ],
  "then": { "label": "Ver mis líneas", "app": "org.malaysia.Restore" } }
```

- `from` is a disk by its UUID, or `{ "phone": "<UDID>" }`.
- `items[].from` is relative to the disk's root: a folder, whose contents go
  into the folder `into`, or a file, which goes there itself. A path with a
  leading `/` or a `..` refuses the plan: exit status 2, the file left as it was.
- `then`, optional, is the button of the end: a label and a desktop file ID
  without `.desktop`.

`fushi --phones` prints the iPhones, iPads and iPods on USB as
`[{"id": …, "name": …, "bytes": …}]`. `bytes` is what their photos and videos
take, or `null` while the device is locked or does not trust the computer.

**Steps.**

1. `fushi --bring` keeps the plan in `platform::bring_dir()`
   (`$XDG_STATE_HOME/fushi/bring/`), deletes the file it was given and has the
   session bus start `org.malaysia.Fushi`. Without its service it becomes that
   Fushi itself.
2. The running Fushi watches that folder. It copies a new plan at once, one
   plan at a time.
3. The disk is found by its UUID and mounted read-only when it is not mounted
   (UDisks2's `Mount` with `ro`). A mount only another user can read is mounted
   again; polkit may ask for an administrator.
4. It counts what is not there yet and compares it with the free space. Too
   little stops the copy before the first file and says how much is missing.
5. Each file is written as `.fushi-bringing` in its folder, synced and then
   renamed, so a cut never leaves a short file under a real name.
6. Folders merge. A file with the size and the date of the one there, under its
   name or a numbered one («name 2»), is already copied and is left.
7. A different file of the same name asks, in the words of a paste. Here Keep
   Both is marked and Return takes it; Replace sends the old one to the Trash.
8. A link is copied as a link and never followed. Links into `/nix/store`,
   sockets, FIFOs and devices are left out. An iPhone gives photos and videos
   only.
9. What cannot be read is skipped, counted and named at the end. The copies
   belong to the user, without setuid and closed to other users' writes.
10. A copy that stops says why and offers Not Now or Resume Copy: Stop, a disk
    or an iPhone that is not connected, no room. A plan that did not finish is
    offered again each time Fushi starts, and goes on where it was.
11. The end says how much was copied and what was not, and stays until it is
    answered: Show Which opens the list in Quick Look, then the plan's app, or
    Eject for a removable disk.

**Left out.** A file answered with Skip is asked about again when the copy
resumes. A folder keeps its permissions, not its date. Fushi does not pair an
iPhone: usbmuxd asks it to trust the computer when it is plugged in.

**Check it.** `cargo test bring` runs the rules between temporary folders and
an iPhone's copy cut mid-file against `src/idevice/fake.rs`. For a window, run
`serve_fake_disk` (`src/platform/linux.rs`), a UDisks2 whose only disk is a
folder, on a private bus that is Fushi's system bus.

## Sources

<!-- Specs -->
[trash]: https://specifications.freedesktop.org/trash/1.0/
[thumb]: https://specifications.freedesktop.org/thumbnail/latest/
[thumb-dir]: https://specifications.freedesktop.org/thumbnail/latest/directory.html
[thumb-save]: https://specifications.freedesktop.org/thumbnail/latest/thumbsave.html
[thumb-fail]: https://specifications.freedesktop.org/thumbnail/latest/failures.html
[smi]: https://specifications.freedesktop.org/shared-mime-info/latest/
[icon-theme]: https://specifications.freedesktop.org/icon-theme/latest/
[icon-naming]: https://specifications.freedesktop.org/icon-naming/latest/
[desktop-entry]: https://specifications.freedesktop.org/desktop-entry/latest/
[de-naming]: https://specifications.freedesktop.org/desktop-entry/latest/file-naming.html
[de-keys]: https://specifications.freedesktop.org/desktop-entry/latest/recognized-keys.html
[de-exec]: https://specifications.freedesktop.org/desktop-entry/latest/exec-variables.html
[de-dbus]: https://specifications.freedesktop.org/desktop-entry/latest/dbus.html
[mimeapps]: https://specifications.freedesktop.org/mime-apps/latest/
[mimeapps-file]: https://specifications.freedesktop.org/mime-apps/latest/file.html
[mimeapps-assoc]: https://specifications.freedesktop.org/mime-apps/latest/associations.html
[mimeapps-default]: https://specifications.freedesktop.org/mime-apps/latest/default.html
[menu-categories]: https://specifications.freedesktop.org/menu/latest/additional-category-registry.html
[onlyshowin]: https://specifications.freedesktop.org/menu/latest/onlyshowin-registry.html
[xdg-terminal-exec]: https://github.com/Vladimir-csp/xdg-terminal-exec
[P-wallpaper]: https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Wallpaper.html
[terminal-intent]: https://specifications.freedesktop.org/terminal-intent/latest/
[intent-apps]: https://specifications.freedesktop.org/intent-apps/latest/
[bookmark-spec]: https://wiki.freedesktop.org/Specifications/desktop-bookmark-spec/
[fm1]: https://wiki.freedesktop.org/Specifications/file-manager-interface/
[cea]: https://wiki.freedesktop.org/CommonExtendedAttributes/
[xdg-user-dirs]: https://wiki.freedesktop.org/Software/xdg-user-dirs/
[user-dirs.5]: https://man.archlinux.org/man/user-dirs.dirs.5
[appstream]: https://www.freedesktop.org/software/appstream/docs/sect-Metadata-Application.html
[dbus-activation]: https://dbus.freedesktop.org/doc/dbus-specification.html#message-bus-starting-services
[dbus-daemon]: https://dbus.freedesktop.org/doc/dbus-daemon.1.html
[systemd-de]: https://systemd.io/DESKTOP_ENVIRONMENTS/
[xdg-activation]: https://wayland.app/protocols/xdg-activation-v1
[polkit]: https://www.freedesktop.org/software/polkit/docs/latest/polkit.8.html
[appnote]: https://pkware.cachefly.net/webdocs/casestudies/APPNOTE.TXT
[rfc1321]: https://www.rfc-editor.org/rfc/rfc1321
[mcp-tools]: https://modelcontextprotocol.io/specification/2025-06-18/server/tools
[mcp-res]: https://modelcontextprotocol.io/specification/2025-06-18/server/resources
[mcp-schema]: https://modelcontextprotocol.io/specification/2025-06-18/schema
[F-h]: https://docs.rs/crate/dx-cli/latest/source/libfffs/Finder.h

<!-- Services -->
[udisks]: https://storaged.org/doc/udisks2-api/latest/
[udisks-block]: https://storaged.org/doc/udisks2-api/latest/gdbus-org.freedesktop.UDisks2.Block.html
[udisks-fs]: https://storaged.org/doc/udisks2-api/latest/gdbus-org.freedesktop.UDisks2.Filesystem.html
[udisks-drive]: https://storaged.org/doc/udisks2-api/latest/gdbus-org.freedesktop.UDisks2.Drive.html
[udisks-opts]: https://storaged.org/doc/udisks2-api/latest/udisks-std-options.html
[P-index]: https://flatpak.github.io/xdg-desktop-portal/docs/api-reference.html
[P-openuri]: https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.OpenURI.html
[P-trash]: https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Trash.html
[P-email]: https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Email.html
[P-filetransfer]: https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.FileTransfer.html
[P-impl-filechooser]: https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.impl.portal.FileChooser.html
[N-repo]: https://gitlab.gnome.org/GNOME/nautilus
[K-portal]: https://invent.kde.org/plasma/xdg-desktop-portal-kde
[tumbler]: https://gitlab.xfce.org/xfce/tumbler/-/blob/master/tumblerd/tumbler-service-dbus.xml.in
[ferricast]: https://github.com/SergioRibera/ferricast
[libheif-rs]: https://github.com/Cykooz/libheif-rs
[tumbler-desktop]: https://gitlab.xfce.org/xfce/tumbler/-/blob/master/plugins/desktop-thumbnailer/desktop-thumbnailer-provider.c
[sushi]: https://gitlab.gnome.org/GNOME/sushi/-/blob/main/data/org.gnome.NautilusPreviewer2.xml
[tinysparql-endpoint]: https://gnome.pages.gitlab.gnome.org/tinysparql/class.EndpointDBus.html
[tinysparql-src]: https://gitlab.gnome.org/GNOME/tinysparql/-/blob/main/src/libtinysparql/tracker-endpoint-dbus.c
[gvfs]: https://gitlab.gnome.org/GNOME/gvfs/-/blob/master/README.md
[gtk-settings]: https://docs.gtk.org/gtk4/property.Settings.gtk-icon-theme-name.html
[gvfsd-fuse]: https://man.archlinux.org/man/gvfsd-fuse.1
[gvfsd-fuse-c]: https://gitlab.gnome.org/GNOME/gvfs/-/blob/1.62.0/client/gvfsfusedaemon.c
[gvfs-goa-volume]: https://gitlab.gnome.org/GNOME/gvfs/-/blob/1.62.0/monitor/goa/goavolume.c
[goa-files]: https://gitlab.gnome.org/GNOME/gnome-online-accounts/-/blob/3.58.1/data/dbus-interfaces.xml
[goa-news]: https://gitlab.gnome.org/GNOME/gnome-online-accounts/-/blob/3.58.1/NEWS
[gvfs-onedrive-c]: https://gitlab.gnome.org/GNOME/gvfs/-/blob/1.62.0/daemon/gvfsbackendonedrive.c
[gvfs-news]: https://gitlab.gnome.org/GNOME/gvfs/-/blob/1.62.0/NEWS
[gio-mount]: https://gitlab.gnome.org/GNOME/glib/-/blob/main/gio/gio-tool-mount.c
[G-unixmounts]: https://gitlab.gnome.org/GNOME/glib/-/blob/main/gio/gunixmounts.c
[G-gconvert]: https://gitlab.gnome.org/GNOME/glib/-/blob/main/glib/gconvert.c
[G-thumbnail]: https://gitlab.gnome.org/GNOME/gnome-desktop/-/blob/master/libgnome-desktop/gnome-desktop-thumbnail.c
[G-thumbnail-script]: https://gitlab.gnome.org/GNOME/gnome-desktop/-/blob/master/libgnome-desktop/gnome-desktop-thumbnail-script.c
[GTK-bookmarks]: https://gitlab.gnome.org/GNOME/gtk/-/blob/main/gtk/gtkbookmarksmanager.c
[GTK-recent]: https://gitlab.gnome.org/GNOME/gtk/-/blob/main/gtk/gtkrecentmanager.c
[xdg-open]: https://gitlab.freedesktop.org/xdg/xdg-utils/-/blob/master/scripts/xdg-open.in
[gio-content-type]: https://docs.gtk.org/gio/func.content_type_guess.html
[qmimedatabase]: https://doc.qt.io/qt-6/qmimedatabase.html
[kio-extras]: https://invent.kde.org/network/kio-extras
[autoar]: https://gitlab.gnome.org/GNOME/gnome-autoar

<!-- Nautilus (main) -->
[N-desktop]: https://gitlab.gnome.org/GNOME/nautilus/-/blob/main/data/org.gnome.Nautilus.desktop.in.in
[N-fm1-service]: https://gitlab.gnome.org/GNOME/nautilus/-/blob/main/data/org.freedesktop.FileManager1.service.in
[N-service]: https://gitlab.gnome.org/GNOME/nautilus/-/blob/main/data/org.gnome.Nautilus.service.in
[N-unit]: https://gitlab.gnome.org/GNOME/nautilus/-/blob/main/data/nautilus.service.in
[N-data-meson]: https://gitlab.gnome.org/GNOME/nautilus/-/blob/main/data/meson.build
[N-fdo-xml]: https://gitlab.gnome.org/GNOME/nautilus/-/blob/main/data/freedesktop-dbus-interfaces.xml
[N-ops2]: https://gitlab.gnome.org/GNOME/nautilus/-/blob/main/data/dbus-interfaces2.xml
[N-dbus]: https://gitlab.gnome.org/GNOME/nautilus/-/blob/main/src/nautilus-dbus-manager.c
[N-fops]: https://gitlab.gnome.org/GNOME/nautilus/-/blob/main/src/nautilus-file-operations.c
[N-fdo-dbus]: https://gitlab.gnome.org/GNOME/nautilus/-/blob/main/src/nautilus-freedesktop-dbus.c
[N-portal]: https://gitlab.gnome.org/GNOME/nautilus/-/blob/main/src/nautilus-portal.c
[N-icons]: https://gitlab.gnome.org/GNOME/nautilus/-/blob/main/src/nautilus-icon-names.h
[N-file-utilities]: https://gitlab.gnome.org/GNOME/nautilus/-/blob/main/src/nautilus-file-utilities.c
[N-bookmarks]: https://gitlab.gnome.org/GNOME/nautilus/-/blob/main/src/nautilus-bookmark-list.c
[N-tag-manager]: https://gitlab.gnome.org/GNOME/nautilus/-/blob/main/src/nautilus-tag-manager.c
[N-thumbnails]: https://gitlab.gnome.org/GNOME/nautilus/-/blob/main/src/nautilus-thumbnails.c
[N-previewer]: https://gitlab.gnome.org/GNOME/nautilus/-/blob/main/src/nautilus-previewer.c
[N-search-engine]: https://gitlab.gnome.org/GNOME/nautilus/-/blob/main/src/nautilus-search-engine.c
[N-search-localsearch]: https://gitlab.gnome.org/GNOME/nautilus/-/blob/main/src/nautilus-search-engine-localsearch.c
[N-localsearch]: https://gitlab.gnome.org/GNOME/nautilus/-/blob/main/src/nautilus-localsearch-utilities.c
[N-undo-manager]: https://gitlab.gnome.org/GNOME/nautilus/-/blob/main/src/nautilus-file-undo-manager.c
[N-undo-ops]: https://gitlab.gnome.org/GNOME/nautilus/-/blob/main/src/nautilus-file-undo-operations.c
[N-compress]: https://gitlab.gnome.org/GNOME/nautilus/-/blob/main/src/nautilus-compress-dialog.c
[N-clipboard]: https://gitlab.gnome.org/GNOME/nautilus/-/blob/main/src/nautilus-clipboard.c
[N-monitor]: https://gitlab.gnome.org/GNOME/nautilus/-/blob/main/src/nautilus-monitor.c
[N-program-choosing]: https://gitlab.gnome.org/GNOME/nautilus/-/blob/main/src/nautilus-program-choosing.c
[N-properties]: https://gitlab.gnome.org/GNOME/nautilus/-/blob/main/src/nautilus-properties.c

<!-- KDE (master) -->
[K-places]: https://invent.kde.org/frameworks/kio/-/blob/master/src/filewidgets/kfileplacesmodel.cpp
[K-trash]: https://invent.kde.org/frameworks/kio/-/tree/master/src/kioworkers/trash
[K-undo]: https://invent.kde.org/frameworks/kio/-/blob/master/src/widgets/fileundomanager_p.h
[K-paste]: https://invent.kde.org/frameworks/kio/-/blob/master/src/widgets/paste.cpp
[K-acl]: https://invent.kde.org/frameworks/kio/-/blob/master/src/widgets/kacleditwidget.cpp
[K-urlmimedata]: https://invent.kde.org/frameworks/kcoreaddons/-/blob/master/src/lib/io/kurlmimedata.cpp
[K-usermetadata]: https://invent.kde.org/frameworks/kfilemetadata/-/blob/master/src/usermetadata.cpp
[baloo-searchstore]: https://invent.kde.org/frameworks/baloo/-/blob/master/src/lib/searchstore.cpp
[D-dbus]: https://invent.kde.org/system/dolphin/-/blob/master/src/dbusinterface.cpp
[D-mw]: https://invent.kde.org/system/dolphin/-/blob/master/src/dolphinmainwindow.h
[D-global]: https://invent.kde.org/system/dolphin/-/blob/master/src/global.cpp
[T-xml]: https://gitlab.xfce.org/xfce/thunar/-/blob/master/thunar/thunar-dbus-service-infos.xml
[D-servicemenus]: https://develop.kde.org/docs/apps/dolphin/service-menus/
[ark]: https://invent.kde.org/utilities/ark/-/blob/master/app/compressfileitemaction.cpp

<!-- Thunar, Nemo, Caja, libfm-qt -->
[T-util]: https://gitlab.xfce.org/xfce/thunar/-/blob/master/thunar/thunar-util.c
[T-thumbnailer]: https://gitlab.xfce.org/xfce/thunar/-/blob/master/thunar/thunar-thumbnailer.c
[T-dbus]: https://gitlab.xfce.org/xfce/thunar/-/blob/master/thunar/thunar-dbus-service.c
[Nemo-bookmarks]: https://github.com/linuxmint/nemo/blob/master/src/nemo-bookmark-list.c
[Caja-bookmarks]: https://github.com/mate-desktop/caja/blob/master/src/caja-bookmark-list.c
[libfm-bookmarks]: https://github.com/lxqt/libfm-qt/blob/master/src/core/bookmarks.cpp
[libfm-thumbnailer]: https://github.com/lxqt/libfm-qt/blob/master/src/core/thumbnailer.cpp

<!-- COSMIC Files (master) -->
[C-cargo]: https://github.com/pop-os/cosmic-files/blob/master/Cargo.toml
[C-app]: https://github.com/pop-os/cosmic-files/blob/master/src/app.rs
[C-config]: https://github.com/pop-os/cosmic-files/blob/master/src/config.rs
[C-item]: https://github.com/pop-os/cosmic-files/blob/master/src/item/mod.rs
[C-trash]: https://github.com/pop-os/cosmic-files/blob/master/src/trash/mod.rs
[C-trash-gvfs]: https://github.com/pop-os/cosmic-files/blob/master/src/trash/gvfs.rs
[C-trash-fallback]: https://github.com/pop-os/cosmic-files/blob/master/src/trash/fallback.rs
[C-mime-icon]: https://github.com/pop-os/cosmic-files/blob/master/src/mime_icon.rs
[C-mime-app]: https://github.com/pop-os/cosmic-files/blob/master/src/mime_app.rs
[C-thumbnailer]: https://github.com/pop-os/cosmic-files/blob/master/src/thumbnailer.rs
[C-thumbnail-cacher]: https://github.com/pop-os/cosmic-files/blob/master/src/thumbnail_cacher.rs
[C-thumbnailer-file]: https://github.com/pop-os/cosmic-files/blob/master/res/com.system76.CosmicFiles.thumbnailer
[C-gvfs]: https://github.com/pop-os/cosmic-files/blob/master/src/mounter/gvfs.rs
[C-recents]: https://github.com/pop-os/cosmic-files/blob/master/src/scan/recents.rs
[C-search]: https://github.com/pop-os/cosmic-files/blob/master/src/scan/search.rs
[C-archive]: https://github.com/pop-os/cosmic-files/blob/master/src/archive.rs
[C-fm1]: https://github.com/pop-os/cosmic-files/blob/master/cosmic-files-applet/src/file_manager.rs
[C-desktop]: https://github.com/pop-os/cosmic-files/blob/master/res/com.system76.CosmicFiles.desktop
[C-justfile]: https://github.com/pop-os/cosmic-files/blob/master/justfile

<!-- Kernel, libc, Rust -->
[inotify.7]: https://man7.org/linux/man-pages/man7/inotify.7.html
[mountinfo]: https://man7.org/linux/man-pages/man5/proc_pid_mountinfo.5.html
[fusermount3]: https://man7.org/linux/man-pages/man1/fusermount3.1.html
[umount.8]: https://man7.org/linux/man-pages/man8/umount.8.html
[xattr.7]: https://man7.org/linux/man-pages/man7/xattr.7.html
[getxattr]: https://man7.org/linux/man-pages/man2/getxattr.2.html
[acl.5]: https://man7.org/linux/man-pages/man5/acl.5.html
[ioctl_iflags.2]: https://man7.org/linux/man-pages/man2/ioctl_iflags.2.html
[posix-acl-xattr]: https://git.kernel.org/pub/scm/linux/kernel/git/torvalds/linux.git/tree/include/uapi/linux/posix_acl_xattr.h
[statx.2]: https://man7.org/linux/man-pages/man2/statx.2.html
[rename.2]: https://man7.org/linux/man-pages/man2/rename.2.html
[chown.2]: https://man7.org/linux/man-pages/man2/chown.2.html
[nix]: https://docs.rs/nix/0.31.3/nix/
[std-copy]: https://doc.rust-lang.org/std/fs/fn.copy.html
[std-metadata]: https://doc.rust-lang.org/std/fs/struct.Metadata.html#method.created
[std-file]: https://doc.rust-lang.org/std/fs/struct.File.html#method.set_times
[xdg-mime]: https://crates.io/crates/xdg-mime

<!-- Apps -->
[kdeconnect]: https://kdeconnect.kde.org/
[localsend]: https://localsend.org/
[brasero]: https://gitlab.gnome.org/GNOME/brasero
[k3b]: https://apps.kde.org/k3b/

<!-- Malaysia and BarrierKit -->
[M-readme]: https://github.com/ES-MRT/malaysia/blob/main/README.md#design
[M-roadmap]: https://github.com/ES-MRT/malaysia/blob/main/ROADMAP.md#known-gaps
[BK-platform]: https://github.com/ES-MRT/barrierkit/blob/main/docs/barrierkit/18-platform.md#who-provides-what-on-each-platform
[BK-thumbnails]: https://github.com/ES-MRT/barrierkit/blob/main/docs/barrierkit/15-backdrops-and-media.md#thumbnails
