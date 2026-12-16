# Split View

## Goal and scope

Split View shows two folders side by side in one window, with one sidebar, as
Dolphin's split view does. Finder has no such view. It is a Linux extra: off
by default, and with it off the window and its menus are exactly Finder's.

This document covers what the view does, where its state lives and how the
window keeps the two panes. It does not cover tabs, which hold one window each
and are untouched, or remote folders, which the panes list once Fushi lists
them.

## Reader

An engineer who changes `src/window.rs` or `src/split.rs`, or who adds a menu
command that must act on the right pane.

## Inputs and outputs

- **Input:** Settings ▸ View ▸ Linux Extras ▸ «Enable Split View», the
  `split_view` preference. Off by default.
- **Input:** Settings ▸ View ▸ Linux Extras ▸ «Use a different view in each
  pane» with its Left pane and Right pane pop-ups (`split_pane_views`,
  `split_left_view`, `split_right_view`). Off by default.
- **Input:** View ▸ Show Split View (F3) and the View ▸ Pane submenu. Both
  exist only while the setting is on (BarrierKit's `use_menu_hidden`).
- **Output:** two panes under the toolbar, each with its own folder, history,
  selection, path bar and status bar. F3 splits only the window in front: a
  new window opens unsplit, and the desktop and the panels never split. App
  storage (`split`) keeps the divider's place and the right pane's folder.
  The toolbar runs unbroken over both panes; the divider starts below it.

## How the window keeps two panes

1. The window holds one live set of state: history, selection, view, listing,
   file operations. That set is the **active** pane. Every menu command, the
   toolbar, the keys, Quick Look, the inspector and the preview pane act on
   it, as they do without a split.
2. The other pane keeps only its history, selection and listing
   (`other_history`, `other_selection`, `other_items` in `window.rs`). It
   lists its folder with the look that folder was left in
   (`folder_views_v2`), or with `Preferences::default_view` when the folder
   has none: Settings ▸ View's `view_defaults`, in the pane's own mode while
   each pane has one. A folder's own view wins in either pane (the owner's
   decision); the active pane's folder follows the same rule.
3. When the other pane becomes active (a click in it, Control-1 or
   Control-2), the two trade places: the live state takes the other pane's
   folder and history, and the other pane takes the live one's. Each keeps its
   selection, by path. `split::Focus` decides when a trade happens.
4. Hiding the split while the right pane is active trades first, so the left
   pane drives the title again (`split::Focus::toggled`). The right pane keeps its
   folder for the next time.
5. The active pane has an accent line under the toolbar, and the title's
   subtitle names it ("left pane", "right pane"). The other pane dims
   its path and status bars and draws its selection gray, as a view without
   the focus does.

## Commands

| Command | Shortcut | What it does |
|---|---|---|
| View ▸ Show / Hide Split View | F3 | Shows or hides the right pane |
| Pane ▸ Copy to Other Pane | ⌃⇧C | Copies the selection into the other pane's folder, as Paste does |
| Pane ▸ Move to Other Pane | ⌃⇧M | Moves it there, as Move Item Here does |
| Pane ▸ Open in Other Pane | | Opens the selected folder in the other pane |
| Pane ▸ Focus Left Pane / Right Pane | ⌃1 / ⌃2 | Makes that pane active |
| Pane ▸ Sync Other Pane | ⌃⇧S | Shows the active pane's folder in the other pane |

⌃ is the kit's Super modifier on Linux, the key the Mac calls Control
(`src/menus.rs`). Control-1 to Control-4 on Linux are Finder's ⌘1–⌘4 view
modes, so the pane keys cannot take them. Dragging items onto the other pane
moves or copies them as a drop on any folder does.

## Limits

- The divider drags between 20 % and 80 % (`split::clamped`); a double click
  centres it, and it takes the accent while the pointer is over it or drags
  it (BarrierKit's `SplitPanes`).
- A click in the pane that is not active only activates it; the next click
  acts.
- The pane that is not active lists local folders only. Recents or a tag
  there shows nothing until that pane becomes active.
- The icon grid of a free arrangement measures the whole detail area, not one
  pane.

## Verify

1. With the setting off, compare a capture of the window before and after a
   change: they must be identical, and the View menu must match
   `docs/finder-menus.md` §4.
2. With the setting on, check F3, Control-1 and Control-2, Copy to Other Pane
   with Undo, and hiding the split while the right pane is active.
