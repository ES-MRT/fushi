# Baseline performance

## Goal

This file records how fast Fushi lists a folder of 10,000 and 100,000 items, and how much memory it takes. Later changes compare against these numbers with the same method.

## Reader

The reader is an engineer who changes listing, the views or file operations and needs a before and after.

## Method and numbers

A debug build (`cargo build`) in the `malaysia-dev` VM: aarch64, 8 GB, software GL (`LIBGL_ALWAYS_SOFTWARE=1`), the
Malaysia compositor at 1280×720. Each folder holds empty files `archivo 000000.txt`…; each run is a Fushi of its own
(`dbus-run-session`, its own `TMPDIR` and settings) opened on the folder in one view; the last column opens it as
the new-window folder for 10,000 items, without a launch argument, which the desktop window could otherwise take
and list itself. «Rows painted» is the last
`wl_surface.attach` before the window settles, checked against a screenshot; memory is `VmRSS` at the end.

| Folder | View | Before the fixes (`b7b6d3d`) | Audit fixes (`65420f1`) | Staged listing | Shared items, rows on screen | Tiles on screen (`b921894`) |
|---|---|---|---|---|---|---|
| 10,000 | Icons | 4.4 s, 238 MB | 0.8 s, 230 MB | 0.8 s, 249 MB | 0.9 s, 237 MB | 0.4 s, 236 MB |
| 10,000 | List | 44.7 s, 259 MB | 8.0 s, 240 MB | 0.9 s, 246 MB | 0.9 s, 228 MB | 0.3 s, 245 MB |
| 100,000 | Icons | 2.4 s, 601 MB | 2.3 s, 581 MB | 1.3 s, 755 MB | 1.3 s, 560 MB | 0.65 s, 370 MB |
| 100,000 | List | rows never painted in 120 s, 369 MB | 85 s, 556 MB | 1.7 s, 885 MB | 1.2 s, 423 MB | 0.7 s, 385 MB |

In the last column the 10,000-item times are the first frame: the desktop window's own frames follow the folder's.
The 100,000-item runs keep the launch argument, as the columns before; without it they hold 340 MB (icons) and
375 MB (list).

The list view was slow because it worked out the Kind of every row on the UI thread, matching each name against
every MIME glob. The staged listing paints the sorted names first, then fills size, date and Kind on four pool
threads. The MIME globs are looked up by extension.

heaptrack put the staged listing's peak heap at 562 MB for the 100,000-item list: every stage and every memo of the
window held a copy of each item, the list view built ten strings per row and copied them for the table, built an
icon for every row, and its drag and drop closures copied every path. An item is shared (`folder::Item` holds an
`Arc`), so a stage or a sorted copy costs a pointer per item; the table keeps only the names and asks a cell's text,
icon and Kind for the rows it draws (BarrierKit's `Table::value` and `Table::icons`); the closures share the
window's items. The peak heap is 242 MB. The tags, one `getxattr` each, and a search result's Kind are read only
for the rows on screen and a screen above and below (`live::use_shown_details`), unless the view sorts or groups by
them or shows columns.

The icon view then peaked at 279 MB of heap for 100,000 items, about 200 MB of it one icon, element and name copy
per item built on every render. A tile now keeps only its name: BarrierKit's `CollectionView` asks the icon, the tag
dots and the item info for the tiles it mounts (`CollectionView::icons`, `tag_dots`, `item_info`), so the icon view
holds less than the list view.
