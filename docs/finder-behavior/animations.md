# Finder narrow toolbar and window animations

## Goal

This file records two things about one Finder browser window, with measured numbers: how the toolbar, title and search field adapt as the window narrows, and which window changes animate, for how long and with what motion. An engineer uses it to rebuild both 1:1 in Fushi.

## Reader and scope

The reader is an engineer who rebuilds the Finder window in Fushi. The scope is the toolbar between the widest and the narrowest window, the minimum window size, and the transitions of the content, sidebar, path bar and toolbar. The window anatomy at rest is in `finder-window.md`. The menu bar is in `finder-menus.md`.

## Inputs and outputs

- Inputs: one Finder window on the lab folder `fx-anim` (Accessibility tree, window screenshots, ScreenCaptureKit frames), Finder's `LocalizableMerged.strings`, AppKit's `Accessibility.loctable`, `Common.loctable` and `Toolbar.loctable`.
- Outputs: this file and ten screenshots in `docs/reference/finder-behavior/animations-*.png`.

## System

macOS 27.2.1 (26B131), es-419, Dark, 2560 × 1440 at 1x and **180 Hz** (`system_profiler SPDisplaysDataType`: "UI Looks like: 2560 x 1440 @ 180.00Hz").

## How it was measured

Shared method, probe tool and lab folder: [README.md](README.md#method).

No mouse or keyboard event was posted; every trigger is an Accessibility action, a file-system change or an `ax resize`.

1. Open the window: `open "$FX/lab/fx-anim"`, then `ax move fx-anim 1450 150` (later `900 150`) and `ax resize fx-anim 1100 600`. The window has CG id 1564. While it is main, Finder's View Options panel takes the title "fx-anim", so every later call goes through `$FX/tools/anim/axw`, which picks the window by `wid=1564` from `ax wins`.
2. Toolbar per width: `$FX/tools/anim/tbq.sh W` runs `axw resize W 600; sleep 0.5; axw tree @AXToolbar 2; axw tree "" 1` and prints each item's x, width and description, plus the title frame. Widths: 1600 to 538 in steps of 100, then 1 pt steps around each change. `tb.sh W 600 tag` adds `axw shot` (window screenshot without shadow).
3. Minimum size: `axw resize 100 600`, `axw resize 538 100`, then read the size back with `ax wins`.
4. Overflow menu: `AXMENU_ACTION=AXPress AXMENU_ALL=1 AXMENU_FRAMES=1 axa menu <index> '@AXPopUpButton=más elementos de la barra de herramientas'`. `axa` is a copy of `ax.swift` whose `menu` command sends `AXPress` instead of `AXShowMenu`; it also cancels the menu. I checked with `screencapture -R` that no menu stayed open.
5. Sidebar hidden: `ax menubar "Visualización>Ocultar barra lateral" <index>`, the scan of step 2 again, then `ax menubar "Visualización>Mostrar barra lateral" <index>`.
6. Long title: `mkdir "$FX/lab/fx-anim/Carpeta con un nombre de título muy largo para probar el truncado"`, `axw act "@AXImage=<that name>" AXOpen`, then step 2 with the sidebar hidden.
7. Frame capture: `$FX/tools/anim/cap.swift` is BarrierKit's `anim/cap.swift` with every CGEvent key and mouse function removed. It keeps only `sh:CMD` (run and wait) and `s:MS` (sleep). It captures my window alone with `SCContentFilter(desktopIndependentWindow:)`, so windows on top do not matter. It asks for 240 fps and stores, per frame, the presentation time and an 8-bit luma image. Call form: `capr NAME x y w h secs action…` (window points). Example: `capr new2 222 52 878 500 3.5 "sh:touch '$FX/lab/fx-anim/cb-nuevo.txt'" s:3000`.
8. Analysis: `an.py NAME` prints, per frame, the pixels that differ by more than 16 gray levels from the first frame and from the last frame. `ROI=x,y,w,h` limits it to one control. A change is "instant" when one frame goes from the old picture to the new one and the next frames equal the last. `shift.py` finds the vertical shift of a band of rows per frame. `edge.py` tracks the lowest bright row of a sliding block. `where.py` gives the bounding box of a change.
9. Triggers (all through `axw` or `axaw`, its twin for `axa`):
   - view: `act '@AXRadioButton=visualización como lista' AXPress`, and back to icons;
   - back and forward: `act @AXButton=atrás AXPress`, `act @AXButton=adelante AXPress`;
   - open: `act @AXImage=Fotos AXOpen`;
   - sidebar row: `select Aplicaciones` (sets `AXSelectedRows` on my sidebar), then Back;
   - sidebar section: `act <Tags header row> AXShowAlternateUI`, `act <its AXDisclosureTriangle> AXPress` twice (expand, collapse), `act <row> AXShowDefaultUI`;
   - icon selection: `axaw isel carta.rtf`, `isel comprimido.zip`, `isel` (sets the IconView's `AXSelectedChildren`; the shared `ax select` finds no item because the items sit inside a section list);
   - new and removed item: `touch` and `rm` of a lab file in icon view (arranged by "Ninguno" and by "Nombre") and in list view;
   - toolbar: `axw resize 820 600` → `700 600` and back, `1160 600` → `1200 600`, and the Group button through `axa menu` with `AXPress`.
10. Restore: icon view, «Ordenar por» (Sort By) back to «Ninguno» (None), sidebar shown (`defaults read com.apple.finder ShowSidebar` = 1 before and after), Tags section collapsed (`AXDisclosing` = 0 as before), test folder removed, window closed with `axw act @AXCloseButton AXPress`.

## Minimum window size

| Sidebar | Minimum (W × H) | Content column at minimum | Source |
|---|---|---|---|
| Shown, 222 pt wide | 538 × 280 pt | 316 pt wide | `ax wins` after `resize 100 600` and `resize 538 100` |
| Hidden | 316 × 280 pt | 316 pt wide | `ax wins` after `resize 200 100` |

- The sidebar never collapses on its own. At 538 pt the splitter value is still 221 and the sidebar keeps its 222 pt (AX dump). The window simply stops shrinking at sidebar width + 316 pt.
- At 538 × 280 the content scroll area is 316 × 200 and the path bar starts at y=251. The path bar shows every segment as an icon only, except the last one, which keeps its name ([animations-window-minimum.png](../reference/finder-behavior/animations-window-minimum.png)).

## Toolbar as the window narrows

### Width bands with the sidebar shown (222 pt)

Window widths are AX sizes. The toolbar is the full window width. Items start after the sidebar: Back/Forward at x=229.

| Window width | View control | Search | In the overflow menu | Title (AX x, width) |
|---|---|---|---|---|
| ≥ 1170 | segmented, 4 segments, 162 pt | text field, 162 → 327 pt | — | x=307, 292 → grows |
| 1006 – 1168 | segmented, 162 pt | 38 × 38 button | — | x=307, 252 – 414 |
| 800 – 1004 | pop-up, 47 pt | button | — | x=307, 161 – 365 |
| 795 – 799 | pop-up | button | unstable: Keka and Action drop out of AX, the screenshot at 796 shows them | 160 – 162 |
| 785 – 794 | pop-up | button | Keka | x=307, 160 |
| 750 – 784 | pop-up | button | + Action | 160 |
| 703 – 749 | pop-up | button | + Edit Tags | 160 |
| 660 – 702 | pop-up | button | + Share | 160 |
| 609 – 659 | pop-up | button | + Group | 160 |
| 560 – 608 | — | button | + View | 160 |
| 538 – 558 | — | button | + Back/Forward | **x=226**, 160 |

Source: `tbq.sh` scans; screenshot [animations-toolbar-narrowing.png](../reference/finder-behavior/animations-toolbar-narrowing.png) (widths 1100, 1000, 900, 800, 700, 650, 600, 550, 538 from top to bottom). The view control switch is not hysteretic: 1004 gives the pop-up and 1006 the segmented control, shrinking and growing.

### Width bands with the sidebar hidden

Back/Forward moves to x=95 and the title to x=173.

| Window width | State |
|---|---|
| ≥ 992 | search is a text field (162 pt at 992, 327 pt from about 1300) |
| 828 – 990 | segmented view control, search button |
| ≤ 826 | view pop-up |
| ≤ 664 | items start to overflow, same order as above (Keka first). 665 is the last width with every item; 664 shows the same unstable state as 795–799 with the sidebar |
| 450 | View is in the menu, Back/Forward still visible |
| ≤ 400 | Back/Forward is in the overflow menu; the title moves to x=92 (the exact width between 401 and 449 was not pinned) |
| 316 (minimum) | only the overflow button and Search remain; the title shrinks to 132 pt |

Source: `tbq.sh` scans; [animations-toolbar-long-title.png](../reference/finder-behavior/animations-toolbar-long-title.png) (widths 1000, 900, 800, 700, 600, 500, 400, 316). Hiding the sidebar shifts the overflow thresholds by 135 pt and the segmented and search thresholds by 178 pt.

### Rules the bands follow

1. Items leave from the right end, one at a time, in this order: Keka, Action, Edit Tags, Share, Group, View, Back/Forward. Search never leaves.
2. An item overflows when the title would drop below **160 pt**. Once every item is in the menu, the title may shrink further (132 pt at the 316 pt minimum).
3. The overflow button sits just left of Search. The free space opens between the last visible item and the overflow button, not at the right edge.
4. When Back/Forward overflows, the title moves left into its place.
5. The members of the shared Share/Edit Tags/Action capsule change AX width when they become the capsule's last member: Action 37 → 41, Edit Tags 38 → 44, Share 36 → 40.
6. The expanded search field takes about 75 % of each extra point and the title 25 %, until the field reaches 327 pt. After that the title takes everything (`tbq.sh` at 1170, 1200, 1300, 1400).

### Overflow button

| Property | Value | Source |
|---|---|---|
| Role | `AXPopUpButton`, actions `AXShowMenu`, `AXPress` | AX attrs |
| Description | «más elementos de la barra de herramientas» (more toolbar items) | AX; AppKit `Accessibility.loctable` key "more toolbar items" |
| Frame | 38 × 38 at y=7, 2–6 pt left of the Search button | AX dumps at 538–700 |
| Glyph | "»" in a glass circle, same capsule size as Search | screenshots |

Apple calls it the More Toolbar Items button and says it appears when the window is too small for all items: https://support.apple.com/guide/mac-help/customize-the-finder-toolbar-on-mac-mchlp3011/mac.

`AXPress` opens the menu. `AXShowMenu` (Finder treats it as a right click) does not: it showed a menu with only the Continuity Camera items «Tomar foto» (Take Photo), «Escanear documentos» (Scan Documents) and «Agregar dibujo» (Add Sketch).

### Overflow menu

Rows are 24 pt tall. The first row's top is at screen y=168 while the button spans y=157–195, so the menu opens over the button, not below it (`AXMENU_FRAMES=1`). It lists only the overflowed items, in toolbar order.

| Toolbar item | Menu row (es-419 → English) | Submenu | Source |
|---|---|---|---|
| Back/Forward | «Atrás/Adelante» (Back/Forward) | none; disabled when both segments are | `LocalizableMerged.strings` TL9 |
| View | «Visualización» (View) | «Como íconos», «Como lista», «Como columnas», «Como galería» (as Icons, as List, as Columns, as Gallery) | TL8, TL41–TL44 |
| Group | «Agrupar por» (Group By) | the Group menu (`finder-window.md`) | N148 |
| Share | «Compartir» (Share) | none; disabled without a selection | TL32 |
| Edit Tags | «Editar etiquetas» (Edit Tags) | none; disabled without a selection | TL33 |
| Action | «Acción» (Action) | the Action menu (`finder-window.md`) | TL26 |
| Keka | «Keka» | Keka's items. **Third-party, not stock Finder.** | AX |

At 700 pt the menu held exactly Share, Edit Tags, Action and Keka. The submenus are not validated until opened: their check marks and "2 elementos" (2 items) titles came from another window.

### Title

- The title is drawn left-aligned from its AX x and truncated at the tail with "…": «Carpeta con un nombre de título m…» at 900 pt, «Carpeta con un no…» at 600 pt, «Carpeta con u…» at 316 pt ([animations-toolbar-long-title.png](../reference/finder-behavior/animations-toolbar-long-title.png)).
- It never centers and never wraps. It only moves when Back/Forward overflows.

### Search

- Collapsed: an `AXGroup` 40–44 pt wide holding an `AXButton` with subrole `AXSearchField`, description «Buscar» (Search), 38 × 38, magnifier glyph.
- Expanded: an `AXTextField` with subrole `AXSearchField`, 38 pt tall, actions `AXShowMenu`, `AXConfirm`. Placeholder «Buscar» (Search) with a leading magnifier (`LocalizableMerged.strings` TL23; AppKit `Toolbar.loctable` "Search"). Screenshot: [animations-toolbar-search-field.png](../reference/finder-behavior/animations-toolbar-search-field.png) (1400 pt, sidebar shown, field 327 pt).
- It switches by width alone, with no click: field at ≥ 1170 pt (sidebar shown) or ≥ 992 pt (hidden), button below.

## Animations

These are the first luma captures. [micro-animations.md](micro-animations.md) measures the toolbar search, toolbar buttons and menus, the overflow button, the sidebar, the icon selection, the window's active look and the bars again in RGB with per-frame geometry and curve fits; where the two differ, it wins.

Capture rate: 180 fps (5.0–6.2 ms between frames during motion; 11 ms in the first third of the list insertion). Durations run from the first changed frame to the first frame that equals the final picture, so they are ±6 ms. "Instant" means one frame.

### Summary

| Trigger (AX) | What changes | Motion | Duration |
|---|---|---|---|
| View segment, icons → list and list → icons | content, segment pill | none: content swaps in one frame | instant |
| Back / Forward | content, title, back/forward enabled look, path bar | none, all in the same frame | instant |
| Open a folder (`AXOpen`) | selection, path bar, then content and title | none (no zoom, no fade) | 2 steps, 24 ms apart |
| Sidebar row selection | sidebar highlight, content, title | none, same frame | instant |
| Sidebar section header, alternate UI | disclosure chevron appears | none | instant |
| Sidebar section expand | rows slide down out of the header | slide, ease-out | ≈ 190 ms |
| Sidebar section collapse | rows slide up under the header | slide, ease-out | ≈ 180 ms (155 ms visible) |
| Icon selection change | old highlight off, new on | none, same frame | instant |
| Share / Edit Tags enable on selection | toolbar glyphs | none, same frame as the selection | instant |
| New or removed file, icon view | item appears or vanishes; sorted view reflows | none | instant, 350–500 ms after the file-system change |
| New file, list view | rows below slide down one row (20 pt) | slide, ease-in-out | ≈ 210 ms motion, 222 ms span |
| Removed file, list view | name vanishes, rows below slide up over the row | slide, ease-in-out | ≈ 215 ms motion, 232 ms span |
| Window shrinks past an overflow width | items vanish; overflow button morphs in | glass morph and glyph scale-up | ≈ 230 ms |
| Window grows back | items return, overflow button leaves | none | instant |
| Window grows past the search width | button becomes a field | field instant; a small trailing magnifier fades out | ≈ 60 ms |

### View change

- Icons → list: frame 149 already shows the full list; the next 30 frames differ from the last only in 908 → 76 pixels (a file icon that loads 177 ms later, then the disclosure triangles' gray at +1.8 s). List → icons: same, one frame (captures `view1`, `view2`).
- The selected segment jumps; it does not slide. The new segment shows a brighter fill for 2 frames (≈ 11–21 ms), then the normal selected fill.

### Back, Forward and opening a folder

- Back and Forward: content, title, the segment enabled states and the path bar change in one frame (`back1`, `fwd2`). Finder delivered no frame for the 60–80 ms before the swap, while it loaded the folder.
- `AXOpen` on a folder icon runs in two steps (`open1`): first the icon is selected and the path bar already ends in the folder's name; 24 ms later the content and the title swap in one frame ([animations-open-folder-select-first.png](../reference/finder-behavior/animations-open-folder-select-first.png), luma frame of the first step).
- Pressed look: in 2 of about 10 `AXPress` calls the segment drew a filled circle behind its chevron for 100–106 ms and did not navigate (`back2`, `fwd1`; [animations-back-press-highlight.png](../reference/finder-behavior/animations-back-press-highlight.png), before, during, after). Presses that navigated showed no pressed look.

### Path bar

- It changes in the same frame as the content on Back, Forward and Open.
- It follows the selection: selecting `viaje.txt` inside `Fotos` appends a «viaje.txt» segment, and the earlier segments get narrower (AX dump of `@AXList=ruta` before and after `isel`). Clearing the selection removes it.

### Sidebar

- Selecting «Aplicaciones» (Applications) through `AXSelectedRows` moves the highlight, the title and the content in one frame. App icons fill in about 170 ms later (`side1`).
- `AXShowAlternateUI` on the «Etiquetas» (Tags) header adds an `AXDisclosureTriangle` (`NSOutlineViewShowHideButtonKey`) at the row's right end, 18 × 17 at x=195. Its title is «Mostrar» (Show) while collapsed and «Ocultar» (Hide) while expanded (AppKit `Common.loctable` "Show"/"Hide"). It appears in one frame.
- Expand (`exp1`): the chevron disappears at the start. The rows come out from under the header, bottom row first, and slide down 153 px. Motion lasts ≈ 194 ms (first change at 190 ms, settled at 378 ms, 35 frames). It starts at full speed (≈ 1.25 px/ms) and stops softly: CSS `cubic-bezier(0, 0, 0.58, 1)` (ease-out) over 194 ms fits every sample within 1 px (`edge.py`). Frames: [animations-sidebar-expand-frames.png](../reference/finder-behavior/animations-sidebar-expand-frames.png) (184, 212, 239, 267, 295, 323, 350, 378 ms).
- Collapse (`col1`): the rows slide up under the header. The same ease-out over ≈ 182 ms fits within 1.5 px; the last ≈ 25 ms is hidden behind the header, so pixels stop changing after 155 ms.

### Selection

- Icon selection, a change of selected icon and deselection all happen in one frame (`sel2`, `sel3`). The old highlight goes and the new one comes in the same frame.
- In an inactive window the Share and Edit Tags glyphs change by less than 16 gray levels when they enable or disable (212 pixels at a 3-level threshold), in the same frame as the selection.

### Items added and removed

- Icon view, arranged by «Ninguno» (None): a new file appears in the first free grid slot (row 2, column 6 here, not at the end). It appears and later vanishes in one frame, 404 ms and 353 ms after `touch` and `rm` (`new1`, `del1`). Neighbours do not move.
- Icon view sorted by «Nombre» (Name): the whole grid reflows in one frame, 497 ms after `touch` and 506 ms after `rm` (`new3`, `del3`). No slide.
- List view, insertion (`new2`): the rows below the new one slide down 20 pt; the new row is revealed from under the row above. Row shift per frame (ms after `touch` → px): 102 → 1, 125 → 2, 153 → 5, 186 → 9, 191 → 10, 225 → 14, 260 → 18, 292 → 20. The midpoint falls at the middle of the motion, with slow ends: a symmetric ease-in-out over ≈ 210 ms. CSS ease-in-out `(0.42, 0, 0.58, 1)` fits within 1.3 px and `(0.3, 0, 0.7, 1)` within 0.7 px (`shift.py`). Frames: [animations-list-insert-frames.png](../reference/finder-behavior/animations-list-insert-frames.png) (69, 114, 153, 186, 208, 230, 260, 313 ms).
- List view, removal (`del2`): the removed row's name disappears in the first frame, its icon stays, and the rows below slide up 20 pt over it, clipping the icon. Motion ≈ 215 ms (363 → 578 ms), same ease-in-out fit within 1 px. Frames: [animations-list-delete-frames.png](../reference/finder-behavior/animations-list-delete-frames.png) (357 to 595 ms).

### Toolbar

- Shrinking from 820 to 700 pt (`ovf1`): Keka, Action, Edit Tags and Share vanish and Search moves in the first frame. The overflow capsule first appears merged with the Search capsule, then separates, and its "»" glyph grows from a dot to full size. It settles 232 ms after the resize; the glyph grows over ≈ 160 ms (257 → 418 ms). Frames: [animations-overflow-button-frames.png](../reference/finder-behavior/animations-overflow-button-frames.png) (180, 219, 257, 313, 368, 418 ms).
- Growing from 700 to 820 pt (`ovf2`): the items return and the overflow button goes in one frame.
- Growing from 1160 to 1200 pt (`srch1`): the search button becomes the field in one frame. A small magnifier at the field's trailing end fades out over ≈ 60 ms.
- Group button (`grp1`): while its menu is open the button shows a lighter filled capsule; it returns in one frame when the menu closes.

## What could not be measured

- **Hover** on toolbar buttons, sidebar headers and traffic lights: it needs the pointer, which the measurement did not use. The sidebar chevron was shown through `AXShowAlternateUI` instead.
- **Pressed state of a real click** (not measured): `AXPress` shows it only sometimes, and the press duration of a real click is unknown. The Mac User Guide page on the toolbar (linked above) gives no timing.
- **Active-window colors during animations**: my window was usually inactive, so the selection and the toolbar glyphs are the inactive gray. The frames are luma only, and the window-only capture draws the traffic lights as a gray capsule. Neither affects timing.
- **The exact Keka threshold**: between 795 and 799 pt the AX tree and the screenshot disagree, so the band is marked unstable.
- **Easing of the overflow morph and of the fades**: they change too few pixels for a reliable curve.
- **Column and gallery view transitions, Quick Look, window open and close, full screen and tab animations**: not triggered.
- **One unexplained resize**: after the first Back capture my window was 1100 × 820 instead of 1000 × 600. Five later navigations did not resize it, so I treat it as not reproduced.
- **Live resize animation**: `AXSize` sets the size in one step; dragging the window edge needs the pointer.
