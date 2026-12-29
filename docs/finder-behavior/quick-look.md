# Quick Look panel

## Goal

Describe the Finder Quick Look panel («Vista rápida», Quick Look) with enough numbers and strings to rebuild it 1:1 in Fushi: window type, size per item type, title bar controls, placement, multi-item navigation, and closing.

## Reader and scope

Fushi engineers who build the preview panel. Scope: the floating panel opened from File > Quick Look on items in a Finder window. Out of scope: the File menu item list (see [finder-menus.md](../finder-menus.md)), the Preview section of the Info window (see [get-info.md](get-info.md)), and animation timing ([animations.md](animations.md)).

## Inputs and outputs

- Input: one or more selected items, then File > Quick Look (⌘Y) or Space.
- Output: one shared floating panel that previews the item, or steps through several items.

## System

macOS 27.2.1 (26B131), es-419, Dark appearance, one 2560 × 1440 display at 1x (visible frame 2560 × 1410: menu bar 30 pt, Dock hidden).

## How it was measured

Shared method, probe tool and lab folder: [README.md](README.md#method).

Helpers are in `$FX/tools/fx-info/`. `ql.sh NAME…` closes any open panel, activates Finder, raises the lab window, selects the names, reads the ⌘Y item title with `ax mbdump`, presses it, waits, then runs `ax wins`, `ax tree` and `ax shot`. `axp` (source `axp.swift`) reads any process: `wins`, `cgwins`, `fonts`, and `menuopen` (opens a menu bar menu, prints titles, sends AXCancel).

1. Open the lab folder in list view: `open "$FX/lab/fx-info"; ax resize fx-info 1100 820`.
2. Add a valid two-page US Letter PDF, because the lab `documento.pdf` has no xref table: `$FX/tools/fx-info/mkpdf $FX/lab/fx-info/paginas.pdf`.
3. Open the panel per item under the lock: `QLOUT=$FX/shots/quick-look-text.png lockf -k $FX/finder.lock env FINDER_LOCK_HELD=1 $FX/tools/fx-info/ql.sh nota.txt`. Repeat for imagen.png, documento.pdf, paginas.pdf, Fotos, Calculadora, and `nota.txt imagen.png paginas.pdf`.
4. Read the panel's owner and level: `$FX/tools/fx-info/axp com.apple.finder cgwins`, then `for p in $(pgrep QuickLookUIService); do axp $p cgwins; axp $p wins; done`.
5. Read fonts and attributes: `axp com.apple.finder fonts "Vista rápida"`, `ax attrs "Vista rápida" ""`.
6. Read the live File menu title: `axp com.apple.finder menuopen Archivo Vista` with 1, 3 and 0 items selected. Check the pointer before and after with `ax mouse`.
7. Toggle the index sheet in the same lock as step 3: `ax act 'Vista rápida' @AXButton=QLControlIndexsheet AXPress`.
8. Read the strings: `plutil` on `/System/Library/Frameworks/QuickLook.framework/Versions/A/Resources/Localizable.loctable` (keys `es_419` and `en`).
9. Close: `ax act "Vista rápida" @AXCloseButton AXPress`.

## Window

| Fact | Value | Source |
|---|---|---|
| Process | Finder. The panel is in Finder's AX tree and its CG window belongs to Finder's pid | `ax wins`, `axp cgwins` |
| QuickLookUIService | 3 instances were running; none owned an on-screen window or an AX window while the panel was open | `axp <pid> cgwins`, `axp <pid> wins` |
| How it was reached | `ax wins` lists it as `"Vista rápida" Quick Look` | `ax wins` |
| AX role | `AXWindow`, subrole `Quick Look`, role description «ventana», title «Vista rápida» | `ax attrs` |
| Window level | CG layer 3 (floating). Browser windows are layer 0 | `axp cgwins` |
| Key / main | AXFocused 1, AXMain 0: the panel becomes key, the browser window stays main | `ax attrs` |
| Singleton | One panel for all of Finder. Every open reused the same CG window id (1906) | `ax wins` |
| Follows selection | It shows the selection of Finder's key browser window. Twice, while it was open, another Finder window became key and the panel switched to that window's items («Fotos», «carpeta sin título», «comprimido.zip») | AX dumps |
| Content inset | 5 pt left, right and bottom; content starts at y = 38 | AX dumps |
| Title bar | 38 pt tall (content top) | AX dumps |
| Corner radius | About 20 pt | alpha scan of [quick-look-folder.png](../reference/finder-behavior/quick-look-folder.png) |
| Colors (Dark) | Content rgb(32, 32, 32); title bar rgb(31, 31, 31) | pixel reads of [quick-look-folder.png](../reference/finder-behavior/quick-look-folder.png) |
| Background | One behind-window material over the whole panel, bar included, with no line under the bar. Over a dark window it reads rgb(41, 43, 45); colors behind it show through darkened | screen captures of `qlmanage -p` and of Finder's panel, 2026-12-11, Reduce Transparency off |

The window capture (`screencapture -l`) has no backdrop. It cannot show whether the background is translucent.

## Title bar

Source: AX dumps; strings from `QuickLook.framework` `Localizable.loctable`.

| Control | AX | Frame | es-419 | English key |
|---|---|---|---|---|
| Close | `AXCloseButton`, id `close panel button` | 14 × 14 at (11, 12) | no label | — |
| Full screen | `AXFullScreenButton`, id `full screen window button` | 14 × 14 at (31, 12) | no label | — |
| Previous/next (several items) | `AXGroup` id `QLControlNext-Item`, description «Mostrar elemento siguiente» | 60 × 26 at (51, 6); segments «Atrás» and «Adelante», 29 × 24 each | «Mostrar elemento siguiente» | Show Next Item |
| Title | `AXStaticText`, the item name | x = 51, or x = 117 after the arrows, 18 pt tall | — | — |
| Index sheet (several items) | id `QLControlIndexsheet` | 34 × 26 | «Mostrar hoja de índice» | Display Index Sheet |
| Markup (image, PDF) | id `QLControlMarkup` | 34 × 26 | «Anotar documento» | Annotate document |
| Rotate (image) | id `QLControlRotateleft` | 34 × 26 | «girar imagen a la izquierda» | rotate image left |
| Share | id `QLControlShare` | 34 × 26 | «Compartir archivo» | Share file |
| Open | id `QLControlOpen`, description «Abrir archivo» (Open file) | 26 pt tall capsule, width fits the text | «Abrir con Editor de Texto», «Abrir con Vista Previa», «Abrir Calculadora» | Open with %@ / Open %@ |
| Open, narrow panel | id `QLControlOpen-Tight`, title «Vista Previa», help «Abrir con Vista Previa» | 98 × 26 | — | — |

1. The close and full-screen buttons are gray circle glyphs (⊗ and diagonal arrows). The panel has no minimize or zoom button. See [quick-look-text.png](../reference/finder-behavior/quick-look-text.png).
2. The title font is SF bold 13, white at 85 %. Source: `axp fonts`.
3. The right-hand buttons are 34 × 26, 6 pt apart. Left to right they are index sheet, markup, rotate, share, open. The open button ends 7 pt from the right edge. Source: AX frames.
4. Buttons per type: text file has share and open; image has markup, rotate, share, open; PDF has markup, share, open; app has share and «Abrir Calculadora»; folder has share only.
5. The generic icon layout (folder, app, unreadable PDF) shows no title in the title bar.
6. The close and full-screen buttons are 14 pt discs of rgb(156, 156, 156) with the glyph cut out. Pixel reads of [quick-look-folder.png](../reference/finder-behavior/quick-look-folder.png).
7. The right-hand buttons have no glass: plain icons, and the open button is a gray capsule. See [quick-look-text.png](../reference/finder-behavior/quick-look-text.png).

![Several items: arrows, title, index sheet, markup, share, open](../reference/finder-behavior/quick-look-multi-titlebar.png)

## Size per item type

Source: `ax wins` and AX dumps.

| Item | Panel | Content |
|---|---|---|
| nota.txt (5 bytes) | 816 × 849 | text view 806 × 806, Menlo 11 |
| imagen.png (256 × 256 px, 144 dpi) | 370 × 299 | image area 360 × 256; the image shows at 256 × 256, centered |
| paginas.pdf (2 Letter pages) | 1132 × 1339 | page view 1000 × 1296 (each page 1000 × 1294, scrolls) plus a 120 pt thumbnail column on the right |
| documento.pdf (no xref table) | 600 × 328 | generic icon layout |
| Fotos (folder) | 594 × 328 | generic icon layout |
| Calculadora.app | 594 × 328 | generic icon layout |
| 3 items (nota.txt, imagen.png, paginas.pdf) | 1132 × 1339 | first item shown: paginas.pdf |

1. 1339 pt is the height limit here. The panel at y = 65 ends at 1404: 35 pt below the menu bar and 36 pt above the screen bottom.
2. The image panel is wider than the image, so 360 pt looks like a minimum content width.
3. The PDF thumbnail buttons are titled «Page 1» and «Page 2» in English, not localized. Source: AX dump of `navigation view`.
4. The panel opens at these sizes; the user can then resize it by its edges and the preview follows (owner's report, 2026-12-11; not measured). Fushi (`src/quick_look.rs`) opens it at its preview's size with BK's `WindowControls::set_content_size`, refits it when the item changes, and lets the preview fill a resized panel: a picture or a thumbnail scales to fit it, text reflows. Finder's minimum size, and whether it scales a picture above its pixels, are not measured.

Generic icon layout (`QLAXImageAndText`, see [quick-look-folder.png](../reference/finder-behavior/quick-look-folder.png)):

1. A 256 × 256 icon sits at (20, 48).
2. A text block starts at x = 298. The name is bold, cap height 15 px (about 21 pt). Below it are gray secondary lines, about 13 pt.
3. Lines for the folder: «Fotos», «2 bytes, 1 elemento», «Última modificación 27 nov 2026, 1:44:58 pm».
4. Lines for the app: «Calculadora», «Versión 1.0», «474 bytes», «Última modificación …».
5. Lines for a file: the name, its size and the date, with no kind line: «comprimido.zip», «171 bytes», «Última modificación 11 dic 2026, 11:18:27 am». An earlier `qlmanage -p` showed a kind line («Archivo MacBinary»); Finder's own panel on macOS 27.2 shows none for any file (zip, bin, yaml, desktop, pdf; see «Kinds»). Fushi follows the panel.
6. Lines for an empty folder: «0 KB, ningún elemento».
7. The date includes seconds. The folder count does not include the folder itself; compare [get-info.md](get-info.md).

![Text file](../reference/finder-behavior/quick-look-text.png)
![Image](../reference/finder-behavior/quick-look-image.png)
![Two-page PDF with thumbnails](../reference/finder-behavior/quick-look-pdf.png)
![Generic layout for a folder](../reference/finder-behavior/quick-look-folder.png)

## Kinds

Measured 2026-12-11 on macOS 27.2 (Dark) with the system Quick Look, one file of each type from the lab folder. Captures: `fushi-lab/ql-2026-12-11/formats/` (`panel-<file>.png` the panel window, `fs-<file>-<wid>.png` the full-screen windows).

| File | Finder's panel | Finder's full screen | Fushi |
|---|---|---|---|
| .txt, .md (raw, not rendered), .json, .xml, .log, .py, .sh, empty .txt | Text view, 816 × 849: dark (#1e1e1e) background, monospaced 11 pt on 13 pt lines from the top left, small inset, no page or border. «Abrir con Editor de Texto» or «Abrir con Xcode» by type | The same text view fills the screen, dark, the text at the same size from the top left, a scroller at the right | The same |
| .rtf | Text view, 816 × 849, rich text rendered | Dark text view filling the screen | The text view with the plain text: control words and the font, color and style tables stripped (BK's `simple::text::extract` with `Format::Rtf`). Bold, fonts and colors are lost |
| .csv | An HTML table on a white sheet with rounded corners: cells with 1 px #dddddd borders, about 5 px padding, Verdana or Arial 10 px, no wrapping. The panel fits the table: 370 × 223 for 3 × 3 | Not captured | The same sheet (`table`); the panel's size comes from an average glyph width; the table scrolls down only. Full screen fills the screen with the sheet |
| .yaml | Generic layout, 583 × 328, with a text-document icon | — | Generic layout |
| .html | The page rendered on white, 1058 × 811 | The page fills the screen, white, with the capsule | Generic layout, or the platform's thumbnail if one exists: Fushi has no HTML renderer |
| .svg | Rendered, 1058 × 811 | — | A picture: BK's `symbol::pixel_size` reads the SVG's own size, and it scales to fit as a picture |
| .gif, .tiff, .heic | Pictures, 370 × 299 for a 104 px image | — | A picture when Skia decodes it (GIF, its first frame only; no animation). TIFF shows the platform's thumbnail as a picture, else the generic layout. HEIC does too, and on Linux then shows itself at full size (`platform::full_picture`) |
| .mp4, .mov, .mkv, .webm | Not measured. The movie plays in the panel, which can trim it ([Mac User Guide](https://support.apple.com/guide/mac-help/), «View and edit files with Quick Look») | Not measured | On Linux the movie plays from its thumbnail, with play/pause, the elapsed time, a playhead and the remaining time over its foot (`src/movie.rs`); no sound, no trim. On macOS the platform's thumbnail as a picture |
| .pdf | Generic layout for the lab's tiny PDF; a real PDF shows its pages (see «Size per item type» and «PDF») | Generic | On Linux the reader of «PDF»; on macOS, and without bwrap, the platform's thumbnail of the first page as a picture, else the generic layout |
| .desktop, unknown types | Generic layout. An unknown type gets a blank document icon with «?» | Black screen, the generic layout larger: a 512 pt icon (its art 328 × 436) whose left edge is about 325 pt from the screen's left on a 2560 pt screen, centered vertically, the lines at the panel's size 44 pt right of it, white at 85 % and 55 % | The same. A launcher shows its app's icon, as Finder shows an app; an unknown type shows the icon theme's |
| folder, .zip, binary | Generic layout | Generic, as above | The same |

Fushi picks the kind from the file's type, not from its bytes (`kind_of` in `src/quick_look.rs`):

1. Linux gives the file's MIME type and its ancestors from shared-mime-info ([Shared MIME-info Database](https://specifications.freedesktop.org/shared-mime-info-spec/latest/), `sub-class-of`; `platform::content_types`). macOS maps the uniform types it conforms to onto the few MIME types this list needs.
2. Any `image/*` is a picture (SVG included).
3. Any `video/*` is a movie.
4. `text/csv` is a table.
5. `application/x-desktop`, `application/yaml` (alias `application/x-yaml`) and `text/html` are generic, though they are text: Finder treats a launcher as an app and shows YAML generic; Fushi cannot render HTML.
6. `application/rtf` is rich text.
7. Anything else that is a `text/plain` is text; the panel reads its first 256 KiB as UTF-8, replacing bad bytes.
8. The rest is generic. A picture Skia cannot decode, and a generic file, try the platform's thumbnail first.

## PDF

Measured 2026-12-17 on macOS 27.2 with `qlmanage -p` on the lab PDFs (informe, libro, articulo, factura-protegida),
the window captured by id: [libro.pdf](../reference/finder-behavior/quick-look-pdf-pages.png),
[factura-protegida.pdf](../reference/finder-behavior/quick-look-pdf-locked.png).

1. Finder's panel shows the pages in a scrolling column and a column of page thumbnails on the right, as for
   paginas.pdf above. It shows no outline.
2. A password-locked PDF shows a 510 × 543 panel: a document icon with a padlock, «Este documento está protegido con
   contraseña.», «Ingresa la contraseña a continuación.» and a password field with its help text «Contraseña»
   centered.
3. Fushi (`src/pdf_view.rs`) draws the pages as 256-pixel tiles from BK's sandboxed reader
   (`simple::thumbnailing::reader`) at the zoom level the panel's zoom and the screen's scale need; a lower level's
   tile shows scaled until the sharp one arrives. ⌘+, ⌘− and a pinch zoom; dragging selects text on one page and ⌘C
   copies it; ⌘F opens a find field whose Return and ⌘G (⇧⌘G back) step through the hits, all highlighted, the
   current one stronger. The thumbnails' column shows for two pages or more; a click shows its page.
4. A locked PDF shows the lock with the same lines; a wrong password adds «The password is incorrect.». Fushi
   opens it at a page's size, not the lock's, since it cannot know it is locked before the reader opens it.
5. Not done: a selection across pages, the current page marked in the thumbnails, a find bar in the title bar as
   Preview's, and Escape in the find field, which closes the panel as everywhere in it.

## Placement

| Open | Frame | Center | Source |
|---|---|---|---|
| nota.txt | (872, 310) 816 × 849 | (1280, 734.5) | `ax wins` |
| imagen.png | (1095, 585) 370 × 299 | (1280, 734.5) | `ax wins` |
| paginas.pdf | (714, 65) 1132 × 1339 | (1280, 734.5) | `ax wins` |
| Fotos | (983, 571) 594 × 328 | (1280, 735) | `ax wins` |
| 3 items, 1st open | (642, 93) 1132 × 1339 | (1208, 762.5) | `ax wins` |
| 3 items, 2nd open | (570, 93) 1132 × 1339 | (1136, 762.5) | `ax wins` |

1. Single-item opens center the panel on the visible frame, whose center is (1280, 735).
2. The two multi-item opens landed off center, each 72 pt further left. The cause is not known.

## Several items

1. With 3 items selected, the panel opens on one item and adds the previous/next arrows and the index sheet button. Apple says "the last item you selected appears first" (https://support.apple.com/guide/mac-help/view-and-edit-files-with-quick-look-mh14119/mac).
2. Pressing «Mostrar hoja de índice» (AXPress) keeps the panel at 1132 × 1339 and shows an `AXList` grid with 2 columns. Each item is an `AXButton` titled with its name, about 489 × 489 for square previews.
3. The selected item has a blue ring, about 3 px. The title shows the selected name at x = 31.
4. In the index sheet the title bar shows only the close button. Full screen, share and open are gone. Source: AX dump, [quick-look-index-sheet.png](../reference/finder-behavior/quick-look-index-sheet.png).
5. The previous/next segments are «Atrás» (Back) and «Adelante» (Forward). Pressing «Adelante» moved to the next item.

![Index sheet](../reference/finder-behavior/quick-look-index-sheet.png)

## Menu title

The live File menu item reads «Vista rápida» (Quick Look, ⌘Y) with 0, 1 and 3 items selected. The menu was opened with AXPress and read while visible, with item height 24. In the same menu, sibling items carry the name: «Comprimir “nota.txt”», «Presentación de diapositivas “nota.txt”». This differs from [finder-menus.md](../finder-menus.md) row 23, which lists «Vista rápida de “humbe”». Source: `axp menuopen`; key `'Quick Look'` → «Vista rápida» in `QuickLook.framework` `Localizable.loctable`.

## Closing

1. AXPress on the close button removes the panel. `ax wins` no longer lists it. `ql.sh` did this before each new open.
2. Pressing Space again also closes the panel, per the Apple Mac User Guide (https://support.apple.com/guide/mac-help/view-and-edit-files-with-quick-look-mh14119/mac) **(not measured: no keyboard events allowed)**.

## Full screen

Measured 2026-12-11 on macOS 27.2: `imagen.png` in Quick Look, the panel's full-screen button pressed through Accessibility, the pointer moved by real events (allowed by the owner for this check). Captures: `fushi-lab/ql-2026-12-11/finder-ql-fullscreen.png` and `finder-ql-fs-*.png`.

1. The panel leaves its window: a black window covers the whole display, the picture is scaled to fit the screen (a 104 pt icon fills its height), and the panel's bar is gone.
2. Moving the pointer shows a glass capsule of controls centered at the screen's foot: its window is 191 × 64 pt with its bottom 72 pt above the screen's edge. It holds Share, a divider, Exit Full Screen (arrows pointing inward) and Close (a circled ×). It is not in the AX tree.
3. The capsule goes 1 to 2 s after the pointer stops (visible 1 s after the last move, gone at 2 s), and comes back with the next move.
4. Exit Full Screen returns to the panel at its size; Close closes Quick Look.
5. Other kinds: see «Kinds». Fushi (`src/quick_look.rs`, `full_screen_preview`) fits a picture, and the platform's thumbnail (a PDF's page), on the black screen, up when it is smaller; text and a table fill the screen with their panel views; the generic layout grows as Finder's.
6. **Several items and the slideshow: not measured.** The bar is gone in full screen, so Fushi puts Back, Forward and Play/Pause first in the capsule. The index sheet stays a panel-only view.

## Light mode

Measured the same day with the Mac in Light: the close and full-screen discs are #343434 with the glyph cut out (#9c9c9c in Dark), the text black; the panel's material is light. Captures: `finder-light-image.png`, `finder-light-generic.png`, `finder-light-blur-onscreen.png`.

## Open and close animation

Measured 2026-12-11 on macOS 27.2, 1x display, with [probe/cap2.swift](probe/cap2.swift) (`f:<wid>`, Finder's windows only) on `imagen.png` (104 pt icon) in a lab window, triggered by Accessibility only: the item's context menu «Vista rápida» (an `AXPress` on the menu item) and the panel's close button. The Finder window lay under another app's window and drew at about 60 Hz; the panel floats above it.

1. **Open.** The panel appears about 550 ms after the press (the preview loads first) at the icon's place and grows to its frame (370 × 300 here) in about 240 ms. Its height from the icon's 104 pt fits cubic-bezier(0.08, 0.89, 0.33, 0.97) over 239 ms (rms 0.9 pt): t50 at 18 ms, t90 at 93 ms, settled at 180 ms. The content is drawn at full opacity from the first frame: a zoom, not a fade.
2. **Close.** About 20 ms after the press the panel shrinks back into the icon in about 200 ms: its height fits cubic-bezier(0.32, 0, 0.60, 1) over 197 ms (rms 0.9 pt), its top edge (0.35, 0.07, 0.53, 1) over 199 ms; t50 at 108 ms. It ends on the icon's picture.
3. **Icon not visible:** not measured.

## What could not be measured

- Light appearance: the system is in Dark mode.
- Space to open and close, arrow keys to step items, ⌘Return for the index sheet, and Option for Rotate Right. These need keyboard events. Apple's guide covers them: https://support.apple.com/guide/mac-help/view-and-edit-files-with-quick-look-mh14119/mac.
- The slideshow (⌥⌘Y): not entered, so its controls were not measured.
- Full screen of a table, a YAML file or an SVG, with several items, or in Light: see «Full screen» and «Kinds».
- Whether the panel hides when Finder is inactive, as the Inspector does: testing it needs another app activated, which was not tried.
- Why the panel did not follow one AX selection change in the lab window while open, yet followed other windows' selections. One trial only, so this is inconclusive.
- Open/close animation: see above.
