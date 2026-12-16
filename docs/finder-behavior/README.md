# Finder behavior reference

## Goal

These files record how Finder behaves on one Mac: the views, the context menus, the item flows, the animations and the auxiliary windows. Engineers rebuild Fushi 1:1 from them. The window anatomy is in [finder-window.md](../finder-window.md) and the menu bar in [finder-menus.md](../finder-menus.md); these files do not repeat them.

## Reader and scope

The reader is an engineer who builds Fushi's views, file operations or window chrome. This file lists the documents and describes the measuring method they share.

| Document | Covers |
|---|---|
| [icon-view.md](icon-view.md) | Grid, tile, labels, selection, groups, icon and text size, keyboard |
| [list-view.md](list-view.md) | Columns, header and sorting, rows, stripes, date, size and kind formats, disclosure |
| [column-view.md](column-view.md) | Column chain, rows, resize grip, selection, preview column |
| [gallery-view.md](gallery-view.md) | Large preview, thumbnail strip, preview pane, Quick Actions |
| [preview-pane.md](preview-pane.md) | View ▸ Show Preview: layout, text styles, folder size, dates, tags, selections |
| [context-menus.md](context-menus.md) | Menus on empty space, files, folders, apps, several items, sidebar and path bar |
| [item-flows.md](item-flows.md) | New Folder, Duplicate, Make Alias, inline rename, invalid names, trash, Undo titles, drag modifiers |
| [animations.md](animations.md) | Transitions and the toolbar in a narrow window |
| [micro-animations.md](micro-animations.md) | Frame-by-frame motion of the search field, toolbar buttons, menus, overflow button, sidebar, selection, active look and bars |
| [feature-catalogue.md](feature-catalogue.md) | Every Finder function, hidden ones included: trigger, source, Linux mapping and Fushi's status |
| [get-info.md](get-info.md) | Info window, Inspector and summary window |
| [folder-customization.md](folder-customization.md) | Customize Folder popover, tag tints, folder symbols and emoji, custom icons, their storage and Linux equivalents |
| [quick-look.md](quick-look.md) | Quick Look panel |
| [toolbar-buttons.md](toolbar-buttons.md) | What each toolbar button opens and does: history menus, Share, Edit Tags, Action by selection, Search, palette items |
| [status-bar.md](status-bar.md) | Status bar text formats and the icon-size slider |
| [settings.md](settings.md) | Settings window: chrome, size per tab, layout of each tab, tab-switch animation |
| [view-options.md](view-options.md) | View Options panel (⌘J): window, controls of each view and their frames |
| [content-under-pane.md](content-under-pane.md) | Content that shows through the preview pane, blurred and tinted |
| [first-launch.md](first-launch.md) | Finder's first window for a new user and Fushi's defaults |
| [search.md](search.md) | Search criteria rows and suggestions |

## Inputs and outputs

- Inputs: the running Finder (Accessibility), window captures, Finder's resources under `/System/Library/CoreServices/Finder.app/Contents/Resources`, `defaults read com.apple.finder` (read only) and Apple's [Mac User Guide](https://support.apple.com/guide/mac-help/).
- Outputs: the documents above and the screenshots in [docs/reference/finder-behavior/](../reference/finder-behavior/).

## System

macOS 27.2.1 (build 26B131), language es-419, region es_MX, Dark appearance, default accent color, one 2560 × 1440 display at 1x (1 pt = 1 px in a capture). Light appearance was not measured.

## Method

1. **Lab folders.** [probe/populate.sh](probe/populate.sh) fills a throwaway folder with sample items: four folders, text, RTF, Markdown, PDF, PNG, JPEG, zip, binary files of 0 B to 12 MB, a long name with spaces, a long name without spaces, a minimal app bundle, and modification dates of today, yesterday, two days ago, 2025 and 2023. `$FX` in the documents is that scratch directory. Every create, rename or trash experiment ran on lab items only.
2. **Accessibility probe.** [probe/ax.swift](probe/ax.swift) (`swiftc -O ax.swift -o ax`) reads Finder's AX tree, frames, menus and attributes, and sends AX actions (`AXPress`, `AXOpen`, `AXShowMenu`, `AXCancel`, `AXRaise`). It posts no mouse or keyboard events. Run it with no arguments for its commands. Each call holds a lock on `$FX/finder.lock`, because several measuring agents shared one Finder.
3. **Captures.** `ax shot W file.png` runs `screencapture -x -o -l <window id>` (no shadow). Pixel values come from small Python PNG readers. Some captures are cropped to the content column so the user's sidebar folders do not show.
4. **Strings.** `plutil -p` on `es_419.lproj/*.strings` and `en.lproj/LocalizableMerged.strings`, `strings -a` on `Base.lproj/*.nib` for English nib text, and AppKit and framework `.loctable` files. Keys are cited as `file key`, for example `LocalizableMerged.strings N2`.
5. **Animations.** A ScreenCaptureKit frame recorder, built from BarrierKit's `scripts/macos-probes/anim/cap.swift` with its event-posting code removed, captures a screen region while an AX action runs. See [animations.md](animations.md); [micro-animations.md](micro-animations.md) uses its RGB successor [probe/cap2.swift](probe/cap2.swift) with the analyzer and fitter in [probe/](probe/).

Helper tools named `$FX/tools/<name>/…` in the steps were throwaway scripts; each step says what they did.

## AX facts that shape the method

- Finder implements `AXShowMenu` on an icon as a secondary click at the element's center. When the center is covered (by the path bar, for example), the covering element's menu opens. Big containers get the click near their top-left corner.
- Menus read while closed report stale titles and enabled states. Open the menu with `AXPress`, read it, then send `AXCancel`.
- Menu bar commands stay disabled unless Finder is the active app.
- Icon view and gallery view have no settable AX selection. Finder AppleScript `set selection` works, and so does `AXSelectedRows` in list view.
- Finder AppleScript `set icon size`, `set text size` and `set arrangement` on a window's icon view options return the new value but do not change the live view. The View Options panel's AX controls do.
- The View Options panel, the Inspector and Quick Look are single shared windows. They follow Finder's main or key browser window.

## What could not be measured

Anything that needs the pointer or the keyboard: hover, clicks, drags, rubber-band selection, typed keys, Return and Escape in editors. Each document marks those facts **(not measured)** and cites an Apple page where one exists.
