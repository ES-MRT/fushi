# Comparing Fushi with Finder

## Goal and scope

This document runs the test bench: one command opens Finder and Fushi on the
same scratch folder at the same window size, captures both windows, and diffs both
menu bars. It starts with a built checkout and ends with images and text diffs
in a scratch folder. It does not judge the result; a person or an agent reads
the images.

## Reader

An engineer or agent who changes Fushi's window or menus and wants to see what
still differs from Finder. macOS only: the bench drives Finder.

## Inputs and outputs

- **Inputs:** a window width and height (default
  907 × 859, the size of `docs/reference/finder-window-dark.png`), and
  `docs/finder-menus.md`.
- **Outputs**, in `$BENCH_OUT` (default `$TMPDIR/fushi-bench`):

| File | What it holds |
|---|---|
| `finder.png`, `fushi.png` | Each window, captured with `screencapture -l` (no shadow) |
| `side-by-side.png` | Finder on the left, Fushi on the right |
| `view1-…` to `view4-…` | The same four files in each view, View ▸ as Icons, as List, as Columns and as Gallery |
| `narrow-…` | The same four files with both windows 745 pt wide, where toolbar items move into the » menu |
| `diff.png` | Pixels that differ by more than 24 levels in red, the rest dimmed |
| `finder-menus.txt`, `fushi-menus.txt` | Each menu bar read through Accessibility, one line per item: `Menu > Item⇥Shortcut`, `---` for a separator |
| `reference-menus.txt` | `docs/finder-menus.md` in the same format, from its es-419 column when the system language is Spanish, else from its English column |
| `menus-vs-reference.diff`, `menus-vs-finder.diff` | Unified diffs of Fushi's menu bar against the document and against the live Finder |

The command also prints the share of differing pixels, how many menu lines
differ, and the status Fushi exits with: anything but 0 is a crash at exit. A
crash while Fushi navigates stops the bench with status 1.

## Steps

1. Give the terminal that runs the bench the **Accessibility** and **Screen
   Recording** permissions (System Settings ▸ Privacy & Security). The bench
   reads and resizes windows through Accessibility and posts no mouse or
   keyboard events.
2. Run it from the repository root:

   ```sh
   scripts/bench.sh 907 859
   ```

   It compiles `scripts/bench.swift` into the output folder once, builds
   Fushi (into `$CARGO_TARGET_DIR` when it is set), bundles it there as
   `Fushi.app` (with the `Info.plist` of `src/platform/macos/run.sh`), makes
   its own folder `fushi-bench` in the output folder (five folders and three
   files), starts that copy on it and quits it when it ends. The copy runs
   with a `TMPDIR` of its own, so it never hands its folder to another
   session's Fushi through the single-instance lock.
3. It opens that folder in a Finder window of its own (`make new Finder
   window`) and keeps that window's number, Finder's AppleScript `id`, in
   `BENCH_WINDOW`. The helper works on that window only and the bench closes
   it by its number when it ends, so no other Finder window is touched, even
   one of the same title (`fushi-lab/README.md`, «Incidents»). Fushi's window
   is found by its title, the folder's name (`BENCH_TITLE`). Then it sets both
   windows to the same size through `AXSize`: Finder at (40, 60), Fushi to its
   right.
4. It raises each window (frontmost app, key window) before capturing it, so
   both show the active look, and converts each capture from the display's
   profile to sRGB, so pixel values compare with the kit's tokens. It writes
   `side-by-side.png` and `diff.png`, dumps both menu bars and the document,
   and writes the two diffs.
5. It navigates Fushi through the Go menu: Enclosing Folder, Back, Forward
   and Back, which ends on the bench folder. If Fushi ends during a step, the
   bench prints the step and Fushi's exit status and stops with status 1;
   `fushi.log` in the output folder holds the panic.
6. It switches both windows through the four views (the first four items of
   the View menu, pressed through Accessibility), captures each, and goes
   back to icon view. Column and gallery views select the first folder and the
   window follows it, so the bench then goes back up with Go ▸ Enclosing
   Folder. Then it narrows both windows to 745 pt and captures them again.
   Last it asks its Fushi to quit, as ⌘Q would, and prints the exit status.
7. Read `side-by-side.png` first, then `diff.png` for small offsets. Finder's
   sidebar items and default view settings are the user's, so a
   difference there may be a setting, not a bug.

## The helper on its own

`scripts/bench.swift` also works alone (`swiftc -O scripts/bench.swift -o
bench`):

| Command | Does |
|---|---|
| `bench window PID` | Prints `id x y width height` of the pid's frontmost window |
| `bench frame PID X Y W H` | Moves and resizes the pid's main window |
| `bench view PID [N]` | Prints the checked view (0–3), or picks view N from the View menu |
| `bench title PID`, `bench up PID` | Prints the pinned window's title; presses Go ▸ Enclosing Folder |
| `bench back PID`, `bench forward PID` | Presses Go ▸ Back or Go ▸ Forward |
| `bench quit PID` | Asks that process, and no other instance of its app, to quit as ⌘Q would |
| `bench raise PID` | Makes the pid's app frontmost and raises its main window |
| `bench tree PID` | Prints the main window's Accessibility tree with frames relative to the window |
| `bench menus PID` | Prints the menu bar as in `fushi-menus.txt` |
| `bench docmenus FILE es\|en` | Prints `docs/finder-menus.md` as in `reference-menus.txt` |
| `bench compose LEFT RIGHT SIDE DIFF` | Writes the side-by-side and diff images of two PNGs |
| `bench clip MOV Y X0 X1 THRESHOLD` | Prints, per frame of a recording, the time and the edges and brightest pixel of a span of one row |

## Comparing an animation

1. Put Finder's bench window and Fushi's side by side at the same size and
   raise the one to record (`bench raise PID`).
2. Record the part that moves, for example the toolbar, while one real click or
   key starts the animation: `screencapture -v -V 3 -R X,Y,W,H clip.mov`.
   Record each app in its own clip, with the same click.
3. Read the moving edge frame by frame: `bench clip clip.mov Y X0 X1 THRESHOLD`
   prints each frame's time in ms, the first and last x on row `Y` brighter than
   `THRESHOLD`, and the brightest pixel there. A glass edge reads at a
   threshold just above the bar (about 37 in Dark), a glyph's fade from the
   brightest pixel.
4. Turn each edge into a fraction of its travel and compare the two curves at
   the same times from the first changed frame (±17 ms at 60 fps). Chapter 14
   of BarrierKit records the curve each token was fitted to.

`bench tree` is the quickest check of a layout bug: Fushi's AccessKit tree
gives each control's frame, so a control drawn away from its frame shows at
once.

## First launch on Linux

**Goal:** tell, on the first run on a Linux machine, which parts of Fushi
work. **Reader:** the owner. **Input:** a build and install from the
[README](../README.md#build-and-run-on-linux), a GNOME or KDE Plasma Wayland
session, and Malaysia for the last rows. **Output:** each box ticked or a note
of what differed, and the terminal log of the rows that failed. BK's own
rows (title bar, sheets, portals, input) are in
[BK's Linux verification](https://github.com/ES-MRT/barrierkit/blob/main/docs/barrierkit/linux-verification.md).

Keys: Finder's ⌘ is Ctrl on Linux, ⌥ is Alt, and ⌃ is Super.

1. Start Fushi from a terminal and keep its output:
   `./target/release/fushi 2>&1 | tee ~/fushi-first-run.log`.
2. Walk the list; note what differs beside each row.
   - [ ] **Window.** It opens on the folder Settings ▸ General names (Recents
     by default), with traffic lights, toolbar, sidebar, path bar and status bar.
     It resizes, and does not get narrower than the sidebar and content need.
   - [ ] **Shortcuts.** On GNOME, where no menu bar shows, Ctrl+1 and Ctrl+, act.
   - [ ] **Sidebar places.** Recents; Favorites from `~/.config/user-dirs.dirs`;
     Locations: mounted disks and Trash, plus home and the computer once
     Settings ▸ Sidebar ticks them. Each row opens its folder.
   - [ ] **The four views.** Ctrl+1 icons, Ctrl+2 list, Ctrl+3 columns, Ctrl+4
     gallery, also from the toolbar pop-up. Files show the icon theme's icons
     and their MIME kind.
   - [ ] **Get Info and Quick Look.** Ctrl+I on a picture opens Get Info with
     its kind, size, place and preview, titled with the file's name. Space
     shows a text file, a picture and, when `bwrap` is installed, a PDF.
   - [ ] **Popovers and View Options.** The toolbar's tag button opens Edit
     Tags; a folder's context menu ▸ Customize Folder opens its popover;
     Ctrl+J opens View Options.
   - [ ] **Copy, move, trash.** Ctrl+C then Ctrl+V copies a file into another
     folder; Ctrl+Alt+V moves it; a drag moves it. Ctrl+Backspace moves it to
     the Trash; in the Trash, Ctrl+Backspace puts it back and
     Shift+Ctrl+Backspace empties the Trash. Ctrl+Z undoes each step. A large
     copy shows the progress window.
   - [ ] **Open With.** Right-click a file ▸ Open With lists its apps, the
     default first; choosing one opens the file, and it appears in Recents.
   - [ ] **Thumbnails.** Open a folder of pictures: the icon view shows the type
     icons, then each picture's thumbnail once Fushi has written it to
     `~/.cache/thumbnails/`. A PDF gets one when `bwrap` is installed: Fushi
     renders it itself, in the sandbox. So does a video Fushi can decode;
     another one needs its thumbnailer (`ffmpegthumbnailer`…).
   - [ ] **Connect to Server.** Ctrl+K, type `sftp://user@host/` or an SMB
     share, Connect: the name and password are asked, the share opens and
     shows under Locations; its eject button unmounts it.
   - [ ] **Volumes.** A USB drive appears under Locations and mounts. Its eject
     button, and File ▸ Eject (Ctrl+E) with the drive itself selected, unmount
     it; with a file of it open in another app, the busy alert offers Force
     Eject. An `sshfs` mount in home shows as a connected server and ejects.
     On a disk image or USB stick with two partitions mounted by UDisks2,
     Ctrl+E on one volume asks Eject All / Eject / Cancel, as the sidebar's
     eject button does; Ctrl+Super+E unmounts only that volume and leaves the
     drive on; Alt+Ctrl+E unmounts both and powers the drive off.
   - [ ] **Tags.** Tag a file with a color dot of its context menu (or File ▸
     a color dot under KDE's Global Menu or Malaysia); the dot shows, the sidebar's Tags row lists it, and
     Dolphin shows the same tag (`user.xdg.tags`).
   - [ ] **Tabs.** Ctrl+T opens a tab, Shift+Ctrl+T shows and hides the tab
     bar, a click switches tabs, Ctrl+double-click a folder opens it in a tab.
   - [ ] **Settings.** Ctrl+, opens it; a sidebar checkbox changes the window at
     once, and the choice survives a restart
     (`~/.config/malaysia/org.malaysia.Fushi.domain`).
   - [ ] **FileManager1.** With Fushi running, and Nautilus or Dolphin closed,
     `busctl --user status org.freedesktop.FileManager1` names `fushi`. Then
     `touch ~/fushi-test.txt` and
     `busctl --user call org.freedesktop.FileManager1 /org/freedesktop/FileManager1 org.freedesktop.FileManager1 ShowItems ass 1 "file://$HOME/fushi-test.txt" ""`
     open home with the file selected. Firefox's Downloads ▸ Show in Folder
     does the same.
   - [ ] **Malaysia only.** The sidebar and toolbar glass, the scroll edge
     effect under the toolbar, Malaysia's menu bar with Finder's menus, and
     the popover arrow.
3. Send back the list, the log, and a screenshot of each row that looked wrong.

**Known gaps** (besides what GNOME and KDE Plasma lack, in the
[README](../README.md#without-malaysia)):

- Tabs have no overview, no dragging, and new windows forget Show Tab Bar.
  ⌃⇥ is Super+Tab, which the desktop takes.
- Connect to Server needs `gio` and GVfs's FUSE folder.
- A Cut in Nautilus pastes in Fushi as a copy.
- FileManager1 goes to the file manager that runs first.
- Outside Malaysia, BK draws menus, popovers and tooltips solid, with an
  outline and a shadow, and draws sheets and alerts inside their window.

### In the Linux box

**Goal:** walk the list above from a Mac, before a Linux machine is at hand.
**Input:** the podman machine (`/opt/podman/bin/podman`) and the Fushi and
BarrierKit checkouts side by side. **Output:** a grim capture per row.

1. `./scripts/linux-box.sh up` makes the `fushi-dev` container: nixos/nix,
   headless sway with the pixman renderer at 1440×900, a session bus, and
   wayvnc at `vnc://127.0.0.1:5902`. Both checkouts are mounted under `/src`;
   `/nix` and the cargo target dir are the volumes `fushi-nix` and
   `fushi-cache`.
2. `./scripts/linux-box.sh build` builds in BK's nix shell. The first build
   compiles Skia from source; later ones reuse it.
3. `./scripts/linux-box.sh start [folder]` runs Fushi in the background;
   `log` prints its output and `stop` ends it.
4. `./scripts/linux-box.sh server` starts an SFTP server for Connect to
   Server at `sftp://root@127.0.0.1:2222/`, with a key made in the box.
5. `./scripts/linux-box.sh shot <file.png>` captures the screen with grim;
   `keys <wtype args>` types into the focused window, such as
   `keys -M ctrl -k 2 -m ctrl` for Ctrl+2.
6. `CHECK_ID=<session> ./scripts/linux-box.sh check <fushi-tree> <barrierkit-tree>`
   runs what Linux CI runs, `cargo fmt --check`, `cargo clippy -- -D warnings`
   and `cargo test`, on copies of two trees, such as `git archive` exports of
   HEAD. It exits non-zero on the first failure. The copies are removed when
   it ends; the session's own target dir `/cache/check-<session>` stays, so a
   warm run takes about 90 s, unless it passed `CHECK_MAX_MB` (default 8192),
   in which case it is removed too. Two sessions never share a target dir.
   It leaves running sessions in the box alone. The disk it needs is in
   [linux-integration.md §14](linux-integration.md#14-packaging).
7. `./scripts/linux-box.sh down` stops the container; the machine keeps
   running for its other containers.

The box draws with Mesa's lavapipe (Vulkan on the CPU). It has no system bus
(no UDisks2, so no volumes), no menu bar (sway shows none), no
`limitless_*` protocols. Sway floats Fushi's windows: it gives a
tiled window server-side decorations, and BK then hides the title bar and the
toolbar. `fushi-dev` runs without SELinux labels and podman's `/proc` masks, so
that `bwrap` can sandbox thumbnailers in it, and with `/dev/fuse` and
`SYS_ADMIN` in its user namespace, so that GVfs can show its mounts.

## AI tools over D-Bus

**Goal:** check that every tool of
[linux-integration.md §16](linux-integration.md#16-tools-for-ai-clients)
works, without touching the user's files, Trash or session. **Reader:** whoever
changes `src/tools/`. **Input:** a debug build, and Malaysia's checkout beside
Fushi's with its compositor built. **Output:** each call's JSON result.

1. Make a scratch folder `$S` with `home/`, `run/` (mode 700) and `out/`.
2. Enter the nested session with everything already pointed at `$S`:

   ```sh
   env -u DISPLAY -u WAYLAND_DISPLAY -u AT_SPI_BUS_ADDRESS -u CHROME_DESKTOP \
     nix develop ../malaysia -c env XDG_RUNTIME_DIR=$S/run HOME=$S/home \
     XDG_DATA_HOME=$S/home/.local/share XDG_CONFIG_HOME=$S/home/.config \
     XDG_CACHE_HOME=$S/home/.cache XDG_STATE_HOME=$S/home/.local/state \
     MALAYSIA_DATA_DIR=$S/home/.local/share/malaysia \
     MALAYSIA_CONFIG_DIR=$S/home/.config/malaysia \
     DBUS_SYSTEM_BUS_ADDRESS=unix:path=$S/none dbus-run-session -- bash
   ```

   The bus daemon hands this environment to every service it starts
   (`malaysia-prefsd`, at-spi, portals), so none of them writes into the
   real home or `/run/user/$UID`. The system bus is a missing socket, so
   nothing reaches logind or UDisks2.
3. Start the compositor nested:
   `WAYLAND_DISPLAY=/run/user/$UID/wayland-1 ../malaysia/target/debug/malaysia-compositor >$S/out/compositor.log 2>&1 &`.
   Take its socket from the log line `listening socket=`, and export it as
   `WAYLAND_DISPLAY`.
4. Start `./target/debug/fushi --gapplication-service &`. It owns
   `org.malaysia.Fushi.Tools` before any window opens.
5. A call from the terminal answers `AccessDenied` until the scratch home's
   Assistant allows it. Write `$S/home/.config/malaysia/privacy.domain`:

   ```toml
   agent-control = true
   agent-changes-without-asking = true

   [agent-apps."org.malaysia.Fushi"]
   allowed = true
   ```

6. Call the tools, for example:

   ```sh
   busctl --user call org.malaysia.Fushi.Tools /org/malaysia/Fushi/Tools org.malaysia.Tools1 ListTools
   busctl --user --timeout=60 call org.malaysia.Fushi.Tools /org/malaysia/Fushi/Tools org.malaysia.Tools1 CallTool ss copy '{"paths":["~/a.txt"],"destination":"~/b","on_conflict":"replace"}'
   ```

   Every path stays inside `$S/home`. `empty_trash` only shows the alert;
   `grim` on the nested socket shows it.
7. Stop Fushi and the compositor by their PIDs. A service the bus started
   outlives it: stop by PID each process whose `/proc/<pid>/environ` holds
   this bus's `DBUS_SESSION_BUS_ADDRESS`. Then remove `$S`.
