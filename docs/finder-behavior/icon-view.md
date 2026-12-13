# Finder icon view reference

## Goal

This file records how Finder lays out, labels and selects items in icon view, with measured numbers, so an engineer can rebuild the view 1:1 in Fushi. The window around the view is in [finder-window.md](../finder-window.md). The menu bar is in [finder-menus.md](../finder-menus.md). The status bar and its icon-size slider are in [status-bar.md](status-bar.md).

## Reader and scope

The reader is an engineer who builds Fushi's icon view. The scope is the content area of one browser window in icon view: the grid, the item tile, the label, the selection look, groups, the View Options controls that change the grid, and the keyboard and mouse behavior that could be sourced.

## Inputs and outputs

- Inputs: the Finder window "fx-icon" (Accessibility tree), window screenshots, Finder's strings files, `defaults read com.apple.finder` (read only), and the Apple Mac User Guide.
- Outputs: this file and the screenshots `docs/reference/finder-behavior/icon-view-*.png`.

## System

macOS 27.2.1 (26B131), es-419, Dark appearance, 2560 × 1440 at 1x (1 pt = 1 px), default accent color (no `AppleAccentColor` key).

## How it was measured

Shared method, probe tool and lab folder: [README.md](README.md#method).

`$FX` is the lab scratch directory. `W` is the window index of "fx-icon" from `ax wins`. All coordinates are window-relative points unless marked otherwise. The window is 1100 × 820; the sidebar ends at x=222, so the content scroll area is (222,52) 878 × 740.

1. Read the tree: `ax tree W 0.2.0 6`. Each item is an `AXGroup` (identifier = file name) holding an `AXImage` whose frame is the icon box.
2. Took window captures without shadow: `ax shot W file.png`. Probed pixels with a 60-line Python PNG reader (`python3 -I $FX/tools/fx-icon/px.py file.png row|col|bbox …`) and an ink-band finder (`bands.py`, `cells.py`).
3. Changed the icon size with the status bar slider of this window, which is in the AX tree even while the status bar is hidden: `ax set W @AXSlider AXValue num:N` (N = 0…112).
4. Opened View Options with `ax menubar 'Visualización>Mostrar opciones de visualización' W`. The panel is one shared floating window that follows the main window, so every change ran under the Finder lock, after raising "fx-icon", and only if the panel's title was "fx-icon": sliders with `ax set P '@AXSlider=Grid spacing:' AXValue num:N`, radio buttons and checkboxes with `ax act P EL AXPress`, popups with a small AX tool (`$FX/tools/fx-icon/pick 'Text size:' 14`) that sends `AXPress` to the popup, then `AXPress` to the menu item.
5. Read the grid at many window widths: `ax resize W <width> 820`, then the item frames.
6. Set the selection with Finder AppleScript while "fx-icon" was Finder's front window: `tell application "Finder" to set selection to {item "Calculadora" of target of Finder window 1}`. `ax select` and `AXSelectedChildren` do not work on this view (see "What could not be measured").
7. Brought Finder forward only for active-look captures: `osascript -e 'tell application "Finder" to activate'`.
8. Opened the rename editor with `ax menubar 'Archivo>Renombrar'` and read it with `ax focused`. Changing the selection closed it without renaming.
9. Read strings with `plutil -p …/es_419.lproj/LocalizableMerged.strings` (and `en.lproj`), `IconCollectionGroupHeaderView.strings`, `ViewOptionsWindow.strings`, `ArrangeByMenu.strings`, and `strings -a Base.lproj/ViewOptionsWindow.nib`.
10. Read item navigation links with a read-only AX tool (`$FX/tools/fx-icon/sib`) that prints `AXNextContentSibling`, `AXPreviousContentSibling`, `AXContentSiblingAbove` and `AXContentSiblingBelow` of every item.

At the end every option was put back: icon size 104 (slider 44), grid spacing 54, text size 12, label at the bottom, item info off, icon preview on, Sort By and Group By «Ninguno» (None), window 1100 × 820, View Options closed.

## Default state

| Property | Value | Source |
|---|---|---|
| Icon size | **104 × 104 pt** on this Mac; factory default 64 pt (see below) | View Options `iconSizeText` "104 × 104"; AX image frames 104 × 104; slider value 44 |
| Text size | 12 pt | View Options `Text size:` popup |
| Grid spacing | 54 (slider 1–100) | View Options `Grid spacing:` slider |
| Label position | Bottom | View Options «Abajo» (Bottom) |
| Show item info | Off | View Options «Mostrar información» (Show item info) |
| Show icon preview | On | View Options «Mostrar ícono de vista previa» (Show icon preview) |
| Sort By / Group By | «Ninguno» (None) / «Ninguno» (None) | View Options popups |
| «Usar como predeterminado» (Use as Defaults) | disabled | AX: the view equals the default |

The factory default is 64 pt: `defaults read com.apple.finder` gives `iconSize = 64` in `FK_StandardViewSettings` and `FK_DefaultIconViewSettings`. This user's `StandardViewSettings` → `IconViewSettings` has `iconSize = 104`, so new folders on this Mac open at 104 pt, and every number measured "at the default size" in this file is at 104 pt. The 64 pt row of the icon-size table gives the factory-default grid.

The AX title, description, `AXFilename` and identifier of an item always hold the full file name. The "…" in `ax tree` output is the `ax` tool's own 60-character clip, not Finder's.

## Two layout modes

Finder uses two different grids. Which one applies depends on Sort By.

1. **Free placement** (Sort By «Ninguno»). Each item has a saved position. The `.DS_Store` stores it as an `Iloc` record: the icon center in view coordinates (for example `archivo…` at (73, 68), `Calculadora` at (199, 68)). Resizing the window moves nothing; the grid that was laid out once stays. In the default window the items sit in 5 columns although 6 would fit, and the area right of x=857 stays empty ([icon-view-default-inactive.png](../reference/finder-behavior/icon-view-default-inactive.png)).
2. **Arranged** (Sort By any key, or Group By). Finder reflows the items on every resize and spreads the free space evenly across the row ([icon-view-sorted-by-name.png](../reference/finder-behavior/icon-view-sorted-by-name.png)).

Turning Group By on and back to «Ninguno» left Sort By at «Ninguno» and put every item back at its saved free position.

### Free placement grid (default 104 pt, 12 pt text, spacing 54)

| Metric | Value | Source |
|---|---|---|
| Item AX frame | 104 × 104 (icon box only; the label is not an AX element) | AX |
| Column pitch | 126 | AX x = 243, 369, 495, 621, 747 |
| Row pitch | 158 | AX y = 68, 226, 384, 542 |
| Grid origin | `AXSectionList` at (232,62): 10 pt right of and below the scroll area | AX |
| First icon | (243,68): cell center x = 10 + 126/2 = 73 from the scroll area; icon top = 10 + 6 | AX |
| Cell width | max(112, …): 112 for icons ≤ 64, 126 at 104, 154 at 128 | AX, icon-size table |

### Moving in free placement

Measured on 2026-11-27 in a lab folder at 104 pt icons, from AX item frames.

1. A drag inside the window moves the items by the pointer's offset; nothing snaps and nothing is copied or moved on disk. Icons may overlap: e.txt dropped on f.txt (a plain file) lands on it. A folder still takes the drop.
2. «Alinear con cuadrícula» (Snap to Grid) moves nothing when chosen. A later drop lands in the nearest cell no icon overlaps: c.txt dropped at (555, 113) went to (621, 226), as the nearer cells were taken.
3. Sort By «Nombre» arranges the grid; back to «Ninguno», every item returns to its free position. Closing and reopening the window keeps them.
4. «Alinear» (Clean Up) moves each item to its nearest free cell. Of two overlapping items one stays and the other takes the free cell left of it in the same row.
5. The positions are kept in grid cells: at 56 pt icons (slider 20) the items kept their cells, gaps included, at the 112 × 104 pitch.
6. A new folder opens free: View ▸ Sort By is «Ninguno» (AppleScript `arrangement`: not arranged; `com.apple.finder` `StandardViewSettings` icon view `arrangeBy = none`), laid out once by name. Sort By belongs to each view: the list view keeps its own sort column. Measured 2026-11-29 with synthetic drags in a lab window.
7. Sorted by «Nombre», a drag inside the window does nothing: the icon snaps back, onto empty space or onto a plain file, and the folder stays arranged.
8. A drag held near the bottom of the scroll area scrolls it: at 20 pt above the edge the view scrolled, at 23 pt it did not (40-file lab folder, 1.5 s holds).

### Arranged grid (justified)

Measured at 104 pt icons with Sort By «Nombre» (Name), window height 820, widths 600–1400.

- Each item takes a box w = 118 pt wide (icon 104 plus its label room).
- The free width is split into n + 1 equal gaps, the outer gaps included: g = (U − n·w) / (n + 1).
- n is the largest count with g ≥ 10. So the minimum pitch is 128.
- U is the scroll area width, minus 17 pt while the vertical scroll bar shows (`AXScrollBar` 19 pt wide at the right edge; the collection list shrinks from 878 to 861). This Mac uses `AppleShowScrollBars = Automatic`.
- Row pitch is 165. The first row's section starts 20 pt below the scroll area top; the icon top is 6 pt lower (y = 78).

| Window width | Scroll area | Columns | Pitch | First icon x (window) |
|---|---|---|---|---|
| 600 | 378 (scroll bar shown) | 2 | 160 | 270 |
| 700 | 478 (scroll bar shown) | 3 | 145 | 255 |
| 760 | 538 (scroll bar shown) | 4 | 128 | 238 |
| 860 | 638 (scroll bar shown) | 4 | 148 | 258 |
| 920 | 698 | 5 | 136 | 247 |
| 996 | 774 | 5 | 145 | 259 |
| 1000 | 778 | 6 | 128 | 239 |
| 1100 | 878 | 6 | 142.2 (142/143) | 253 |
| 1200 | 978 | 7 | 137 | 248 |
| 1300 | 1078 | 8 | 133 | 243 |
| 1400 | 1178 | 9 | 129.6 | 240 |

Source: AX item frames after `ax resize`. At 996 (U = 774) a sixth column would leave g = 9.4, so Finder keeps 5; at 1000 (U = 778) g = 10 and it takes 6.

## Item anatomy at the default size

Window-relative numbers for `Fotos` (icon box (747,226)–(851,330)) and `archivo…` (icon box (243,68)–(347,172)), from [icon-view-default-inactive.png](../reference/finder-behavior/icon-view-default-inactive.png) and [icon-view-selection-active.png](../reference/finder-behavior/icon-view-selection-active.png).

| Part | Value |
|---|---|
| Icon box | 104 × 104. Artwork is drawn inside it at its own proportions: a folder is 96 × 79, the app icon 86 × 86, a document page 69 × 92. |
| Selection backing | 117 × 117: the icon box plus 6.5 pt on every side (icon/16). Corner radius about 10. |
| Label width | at most 116 pt, centered on the icon center |
| Label line pitch | 16 pt at 12 pt text |
| Label top | the first line's ascender ink starts 11 pt below the icon box bottom |
| Label lines | at most 2 |
| Name pill (selected) | starts 8 pt below the icon box (1.5 pt below the backing), 17 pt tall per line |
| Label text color | about rgb(221,221,221) unselected; white on the active pill |
| Content background | rgb(31,31,32) |

## How metrics change with icon size

Free placement, text 12 pt, spacing 54. The size was set with the status bar slider (values in [status-bar.md](status-bar.md)). `AppleScript set icon size` does not work (see "What could not be measured"). The free row pitch is the section height divided by its 4 rows (632/4 = 158 at 104 pt); the arranged columns come from windows 1100 and 1400 with w = 2 × (pitch − first icon center).

| Icon | Free: column × row pitch | Free: first icon (rel. scroll area) | Arranged: item box w × row pitch | Label max width | Ascender ink below icon | Pill top below icon |
|---|---|---|---|---|---|---|
| 16 | 112 × 58 | (58, 11) | 106 × 59 | 100 | 6 | 3 |
| 32 | 112 × 76 | (50, 12) | 106 × 78 | 100 | 7 | 4 |
| 64 | 112 × 112 | (34, 14) | 106 × 116 | 100 | 9 | 6 |
| 96 | 118 × 148 | (21, 16) | 112 × 154 | — | — | — |
| 104 | 126 × 158 | (21, 16) | 118 × 165 | 116 | 11 | 8 |
| 116 | 140 × 172 (5 cols) | (22, 17) | 134 × 180 | — | — | — |
| 128 | 154 × 184 | (23, 18) | 148 × 192 | 144 | 13 | 10 |
| 152 | 180 × 212 (5 cols) | (24, 19) | 174 × 222 | — | — | — |

Rules that fit every row:

- The backing tile and the gap above the label both grow with the icon: padding = icon/16. Icon top = cell top + icon/16. Pill top = icon bottom + icon/16 + 2.
- Label max width = max(100, icon × 9/8): 100 up to 64 pt, 116 at 104 (tile 117), 144 at 128 (tile 144).
- The arranged item box is about the label width plus 2–6: max(106, icon × 9/8 + 4).
- From 180 pt up the view keeps the zoom centered, so the items scroll off the top-left (AX y goes negative: −478 at 512 pt). Sizes above 152 were read only from AX.

## How metrics change with text size

Free placement, 104 pt icons, spacing 54. The positions are saved, so the pitch stays 126 × 158 at every text size; only the label changes. The section list grows 2 pt per text point (626 at 10 pt, 638 at 15 pt).

| Text size | Line pitch (ink top to ink top) | Label max width | "Documentos de prueba" |
|---|---|---|---|
| 10 | 13 | 116 | one line, 112 wide |
| 11 | 14 | 117 | two lines |
| 12 | 16 | 116 | two lines |
| 13 | 17 | 116 | two lines |
| 14 | 18 | 110–114 (truncated lines) | two lines |
| 15 | 19 | 123–126 | two lines |
| 16 | 19–20 | 124–127 | two lines |

The first line's ink top stays 11–12 pt below the icon box at every size. The popup offers 10, 11, 12, 13, 14, 15, 16 (`pick` output). Source: `ts10…ts16` captures, ink bands of three labels each.

## Grid spacing

«Espaciado de la cuadrícula:» (Grid spacing:), slider 1–100, default 54. At 104 pt icons and 12 pt text it changes the row pitch below about 30–40 and the column width above about 60; between those it changes nothing.

| Spacing | Free: column × row pitch | Arranged (1100 window): item box w, columns, row pitch |
|---|---|---|
| 1 | 126 × 142 | 118, 6, 149 |
| 10 | 126 × 148 | — |
| 20 | 126 × 154 | 118, 6, 161 |
| 30–60 | 126 × 158 | 118, 6, 165 (40 and 54 measured) |
| 70 | 132 × 158 | 124, 6, 165 |
| 80 | 144 × 158 | — |
| 85 | — | 142, 5, 165 |
| 90 | 158 × 158 | — |
| 100 | 170 × 158 | 162, 5, 165 |

Source: AX frames after each slider change. Finder AppleScript has no grid spacing property (`sdef` lists only arrangement, icon size, shows item info, shows icon preview, text size, label position, background picture, background color).

## Label position «Derecha» (Right)

[icon-view-label-right.png](../reference/finder-behavior/icon-view-label-right.png). Free placement, 104 pt icons.

| Metric | Value |
|---|---|
| Pitch | 230 × 124 (still 5 columns, so the row is 1150 wide and a horizontal scroll bar appears) |
| Icon | 6 pt from the section's left edge, 10 pt below its top |
| Label x | icon box right edge + 12 |
| Label max width | 100, left-aligned, at most 2 lines |
| Label vertical | centered on the icon: one line `Calculadora` ink 118–128 for icon 72–176; two lines `archivo…` ink 110–135 |
| Truncation | "archivo-con-un-" / "nombre…cado.txt"; "Informe trimestral" / "de vent…isada.txt" |

## «Mostrar información» (Show item info)

[icon-view-item-info.png](../reference/finder-behavior/icon-view-item-info.png). A third text line appears under the name, at the same 16 pt pitch, in a smaller font (ink 8 pt tall for "1 elemento") and accent blue (brightest pixel rgb(117,151,242)). The pitch stays 126 × 158; the section grows 12 pt.

| Item | Info line |
|---|---|
| Folder with 0 items | «Ningún elemento» (No items), key `U_COUNT_V1` |
| Folder with 1 item | «1 elemento» (1 item), `U_COUNT_V2` "^0 elemento" |
| Folder with N items | `U_COUNT_V3` «^0 elementos» (^0 items); rule keys `U_COUNT_R1` "=0", `R2` "=1", `R3` "" |
| comprimido.zip | «171 bytes» |
| datos.bin, grande.dmg.bin | «1.5 MB», «12.6 MB» (decimal units, period as decimal separator) |
| txt, rtf, md, pdf, png, jpg, app | no info line in this folder |

## «Mostrar ícono de vista previa» (Show icon preview)

[icon-view-no-preview.png](../reference/finder-behavior/icon-view-no-preview.png). On: images show their content and text files show a page thumbnail. Off: every file shows its generic type icon (TXT, RTF, PDF, JPG, PNG, ZIP, BIN). Folders and the app do not change. The grid does not change.

On, a thumbnail shows only from the size its QuickLook extension declares as `QLThumbnailMinimumDimension`, in points, and the type icon shows below it, in every view: TextThumbnailExtension and FontThumbnailExtension 33, the Office, Web, Calendar, Contacts and Clippings extensions 17, PDF 17 (`QLThumbnailMinimumSize` of `/System/Library/QuickLook/PDF.qlgenerator`), Image and Audiovisual none (macOS 27.2, `/System/Library/ExtensionKit/Extensions/*ThumbnailExtension.appex/Contents/Info.plist`). QuickLook itself makes a thumbnail at any size. So the list and column views' 16 pt icons of text, CSV and PDF files are type icons with the folded corner, and pictures show their content. A symlink shows its kind's icon with the alias arrow at the bottom left, never its target's thumbnail. Measured on a scratch folder at 16, 64 and 104 pt (2026-11-30).

## Page arrows

[icon-view-page-arrows.png](../reference/finder-behavior/icon-view-page-arrows.png) (owner's capture, Dark mode, macOS 27). In icon view, with the pointer over a multi-page document's thumbnail, two buttons cover its lower part: ← at the bottom left and → at the bottom right. Clicking one redraws the icon with the previous or next page in place; the file does not open.

- **Look, measured against the icon's square.** Discs 0.33 of it wide, centered 0.30 in from its left and right sides and 0.80 down from its top; they nearly touch. The disc is grey, all but opaque (sRGB 95 over the white page, 91 over a dark picture: about 84 grey at 0.93). The arrows are white, 0.13 of the square long (`arrow.left`, `arrow.right`). On the first page the ← arrow is dimmed to white at half strength (sRGB 176 on the disc); the disc does not change.
- **Where.** Icon view and the desktop: an Apple Community thread names the arrows on desktop PDF icons and in icon view (macOS 14.7) ([community]); OS X Daily describes them in the Finder and on the desktop since 2010 ([osxdaily]). No source shows them in list, column or Gallery view, so Fushi draws them only in icon view and on the desktop.
- **After the pointer leaves.** The page stays: a macOS Tahoe report in the same thread says clicking the arrows can leave a thumbnail on a page other than the first ([community]).
- **Not measured.** The → arrow on the last page; Fushi dims it as Finder dims ← on the first. Finder's selection after a click on an arrow (no pointer events are posted on the test Mac); Fushi keeps the selection, as the arrows only turn the page. The Mac User Guide does not describe the arrows.

[community]: https://discussions.apple.com/thread/255500199
[osxdaily]: https://osxdaily.com/2010/11/04/flip-through-a-pdf-in-the-finder-of-os-x/

## Document thumbnails as pages

Finder draws a document's thumbnail (PDF, text) as QuickLook's icon mode. Measured on `QLThumbnailGenerator` output with `iconMode` on, from a script in our own process at 64, 128 and 256 px (`fushi-lab/scratch/night6/ql.swift`, `ql-*.png`, macOS 27). The light and dark appearances give the same pixels.

- **Page.** White, fitted so its longer side is 0.89 of the square and centered. Corners are rounded by about 0.05 of that side. There is no outline.
- **Shadow.** Black under the page, alpha 0.27, Gaussian sigma 0.026 of the longer side, dropped 0.014 of it.
- **Fold (PDF).** A square 0.24 of the longer side at the top-right corner. Its back is sRGB 242; its front shades from white to 234 at the diagonal crease; its edges are about 239.
- **Text.** QuickLook's own text page is 3:4 and has no fold, but Finder's icon view shows text pages with the fold ([icon-view-no-preview.png](../reference/finder-behavior/icon-view-no-preview.png)); Fushi follows Finder.

Pictures and video show as they are, and Gallery view's strip shows plain pictures. Fushi draws the page with BK's `symbol::icon_mode` (token `THUMBNAIL_PAGE`).

## Label wrapping and truncation

Default 104 pt icons, 12 pt text ([icon-view-default-inactive.png](../reference/finder-behavior/icon-view-default-inactive.png); full names from AX).

| Full name | Line 1 | Line 2 |
|---|---|---|
| archivo-con-un-nombre-extremadamente-largo-sin-espacios-para-probar-truncado.txt | archivo-con-un- | nombre-e…ncado.txt |
| Informe trimestral de ventas 2026 versión final revisada.txt | Informe trimestral | de ventas…visada.txt |
| Documentos de prueba | Documentos de | prueba |
| Carpeta vacía | Carpeta vacía | — |

- Lines break at spaces and after hyphens.
- There are never more than 2 lines.
- When the rest does not fit on line 2, Finder truncates line 2 in the middle with "…" and keeps the tail of the name, extension included ("ncado.txt", "visada.txt").
- A selected item shows exactly the same two lines and the same ellipsis, active or inactive. Selection does not expand the name ([icon-view-selection-active.png](../reference/finder-behavior/icon-view-selection-active.png)).
- The full name appears only in the rename editor. «Renombrar» (Rename) opens an `AXTextField` with identifier "ShrinkToFit Text Field" over the label. Its value is the full name (80 characters). The selected range is 0–76: the name without ".txt". It shows 3 lines (box about 133 × 51 pt with a 3 pt focus ring, y=178–228) and a vertical scroller; the selected text background is rgb(82,98,135) ([icon-view-rename-editor.png](../reference/finder-behavior/icon-view-rename-editor.png)).

## Selection look

| Part | Active (Finder frontmost, window key) | Inactive (window not key or Finder in the background) |
|---|---|---|
| Icon backing | rgb(53,53,54), 117 × 117, radius about 10 | same |
| Name pill | rgb(70,89,200) | rgb(70,70,70) |
| Pill text | white (255) | about rgb(226,226,226) |
| Pill shape | 17 pt per line, about 4–5 pt padding left and right of the ink, corner radius about 4. Two lines give one merged shape, 33 pt tall, each line as wide as its own text (line 1 102 pt, line 2 126 pt for `archivo…`). | same |

- Multiple selection draws one backing and one pill per item. Neighboring backings do not merge ([icon-view-selection-active.png](../reference/finder-behavior/icon-view-selection-active.png): 4 items).
- The inactive look appears whenever another app or another Finder window is in front ([icon-view-default-inactive.png](../reference/finder-behavior/icon-view-default-inactive.png), [icon-view-groups-collapsed.png](../reference/finder-behavior/icon-view-groups-collapsed.png)). The toolbar glyphs and traffic lights also dim then.

## Sort and groups

Menus and shortcuts are in [finder-menus.md](../finder-menus.md#4-view-visualización). This section adds what the view does.

- With groups off, View shows «Ordenar por» (Sort By) instead of «Agrupar por» (`mbdump 'Visualización'`). Its submenu: «Ninguno» (None) ⌃⌥⌘0 ✓, separator, «Alinear con cuadrícula» (Snap to Grid), separator, «Nombre» (Name) ⌃⌥⌘1, «Clase» (Kind) ⌃⌥⌘2, «Fecha de última apertura» (Date Last Opened) ⌃⌥⌘3, «Fecha en que se agregó» (Date Added) ⌃⌥⌘4, «Fecha de modificación» (Date Modified) ⌃⌥⌘5, «Fecha de creación» (Date Created), «Tamaño» (Size) ⌃⌥⌘6, «Etiquetas» (Tags) ⌃⌥⌘7. Strings: `ArrangeByMenu.strings` (144 "Alinear con cuadrícula", 110 "Ninguno", …).
- View Options «Agrupar por:» (Group By:) lists Ninguno, —, Nombre, Clase, Aplicación (Application), Fecha de última apertura, Fecha en que se agregó, Fecha de modificación, Fecha de creación, Tamaño, Etiquetas. «Ordenar por:» (Sort By:) lists the Sort By items above.

### Groups in icon view

Group By «Clase» (Kind), 104 pt icons ([icon-view-groups-collapsed.png](../reference/finder-behavior/icon-view-groups-collapsed.png), [icon-view-groups-expanded.png](../reference/finder-behavior/icon-view-groups-expanded.png)).

| Metric | Value | Source |
|---|---|---|
| Group order | «Carpetas» (Folders), «Aplicaciones» (Applications), «Documentos» (Documents), «Imágenes» (Images), then «Documentos PDF» (PDF Documents: documento.pdf), «Desarrollador» (Developer: script.sh) and «Otros» (Other: archivo.zip, grande.bin), read 2026-12-01 in the sweep's lab window | AX; keys `GROUP_DIRECTORIES`, `GROUP_APPLICATIONS`, `GROUP_DOCUMENTS`, `GROUP_IMAGES`; the last three are Spotlight's `PDF`, `SOURCE` and `OTHER` (`Metadata.framework` `GroupNames.strings`) |
| Group | `AXSectionList` with the group name as description, full list width | AX |
| Header | 32 pt tall at the section top | AX |
| Header label | x = list left + 18, 21 pt tall frame, ink 11 pt cap height (about 15 pt bold), rgb(154,154,155) | AX, pixels |
| Separator | 1 pt line rgb(53,53,54) across the full width at the top edge of each group after the first | pixels |
| Pinned header | the top group's header has its own background rgb(38,38,40) with a 1 pt line rgb(63,63,64) at its bottom (y=83) | pixels |
| Items | one row; first icon x = list left + 15; fixed pitch 128 (not justified); icon top = header bottom + 16 | AX |
| Collapsed group height | 200 (header 32 + one row 168); groups 202 apart | AX |
| Expanded rows | wrap at pitch 128 × 165; group height 365 for 2 rows | AX |

- A group whose single row does not fit shows a button at the right of its header: «Mostrar todo (6)» (Show All (6)), key `GV_ALL_V1` "Mostrar todo (^0)". It is an `AXButton` with identifier `groupDisclosureButton`, 93 × 16, right edge 18 pt from the list's right edge, small gray text (cap height 8, rgb(154,154,155)). The hidden items continue to the right of the visible width (AX x = 749, 877 in a 783 wide list).
- Pressing it expands the group to all rows. The button becomes «Mostrar menos» (Show Less), key `GV6`, also in `IconCollectionGroupHeaderView.strings` `Y6z-b0-II4.title`, 85 × 16.
- The button works only while the window is key: pressed in an inactive window it reports success and does nothing, and AX marks it disabled.
- Groups that fit show no button.

### Tags as the sort or the groups

Measured 2026-12-01 in the lab window (window id 7780) on eight new scratch files, a.txt to h.txt, tagged through their `com.apple.metadata:_kMDItemUserTags` with names from the owner's tag list: a «Rojo\n6», b «Azul\n4», c «Verde\n2», d «Amarillo\n5», f «Azul\n4», «Rojo\n6», g «Rojo\n6», «Azul\n4», e and h none. Sort By and Group By were switched through the toolbar's Action and Group menus (`AXPress`, Finder kept in the background), read, and put back to «Ninguno»; both menus read «Ninguno» again afterwards. Source of the groups: [icon-view-tag-groups.png](../reference/finder-behavior/icon-view-tag-groups.png).

| Fact | Value |
|---|---|
| Sort By ▸ Etiquetas | d, b, f, a, g, c, e, h: by the first tag's name, alphabetically (Amarillo, Azul, Rojo, Verde: not the sidebar's order, not the colour numbers), then the rest of the tags; untagged items last, by name. |
| Group By ▸ Etiquetas | One group per tag, alphabetically, and «Sin etiquetas» (No Tags, `GV12`) last. |
| An item with two tags | In both groups: f and g sit under Azul and under Rojo. |
| Group header | The tag's 14 pt dot, then its name; «Sin etiquetas» has an empty circle. |
| Inside a group | «Ordenar grupos por» (Sort Groups By, in the Action menu while groups are on) ▸ «Nombre» ✓ by default: b, f, g under Azul. |

## Keyboard

Keys could not be posted. Every row below comes from a menu shortcut, a nib item or an Apple page, and is **(not measured)** as a live behavior.

| Key | Action | Source |
|---|---|---|
| Arrow keys | move the selection to the adjacent item | [Mac keyboard shortcuts](https://support.apple.com/en-us/102650) (generic "move to the adjacent item") |
| Return | rename the selected item; Return again finishes | [Rename files, folders and disks](https://support.apple.com/guide/mac-help/rename-files-folders-and-disks-mchlp1144/mac) |
| ⌘O | «Abrir» (Open) | finder-menus.md, File #6 |
| ⌘↓ | «Abrir selección» (Open Selection), hidden nib item `cmdOpenWithDownArrow:` | finder-menus.md, Go "not shown" table |
| ⌘↑ | «Carpeta contenedora» (Enclosing Folder) | finder-menus.md, Go |
| Space | Quick Look; Space again closes; ← → step through several items | [Quick Look](https://support.apple.com/guide/mac-help/view-and-edit-files-with-quick-look-mh14119/mac) |
| ⌘Y | «Vista rápida» (Quick Look) | finder-menus.md, File #23 |
| ⌘A / ⌥⌘A | «Seleccionar todo» (Select All) / «No seleccionar nada» (Deselect All) | finder-menus.md, Edit #11–12 |
| ⌘+ / ⌘− | «Aumentar / Reducir el tamaño de los íconos» (Increase / Decrease Icon Size), hidden nib items | finder-menus.md, View "not shown" table |
| ⌘J | View Options | finder-menus.md, View #25 |
| Type-select | typing a name selects the first matching item | general Finder behavior, no Apple page found |
| Tab / ⇧Tab | select the next / previous item in alphabetical order | general Finder behavior, no Apple page found |

### What AX says about arrow navigation

Each item `AXGroup` has `AXIndex` (1–17, row-major order here), `AXNextContentSibling`, `AXPreviousContentSibling`, `AXContentSiblingAbove` and `AXContentSiblingBelow` (`sib` output, free placement, 5 columns):

- Next and previous follow the index order and wrap across rows (`comprimido.zip` → `datos.bin`).
- Above and below follow the column (`Calculadora` ↓ `documento.pdf` ↓ `imagen.png`). The top row has no item above.
- In the short last row (2 items), `Informe…` (column 3) has `vacio.txt` (column 2) below it, but `nota.txt` and `Proyectos 2026` (columns 4–5) have nothing below. Down from a column past the end of the last row goes to the nearest item only when it is one column away.

## Rubber-band selection

**(Not measured: needs the mouse.)** The Apple guide says to press near the first item and drag over the items, "especially useful" in icon view ([Select items on your Mac screen](https://support.apple.com/guide/mac-help/select-items-mchlp1378/mac)). Command-click toggles an item; Shift-click extends the selection. The AX tree exposes nothing about it: the `IconView` collection list has only `AXSelectedChildren`, `AXVisibleChildren`, `AXChildrenInNavigationOrder`, `AXRowCount`, `AXColumnCount`, `AXOrientation` (horizontal) and `AXShowMenu`. There is no selection-rectangle element or attribute.

## View Options panel (icon view)

`ViewOptionsWindow.strings` (es-419) and `Base.lproj/ViewOptionsWindow.nib` (English). Window identifier `ViewOptions`, subrole `AXSystemFloatingWindow`, 286 × 632, titled with the main window's folder name.

| Control | es-419 | English | Range / values |
|---|---|---|---|
| Checkbox | Abrir siempre en visualización como íconos | Always open in icon view | off |
| Checkbox | Explorar con visualización como íconos | Browse in icon view | disabled |
| Popup | Agrupar por: | Group By: | see Sort and groups |
| Popup | Ordenar por: | Sort By: | see Sort and groups |
| Slider + text | Tamaño de íconos: / "104 × 104" | Icon size: | 0–112, value 44 |
| Slider | Espaciado de la cuadrícula: | Grid spacing: | 1–100, value 54 |
| Popup | Tamaño del texto: | Text size: | 10–16 |
| Radio | Posición de la etiqueta: Abajo / Derecha | Label position: Bottom / Right | Bottom |
| Checkbox | Mostrar información | Show item info | off |
| Checkbox | Mostrar ícono de vista previa | Show icon preview | on |
| Radio | Fondo: Predeterminado / Color / Imagen | Background: Default / Color / Picture | Default |
| Button | Usar como predeterminado | Use as Defaults | disabled (never pressed) |

## What could not be measured

- **AppleScript icon view options are ignored by the live view.** `set icon size`, `set text size` and `set arrangement` of `icon view options of Finder window` return the new value, but the window and View Options do not change, even after a resize or a view switch. Later reads return the live value again. All changes here went through AX.
- **`ax select` and AX selection.** The collection list's `AXSelectedChildren` reports its section, not items; setting it to items or images selects nothing or clears the selection. Selection was set with Finder AppleScript instead.
- **Mouse behavior:** rubber band, click, Command/Shift-click, drag and drop, hover tooltips, the horizontal scrolling of a collapsed group row.
- **Keyboard behavior:** no key was posted (see Keyboard).
- **Light appearance.** All colors are Dark mode.
- **Item info for images.** The test PNG and JPG show no dimensions. They lay in `/private/tmp`, which Spotlight does not index, and Finder reads a picture's dimensions from Spotlight. In an indexed folder it was not measured: «Mostrar información» there is the panel's app-wide checkbox (AppleScript's `shows item info` is ignored and not kept).
- **Arranged grid at other text sizes and with item info or right labels.** Only icon size and grid spacing were swept in arranged mode.
- **Exact formulas.** The pitch rules above fit the measured points to ±1–2 pt; Finder's own constants were not found.
