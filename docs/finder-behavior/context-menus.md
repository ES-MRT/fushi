# Finder context menus

## Goal

This file records Finder's context menus on one Mac: the items, their order, separators, enabled state, submenus, Option and Control alternates, and the strings key of every title. An engineer rebuilds them 1:1 in Fushi from it.

## Reader and scope

The reader is an engineer who builds Fushi's context menus. The scope is the menus a secondary click opens in a Finder window: empty space (icon and list view), single items by kind (file, image, PDF, app, zip, folder, alias), multiple selections, column view and gallery view, the sidebar and the path bar. Menu geometry (item height, separator height, padding) and every menu bar item are in [docs/finder-menus.md](../finder-menus.md); this file does not repeat them. Rename, duplicate, alias and trash flows are in [item-flows.md](item-flows.md).

## Inputs and outputs

- Inputs: the running Finder (Accessibility), `Finder.app/Contents/Resources/{es_419,en}.lproj/LocalizableMerged.strings`, `Base.lproj/ArrangeByMenu.nib`, `LaunchServices.framework/Resources/{es_419,en}.lproj/OpenWith.strings`, `AppKit.framework/Resources/*.loctable`, service bundles' `ServicesMenu.strings`.
- Output: this file and the screenshots `docs/reference/finder-behavior/context-menus-*.png`.

## System

macOS 27.2.1 (26B131), es-419, Dark appearance, 1x display; Finder was often not the frontmost app.

## How it was measured

Shared method, probe tool and lab folder: [README.md](README.md#method).

1. Opened own lab windows: `open "$FX/lab/fx-menus"`, then `ax move fx-menus 1420 300` and `ax resize fx-menus 1100 1120`. A second window on an empty folder gave the list-view empty space: `mkdir $FX/lab/fx-menus/fxm-vacia; open …/fxm-vacia`.
2. Switched views with Finder AppleScript: `tell application "Finder" to set current view of (Finder window "fx-menus") to icon view` (and `list view`).
3. Read each menu with `AXMENU_ALL=1 AXMENU_FRAMES=1 ax menu fx-menus @AXImage=nota.txt` (icon view) or `@AXTextField=nota.txt` (list view row). Empty space: `ax menu fx-menus @AXCollectionList` and `ax menu fxm-vacia 0.2.0.0` (list outline).
4. A helper (`$FX/tools/fx-menus/mshot.swift`) sends `AXShowMenu`, prints each root item's `AXIdentifier` and `AXMenuItemCmdModifiers`, optionally opens one submenu with `AXPress` on its title and prints its items with frames, captures the menu with `screencapture -x -R<frame>`, then sends `AXCancel`. `MSHOT_TREE=Etiquetas` dumps the Tags row's AX subtree.
5. Multiple selection: list view, `ax select fx-menus nota.txt README.md` (sets `AXSelectedRows`), then the menu on `@AXTextField=nota.txt`. `ax select` does not work in icon view on this build (see What could not be measured).
6. Titles were matched to keys with `$FX/tools/fx-menus/lk.py` (joins es_419 and en `LocalizableMerged.strings`, nib strings and AppKit loctables) and `sfind.py` for other frameworks.

Note on `AXShowMenu`: Finder opens the menu at the element's top-left area for big containers (collection list, outline, sidebar) and at the center for an icon. On a list-view outline the point lands on row 0, so the list-view empty-space menu needs an empty folder. The sidebar menu always targets its first row ("Recientes").

## Conventions

- "Alt ⌥" means an alternate item: same frame as the item above, hidden until the modifier is held. AX modifier bits: 2 = ⌥, 4 = ⌃, 1 = ⇧, 8 = no ⌘ (context items have no key equivalents, so ⌥ shows as `mods=10`, ⌃ as `12`, ⌥⇧ as `11`).
- Keys are from `LocalizableMerged.strings` unless another file is named.
- `^1` is the item name in quotes, `^0` the item count.
- No context item shows a keyboard shortcut.
- Every item was enabled unless marked disabled.

## Empty space, icon view

Source: `ax menu fx-menus @AXCollectionList`, `mshot` with `MSHOT_MODS=1`, screenshot [context-menus-icon-empty-sortby.png](../reference/finder-behavior/context-menus-icon-empty-sortby.png) (Sort By open).

| # | English | es-419 | Key | AX id | Notes |
|---|---|---|---|---|---|
| 1 | New Folder | Nueva carpeta | N156 | `cmdNewFolderAtMouseLocation:` | Creates the folder at the click point. |
| 1a | Paste Item / Paste ^0 Items | Pegar elemento / Pegar ^0 elementos | N49_V2 / N49_V3 | — | Only while the clipboard holds files (AX read of a lab window, 2026-11-29). |
| 1a⌥ | Paste Item Exactly | Pegar elemento exactamente | N62_V2 | — | Alt ⌥. |
| — | separator | | | | |
| 2 | Get Info | Obtener información | N165 | `cmdShowStaticInfo:` | |
| 2⌥ | Show Inspector / Hide Inspector | Mostrar inspector / Ocultar inspector | N33 / N34 | `cmdShowInspector:` | Alt ⌥. Reads "Ocultar inspector" while an Inspector is open. |
| — | separator | | | | |
| 3 | View ▸ | Visualización ▸ | TL8 | `_NS:192` | Submenu: as Icons / as List / as Columns / as Gallery (Como íconos / Como lista / Como columnas / Como galería, TL41–TL44). The current view has ✓. No shortcuts shown. |
| 4 | Use Groups | Usar grupos | N148.2 | `cmdUseGroupsOrStacks:` | ✓ when groups are on (off here). |
| 5 | Sort By ▸ | Ordenar por ▸ | N149.1 | — | Submenu below. Read with groups off only. |
| 6 | Clean Up | Alinear | N169.3 | — | Icon view only; absent in an empty folder. No ⌥ alternate. |
| 7 | Clean Up By ▸ | Alinear por ▸ | N169.3.2 | — | Icon view only; absent in an empty folder. Submenu: Name, Kind, Date Modified, Date Created, Size, Tags (Nombre, Clase, Fecha de modificación, Fecha de creación, Tamaño, Etiquetas). |
| 8 | Show View Options / Hide View Options | Mostrar opciones de visualización / Ocultar opciones de visualización | N35 / N36 | `cmdToggleViewOptions:` | Title flips while the View Options panel is open. |
| — | separator | | | | |
| 9 | Import from iPhone ▸ | Importar desde iPhone ▸ | not in Finder strings | `NSMenuItemImportFromDeviceIdentifier` | Continuity Camera, added by AppKit. Submenu: device name header (disabled), Take Photo (Tomar foto), Scan Documents (Escanear documentos), Add Sketch (Agregar dibujo). Present only when a device is nearby (not measured). |

Sort By submenu, icon view (`ArrangeByMenu.strings` / `ArrangeByMenu.nib`):

| # | English | es-419 | Key | Notes |
|---|---|---|---|---|
| 1 | None | Ninguno | ArrangeByMenu 110 | ✓ here. Hidden in list view (nib binding `viewSettings.sortByNoneSupported`). |
| — | separator | | | |
| 2 | Snap to Grid | Alinear con cuadrícula | ArrangeByMenu 144 | Icon view only. |
| — | separator | | | |
| 3–10 | Name, Kind, Date Last Opened, Date Added, Date Modified, Date Created, Size, Tags | Nombre, Clase, Fecha de última apertura, Fecha en que se agregó, Fecha de modificación, Fecha de creación, Tamaño, Etiquetas | ArrangeByMenu 108, 119, 116, 115, 114, 113, 112, 111 | Radio group; the current sort has ✓. |

The empty-space menu has no Services submenu and no Tags row.

## Empty space, the desktop

Source: the strings below, read on macOS 27.2.1, and Apple's pages ([mchlp2209](https://support.apple.com/guide/mac-help/mchlp2209/mac), [mh35846](https://support.apple.com/guide/mac-help/mh35846/mac)). No source transcribes the menu, so its order is a reconstruction and waits for one right click ([desktop.md](../desktop.md) §7).

| # | English | es-419 | Key | Notes |
|---|---|---|---|---|
| 1 | New Folder | Nueva carpeta | N156 | Paste follows it, as in a window. |
| — | separator | | | |
| 2 | Get Info | Obtener información | N165 | |
| 3 | Change Wallpaper… | Cambiar el fondo de pantalla… | N164 | Fushi opens Malaysia's System Settings at Wallpaper ([linux-integration.md](../linux-integration.md) §15) and leaves the item out elsewhere. |
| 4 | Edit Widgets… | Editar widgets… | N164.5 | Fushi opens Malaysia's widget gallery ([linux-integration.md](../linux-integration.md) §15) and leaves the item out elsewhere. |
| — | separator | | | |
| 5 | Use Stacks | Apilar | N148.1 | ✓ when stacks are on. |
| 6 | Group Stacks By ▸ | Apilar por ▸ | N148.4 | Only while stacks are on. |
| 7 | Sort By ▸ | Ordenar por ▸ | N149.1 | |
| 8 | Clean Up, Clean Up By ▸ | Alinear, Alinear por ▸ | N169.3, N169.3.2 | Absent while stacks are on (mchlp2209). |
| 9 | Show View Options | Mostrar opciones de visualización | N35 | |

## Empty space, list view

Source: `mshot fxm-vacia 0.2.0.0 … 'Ordenar por'`, screenshot [context-menus-list-empty.png](../reference/finder-behavior/context-menus-list-empty.png).

Same as icon view minus Clean Up and Clean Up By. Sort By lists only the eight attributes (Nombre ✓ … Etiquetas): no None, no Snap to Grid, no separators.

## Item menu (one file)

Source: `ax menu fx-menus @AXImage=nota.txt` and `@AXTextField=nota.txt`, `mshot` ids and modifiers, screenshot [context-menus-list-row-nota.png](../reference/finder-behavior/context-menus-list-row-nota.png). Icon view and list view give the same item menu.

| # | English | es-419 | Key | AX id | Notes |
|---|---|---|---|---|---|
| 1 | Open | Abrir | N151 | `cmdOpen:` | |
| 2 | Open With ▸ | Abrir con ▸ | N152 | `cmdOpenWith:` | Submenu below. |
| 2⌥ | Always Open With ▸ | Abrir siempre con esta app ▸ | N161 | `cmdAlwaysOpenWith:` | Alt ⌥. Same submenu content. The menu bar uses the shorter "Abrir siempre con" (MenuBar.strings). |
| — | separator | | | | |
| 3 | Move to Trash | Transferir al basurero | N153 | `cmdMoveToTrash:` | Trash icon at the left. |
| — | separator | | | | |
| 4 | Get Info | Obtener información | N165 | `cmdShowStaticInfo:` | |
| 4⌥ | Show Inspector | Mostrar inspector | N33 (N34 "Ocultar inspector" when open) | `cmdShowInspector:` | Alt ⌥. |
| 5 | Rename | Renombrar | N169.7 | `cmdRename:` | Starts inline rename ([item-flows.md](item-flows.md)). |
| 6 | Compress “nota.txt” | Comprimir “nota.txt” | N168_V2 | `cmdArchive:` | Dynamic, see Dynamic titles. |
| 6⌥ | (compress with options) | Comprimir “nota.txt” | AX title = N168_V2 | `cmdArchiveWithOptions:` | Alt ⌥. AX reports the same title as #6 while ⌥ is up; the ⌥ title (likely N168.1_V2 "Comprimir “^1” con contraseña…" / "Compress “^1” with Password…") was not seen. |
| 7 | Duplicate | Duplicar | N154 | `cmdDuplicate:` | |
| 7⌥⇧ | Duplicate Exactly | Duplicar exactamente | N154.1 | `cmdDuplicateExactly:` | Alt ⌥⇧. |
| 8 | Make Alias | Crear alias | N155 | `cmdMakeAlias:` | |
| 9 | Quick Look | Vista rápida | N169.18_V1 | `cmdQuickLook:` | Zip shows "Vista rápida de “comprimido.zip”" (N169.18_V2, Quick Look “^1”). |
| 9⌥ | Slideshow “nota.txt” | Presentación de diapositivas “nota.txt” | N169.23_V2 | `cmdSlideshow:` | Alt ⌥. |
| 10 | Copy | Copiar | N47_V1 | `copy:` | |
| 10⌥ | Copy “nota.txt” as Pathname | Copiar “nota.txt” como ruta de acceso | N48_V2 | `cmdCopyAsPathname:` | Alt ⌥. |
| — | separator | | | | |
| 11 | Share… | Compartir… | N166.0 | `cmdShare:` | Share icon (square with arrow up). |
| — | separator | | | | |
| 12 | Tags row | (AX title "Etiquetas") | GT10 / N160 | `cmdSetLabel:` | Custom view item, 49 pt tall. See Tags row. |
| — | separator | | | | |
| 13 | Quick Actions ▸ | Menú de acciones rápidas ▸ | N270 (QK1) | — | Gear icon. Submenu varies by kind (below). |
| — | separator | | | | |
| 14 | Services ▸ | Servicios ▸ | AppKit `Services.loctable` "Services" | — | Icon. Submenu varies (below). |

AX also lists untitled, disabled 24 pt placeholder items that share the y of "Obtener información", "Menú de acciones rápidas" and the first row. The screenshots draw nothing for them; do not render them.

### Open With submenu

Structure, from `ax menu` (submenu read hidden) and an opened submenu (`mshot … 'Abrir con'`):

1. Default app with the suffix " (predeterminada)" / " (default)" (`LaunchServices OpenWith.strings` DEFAULT_APP_SUFFIX).
2. Separator.
3. Other apps that claim the type, sorted by name, each with its app icon.
4. Separator.
5. "App Store…" (APP_STORE_LABEL, same in English).
6. "Otro…" / "Other…" (OTHER_LABEL).

The app list is the user's installed apps; it is not recorded here.

### Quick Actions submenu

| Kind | Items (from an opened submenu) | Source |
|---|---|---|
| Image (png, jpg) | Girar a la izquierda (Rotate Left, N271), its Alt ⌥ Girar a la derecha (Rotate Right, N272), Marcado (Markup, QK4), Crear PDF (Create PDF), Convertir imagen (Convert Image), Quitar fondo (Remove Background), separator, Personalizar… (Customize…, N274) | `mshot … 'Menú de acciones rápidas'` (Rotate Right shares y=945 with Rotate Left), [context-menus-image-quickactions.png](../reference/finder-behavior/context-menus-image-quickactions.png) |
| PDF | Marcado, separator, Personalizar… | [context-menus-pdf-quickactions.png](../reference/finder-behavior/context-menus-pdf-quickactions.png) |
| Text, Markdown, zip, folder, app | separator, Personalizar… (read closed; whether the lone separator draws was not seen) | `ax menu` |

Each Quick Action row has a small icon. The English for Create PDF, Convert Image and Remove Background comes from `VoiceShortcutClient.framework` / `WorkflowKit.framework` loctables, not Finder's.

### Services submenu

Services are the system's and the user's installed service providers, sorted by title, with no section headers. Their set depends on the selection: images add "Establecer como imagen del escritorio" (Set Desktop Picture, `Set Desktop Picture.workflow` ServicesMenu.strings); folders and packages add "Configuración de Acciones de Carpeta…" (Folder Actions Setup…) and Terminal's "Nueva pestaña de terminal en la carpeta" / "Nuevo terminal en la carpeta" (New Terminal Tab at Folder / New Terminal at Folder, Terminal ServicesMenu.strings). This Mac also shows third-party services (archivers, terminals, an AI app); Fushi should render whatever its own service registry provides.

### Tags row

Source: `MSHOT_TREE=Etiquetas mshot fx-menus @AXTextField=nota.txt`, screenshot [context-menus-list-row-nota.png](../reference/finder-behavior/context-menus-list-row-nota.png). Offsets are from the menu's left edge and the item's top.

| Part | AX | Frame | Text |
|---|---|---|---|
| Row | AXMenuItem "Etiquetas" | 263 × 49: the group plus 11 on each side; it sets the menu's width, 263 in [context-menus-list-row-nota.png](../reference/finder-behavior/context-menus-list-row-nota.png) | |
| Color dots | AXRadioGroup with 7 AXRadioButtons | group at x+11, y−1, 241×48; dots 24×22 each, first at x+14, y+1, step 24 | Red, Orange, Yellow, Green, Blue, Purple, Gray. Description "etiqueta Agregar “Rojo”" (TG5 "Agregar “^0”" / Add “^0”; colors TG_COLOR_6, 7, 5, 2, 4, 3, 1). A hidden eighth radio "Agregar “”" has a 0×0 frame. |
| Tag icon | AXImage "etiqueta" | 18×18 at x+15, y+29 | |
| Tags… | AXButton "Etiquetas…" | 70×18 at x+39, y+28 | «Etiquetas…» (Tags…, N160) |

The dots are filled circles 14 pt wide, 24 pt apart, centered in their radio frames. Sampled centers over the dark menu: #db8171, #e4b06e, #f0e071, #9dd488, #86a5f8, #c877ed, #acacb0 (pixel read of [context-menus-list-row-nota.png](../reference/finder-behavior/context-menus-list-row-nota.png); the menu material tints them). An applied tag would change the description to a remove action (N160.1 "Eliminar etiqueta “^0”" / Remove Tag “^0”, not measured).

## Differences by item kind

All from `ax menu` on each icon plus `mshot` ids. Rows not listed match the one-file table.

| Kind | Difference |
|---|---|
| Folder (Proyectos 2026) | #1 is "Abrir en una pestaña nueva" (Open in New Tab, N151.1, `cmdOpenInNewTab:`) with Alt ⌥ "Abrir en una ventana nueva" (Open in New Window, N151.3, `cmdOpenInNewWindow:`). No Open With. "Importar desde iPhone ▸" sits before Quick Actions (no separator between them). Services gain the folder services. |
| App (Calculadora.app) | #1 "Abrir", #2 "Mostrar contenido del paquete" (Show Package Contents, N158, `cmdShowPackageContents:`). No Open With. Titles use the display name without ".app" ("Comprimir “Calculadora”"). |
| Zip (comprimido.zip) | No Compress item. Quick Look reads "Vista rápida de “comprimido.zip”". Screenshot [context-menus-zip.png](../reference/finder-behavior/context-menus-zip.png). |
| Image (imagen.png, foto.jpg) | Same items; Quick Actions has image actions; Services gain Set Desktop Picture. Screenshot [context-menus-image-quickactions.png](../reference/finder-behavior/context-menus-image-quickactions.png). |
| PDF (documento.pdf) | Same items; Quick Actions has Markup only. |
| Alias (Alias de nota.txt) | #1 "Abrir", #2 "Mostrar original" (Show Original, N163, `cmdShowOriginal:`). No Open With. |
| Markdown, text | As the one-file table. |

## Multiple selection

Source: list view, `ax select fx-menus nota.txt README.md` then `ax menu fx-menus @AXTextField=nota.txt`; also nota.txt + "Proyectos 2026" (same result). Screenshot [context-menus-multi-2.png](../reference/finder-behavior/context-menus-multi-2.png).

| Change from one file | es-419 | English | Key / AX id |
|---|---|---|---|
| New first item | Nueva carpeta con la selección (2 elementos) | New Folder with Selection (2 Items) | GF2_V2, `cmdGroupAsFolder:` |
| Get Info gains a second alternate | Obtener resumen de información | Get Summary Info | N165.2, `cmdShowStaticInfoSummary:`, Alt ⌃ |
| Rename becomes bulk rename | Renombrar… | Rename… | ME22_V1 |
| Compress title | Comprimir (drawn); Alt ⌥ AX title "Comprimir 2 elementos" | Compress; Compress 2 Items | N168_V1; N168_V3 on `cmdArchiveWithOptions:` |
| Slideshow alternate | Presentación de diapositivas de 2 elementos | Slideshow 2 Items | N169.23_V3 |
| Copy as Pathname alternate | Copiar 2 elementos como ruta de acceso | Copy 2 Items as Pathnames | N48_V3 |
| Open With | Abrir con ▸ (apps common to both) | Open With | N152 |

A file + folder selection gives the same menu as two files (Open, Open With present). Quick Look stays "Vista rápida".

## Dynamic titles

Finder picks a title variant by count with plural rules `_R1 "=0"`, `_R2 "=1"`, `_R3 ""` mapping to `_V1`, `_V2`, `_V3`:

| Item | 0 / generic (V1) | 1 item (V2) | n items (V3) |
|---|---|---|---|
| Compress (N168) | Comprimir / Compress | Comprimir “^1” / Compress “^1” | Comprimir ^0 elementos / Compress ^0 Items |
| Compress with password (N168.1) | Comprimir con contraseña… | Comprimir “^1” con contraseña… | Comprimir ^0 elementos con contraseña… |
| Quick Look (N169.18) | Vista rápida / Quick Look | Vista rápida de “^1” / Quick Look “^1” | Vista rápida de ^0 elementos / Quick Look ^0 Items |
| Slideshow (N169.23) | Presentación de diapositivas | Presentación de diapositivas “^1” | Presentación de diapositivas de ^0 elementos |
| Copy as Pathname (N48) | Copiar como ruta de acceso | Copiar “^1” como ruta de acceso | Copiar ^0 elementos como ruta de acceso |
| New Folder with Selection (GF2) | — | Nueva carpeta con “^1” / New Folder with “^1” (menu bar only) | Nueva carpeta con la selección (^0 elementos) |
| Rename (ME22) | Renombrar… | Renombrar “^1” | Renombrar ^0 elementos… |

Measured exceptions: one-item context menus show Quick Look as plain "Vista rápida" (V1) except the zip (V2), and Rename as plain "Renombrar" (N169.7); two items show "Renombrar…" (V1) and "Comprimir" (V1), not the V3 variants. The count is the selection count; the name is the display name (extension hidden for apps).

## Sidebar item

Source: `mshot fx-menus 0.0.0` (the sidebar outline's `AXShowMenu` hits row 0, "Recientes"), screenshot [context-menus-sidebar-recents.png](../reference/finder-behavior/context-menus-sidebar-recents.png).

| # | English | es-419 | Key | AX id |
|---|---|---|---|---|
| 1 | Open in New Tab | Abrir en una pestaña nueva | N151.1 | `cmdOpenInNewTab:` |
| 1⌥ | Open in New Window | Abrir en una ventana nueva | N151.3 | `cmdOpenInNewWindow:` |
| — | separator | | | |
| 2 | Remove from Sidebar | Eliminar de la barra lateral | N169.2 | `cmdRemoveFromSidebar:` |
| — | separator | | | |
| 3 | Add to Dock | Agregar al Dock | N169.13 | `cmdAddToDock:` |

This is the Recents item. A folder favorite's menu was not reachable (see What could not be measured).

## Path bar item

Source: `mshot fx-menus 0.2.2.8` on the path segment "fx-menus" (a folder) and `AXMENU_ALL=1 ax menu fx-menus 0.2.2.8`, screenshot [context-menus-pathbar.png](../reference/finder-behavior/context-menus-pathbar.png).

| # | English | es-419 | Key | AX id | Notes |
|---|---|---|---|---|---|
| 1 | Open in New Tab | Abrir en una pestaña nueva | N151.1 | `cmdOpenInNewTab:` | Alt ⌥ "Abrir en una ventana nueva". |
| 2 | Show in Enclosing Folder | Mostrar en la carpeta contenedora | N162 | `cmdShowInEnclosingFolder:` | |
| — | separator | | | | |
| 3 | Get Info | Obtener información | N165 | `cmdShowStaticInfo:` | Alt ⌥ "Mostrar inspector". |
| 4 | Copy “fx-menus” as Pathname | Copiar “fx-menus” como ruta de acceso | N48_V2 | `cmdCopyAsPathname:` | Shown directly, not as an alternate. |
| — | separator | | | | |
| 5 | Open in Terminal | Abrir en Terminal | N67 | `cmdOpenInTerminal:` | |
| — | separator | | | | |
| 6 | (device name) | | | `_importFromDeviceText:` | Disabled section header, small gray text. |
| 7–9 | Take Photo, Scan Documents, Add Sketch | Tomar foto, Escanear documentos, Agregar dibujo | not in Finder strings | `importFromDevice:` | Inline (not a submenu), each with an icon, all disabled here. |
| — | separator | | | | |
| 10 | Services ▸ | Servicios ▸ | AppKit Services | — | Folder services. |

## Column view

Source: a lab window in column view, 2026-11-30. Rows and column lists were read with `ax menu` (`AXShowMenu`). The preview column does not answer `AXShowMenu` (error -25206), so a secondary click was posted at the point, only after `front` raised the lab window and a window-list check found it topmost there; the open menu was read through AX.

| Where | Menu |
|---|---|
| A row | The item menu of its kind ([Item menu](#item-menu-one-file), [Differences by item kind](#differences-by-item-kind)); the row becomes selected. |
| A row of a multiple selection | The [Multiple selection](#multiple-selection) menu. |
| A column's empty space, under its rows | The empty-space menu of the folder the column lists: New Folder, Paste Item while the clipboard holds files, separator, Get Info, separator, View ▸, Use Groups, Sort By ▸, Show View Options, separator, Import from iPhone. No Clean Up. |
| An empty folder's column | The same menu, of that folder. |
| The preview column's picture or name | The previewed item's menu. |
| The preview column's empty space | Get Info, separator, View ▸, Use Groups, Sort By ▸, Show View Options, Show Preview Options. No New Folder or Paste. |
| The preview column's metadata values | No menu; the click selects the value's text. |

While the preview column shows, the window's menus gain «Mostrar opciones de vista previa» (Show Preview Options): in the item menu as a group of its own after Tags, in the empty-space menus after Show View Options.

## Gallery view

Source: the same lab window in gallery view (`flow view` in Finder's AppleScript), by posted secondary clicks as in column view.

| Where | Menu |
|---|---|
| The large preview | The selection's menu: the item menu of one item, the multiple selection menu of several. |
| A selected thumbnail | The same. |
| A thumbnail outside the selection | It becomes the selection, and its item menu opens. |
| The empty area around the preview | The column view's empty-space menu, with Use Groups disabled. |

## What could not be measured

- **Option and Control alternates drawn.** No key can be held (no synthetic events). Alternates come from AX frames (same y as the primary) and `AXMenuItemCmdModifiers`; the ⌥ title of "Compress with options" never appeared.
- **Icon-view multiple selection.** `ax select` sets the section list instead of items, and `AXSelected` on a second `AXImage` returns success without selecting it. Multiple selection was measured in list view; the item menu is the same in both views for single items.
- **List-view empty space in a non-empty folder.** The outline's `AXShowMenu` lands on row 0; the empty folder stands in for it.
- **Sidebar folder favorites, volumes, Trash, tags.** Only the first sidebar row (Recents) is reachable through `AXShowMenu`. Expected extra items for a folder favorite (Get Info, Show in Enclosing Folder, Rename…) are **(not measured)**.
- **Continuity Camera English titles.** "Importar desde iPhone", "Tomar foto", "Escanear documentos", "Agregar dibujo" are not in Finder's or AppKit's string tables on this system; the English (Import from iPhone, Take Photo, Scan Documents, Add Sketch) follows Apple's wording **(not measured)**.
- **Groups on.** All menus were read with "Usar grupos" off in the lab folders.
- **Light mode and the active-app look.** Finder was often not frontmost; selection colors in screenshots may be the inactive variant.
