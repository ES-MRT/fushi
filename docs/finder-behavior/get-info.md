# Get Info windows

## Goal

Describe the Finder Info window («Obtener información», Get Info), the Inspector («Mostrar inspector», Show Inspector) and the summary window («Obtener resumen de información», Get Summary Info) with enough numbers and strings to rebuild them 1:1 in Fushi.

## Reader and scope

Fushi engineers who build the Info window. Scope: how the window opens, where it goes, its size, title, header, every section and field, value formats, and the permissions table. Out of scope: the File menu items themselves (see [finder-menus.md](../finder-menus.md)), the Finder browser window (see [finder-window.md](../finder-window.md)), and the Quick Look panel (see [quick-look.md](quick-look.md)).

## Inputs and outputs

- Input: a selection of one or more items in a Finder window, then ⌘I, ⌥⌘I or ⌃⌘I.
- Output: one Info window per item (⌘I), one live Inspector panel (⌥⌘I), or one summary window for all items (⌃⌘I).

## System

macOS 27.2.1 (26B131), es-419, Dark appearance, one 2560 × 1440 display at 1x (visible frame 2560 × 1410: menu bar 30 pt, Dock hidden).

## How it was measured

Shared method, probe tool and lab folder: [README.md](README.md#method).

Helper scripts are in `$FX/tools/fx-info/`: `lab.sh` prints the AX index of the lab window; `axp` (source `axp.swift`) reads fonts and colors through `AXAttributedStringForRange`; `crop` and `pngpx.py` and `corner.py` measure screenshots.

1. Open the lab folder and size it: `open "$FX/lab/fx-info"; ax resize fx-info 1100 820`.
2. Switch the lab window to list view so `ax select` works (icon view in macOS 27 has no selectable container): `osascript -e 'tell application "Finder" to set current view of (first window whose name is "fx-info") to list view'`.
3. Open one Info window per item, holding the lock: `lockf -k $FX/finder.lock env FINDER_LOCK_HELD=1 sh -c "osascript -e 'tell application \"Finder\" to activate'; L=\$($FX/tools/fx-info/lab.sh); ax raise \$L; ax select \$L nota.txt; ax menubar 'Archivo>Obtener información' \$L; sleep 1.5; ax wins"`. Items measured: nota.txt, Fotos, imagen.png, Calculadora.app, carta.rtf, documento.pdf, README.md, comprimido.zip, datos.bin, foto.jpg, vacio.txt, Carpeta vacía, and the long name with spaces.
4. Dump and capture each window: `ax tree "Información de nota.txt" "" 12`, `ax shot "Información de nota.txt" $FX/shots/get-info-text-file.png`, `$FX/tools/fx-info/axp com.apple.finder fonts "Información de nota.txt"`.
5. Expand the collapsed sections, dump, then collapse them again: `ax act "Información de nota.txt" @AXDisclosureTriangle=MetaData AXPress` (same for `Name`, `Comments`, `OpenWith`, `Privileges`).
6. Read the menus without choosing anything: `AXMENU_ALL=1 ax menu "Información de nota.txt" 0.37.2` (permissions Action menu), `... 0.36.0.0.1.0` (privilege pop-up), `... @AXPopUpButton="Editor de Texto (predeterminada)"` (Open With).
7. Probe the width limits: `ax resize "Información de nota.txt" 100 300`, then `1000 300`, then back to `265 969`.
8. Multi-selection: `ax select $L carta.rtf README.md documento.pdf`, then `ax menubar 'Archivo>Obtener información' $L`, `'Archivo>Mostrar inspector'` and `'Archivo>Obtener resumen de información' $L`.
9. Read strings: `plutil -p .../Resources/es_419.lproj/InfoWindow*.strings`, `plutil -p .../es_419.lproj/LocalizableMerged.strings | grep IN`, `strings -a .../Base.lproj/InfoWindow*.nib`.
10. Diff the Finder defaults: `defaults read com.apple.finder > before.txt` at the start and `> after.txt` at the end.
11. Close every window: `ax act "Información de nota.txt" @AXCloseButton AXPress`.

## Window

| Fact | Value | Source |
|---|---|---|
| AX role | `AXWindow`, subrole `AXStandardWindow`, identifier `Info` | AX dump |
| Default width | 265 pt | AX dump, [get-info-text-file.png](../reference/finder-behavior/get-info-text-file.png) |
| Width range | 265 to 400 pt (AXSize requests of 100 and 1000 clamp to 265 and 400) | AX resize probe |
| Height | Fits the content; a requested height is ignored. 969 pt for nota.txt with default sections, 1378 pt with all sections open | AX dump |
| Height limit | Stops at the bottom of the visible frame. vacio.txt at y = 124 got height 1316 (bottom = 1440), a 19 pt vertical scroller, and width 273 | AX dump |
| Title bar | 32 pt tall; content starts at y = 32 | AX dump |
| Traffic lights | Close, minimize, zoom, 16 × 16 at x = 8, 31, 54, y = 8; all enabled. No full-screen button | AX dump |
| Proxy icon | 18 × 18 at (81, 6), before the title | AX dump |
| Title text | At x = 100, 16 pt tall, truncated at the tail («Información de Infor…») | AX dump, screenshot |
| Corner radius | About 16 pt | alpha scan of [get-info-text-file.png](../reference/finder-behavior/get-info-text-file.png) |
| Colors (Dark) | Content background rgb(31, 31, 32); title bar rgb(38, 38, 39); section separators rgb(58, 58, 59) | pixel reads of [get-info-text-file.png](../reference/finder-behavior/get-info-text-file.png) |
| Finder deactivated | Info windows stay on screen and in the AX window list | AX window list |

Title format: «Información de nota.txt» (nota.txt Info), key `IN1_V1` «Información de ^1» / "^1 Info" in `LocalizableMerged.strings`. Several items: «Información de varios elementos» (Multiple Item Info), key `IN1_V2`.

![Info window for a text file, default sections](../reference/finder-behavior/get-info-text-file.png)

## Placement

Windows do not cascade. They tile in a row along the top of the visible frame.

| Window | Frame origin | Source |
|---|---|---|
| 1st | (10, 40): 10 pt from the left edge, 10 pt below the menu bar | `ax wins` |
| 2nd to 9th | x grows by 285 (265 width + 20 gap): 295, 580, 865, 1150, 1435, 1720, 2005, 2290; y stays 40 | `ax wins` |
| 10th | (19, 124) | `ax wins` |
| 11th | (304, 124) | `ax wins` |

1. A new window takes the first free slot. After closing windows 5 to 11, the next window opened at (1150, 40). With no window open, the next one opened at (10, 40).
2. ⌘I with several items selected opens one window per item, in list order. carta.rtf, documento.pdf and README.md opened at x = 1150, 1435 and 1720.
3. ⌘I on an item whose Info window is already open brings that window forward. No second window opens.

## Header

| Element | Frame (window coords) | Font and color | Source |
|---|---|---|---|
| Icon | `AXImage` id `Icon`, 44 × 44 at (5, 37); the glyph is a 32 pt icon (document glyph 22 × 28 at (16, 45)) | — | AX dump, pixel scan |
| Name | (48, 40), 159 × 18, one line, truncated at the tail; full name in AXHelp | system bold 13, white | `axp fonts` |
| Size | `headerSizeText`, right edge at x = 258, width fits the text | system 13, white | `axp fonts` |
| «Modificación:» (Modified:) | (48, 59), 73 × 16 | system 11, white 55 % | `axp fonts`; `InfoWindowTaggingHeaderView.strings` 66.title |
| Date | (123, 59), 135 × 16 | system 11, white 55 % | `axp fonts` |
| Tags field | `AXTextField` «editor de etiquetas» (tag editor) in a scroll area at (4, 83), 257 × 33; border lines rgb(52, 52, 52) at y = 83 and 115 | placeholder «Agregar etiquetas…» (Add Tags) | AX dump; `InfoWindowTaggingHeaderView.strings` POw-SX-zUH.placeholderString |

Header size strings: «5 bytes», «474 bytes», «28 KB» (27,660 bytes), «11 KB», «1.5 MB», and «0 KB» for a 0-byte file and for an empty folder. Source: AX dumps.

Header date strings: relative words for recent days, «hoy, 1:44 pm» (today), «ayer, 3:30 pm» (yesterday), «antier, 9:05 am» (day before yesterday); otherwise «15 ene 2025, 12:00 pm». Source: AX dumps.

## Sections

Each section has a disclosure triangle (`AXDisclosureTriangle`, 15 × 15 at x = 6) and a title at x = 21 in system 11 white. The triangle is AppKit's disclosure button: its ink is rgb(128,128,128) in Dark, 8 × 5 px when open. A one-point separator line sits above each section. Source: AX dump, [get-info-text-expanded.png](../reference/finder-behavior/get-info-text-expanded.png).

Pixels of the 2026-12-10 Finder captures (`fushi-lab/compare-2026-12-10`, raw pixels) (the text file's window, 927 tall):

- Separators run the window's width. Closed sections are 20 px apart, a 19 px row and the line.
- The header's icon box is 4 px under the title bar and 5 px in; the name starts right after it. The tag field is a square box 4 px in, 33 px tall, with a 1 px rgb(53,53,53) line and no fill; its placeholder sits at its top left.
- General's labels end at x = 87 and their values start at x = 93; rows are 14 px apart, and a label stays on the first line of a wrapped value. The checkboxes are small (14 px boxes), 20 px apart, 15 px under the rows.
- «Ubicación» starts at the item's volume: «Ext-SSD ▸ Dev ▸ …» for a folder on an external disk.
- Preview's text view is framed: x 15–249, a 2 px rgb(41,41,41) line, the text 9 px in from the frame's edge, an always-shown scroller.

| # | AX id | es-419 | English | Strings | Default | Present for |
|---|---|---|---|---|---|---|
| 1 | `General` | «General:» | General: | `InfoWindowGeneralView` 4.title | expanded | all |
| 2 | `MetaData` | «Más información:» | More Info: | `InfoWindowMoreInfoView` 5.title | collapsed | single items |
| 3 | `Name` | «Nombre y extensión:» | Name & Extension: | `InfoWindowNameView` 5.title | collapsed | all |
| 4 | `Comments` | «Comentarios:» | Comments: | `InfoWindowCommentsView` 126.title | collapsed | single items |
| 5 | `OpenWith` | «Abrir con:» | Open with: | `InfoWindowOpenWithView` 5.title | collapsed | documents only (absent for the folder and the app) |
| 6 | `Preview` | «Vista previa:» | Preview: | `InfoWindowPreviewView` 4.title | expanded | single items |
| 7 | `Privileges` | «Compartir y permisos:» | Sharing & Permissions: | `InfoWindowPermissionsView` 6.title | collapsed | all |

English titles come from `strings -a Base.lproj/InfoWindow*View.nib`.

Expanded state:

1. "Default" above is the state on this Mac before the run, when `com.apple.finder` had no `FXInfoPanesExpanded` key.
2. Toggling a section in any Info window sets the state for windows opened later. Windows already open keep their own state.
3. Finder stores the state in `com.apple.finder` → `FXInfoPanesExpanded` (keys `Comments`, `MetaData`, `Name`, `OpenWith`, `Privileges` appeared after the toggles). Source: defaults diff.

![Info window with every section expanded](../reference/finder-behavior/get-info-text-expanded.png)

## General

Rows are label/value pairs. Labels are right-aligned in a column at x = 13, 77 pt wide. Values start at x = 92, 160 pt wide, and wrap. A one-line row is 14 pt; each extra line adds 14 pt. Font: system 11. Source: AX dump.

| Row | es-419 | English | Strings key | Example values |
|---|---|---|---|---|
| Kind | «Clase:» | Kind: | e47-fn-sRz | «Documento de texto sin formato», «Carpeta», «Imagen PNG», «Aplicación», «Documento RTF», «Documento PDF», «Archivo ZIP», «Archivo MacBinary», «Markdown Document» (not localized) |
| Size | «Tamaño:» | Size: | evJ-mS-qpx | see formats below; value color white 85 % |
| Where | «Ubicación:» | Where: | 8C4-bd-mis | «Macintosh HD ▸ private ▸ tmp ▸ …» joined by « ▸ » (`IN_G2`); 6 lines here |
| Created | «Creación:» | Created: | fFF-8N-g0F | «27 nov 2026, 1:44 pm» |
| Modified | «Modificación:» | Modified: | fBB-wo-vu6 | «15 ene 2025, 12:00 pm» |
| Version (apps) | «Versión:» | Version: | r8D-oa-vcg | «1.0» |

General dates are always absolute (no «hoy»/«ayer»). Keys are in `InfoWindowGeneralView.strings`.

Size formats (AX dumps; keys in `LocalizableMerged.strings`):

| Item | Value | Key |
|---|---|---|
| 5-byte file | «5 bytes (4 KB en el disco)» | `IN_G1` «^1 (^0 en el disco)» / "^1 (^0 on disk)" |
| 27,660-byte image | «27,660 bytes (29 KB en el disco)» | `IN_G1` |
| 1.5 MB file | «1,536,000 bytes (1.5 MB en el disco)» | `IN_G1` |
| 0-byte file | «0 bytes (0 bytes en el disco)» | `IN_G1` |
| Folder with 1 file | «2 bytes (4 KB en el disco) para 2 elementos» | `IN_G4` «^1 (^0 en el disco) para ^2» |
| Empty folder | «0 bytes (0 bytes en el disco) para 1 elemento» | `IN_G4` |
| 3 documents | «720 bytes (12 KB en el disco)» | `IN_G1` |

The folder item count includes the folder itself: Fotos holds one file and shows «2 elementos». Thousands use a comma and decimals a point.

Checkboxes sit at x = 75, 20 pt apart, below the rows:

| Item type | First checkbox | Second checkbox |
|---|---|---|
| Document | «Plantilla» (Stationery pad), 1071.title | «Bloqueado» (Locked), 1073.title |
| Folder | «Carpeta compartida» (Shared folder), 1069.title | «Bloqueado» |
| App | «Impedir App Nap» (Prevent App Nap), 1376.title | «Bloqueado» |

## Other sections

More Info (`MetaData`):

1. While it loads, it shows a busy indicator and «Descargando…» (Fetching…), key `IN_MD1`.
2. Then it lists Spotlight rows. Every item showed «Última apertura:» (Last opened) with a full date.
3. carta.rtf showed three rows: «Última apertura:», «Creación del contenido:» (Content created), «Modificación del contenido:» (Content modified). The label column widened to 147 pt and the dates shortened to «25/11/26».

Name & Extension (`Name`):

1. A text field at (11, y), 243 × 26, holds the full name with extension, for example «Calculadora.app».
2. Checkbox «Ocultar extensión» (Hide extension), `InfoWindowNameView` 82.title. It is disabled for folders, and checked and disabled for the app.
3. With several items the field shows «3 elementos» and is disabled.

Comments (`Comments`): an empty `AXTextArea` in a scroll area at (4, y), 257 × 46.

Open with (`OpenWith`):

1. A pop-up button at (14, y), 237 × 22, shows the app plus «(predeterminada)» (default) in secondary color, for example «Editor de Texto (predeterminada)».
2. Below it is the text «Usar esta aplicación para abrir todos los documentos de este tipo.» (Use this application to open all documents like this one.), 237 × 30, key `IN8_V1`. With several items it is «…de estos tipos.», key `IN8_V2`.
3. Next is the button «Cambiar todo…» (Change All…), 102 × 22, disabled until the pop-up changes. Key `InfoWindowOpenWithView` 131.title.
4. Pop-up menu order: the default app with ✓, separator, other apps A→Z, separator, «App Store…», «Otro…» (Other…). Source: `ax menu`.

Preview (`Preview`):

- Text file: a scrolling text view, 233 × 480 at x = 16, in Menlo 11.
- Image: a square scroll area, 233 × 233.
- Folder and app: the 128 × 128 icon, centered at x = 69.
- The view is a Quick Look preview view (`TQLPreviewViewWrapper` in `InfoWindowPreviewView.nib`). See [quick-look.md](quick-look.md).

## Sharing & Permissions

Source: AX dump, [get-info-text-expanded.png](../reference/finder-behavior/get-info-text-expanded.png), `InfoWindowPermissionsView.strings`.

1. Summary line at (13, y), 239 × 16: «Puedes leer y escribir» (You can read and write, `IN_S7`). The app bundle showed «Tienes acceso personalizado» (You have custom access, `IN_S12.2`).
2. The table sits in a scroll area at x = 14, 236 × 113. The header is 28 pt and rows are 16 pt. The area shows 3 filled rows plus empty striped rows.
3. Columns: «Nombre» (Name, 64.headerCell) and «Privilegio» (Privilege, 65.headerCell), 117 pt each.
4. Each row has an icon (24 × 11 frame) and a name. The icon is «cuenta» (account) for the user and «Dos personas, con relleno» (two people, filled) for groups. The privilege column holds a pop-up, 113 × 16.
5. Rows for a file in the lab: «humbe (Yo)» (" (Me)", `IN_S25`) «Leer y escribir» (Read & Write); «wheel» «Sólo leer» (Read only); «everyone» «Sólo leer».
6. The privilege pop-up for the owner of a file listed «Leer y escribir» ✓ and «Sólo leer». The strings file also has «Sólo escribir (Buzón de entrega)» (Write only (Drop Box)) and «Sin acceso» (No Access).
7. Below the table is a segmented control at (14, y), 80 × 22. «+» has description «agregar» and tooltip «Agregar» (Add). «−» has description «eliminar» and tooltip «Eliminar» (Remove), and is disabled. The action menu button has description «Más» and tooltip «Acción» (Action), and is 35 × 20.
8. While locked, the action menu showed only «Restaurar cambios» (Revert changes), disabled. The strings also hold «Aplicar a los elementos incluidos…» (Apply to enclosed items…) and «Convertir a “^0” en el propietario» (Make “^0” the owner).
9. The lock is an `AXCheckBox` toggle, description «bloquear» (lock), 20 × 20, right-aligned at x = 232. Its value was 1 (locked) in every window.

## Inspector (⌥⌘I)

Source: AX dumps, [get-info-inspector-multi.png](../reference/finder-behavior/get-info-inspector-multi.png), defaults diff.

| Fact | Value |
|---|---|
| AX role | `AXWindow`, subrole `AXFloatingWindow`, identifier `Info inspector` |
| Frame | (10, 40), 265 wide, height fits the content (721 for 3 documents) |
| Title bar | 24 pt; traffic lights 12 × 12 at x = 7, 24, 41, y = 7; proxy icon 14 × 14; title 14 pt tall |
| Title | Follows the selection: «Información de varios elementos», then «Información de foto.jpg», then «Información de Fotos», in the same window (same CG window id) |
| Live | It shows the selection of the frontmost Finder browser window, not only the window it was opened from |
| Hides | It leaves the screen and the AX window list while Finder is inactive, and returns when Finder activates |
| Menu | While it is open, the File menu item reads «Ocultar inspector» (Hide Inspector, `N34`) |
| Saved position | `com.apple.finder` → `InspectorWindow.Location = "{10, 40}"` |

Inspector content for 3 documents:

1. The header icon is «varios documentos» (multiple documents). The name reads «3 elementos» (`IN3_V2` "^0 items") and the size «720 bytes».
2. The date reads «15 de ene de 2025 – 26 de nov de 2026», a range with an en dash, truncated at the tail.
3. General shows «3 documentos», «720 bytes (12 KB en el disco)», Ubicación, Creación and Modificación as date ranges, then «Plantilla» and «Bloqueado».
4. Sections: General, Nombre y extensión, Abrir con, Compartir y permisos. More Info, Comments and Preview are absent.

![Inspector with three documents](../reference/finder-behavior/get-info-inspector-multi.png)

## Summary window (⌃⌘I)

1. ⌃⌘I with 3 items opens one `AXStandardWindow` titled «Información de varios elementos». Source: `ax wins`.
2. It took the next free slot, (1150, 40), at 265 × 729.
3. Its title bar matches the Info window (32 pt, 16 pt traffic lights). Its content matches the Inspector content above.

## Per-type differences

| Item | Kind | Extra row | First checkbox | Open with | Preview | Source |
|---|---|---|---|---|---|---|
| nota.txt | Documento de texto sin formato | — | Plantilla | yes | text, 233 × 480 | [get-info-text-file.png](../reference/finder-behavior/get-info-text-file.png) |
| Fotos | Carpeta | — | Carpeta compartida | no | icon 128 | [get-info-folder.png](../reference/finder-behavior/get-info-folder.png) |
| imagen.png | Imagen PNG | — | Plantilla | yes | image 233 × 233 | [get-info-image.png](../reference/finder-behavior/get-info-image.png) |
| Calculadora.app | Aplicación | Versión | Impedir App Nap | no | icon 128 | [get-info-app.png](../reference/finder-behavior/get-info-app.png) |

![Folder](../reference/finder-behavior/get-info-folder.png)
![App bundle](../reference/finder-behavior/get-info-app.png)
![Image](../reference/finder-behavior/get-info-image.png)

## What could not be measured

- Light appearance: the system is in Dark mode.
- Image metadata rows in More Info, such as «Dimensiones» (Dimensions, `IN_MD3`) and «Resolución» (Resolution, `IN_MD4`). Spotlight does not index `/private/tmp`, so the lab images showed only «Última apertura:» **(not measured)**.
- Unlocking the lock, editing privileges, adding or removing users, and the folder privilege menu. These need authentication and would change permissions **(not measured)**. Apple describes the flow at https://support.apple.com/guide/mac-help/change-permissions-for-files-folders-or-disks-mchlp1203/mac.
- The row-wrap rule for the 10th window and later: only one sample, (19, 124) **(not measured beyond that)**.
- Open and close animations of Info windows; [animations.md](animations.md) does not cover them.
- Whether the summary window updates live with the selection **(not measured)**.
- General Get Info steps from Apple: https://support.apple.com/guide/mac-help/mchlp1774/mac.
