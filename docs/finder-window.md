# Finder main window reference

## Goal

This file records the anatomy of one Finder browser window on one Mac, with measured numbers, so an engineer can rebuild it 1:1 in a Rust toolkit. The menu bar is in `finder-menus.md`.

## Reader and scope

The reader is an engineer who rebuilds the Finder window in Fushi. The scope is one browser window in icon view: frame, traffic lights, title, toolbar, sidebar, content, path bar and status bar.

## Inputs and outputs

- Inputs: the running Finder window (Accessibility), its screenshot, Finder's strings files, and `defaults read com.apple.finder`.
- Outputs: this file and `docs/reference/finder-window-dark.png`.

## System

- macOS 27.2.1, build 26B131 (`sw_vers`).
- System language es-419. Keyboard layout "Spanish - ISO".
- Appearance: **Dark**. Light appearance was not available without changing a system setting, so no light capture exists.
- Display scale 1x. One point is one pixel in the screenshot.

## State at capture time

- No Finder window was on the current Space, so I opened one with `open ~`. It shows the home folder "humbe".
- Window id 1079. Screen frame x=628, y=214 (top-left origin), 907 × 859 pt.
- Icon view. Nothing selected. "Use Groups" is on, grouped by Kind.
- Sidebar, toolbar and path bar are visible. Status bar and tab bar are hidden.
- Sidebar icon size is the system default (no `NSTableViewDefaultSizeMode` override).

## How the data was obtained

1. **Accessibility tree.** A Swift tool walks the main window (`AXWindows`, the one with `AXMain = true`). For every element it prints `AXRole`, `AXSubrole`, `AXIdentifier`, `AXTitle`, `AXDescription`, `AXHelp`, `AXValue`, `AXEnabled`, `AXSelected`, `AXDisclosureLevel`, the actions, `AXPosition` and `AXSize`. Positions are converted to window-relative points (element position minus window position).

   ```swift
   let w = (a(app, "AXWindows") as! [AXUIElement]).first { (a($0, "AXMain") as? Bool) == true }!
   let o = pt(w)                                   // window origin, screen points
   func dump(_ e: AXUIElement, _ d: Int) { print(role(e), pt(e) - o, sz(e)); kids(e).forEach { dump($0, d + 1) } }
   ```

2. **Toolbar menus.** The tool sends `AXShowMenu` to the Group and Action buttons, reads the `AXMenu` child, then closes it with `AXCancel` and Escape.
3. **Screenshot.** A `CGWindowListCopyWindowInfo` snippet gives the window id. Then `screencapture -x -o -l 1079 docs/reference/finder-window-dark.png` saves the window without a shadow.
4. **Pixel probes.** A small Python PNG reader measures things AX does not expose: icon boxes, capsule extents, the selection pill and the corner radius.
5. **English names.** Spanish strings were matched to English through Finder's `LocalizableMerged.strings`, `Toolbar.nib`, `SidebarView.nib`, `StatusBar.nib`, `ListView.nib` and AppKit loctables (same method as `finder-menus.md`).
6. **Defaults (read only).** `defaults read com.apple.finder StandardViewSettings` gives the icon view defaults.

## What could not be read

- **Light appearance.** The Mac is in Dark mode. The screenshot is dark: `docs/reference/finder-window-dark.png`. `finder-window.png` (light) was not created.
- **List view column headers.** The window is in icon view. I did not switch views, because that changes the folder's saved view. `ListView.nib` defines these columns: Name, Date Modified, Date Created, Date Added, Date Last Opened, Size, Kind, Version, Comments, Tags, Shared By, Last Modified By, Invitation Status, iCloud Status. Which columns are visible by default was not read.
- **Status bar.** It is hidden. AX still reports its frame just below the window (numbers below), but it was not seen drawn.
- **The view switcher menu.** `AXShowMenu` on the view popup returned no `AXMenu` child.
- **Corner radii of capsules and the selection pill.** These were not measured. The window corner radius was estimated from the alpha channel.
- **Fonts and colors.** AX exposes no font. Colors were measured in Dark mode only.

## Window

| Property | Value |
|---|---|
| Size | 907 × 859 pt |
| Corner radius | About 16 pt. It is a continuous corner: row 0 becomes opaque at x=15, row 8 at x=2, row 16 at x=0. |
| Title bar | No separate title bar. The toolbar is unified with it. |
| Toolbar band | y=0–52, full width (`AXToolbar` 907 × 52). |
| Sidebar | x=0–229, full height. It also runs under the traffic lights (y=0–52). |
| Sidebar/content divider | `AXSplitter` at x=228, 1 pt wide, value 228, from y=52 down. |
| Content column | x=229–907. |
| Colors (Dark) | Sidebar and toolbar band: rgb(38,38,38). Content and path bar: rgb(30,30,30). Sidebar selection: rgb(67,67,67). |

### Traffic lights

All three are 16 × 16 pt hit areas. Their centers sit at y=26, the vertical center of the 52 pt toolbar band.

| Button | AXSubrole | Position | Size |
|---|---|---|---|
| Close | AXCloseButton | (18, 18) | 16 × 16 |
| Minimize | AXMinimizeButton | (41, 18) | 16 × 16 |
| Full screen | AXFullScreenButton | (64, 18) | 16 × 16 (inner circle group 14 × 14 at (65, 19)) |

The pitch is 23 pt. AX order is Close, Full screen, Minimize. The full-screen button also has the `AXZoomWindow` action.

### Window title

- It is an `AXStaticText` child of the window (not of the toolbar). Value "humbe".
- AX frame: (314, 0), 261 × 52. It fills the gap between Back/Forward and the view popup.
- Drawn text starts at x=322, left-aligned, bold, vertically centered (about y=26).
- It has the `AXPress` action.

## Toolbar

Each AX toolbar item spans the full band height (52 pt). The visible controls are glass capsules, all 36 pt tall (y=8–43). The table lists the AX item frames, then the visible capsule measured in the screenshot.

| # | Item | AXRole (subrole) | AXDescription (es → en) | AXHelp (es → en) | AX frame | Visible capsule |
|---|---|---|---|---|---|---|
| 1 | Back/Forward | AXGroup → AXGroup "Atrás/Adelante" (Back/Forward) | — | Mostrar las carpetas visualizadas previamente → See folders you viewed previously | (233,0) 81 × 52. Inner group (236,7) 75 × 38. | x=236–311 (75), one capsule with a divider |
| 1a | Back | AXButton (AXSegment) | atrás → back | — | (238,9) 36 × 36. Disabled. | left half, chevron ‹ |
| 1b | Forward | AXButton (AXSegment) | adelante → forward | — | (274,9) 37 × 36. Disabled. | right half, chevron › |
| — | Title | AXStaticText (window child) | "humbe" | — | (314,0) 261 × 52 | text from x=322 |
| 2 | View | AXGroup → AXPopUpButton | visualización como íconos → icon view. Value "Como íconos" (as Icons). | Mostrar elementos como íconos, como lista, como columnas o como galería → Show items as icons, in a list, in columns, or in a gallery | group (575,0) 49 × 52. Popup (578,7) 47 × 38. | x=578–625 (47). Grid glyph plus an up/down chevron. |
| 3 | Group | AXMenuButton | Grupo → Group | Modificar los grupos de los elementos (mantener presionada la tecla Opción para cambiar el orden) → Change the item grouping (hold down Option to change the sort) | (632,0) 47 × 52 | x=631–680 (49). Group glyph plus a down chevron. |
| 4 | Share | AXButton | Compartir → Share | Compartir los elementos seleccionados → Share the selected items | (687,0) 36 × 52. Disabled. | shared capsule x=686–799 (113) |
| 5 | Edit Tags | AXButton | Editar etiquetas → Edit Tags | Editar etiquetas → Edit Tags | (723,0) 38 × 52. Disabled. | same shared capsule |
| 6 | Action | AXMenuButton | Acción → Action | Realizar tareas con los elementos seleccionados → Perform tasks with the selected items | (761,0) 37 × 52 | same shared capsule, "…" glyph |
| 7 | Keka | AXMenuButton | Keka | Keka | (806,0) 53 × 52 | x=805–856 (51). App icon plus a down chevron. **Third-party item (the Keka app), not stock Finder.** |
| 8 | Search | AXGroup → AXButton (AXSearchField) | Buscar → Search | — | group (859,0) 44 × 52. Button (862,7) 38 × 38. | circle x=862–900 (38), magnifier glyph. Collapsed. It expands into a field when clicked. |

Gaps between capsules: 6 pt (625→631, 680→686, 799→805, 856→862). The right margin after Search is 7 pt.

Every toolbar item has the actions "Desplazar a la posición anterior/siguiente" (move left/right) and "Eliminar de la barra de herramientas" (remove from toolbar), plus `AXShowMenu` on the toolbar for customization.

### Group menu (toolbar item 3)

The menu frame is 196 × 261 pt. Items are 24 pt tall and separators 11 pt. Same items as View ▸ Group By, without shortcuts:

None (Ninguno) · separator · Name (Nombre) · Kind (Clase) ✓ · Application (Aplicación) · Date Last Opened (Fecha de última apertura) · Date Added (Fecha en que se agregó) · Date Modified (Fecha de modificación) · Date Created (Fecha de creación) · Size (Tamaño) · Tags (Etiquetas)

### Action menu (toolbar item 6)

The menu frame is 282 × 200 pt. AX order, nothing selected:

| # | English | es-419 | Notes |
|---|---|---|---|
| 1 | New Folder | Nueva carpeta | |
| 2 | Open in New Tab | Abrir en una pestaña nueva | |
| 3 | — | — | separator |
| 4–6 | (untitled) | (untitled) | 3 untitled items (`_popUpItemAction:`), 24 pt frames. Their content is unknown. |
| 7 | Get Info | Obtener información | |
| 8 | Show Inspector | Mostrar inspector | ⌥ alternate (mask ⌥) |
| 9 | Get Summary Info | Obtener resumen de información | ⌃ alternate |
| 10 | Quick Look “humbe” | Vista rápida de “humbe” | |
| 11 | Slideshow “humbe” | Presentación de diapositivas “humbe” | ⌥ alternate |
| 12 | Copy “humbe” as Pathname | Copiar “humbe” como ruta de acceso | ⌥ alternate |
| 13 | — | — | separator |
| 14–15 | (untitled) | (untitled) | 2 untitled 24 pt items. They are probably the tag dots and "Tags…", as in File. Not verified. |
| 16 | Use Groups | Usar grupos | ✓ |
| 17 | Group By | Agrupar por | submenu, same as View ▸ Group By |
| 18 | Sort Groups By | Ordenar grupos por | ⌥ alternate, submenu |
| 19 | Show View Options | Mostrar opciones de visualización | |
| 20–22 | (untitled) | (untitled) | zero-height items, not drawn |

## Sidebar

- `AXScrollArea` (0,52) 229 × 807 contains an `AXOutline`. Its AXDescription is "barra lateral" (sidebar).
- One `AXColumn` (`AutomaticTableColumnIdentifier.0`) at x=10, 209 wide. Cells span x=10–219.
- Item rows are **32 pt** tall, edge to edge (no gap between items), at the default sidebar icon size; SwiftUI's `List` rows are 28 pt. Rechecked on macOS 27.3 (2026-12-21): rows 32 pt, glyphs the same size as Fushi's (Downloads 17 × 17).
- Section header rows have a 19 pt AX frame. Each starts 13 pt below the previous row, so a header takes a 32 pt slot with the label at the bottom.
- Item label text frame: x=45, width 167, height 18. It sits 7 pt below the row top.
- Header label text frame: x=15, width 211, height 21. `AXIdentifier` is `xSidebarHeader`. The header is small, gray and semibold in the screenshot.
- Icons are not in the AX tree. In the screenshot, each item has an SF Symbol icon, about 17 × 17 pt, in x≈19–40, vertically centered in the row (e.g. Applications: x=20, y=124, 18 × 16, in row 116–148). Tint: accent blue for Favorites, gray for Locations.
- Selected row: a rounded pill over the cell frame, x=10–219, y=500–531 (32 tall), rgb(67,67,67) in Dark mode. Selected text and icon stay white.
- The section header rows have `AXShowDefaultUI` / `AXShowAlternateUI` (the hover disclosure chevron).

### Rows in order

Level 0 = section header or top item. Level 1 = item inside a section. y is the row top.

| # | Kind | es-419 | English | Level | Row y | Height | Text x | Notes |
|---|---|---|---|---|---|---|---|---|
| 1 | item | Recientes | Recents | 0 | 52 | 32 | 45 | Top item without a section. Icon: clock. |
| 2 | header | Favoritos | Favorites | 0 | 97 | 19 | 15 | Expanded (`AXDisclosing` true) |
| 3 | item | Aplicaciones | Applications | 1 | 116 | 32 | 45 | |
| 4 | item | Funeraria | (user folder) | 1 | 148 | 32 | 45 | User data |
| 5 | item | Financiera | (user folder) | 1 | 180 | 32 | 45 | User data |
| 6 | item | Descargas | Downloads | 1 | 212 | 32 | 45 | |
| 7 | item | Videos | Movies | 1 | 244 | 32 | 45 | |
| 8 | item | Escritorio | Desktop | 1 | 276 | 32 | 45 | |
| 9 | item | Documentos | Documents | 1 | 308 | 32 | 45 | |
| 10 | item | Música | Music | 1 | 340 | 32 | 45 | |
| 11 | item | Imágenes | Pictures | 1 | 372 | 32 | 45 | |
| 12 | header | Ubicaciones | Locations | 0 | 417 | 19 | 15 | Expanded |
| 13 | item | iCloud Drive | iCloud Drive | 1 | 436 | 32 | 45 | |
| 14 | item | OneDrive | OneDrive | 1 | 468 | 32 | 45 | File Provider location |
| 15 | item | humbe | (home folder) | 1 | 500 | 32 | 45 | **Selected** (the current folder) |
| 16 | item | Macintosh HD | Macintosh HD | 1 | 532 | 32 | 45 | |
| 17 | item | "  " | (volume named two spaces) | 1 | 564 | 32 | 45 | Ejectable. Text frame width 149. Eject `AXButton` "Expulsar"/"expulsar" (Eject) at (197,575), 14 × 11. |
| 18 | item | Basurero | Trash | 1 | 596 | 32 | 45 | |
| 19 | header | Etiquetas | Tags | 0 | 641 | 19 | 15 | Collapsed (`AXDisclosing` false). No tag rows shown. |

## Content area

- `AXSplitGroup` (0,0) 907 × 859 holds the content column.
- `AXScrollArea` (229,52) 678 × 779. It ends at y=831, where the path bar starts.
- The view is an `AXList` with subrole `AXCollectionList`, `AXIdentifier` "IconView" and description "visualización como íconos" (icon view). Orientation horizontal.
- It is not an `AXOutline` or `AXBrowser`. List view and column view were not captured (see "What could not be read").

### Icon view (grouped by Kind)

- Each group is an `AXList` (`AXSectionList`). Here there is one: "Carpetas" (Folders), (229,52) 678 × 365.
- Group header: `AXGroup` (229,52), 678 × 32.
  - Label `AXStaticText` "Carpetas" at (247,57), 68 × 21. Bold, about 15 pt.
  - `AXButton` `groupDisclosureButton` "Mostrar menos" (Show Less) at (804,60), 85 × 16. Small gray text, right-aligned.
  - A hairline under the header at about y=84.
- Items: `AXGroup` → `AXImage` (actions `AXOpen`, `AXShowMenu`). The 104 × 104 frame covers the icon only.
  - Columns at x=244, 372, 500, 628, 756 (pitch 128).
  - Rows at y=100 and 265 (pitch 165).
  - The label is centered under the icon. Its baseline is about 16 pt below the frame (text at about y=213–228 for row 1). It is not a separate AX element.
- Icon view defaults (`StandardViewSettings` → `IconViewSettings`): iconSize 104, gridSpacing 54, text size 12, labelOnBottom 1, arrangeBy none, showIconPreview 1.
- Items in order (row-major): Aplicaciones (Applications), Descargas (Downloads), Documentos (Documents), Escritorio (Desktop), Imágenes (Pictures) / Música (Music), OneDrive (alias badge), Público (Public), src, Videos (Movies).

## Path bar (visible)

- `AXList`, description "ruta" (path). Frame (234,830), 664 × 30.
- The bar spans the content column only (x=229–907, y≈830–859). It is not under the sidebar. Its top edge is at y=830. Background rgb(30,30,30).
- Segments are `AXStaticText` with `AXOpen` and `AXShowMenu`, each 28 pt tall. Each has a small icon, then the name, then a "›" separator.

| # | Value | English | Position | Size |
|---|---|---|---|---|
| 1 | Macintosh HD | Macintosh HD | (235,831) | 107 × 28 |
| 2 | Usuarios | Users | (342,831) | 80 × 28 |
| 3 | humbe | (home) | (422,831) | 64 × 28 |

- The path starts at the folder's disk: «Macintosh HD» for the startup disk, the volume itself for another one («Ext-SSD ▸ Dev ▸ src», with the volume's icon), never «Volumes». With one item selected the item ends the path («… ▸ sweep ▸ note-a.txt»); with several, the folder does (AX, macOS 27.2, 2026-11-30).
- When the path does not fit, the leading segments shrink to their icon and chevron (29 pt), and a cut name fades out (`AXStaticText` widths at 1000 and 800 pt windows, same date).

## Status bar (hidden)

AX reports it even while hidden. It sits just below the window bottom edge.

- `AXUnknown` with `AXIdentifier` `statusBar`, (229,859), 678 × 28.
- `statusBarText`: "10 elementos, 60.44 GB disponible(s)" (10 items, 60.44 GB available), (457,865), 210 × 16. Centered.
- `AXSlider` "redimensionar ícono" (resize icon), (810,865), 82 × 16, value 44. The thumb (`AXValueIndicator`) is at (835,866), 18 × 14.

With a selection it counts it: «1 de 15 seleccionado, 260.56 GB disponible(s)», «2 de 15 seleccionados, …» (`statusBarText`, macOS 27.2, 2026-11-30; Finder's strings `SB_1ofN_V1` and `SB18`).

When shown, it takes 28 pt at the bottom of the content column, and the window grows by 28 pt (measured 2026-11-30, 1000 × 560 window, Dark). Its top row is a black (0,0,0) line; 27 pt of content colour follow. The path bar sits right on it with no gap: its own top line is two rows, (49,51,48) over (58,61,56), and it is 29 pt with that line. Both lines end at the preview pane's divider.

## Screenshot

`docs/reference/finder-window-dark.png`: 907 × 859 px, Dark appearance, no shadow, transparent corners.
