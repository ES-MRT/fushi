# The desktop: research and plan

Goal: Fushi owns the desktop on Linux as Finder owns it on macOS 27: the
items of `~/Desktop` and the mounted volumes, on a grid above the wallpaper
and below every window, with Finder's menus, view options and interaction.
Reader: whoever builds or checks the desktop in BarrierKit (BK), Fushi or
Malaysia. Scope: this document ends at the agreed plan; each step updates it
when it lands.

Tags: **[Apple]** an Apple page; **[local]** read with `defaults` or the
window list on the reference Mac (macOS 27.2.1, 2560×1440), nothing changed;
**[code]** read in the project's source; **unverified** has no source yet and
is measured before it is copied.

## 1. What Finder shows

1. The contents of `~/Desktop`, hidden files left out (⇧⌘D opens the folder)
   ([Apple 102650](https://support.apple.com/en-us/102650)).
2. Volumes, per Finder › Settings › General › «Show these items on the
   desktop» ([Apple mchlp1039](https://support.apple.com/guide/mac-help/mchlp1039/mac)).
   Defaults ([nix-darwin finder.nix](https://raw.githubusercontent.com/nix-darwin/nix-darwin/master/modules/system/defaults/finder.nix), agrees with [local]):

   | Setting | `com.apple.finder` key | Default |
   |---|---|---|
   | Hard disks | `ShowHardDrivesOnDesktop` | off |
   | External disks | `ShowExternalHardDrivesOnDesktop` | on |
   | CDs, DVDs, and iPods | `ShowRemovableMediaOnDesktop` | on |
   | Connected servers | `ShowMountedServersOnDesktop` | off |

   Fushi's Settings ▸ General draws these four with these defaults
   (`desktop_hard_disks` … `desktop_servers` in `src/settings.rs`).
3. No Trash: it lives in the Dock (unverified as an Apple statement; true on
   every Mac).
4. `CreateDesktop = false` removes the icons and the desktop takes no clicks
   or drops (third-party; no UI). Desktop & Dock › Show Items › On Desktop
   (`com.apple.WindowManager StandardHideDesktopIcons`) hides the icons
   ([Apple mchlp1119](https://support.apple.com/guide/mac-help/mchlp1119)).

## 2. Layout

1. Items fill from the top-right corner, down each column, then the next
   column to the left. Volumes take the first cells (community reports; no
   Apple page).
2. View Options for the desktop (⌘J) hold icon size, grid spacing, text
   size, label position, Show item info, Show icon preview and Sort By
   ([Apple mh35951](https://support.apple.com/guide/mac-help/mh35951/mac)).
   Values stored in `com.apple.finder DesktopViewSettings.IconViewSettings`
   [local]: `iconSize 64`, `gridSpacing 54`, `textSize 12`, `labelOnBottom 1`,
   `showIconPreview 1`, `showItemInfo 0`; Finder's built-in window defaults
   are 64/54/12 too. The panel has no background section on the desktop.
3. Sort By: None, Snap to Grid, then the sort keys. Clean Up and Clean Up By
   exist only while Sort By is None and Stacks are off
   ([Apple mchlp2209](https://support.apple.com/guide/mac-help/mchlp2209/mac)).
4. Use Stacks (⌃⌘0) and Group Stacks By (Kind, the four dates, Tags)
   ([Apple mh35846](https://support.apple.com/en-au/guide/mac-help/mh35846)).
5. Positions: files in `~/Desktop/.DS_Store` `Iloc` records, the icon centre
   in points from the top-left
   ([DSStoreFormat](https://metacpan.org/dist/Mac-Finder-DSStore/view/DSStoreFormat.pod));
   volumes in `com.apple.finder FXDesktopVolumePositions`, anchored to the
   top-right of a `ScreenID` (x −66, y 70/182/294 at 64/54/12: a 112 pt row
   pitch) [local, reading inferred]. After a resolution or display change an
   icon that would fall off screen moves to the nearest free cell (community
   reports).

## 3. Interaction

From [Apple 102650](https://support.apple.com/en-us/102650) unless marked:
double-click or ⌘O opens; Space is Quick Look; ⌘A selects all; ⇧⌘N New
Folder, ⌃⌘N New Folder with Selection, ⌘I Get Info, ⌘D Duplicate, ⌃⌘A Make
Alias, ⌘⌫ Move to Trash, ⌘J View Options; ⌥-drag copies, ⌥⌘-drag makes an
alias. Rubber band, arrows, type-select and Return to rename are Finder's icon
view rules (unverified on the desktop, standard since 10.0). The context menus
on an item and on empty desktop are captured on screen before they are built
(§7).

## 4. Window interplay

1. Finder's icon window sits at `kCGDesktopIconWindowLevel` (−2147483603),
   20 levels above the wallpaper (`kCGDesktopWindowLevel`, −2147483623), one
   per display, covering the whole display [local; levels:
   [CGWindowLevelKey](https://developer.apple.com/documentation/coregraphics/cgwindowlevelkey)].
   It is stationary: it stays on every Space and does not move when Spaces
   slide ([NSWindow.CollectionBehavior.stationary](https://developer.apple.com/documentation/appkit/nswindow/collectionbehavior-swift.struct/stationary)).
2. A click on the desktop makes Finder active: the menu bar shows Finder's
   menus, and its commands act on the desktop (every Apple procedure starts
   «click the desktop, then choose View ›», [mh35951](https://support.apple.com/guide/mac-help/mh35951/mac)).
3. Show Desktop (⌘ Mission Control, fn H, fn F11, a hot corner, a spread
   gesture) moves every window aside and gives the desktop the focus
   ([102650](https://support.apple.com/en-us/102650), [mchlp1119](https://support.apple.com/guide/mac-help/mchlp1119)).
   macOS 27's «Show Desktop: Always on Wallpaper Click / Only in Stage Manager
   on Click» (`EnableStandardClickToShowDesktop`, default Always) does the same
   on a click on bare wallpaper (mchlp1119).

## 5. How Linux desktops do it

| Project | Surface | Layer | Keyboard | Per output | Wallpaper | Show Desktop |
|---|---|---|---|---|---|---|
| Nautilus ≤ 3.26 | X11 `_NET_WM_WINDOW_TYPE_DESKTOP` | — | yes | one window | same window | WM |
| DING (GNOME) | GTK window kept below by a Shell extension | — | yes | one per monitor | Shell | Shell |
| Plasma 6 | layer-shell, namespace `desktop` | Background | on demand | yes | same surface | KWin hides windows, focuses desktop |
| xfdesktop 4.20 | layer-shell | icons Bottom, wallpaper Background | on demand | yes | own surface | none |
| COSMIC (`cosmic-files-applet`) | layer-shell | Bottom | on demand | yes | own client | none |
| pcmanfm-qt `--desktop` | layer-shell | Background | on demand | yes | same surface | none |

Sources: [nautilus#158](https://gitlab.gnome.org/GNOME/nautilus/issues/158)
(the desktop left Nautilus because an app was doing the compositor's job);
[DING](https://gitlab.com/rastersoft/desktop-icons-ng) (positions in
`metadata::nautilus-icon-position`);
[plasma-workspace desktopview.cpp](https://invent.kde.org/plasma/plasma-workspace/-/blob/master/shell/desktopview.cpp),
[KWin workspace.cpp](https://invent.kde.org/plasma/kwin/-/blob/master/src/workspace.cpp)
(`setShowingDesktop`), [Plasma positioner.cpp](https://invent.kde.org/plasma/plasma-desktop/-/blob/master/containments/desktop/plugins/folder/positioner.cpp)
(positions per screen resolution);
[xfdesktop-icon-view-holder.c](https://gitlab.xfce.org/xfce/xfdesktop/-/blob/master/src/xfdesktop-icon-view-holder.c);
[cosmic-files app.rs](https://github.com/pop-os/cosmic-files/blob/master/src/app.rs),
[cosmic-comp focus/order.rs](https://github.com/pop-os/cosmic-comp/blob/master/src/shell/focus/order.rs);
[pcmanfm-qt desktopwindow.cpp](https://github.com/lxqt/pcmanfm-qt/blob/master/pcmanfm/desktopwindow.cpp).
Protocol: [wlr-layer-shell](https://wayland.app/protocols/wlr-layer-shell-unstable-v1)
(Bottom sits above Background and below windows; `on_demand` keyboard needs
v4; a layer surface stays on its output). No Wayland protocol covers Show
Desktop; the `ext-layer-shell` draft ([MR !28](https://gitlab.freedesktop.org/wayland/wayland-protocols/-/merge_requests/28))
is not merged.

## 6. Decisions

1. **Surface: wlr-layer-shell, layer Bottom**, namespace `desktop`, anchored
   to all four edges, exclusive zone −1 with a top margin of
   `ctdesign::MENUBAR_HEIGHT` (it reaches under the Dock, as Finder's desktop
   window covers the screen, and stops at the menu bar), keyboard
   `on_demand`, one surface per output.
   `malaysia-wallpaper` stays alone on Background. Why: xfdesktop and COSMIC
   do exactly this, it needs no new protocol, and it works on sway, niri and
   labwc too. A private `limitless` role would buy nothing today; the one
   private request later is «click on bare wallpaper» (§8 step 5).
2. **Process: the running Fushi.** The desktop is a scene of the
   `--gapplication-service` process, as Finder's desktop is Finder's: one
   process, one menu, one clipboard and drag source. Malaysia starts the
   service at session start through D-Bus activation of `org.malaysia.Fushi`.
3. **Menu bar:** the desktop surface exports its own menu, as a window does
   (`org_kde_kwin_appmenu` on the layer surface); the compositor treats the
   focused desktop like a focused toplevel for the menu address. Its commands
   act on `~/Desktop` (New Folder makes it there; View › Clean Up cleans the
   desktop). With nothing focused the menu bar already falls back to Fushi's
   windowless menu (`malaysia-shell/src/menubar/focus.rs`).
4. **BK:** a window level, AppKit's `NSWindow.Level.desktopIcon`, named
   `WindowLevel::DesktopIcon` by the glossary rule
   (`WindowOptions::level`). On Linux it makes a layer surface with sctk 0.20's
   `wlr_layer` (already in BK's tree: no new dependency), one per `wl_output`,
   which keeps a service alive like a main window, parents popups through
   `get_popup`, and takes drags. On macOS BK sets the NSWindow level, but Fushi
   never opens the desktop there.
5. **macOS: hidden.** Finder owns the real desktop; Fushi only runs on top of
   it. `src/platform` answers `OWNS_DESKTOP = false` on macOS, `true` on
   Linux, so no `cfg` leaves `src/platform/mod.rs`.
6. **Layout in Fushi, not BK:** the desktop is Fushi's icon view
   (`views::icon_view`, `CollectionView::free_positions`) in a free
   arrangement. Fushi stores a desktop cell as (columns from the right, row)
   and turns it into BK's grid cells for the surface's width, so icons stay
   anchored top-right across sizes; new items take the next free cell in
   Finder's order (down, then leftward). Positions per output name, as
   Plasma's per-resolution sets.
7. **Look:** white names with a shadow, the icon's backing and the accent
   pill as Finder's; BK's `CollectionViewStyle` gains the label shadow, its
   values as ctdesign tokens once measured (§7).

## 7. Measurements on the Mac

Accessibility only, no Finder setting changed (lab rules). To capture, with
`screencapture` and `sips -m` to sRGB, into
`fushi-lab/scratch/desktop/`:

1. The desktop's two context menus, read as AX menus (`AXShowMenu` on the
   desktop's AX group and on one item, then Escape).
2. A selected item's look, focused and unfocused: backing inset and radius,
   pill padding and radius, label shadow, grey of an inactive selection. A
   selection is not a setting; selecting one item by AX and clearing it after
   is the one state touched.
3. The first cell's offset under the menu bar and the column pitch at 64/54/12.
4. Show Desktop's slivers and Mission Control with desktop icons: needs the
   keyboard shortcut posted, which the lab rules forbid; the owner runs it
   once, or it stays unverified.

Measured on 2026-12-11 (AX frames, and `screencapture -l` of Finder's desktop
window, which keeps its alpha): icons 64 pt at 34 pt from the right edge, the
first 8 pt under the menu bar, rows 112 pt apart; an inactive selection is a
72 × 72 backing (black α 0.30, a 2 pt #979797 α 0.51 rim, radius ≈ 6) and a
#d0d0d0 pill per name line (16 pt tall, radius ≈ 3) with #666666 text 2 pt
below it; unselected names are white over a black shadow (≈ 1 pt down,
≈ 3 pt blur). Item 1 (the context menus) and the active selection did not
open over AX: `AXShowMenu` on the desktop group fails while Finder is not
frontmost. They wait for one right click by the owner.

## 8. Plan

Status: steps 1–3 landed (BK `75439a8`, Fushi `325ae05`, and Malaysia) and were checked together in the box: the grid, white names, focused
and unfocused selection, both context menus, double-click opening a window,
drag desktop → window and window → desktop, moving an icon (kept, anchored
right), a click on the desktop taking focus and Fushi's menu, and ⇧⌘N making a
folder there. Step 4 holds the shadow as fitted constants (`views.rs`); the
menus' exact order waits on §7 item 1.

Each step: built and checked (`./dev.sh check` in BK; build, clippy, fmt on
the HEAD export and tests in Fushi; Malaysia's checks in the `vm.sh` box with
its own sway, `dbus-run-session`, `TMPDIR` and `MALAYSIA_CONFIG_DIR`, the VM
stopped after); committed per repo rules; pushed after the owner's yes.

1. **BK: `WindowLevel::DesktopIcon`.** Layer surface per output on Linux
   (configure, scale, close, output add and remove), service keep-alive,
   popups and context menus, drag source and target, the appmenu export on
   the layer surface; NSWindow level on macOS; `label_shadow` on
   `CollectionViewStyle`; glossary row, chapter, recipe.
2. **Fushi: the desktop scene** (`src/desktop.rs`): `~/Desktop` through the
   existing folder model and inotify watch, plus volumes per the four
   settings, made live in General; top-right anchored positions; the icon
   view, rename, Quick Look, drag and drop, keyboard, Get Info; desktop
   context menus and the menu bar's commands on the desktop; View Options for
   the desktop; Settings › Advanced «Keep folders on top: On Desktop» made
   live; `OWNS_DESKTOP` gate. Tests for the position mapping.
3. **Malaysia: host it.** Trust `fushi` on Bottom (`layers.rs`
   `new_layer_surface`, `commit_layer`); draw Bottom between the wallpaper
   and the windows, still during a Space slide and under full-screen Spaces;
   hit-test it after windows (`input.rs` `surface_under`); click focus for
   `on_demand`; `clear_focus` falls back to it; menu address for it
   (`handlers.rs` `focus_changed`), `menu_closed_on_bar` skips it; start the
   Fushi service at session start; `dev.sh`/`flake.nix` put `fushi` in the
   compositor's bin dir for the sibling check.
4. **Measured look (after §7):** ctdesign tokens for the label shadow and
   desktop selection; the context menus as captured.
5. **Show Desktop and click-to-reveal:** a compositor mode that moves windows
   aside to slivers and focuses the desktop, toggled by a shortcut and, per
   `EnableStandardClickToShowDesktop`'s Linux setting, by a click on bare
   desktop (one request on `limitless_focus_surface_v1` tells the compositor
   the click hit no item).
6. **Stacks:** Use Stacks and Group Stacks By in Fushi's desktop.

Left out: desktop widgets (WindowManager owns them, not Finder), iCloud
Desktop, Import from iPhone, and Stage Manager's own hide setting.
