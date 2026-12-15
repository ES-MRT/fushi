# Finder menu bar reference

## Goal

This file records every item of Finder's menu bar on one Mac, so an engineer can rebuild the menus 1:1 in a Rust toolkit. Each item has its English title, its es-419 title, its shortcut, its kind and the state seen.

## Reader and scope

The reader is an engineer who rebuilds Finder's menu bar in Fushi. The scope is the seven Finder menus; the Apple menu belongs to the system and only its title is recorded.

## Inputs and outputs

- Inputs: the running Finder process (Accessibility), `Finder.app/Contents/Resources` (nibs and strings), and `AppKit.framework/Resources/*.loctable`.
- Output: this file.

## System

- macOS 27.2.1, build 26B131 (`sw_vers`).
- System language es-419 (`defaults read -g AppleLanguages`).
- Keyboard layout "Spanish - ISO". AppKit adapts some shortcuts to this layout (see Conventions).
- Appearance: Dark.
- Display scale 1x (the menu bar is 2560 pt wide).

## State at capture time

- Finder is frontmost. The key window is "humbe" (the home folder), opened with `open ~` for this capture.
- Icon view. Nothing is selected. "Use Groups" is on, grouped by Kind.
- Sidebar and path bar are visible. Status bar and tab bar are hidden. The window has one tab.
- Many enabled states and titles depend on this state. The Notes column says where.

## How the data was obtained

1. **Live menus through Accessibility.** A Swift tool opens each top menu with `AXPress`, reads it, and closes it with `AXCancel`. It reads `AXTitle`, `AXEnabled`, `AXMenuItemCmdChar`, `AXMenuItemCmdModifiers`, `AXMenuItemCmdVirtualKey`, `AXMenuItemCmdGlyph`, `AXMenuItemMarkChar`, `AXIdentifier`, `AXMenuItemPrimaryUIElement` and `AXFrame`, and walks submenus recursively.

   ```swift
   let bar = a(app, "AXMenuBar") as! AXUIElement            // app = AXUIElementCreateApplication(finderPid)
   for top in kids(bar).dropFirst() {
       AXUIElementPerformAction(top, "AXPress" as CFString); usleep(600_000)
       dump(kids(kids(top)[0]))                               // the attributes above, recursively
       AXUIElementPerformAction(kids(top)[0], "AXCancel" as CFString)
   }
   ```

2. **The menu nib.** `Finder.app/Contents/Resources/Base.lproj/MenuBar.nib` is a compiled NIBArchive. A small Python reader decodes it. Each `NSMenuItem` gives `NSTitle` (an `NSLocalizableString` with `NSKey` and the English `NSDev`), `NSKeyEquiv`, `NSKeyEquivModMask`, `NSIsAlternate`, `NSIsHidden`, and its action from `NSNibControlConnector`. The AX identifiers `_NS:<n>` equal the nib object indices, so each live item maps to its nib object exactly.

   ```sh
   python3 -I nib.py  Base.lproj/MenuBar.nib            # key -> English title
   plutil -p es_419.lproj/MenuBar.strings                # key -> es-419 title
   ```

3. **English titles.** The tool joins `es_419.lproj/<Nib>.strings` with the English `NSDev` of the same key in each `Base.lproj/<Nib>.nib`. It also joins `en.lproj` and `es_419.lproj` `Localizable.strings` and `LocalizableMerged.strings`, and the `en` and `es_419` tables of every `AppKit.framework/Resources/*.loctable` (`plutil -p MenuCommands.loctable`). Titles built at runtime are matched against templates with `^0`, `^1`, `%@` and `${…}` placeholders. Nothing in the system was changed.

4. **Verification screenshots.** Each open menu was captured once with `screencapture -x -R<AXFrame>` into a scratch folder (not kept). They confirm which alternates are hidden and which items show icons.

## What could not be read

- **Option-key alternates are known, but not seen drawn.** AX lists them on this system. When a menu is open, `AXMenuItemPrimaryUIElement` of an alternate points to its primary item. The nib flags them too (`NSIsAlternate`). Option was never held, so the drawn look of an alternate row is not captured.
- **Icons.** AX exposes no image for menu items. Icon descriptions come from the screenshots. The SF Symbol names come from Finder's `Base.lproj/MenuBar.nib`, loaded with `NSNib` and read item by item (2026-11-27): Settings `gear`, Empty Trash, Move to Trash and Delete Immediately `trash`, Share `square.and.arrow.up`, Manage Shared File and Shared `person.2`, Eject `eject`, Tags `tag`, Print `printer`, Search `magnifyingglass`, as Icons, List, Columns and Gallery `square.grid.2x2`, `list.bullet`, `rectangle.split.3x1`, `squares.below.rectangle`, Recents `clock`, Documents `document`, Desktop `menubar.dock.rectangle`, Downloads `arrow.down.circle`, Home `house`, Network `network`, iCloud Drive `icloud`, Applications `appstore` (private), AirDrop `airdrop` (private), Utilities `wrench.and.screwdriver`. Computer has none in the nib; the screenshots show a computer, which Fushi draws with `desktopcomputer`, the symbol of its sidebar and path bar. The nib's other images (New Folder, Get Info, Copy…) are action images that macOS 27 hides.
- **Submenus were not opened.** Their items were read while closed, so their enabled and check states may be stale (AppKit validates items on open). Their frames were not measured.
- **Dynamic content.** Open With, Always Open With, Services, Recent Folders, the Go menu cloud locations and the window list depend on the user and the selection.
- **Selection-dependent states.** Nothing was selected, so most item commands are disabled. Other titles and states appear with a selection. Notes list the known title variants from the strings files.
- No English title is missing: every Spanish title matched a key, except user data, which is not localized.

## Conventions

- Shortcut glyphs: ⌃ Control, ⌥ Option, ⇧ Shift, ⌘ Command, 🌐 Globe (fn), ⌫ Delete, ⇥ Tab, ↑ ↓ ← → arrows. Glyph order follows macOS (⌃ ⌥ ⇧ ⌘). The screenshot shows "⌃🌐F" for Fill, so 🌐 comes after ⌃.
- AX modifier bits: 1 = ⇧, 2 = ⌥, 4 = ⌃, 8 = no ⌘, 16 = 🌐.
- The Shortcut column shows what this Mac displays. AppKit localizes some keys for the Spanish ISO layout: ⌘[ → ⌘Ñ, ⌘] → ⌘´, ⌘` → ⌘<, ⇧⌘\ → ⇧⌘Ç, ⌘/ → ⌘'. The Notes column gives the nib (US layout) shortcut when it differs.
- The menu draws the up arrow key (glyph 104) as a filled triangle "▲".
- Kinds:
  - **action**: a plain command.
  - **submenu**: opens a nested menu. Its table follows right after the row, quoted.
  - **separator**: a divider line.
  - **checkable**: shows ✓ when on. Radio groups (view modes, Group By) count as checkable.
  - **alternate (hold X)**: hidden until modifier X is held. Then it replaces the item above it, in the same frame.
  - **header**: a disabled section label inside a submenu.
  - **view**: a custom view item (tag dots, Help search field).
- "Disabled." in Notes means `AXEnabled = 0` at capture time.

## Menu geometry (AXFrame, points)

- Menu bar height: 30. Top-level titles start at x = 43 (Finder). The Apple logo slot is x = 10, width 34.
- An open menu's top edge is at y = 31. The first item starts 5 pt below that edge.
- Regular item height: 24. Separator height: 11. The Help search field item: 40.
- Alternates share the frame of their primary item.
- macOS 27 shows SF Symbol icons on some items (listed in Notes). Items with an icon shift their title right by the icon width. The View menu keeps a checkmark column, so all its titles align after it.
- Two adjacent separators are drawn as one (Window menu, rows 20–21).

## Totals

210 titled or view items and 40 separators were captured from AX (all menus and submenus, alternates included). The "Not shown in this state" tables add the nib items that AX did not list.


## 0. None (Apple)

System menu. Only the title is recorded: the Apple logo. Menu bar slot x=10, width 34.

## 1. Finder (Finder)

Menu bar title x=43, width 62. Open menu frame: x=38, y=31, 221×222 pt.

| # | English | es-419 | Shortcut | Kind | Notes |
|---|---|---|---|---|---|
| 1 | About Finder | Acerca del Finder |  | action |  |
| 2 | — | — | | separator | |
| 3 | Settings… | Configuración… | ⌘, | action | AppKit renames the nib title “Preferences…” to “Settings…”. Icon: gear. |
| 4 | — | — | | separator | |
| 5 | Empty Trash… | Vaciar basurero… | ⇧⌘⌫ | action | The ellipsis means it asks for confirmation (string A3). Icon: trash. |
| 6 | Empty Trash | Vaciar basurero | ⌥⇧⌘⌫ | alternate (hold ⌥) | Alternate of “Empty Trash…”. Empties without confirmation (cmdEmptyTrashSilently:). |
| 7 | — | — | | separator | |
| 8 | Services | Servicios |  | submenu | Content comes from installed services. Here only Instruments services exist. |

> **Submenu of #8 “Services” (Servicios)**
> 
> | # | English | es-419 | Shortcut | Kind | Notes |
> |---|---|---|---|---|---|
> | 1 | Activity Monitor | Activity Monitor |  | action | User data, not localized. |
> | 2 | Allocations & Leaks | Allocations & Leaks |  | action | User data, not localized. |
> | 3 | File Activity | File Activity |  | action | User data, not localized. |
> | 4 | System Trace | System Trace |  | action | User data, not localized. |
> | 5 | Time Profile Active Application | Time Profile Active Application |  | action | User data, not localized. |
> | 6 | Time Profile App Under Mouse | Time Profile App Under Mouse |  | action | User data, not localized. |
> | 7 | Time Profile Entire System | Time Profile Entire System |  | action | User data, not localized. |
> | 8 | Toggle Instruments Recording | Toggle Instruments Recording |  | action | User data, not localized. |
> | 9 | Services Settings… | Configuración de los servicios… |  | action |  |

| # | English | es-419 | Shortcut | Kind | Notes |
|---|---|---|---|---|---|
| 9 | — | — | | separator | |
| 10 | Hide Finder | Ocultar Finder | ⌘H | action |  |
| 11 | Hide Others | Ocultar otros | ⌥⌘H | action |  |
| 12 | Show All | Mostrar todo |  | action | Disabled. No app is hidden. |

Not shown in this state (in MenuBar.nib, absent from AX):

| English (nib) | es-419 (MenuBar.strings) | Nib shortcut | Why | Action |
|---|---|---|---|---|
| Quit Finder | Salir de Finder | ⌘Q | removed or hidden at runtime | `terminate:` |

## 2. File (Archivo)

Menu bar title x=104, width 67. Open menu frame: x=99, y=31, 314×629 pt.

| # | English | es-419 | Shortcut | Kind | Notes |
|---|---|---|---|---|---|
| 1 | New Finder Window | Nueva ventana del Finder | ⌘N | action |  |
| 2 | New Folder | Nueva carpeta | ⇧⌘N | action |  |
| 3 | New Folder with Selection | Nueva carpeta con la selección | ⌃⌘N | action | Disabled. Needs a selection. “New Folder with “^1”” (GF2_V1) / “New Folder with Selection (^0 Items)” (GF2_V2). |
| 4 | New Smart Folder | Nueva carpeta inteligente |  | action |  |
| 5 | New Tab | Nueva pestaña | ⌘T | action |  |
| 6 | Open | Abrir | ⌘O | action |  |
| 7 | Open in New Tab | Abrir en una pestaña nueva | ⌃⌘O | alternate (hold ⌃) | Alternate of “Open”. Nib title “Open in New Window”. Title follows the “open folders in tabs” setting: “Open in New Tab” (FV17) / “Open in New Window” (FV7). |
| 8 | Open and Close Window | Abrir y cerrar ventana | ⌥⌘O | alternate (hold ⌥) | Alternate of “Open”. Disabled. The live Finder showed “Abrir y cerrar ventana” (FV16) in the 2026-11-27 bench run; the title follows the selection and the tabs setting: “Open in New Window and Close” (FV15) / “Open in New Tab and Close” (FV18) / “Open and Close Window” (FV16). |
| 9 | Open With | Abrir con |  | submenu | Disabled. Filled with apps for the selection. Only a placeholder “Item” now. |

> **Submenu of #9 “Open With” (Abrir con)**
> 
> | # | English | es-419 | Shortcut | Kind | Notes |
> |---|---|---|---|---|---|
> | 1 | Item | Item |  | action | Disabled. |

| # | English | es-419 | Shortcut | Kind | Notes |
|---|---|---|---|---|---|
| 10 | Always Open With | Abrir siempre con |  | alternate (hold ⌥) + submenu | Alternate of “Open With”. Disabled. Filled like Open With. |

> **Submenu of #10 “Always Open With” (Abrir siempre con)**
> 
> | # | English | es-419 | Shortcut | Kind | Notes |
> |---|---|---|---|---|---|
> | 1 | Item | Item |  | action | Disabled. |

| # | English | es-419 | Shortcut | Kind | Notes |
|---|---|---|---|---|---|
| 11 | Close Window | Cerrar ventana | ⌘W | action |  |
| 12 | Close All | Cerrar todo | ⌥⌘W | alternate (hold ⌥) | Alternate of “Close Window”. Added by AppKit at runtime (closeAll:). |
| 13 | — | — | | separator | |
| 14 | Get Info | Obtener información | ⌘I | action |  |
| 15 | Show Inspector | Mostrar inspector | ⌥⌘I | alternate (hold ⌥) | Alternate of “Get Info”. |
| 16 | Get Summary Info | Obtener resumen de información | ⌃⌘I | alternate (hold ⌃) | Alternate of “Get Info”. |
| 17 | Rename | Renombrar |  | action | Disabled. |
| 18 | Compress | Comprimir |  | action | Disabled. Title variants (N168_V1..): “Compress”, “Compress “^1””, “Compress ^0 Items”. |
| 19 | Compress | Comprimir |  | alternate (hold ⌥) | Alternate of “Compress”. Disabled. Nib title “Compress with password”. Runtime variants: “Compress with Password…”, “Compress “^1” with Password…”, “Compress ^0 Items with Password…”. |
| 20 | Duplicate | Duplicar | ⌘D | action | Disabled. |
| 21 | Duplicate Exactly | Duplicar exactamente | ⌥⇧⌘D | alternate (hold ⌥⇧) | Alternate of “Duplicate”. Disabled. |
| 22 | Make Alias | Crear alias | ⌃⌘A | action | Disabled. |
| 23 | Quick Look “humbe” | Vista rápida de “humbe” | ⌘Y | action | Uses the window target name when nothing is selected; with one or more items selected it reads “Quick Look” (Vista rápida), measured with the File menu open on macOS 27.2, 2026-11-30. Title variants (N169.18_V1..): “Quick Look”, “Quick Look “^1””, “Quick Look ^0 Items”. |
| 24 | Slideshow “humbe” | Presentación de diapositivas “humbe” | ⌥⌘Y | alternate (hold ⌥) | Alternate of “Quick Look “humbe””. Names the folder, the one selected item, or “de 2 elementos” for several (same measure). Nib title “Slideshow”. Title variants (N169.23_V1..): “Slideshow”, “Slideshow “^1””, “Slideshow ^0 Items”. |
| 25 | — | — | | separator | |
| 26 | Share… | Compartir… |  | action | Disabled. Icon: share (square + arrow up). |
| 27 | Manage Shared File… | Administrar archivo compartido… |  | action | Disabled. Icon: two people. |
| 28 | — | — | | separator | |
| 29 | Show Original | Mostrar original | ⌘R | action | Disabled. |
| 30 | Add to Sidebar | Agregar a la barra lateral | ⌃⌘T | action | Disabled. |
| 31 | Add to Dock | Agregar al Dock | ⌃⇧⌘T | alternate (hold ⇧) | Alternate of “Add to Sidebar”. |
| 32 | — | — | | separator | |
| 33 | Move to Trash | Transferir al basurero | ⌘⌫ | action | Disabled. Icon: trash. |
| 34 | Delete Immediately… | Eliminar permanentemente… | ⌥⌘⌫ | alternate (hold ⌥) | Alternate of “Move to Trash”. Disabled. |
| 35 | Eject | Expulsar | ⌘E | action | Disabled. Acts on a selected volume only: with nothing selected, or a file on the volume, it stays “Expulsar” and disabled (macOS 27.2, 2026-11-30). Variants: “Eject “^0”” (N57) / “Eject ^0 Volumes” (N58.1). Icon: eject. |
| 36 | Eject | Expulsar | ⌃⌘E | alternate (hold ⌃) | Alternate of “Eject”. Disabled. Nib title “Eject One”. Variant: “Eject Only “^0”” (N58.2). Icon: eject. |
| 37 | Eject | Expulsar | ⌥⌘E | alternate (hold ⌥) | Alternate of “Eject”. Disabled. Nib title “Eject All”. Icon: eject. |
| 38 | — | — | | separator | |
| 39 | Tags (color dots + “Tags…”) | (untitled) |  | view | Custom view. The screenshot shows a row of 7 tag color dots, then “Etiquetas…” (Tags…, disabled) under it. AX exposes one untitled item (cmdSetLabel:). |
| 40 | — | — | | separator | |
| 41 | Print | Imprimir | ⌘P | action | Disabled. Icon: printer. |

Not shown in this state (in MenuBar.nib, absent from AX):

| English (nib) | es-419 (MenuBar.strings) | Nib shortcut | Why | Action |
|---|---|---|---|---|
| New Finder Window | Nueva ventana del Finder | ⌥⌘N | removed or hidden at runtime | `cmdNewFinderWindowWithOption:` |
| New Burn Folder | Nueva carpeta de grabación |  | removed or hidden at runtime | `cmdNewBurnableFolder:` |
| New Window as Tab | Nueva ventana como pestaña | ⌘N | hidden in nib | `cmdNewTab:` |
| Create/Copy iCloud Link | Crear/copiar enlace de iCloud |  | removed or hidden at runtime | `cmdCreateOrCopyiCloudLink:` |
| Burn Disc | Grabar disco |  | removed or hidden at runtime | `cmdBurn:` |
| Show Package Contents | Mostrar contenido del paquete |  | hidden in nib | `cmdShowPackageContents:` |
| Tags… | Etiquetas… |  | not listed by AX, but the screenshot shows it under the tag dots (disabled) | `cmdEditTags:` |
| Customize Folder… | Personalizar carpeta… |  | a button inside the tag row (`cmdSetLabel:`) in place of «Etiquetas…» when one folder is selected, so AX lists no menu item ([folder-customization.md](finder-behavior/folder-customization.md)); Fushi shows it as the item under the dots and hides Tags… while one folder is selected | `cmdCustomizeFolderPopover:` |

## 3. Edit (Edición)

Menu bar title x=170, width 65. Open menu frame: x=165, y=31, 272×353 pt.

| # | English | es-419 | Shortcut | Kind | Notes |
|---|---|---|---|---|---|
| 1 | Undo | Deshacer | ⌘Z | action | Disabled. Title gains the action name, e.g. “Undo ^0” (ME19) / “Undo Move of “^1”” (MV2_V1). |
| 2 | Redo | Rehacer | ⇧⌘Z | action | Disabled. Title gains the action name, e.g. “Redo ^0” (ME20). |
| 3 | — | — | | separator | |
| 4 | Cut | Cortar | ⌘X | action | Disabled. |
| 5 | Copy | Copiar | ⌘C | action | Disabled. |
| 6 | Copy “humbe” as Pathname | Copiar “humbe” como ruta de acceso | ⌥⌘C | alternate (hold ⌥) | Alternate of “Copy”. Nib title “Copy as Pathname”. Title variants (N48_V1..): “Copy as Pathname”, “Copy “^1” as Pathname”, “Copy ^0 Items as Pathnames”. |
| 7 | Copy as Link | Copiar como enlace | ⌃⌥⌘C | alternate (hold ⌃⌥) | Alternate of “Copy”. Disabled. Title variants (N48.1_V1..): “Copy as Link”, “Copy “^1” as Link”, “Copy ^0 Items as Links”. |
| 8 | Paste | Pegar | ⌘V | action | Disabled. |
| 9 | Move Item Here | Transferir elemento aquí | ⌥⌘V | alternate (hold ⌥) | Alternate of “Paste”. Disabled. Nib title “Move Items Here”. Title variants (N66_V1..): “Move Item Here”, “Move ^0 Items Here”. |
| 10 | Paste Exactly | Pegar exactamente | ⌥⇧⌘V | alternate (hold ⌥⇧) | Alternate of “Paste”. Disabled. |
| 11 | Select All | Seleccionar todo | ⌘A | action |  |
| 12 | Deselect All | No seleccionar nada | ⌥⌘A | alternate (hold ⌥) | Alternate of “Select All”. Disabled. |
| 13 | — | — | | separator | |
| 14 | Show Clipboard | Mostrar portapapeles |  | action | Opens the “Portapapeles” window, 488 × 365 pt: the clipboard's text, then a 20 pt footer «Contenido del Portapapeles: texto» (CW1; “ninguno” when empty, CW3). |
| 15 | — | — | | separator | |
| 16 | Search | Buscar | ⌘F | action | Icon: magnifying glass. |
| 17 | Search by Name… | Buscar por nombre… | ⌃⇧⌘F | alternate (hold ⌃⇧) | Alternate of “Search”. |
| 18 | — | — | | separator | |
| 19 | AutoFill | Autorrelleno |  | submenu | Added by AppKit. Icon: keyboard/form. |

> **Submenu of #19 “AutoFill” (Autorrelleno)**
> 
> | # | English | es-419 | Shortcut | Kind | Notes |
> |---|---|---|---|---|---|
> | 1 | Contact… | Contactos… |  | action | Disabled. |
> | 2 | Passwords… | Contraseñas… |  | action | Disabled. |
> | 3 | Credit Card… | Tarjetas de crédito… |  | action | Disabled. |

| # | English | es-419 | Shortcut | Kind | Notes |
|---|---|---|---|---|---|
| 20 | Start Dictation… | Iniciar dictado… |  | action | Added by AppKit. Icon: microphone. |
| 21 | Emoji & Symbols | Emojis y símbolos | 🌐E | action | Added by AppKit. Icon: `emoji.face.grinning`. |

Not shown in this state (in MenuBar.nib, absent from AX):

| English (nib) | es-419 (MenuBar.strings) | Nib shortcut | Why | Action |
|---|---|---|---|---|
| Rotate Right | Girar a la derecha |  | hidden in nib | `cmdRotateClockwise:` |
| Rotate Left | Girar a la izquierda | ⌥⌘R | hidden in nib | `cmdRotateCounterclockwise:` |
| Rotate Left | Girar a la izquierda | ⌘L | hidden in nib | `cmdRotateCounterclockwise:` |
| Set Focus To Search Field | Colocar cursor en campo de búsqueda | ⌥⌘F | hidden in nib | `cmdSetFocusToSearchField:` |

## 4. View (Visualización)

Menu bar title x=234, width 100. Open menu frame: x=229, y=31, 347×543 pt.

| # | English | es-419 | Shortcut | Kind | Notes |
|---|---|---|---|---|---|
| 1 | as Icons | Como íconos | ⌘1 | checkable | Checked (✓). Icon: 2x2 grid. |
| 2 | as List | Como lista | ⌘2 | action | Icon: list. |
| 3 | as Columns | Como columnas | ⌘3 | action | Icon: columns. |
| 4 | as Gallery | Como galería | ⌘4 | action | Icon: gallery. |
| 5 | — | — | | separator | |
| 6 | Use Groups | Usar grupos | ⌃⌘0 | checkable | Checked (✓). On the desktop: “Use Stacks” (N148.1). |
| 7 | Group By | Agrupar por |  | submenu | On the desktop: “Group Stacks By” (N148.4). |

> **Submenu of #7 “Group By” (Agrupar por)**
> 
> | # | English | es-419 | Shortcut | Kind | Notes |
> |---|---|---|---|---|---|
> | 1 | None | Ninguno |  | checkable |  |
> | 2 | — | — | | separator | |
> | 3 | Name | Nombre | ⌃⌘1 | checkable |  |
> | 4 | Kind | Clase | ⌃⌘2 | checkable | Checked (✓). |
> | 5 | Application | Aplicación |  | checkable |  |
> | 6 | Date Last Opened | Fecha de última apertura | ⌃⌘3 | checkable |  |
> | 7 | Date Added | Fecha en que se agregó | ⌃⌘4 | checkable |  |
> | 8 | Date Modified | Fecha de modificación | ⌃⌘5 | checkable |  |
> | 9 | Date Created | Fecha de creación |  | checkable |  |
> | 10 | Size | Tamaño | ⌃⌘6 | checkable |  |
> | 11 | Tags | Etiquetas | ⌃⌘7 | checkable |  |

| # | English | es-419 | Shortcut | Kind | Notes |
|---|---|---|---|---|---|
| 8 | Sort Groups By | Ordenar grupos por |  | alternate (hold ⌥) + submenu | Alternate of “Group By”. Nib title “Sort By”. On the desktop: “Sort Stacks By” (N148.6). Hidden in the screenshot (needs ⌥). With groups off it is probably a plain “Sort By” item (not verified). |

> **Submenu of #8 “Sort Groups By” (Ordenar grupos por)**
> 
> | # | English | es-419 | Shortcut | Kind | Notes |
> |---|---|---|---|---|---|
> | 1 | Name | Nombre | ⌃⌥⌘1 | checkable | Checked (✓). |
> | 2 | Kind | Clase | ⌃⌥⌘2 | checkable |  |
> | 3 | Date Last Opened | Fecha de última apertura | ⌃⌥⌘3 | checkable |  |
> | 4 | Date Added | Fecha en que se agregó | ⌃⌥⌘4 | checkable |  |
> | 5 | Date Modified | Fecha de modificación | ⌃⌥⌘5 | checkable |  |
> | 6 | Date Created | Fecha de creación |  | checkable |  |
> | 7 | Size | Tamaño | ⌃⌥⌘6 | checkable |  |
> | 8 | Tags | Etiquetas | ⌃⌥⌘7 | checkable |  |

| # | English | es-419 | Shortcut | Kind | Notes |
|---|---|---|---|---|---|
| 9 | Clean Up | Alinear |  | action | Disabled. Groups are on. |
| 10 | Clean Up Selection | Alinear selección |  | alternate (hold ⌥) | Alternate of “Clean Up”. Disabled. |
| 11 | Clean Up By | Alinear por |  | submenu | Disabled. |

> **Submenu of #11 “Clean Up By” (Alinear por)**
> 
> | # | English | es-419 | Shortcut | Kind | Notes |
> |---|---|---|---|---|---|
> | 1 | Name | Nombre | ⌥⌘1 | action | Disabled. |
> | 2 | Kind | Clase | ⌥⌘2 | action | Disabled. |
> | 3 | Date Modified | Fecha de modificación | ⌥⌘5 | action | Disabled. |
> | 4 | Date Created | Fecha de creación |  | action | Disabled. |
> | 5 | Size | Tamaño | ⌥⌘6 | action | Disabled. |
> | 6 | Tags | Etiquetas | ⌥⌘7 | action | Disabled. |

| # | English | es-419 | Shortcut | Kind | Notes |
|---|---|---|---|---|---|
| 12 | — | — | | separator | |
| 13 | Show Tab Bar | Mostrar barra de pestañas | ⇧⌘T | action | Toggle: “Hide Tab Bar” / “Show Tab Bar” (AppKit MenuCommands). |
| 14 | Show All Tabs | Mostrar todas las pestañas | ⇧⌘Ç | action | Nib/US-layout shortcut ⇧⌘\. |
| 15 | — | — | | separator | |
| 16 | Hide Sidebar | Ocultar barra lateral | ⌃⌘S | action | Toggle: “Hide Sidebar” (FV14) / “Show Sidebar” (FV13). |
| 17 | Show Preview | Mostrar vista previa | ⇧⌘P | action | Toggle: “Hide Preview” (FV22) / “Show Preview” (FV23). |
| 18 | — | — | | separator | |
| 19 | Hide Toolbar | Ocultar barra de herramientas | ⌥⌘T | action | Toggle: “Hide Toolbar” (FV1) / “Show Toolbar” (FV2). |
| 20 | Hide Path Bar | Ocultar barra de ruta | ⌥⌘P | action | Toggle: “Hide Path Bar” (FV11) / “Show Path Bar” (FV12). |
| 21 | Show Status Bar | Mostrar barra de estado | ⌘' | action | Toggle: “Hide Status Bar” (FV5) / “Show Status Bar” (FV6). |
| 22 | — | — | | separator | |
| 23 | Customize Toolbar… | Personalizar barra de herramientas… |  | action |  |
| 24 | — | — | | separator | |
| 25 | Show View Options | Mostrar opciones de visualización | ⌘J | action |  |
| 26 | Show Preview Options | Mostrar opciones de vista previa |  | action | Disabled. |
| 27 | — | — | | separator | |
| 28 | Enter Full Screen | Ver en pantalla completa | 🌐F | action | Nib/US-layout shortcut ⌃⌘F. Toggle: “Enter Full Screen” (FV21) / “Exit Full Screen” (FV20). The system shows 🌐F instead of the nib shortcut. |

Not shown in this state (in MenuBar.nib, absent from AX):

| English (nib) | es-419 (MenuBar.strings) | Nib shortcut | Why | Action |
|---|---|---|---|---|
| Clean Up By ▸ Last Opened | Última apertura | ⌥⌘3 | hidden in nib | `cmdCleanUpByLastOpenDate:` |
| Clean Up By ▸ Date Added | Fecha en que se agregó | ⌥⌘4 | hidden in nib | `cmdCleanUpByDateAdded:` |
| Hide Sidebar | Ocultar barra lateral | ⌥⌘S | hidden in nib | `cmdToggleSidebar:` |
| Customize Touch Bar… | Personalizar Touch Bar… |  | removed or hidden at runtime | `toggleTouchBarCustomizationPalette:` |
| Increase Icon Size | Aumentar el tamaño de los íconos | ⌘+ | hidden in nib | `cmdIncreaseIconSize:` |
| Decrease Icon Size | Reducir el tamaño de los íconos | ⌘- | hidden in nib | `cmdDecreaseIconSize:` |

## 5. Go (Ir)

Menu bar title x=333, width 29. Open menu frame: x=328, y=31, 261×523 pt.

| # | English | es-419 | Shortcut | Kind | Notes |
|---|---|---|---|---|---|
| 1 | Back | Atrás | ⌘Ñ | action | Disabled. Nib/US-layout shortcut ⌘[. |
| 2 | Forward | Adelante | ⌘´ | action | Disabled. Nib/US-layout shortcut ⌘]. |
| 3 | Enclosing Folder | Carpeta contenedora | ⌘↑ | action |  |
| 4 | Enclosing Folder | Carpeta contenedora | ⌥⌘↑ | alternate (hold ⌥) | Alternate of “Enclosing Folder”. Same title and action (cmdOpenParent:). |
| 5 | Enclosing Folder in New Window | Carpeta contenedora en una ventana nueva | ⌃⌘↑ | alternate (hold ⌃) | Alternate of “Enclosing Folder”. Nib title “Open Enclosing Folder in New Window”. Variants: “Enclosing Folder in New Window” (FV9) / “Enclosing Folder in this Window” (FV10). |
| 6 | Select Startup Disk | Seleccionar disco de arranque | ⇧⌘↑ | alternate (hold ⇧) | Alternate of “Enclosing Folder”. Nib title “Select Startup Disk on Desktop”. |
| 7 | — | — | | separator | |
| 8 | Recents | Recientes | ⇧⌘F | action | Icon: clock. |
| 9 | Documents | Documentos | ⇧⌘O | action | Icon: document. |
| 10 | Desktop | Escritorio | ⇧⌘D | action | Icon: desktop/display. |
| 11 | Downloads | Descargas | ⌥⌘L | action | Icon: arrow down in circle. |
| 12 | Home | Inicio | ⇧⌘H | action | Icon: house. |
| 13 | Library | Biblioteca |  | alternate (hold ⌥) | Alternate of “Home”. Nib marks it the ⌥ alternate. AX does not link it to a primary, but it is hidden in the screenshot, so it shows only while ⌥ is held. |
| 14 | Computer | Computadora | ⇧⌘C | action | Icon: computer. |
| 15 | AirDrop | AirDrop | ⇧⌘R | action | Icon: AirDrop waves. |
| 16 | Network | Red | ⇧⌘K | action | Icon: globe. |
| 17 | iCloud Drive | iCloud Drive | ⇧⌘I | action | Icon: cloud. |
| 18 | Shared | Compartido | ⇧⌘S | action | Icon: two people. |
| 19 | Applications | Aplicaciones | ⇧⌘A | action | Icon: App Store “A”. |
| 20 | Utilities | Utilidades | ⇧⌘U | action | Icon: tools. |
| 21 | OneDrive | OneDrive |  | action | File Provider location, user-specific. User data, not localized. |
| 22 | Google Drive | Google Drive |  | action | File Provider location, user-specific. User data, not localized. |
| 23 | — | — | | separator | |
| 24 | Recent Folders | Carpetas recientes |  | submenu |  |

> **Submenu of #24 “Recent Folders” (Carpetas recientes)**
> 
> | # | English | es-419 | Shortcut | Kind | Notes |
> |---|---|---|---|---|---|
> | 1 | bot-binance | bot-binance |  | action | User data, not localized. |
> | 2 | Capturas de pantalla | Capturas de pantalla |  | action | User data, not localized. |
> | 3 | datos | datos |  | action | User data, not localized. |
> | 4 | docs | docs |  | action | User data, not localized. |
> | 5 | humbe | humbe |  | action | User data, not localized. |
> | 6 | Imágenes | Imágenes |  | action | User data, not localized. |
> | 7 | Imágenes | Imágenes |  | action | User data, not localized. |
> | 8 | OneDrive | OneDrive |  | action | File Provider location, user-specific. User data, not localized. |
> | 9 | src | src |  | action | User data, not localized. |
> | 10 | velas | velas |  | action | User data, not localized. |
> | 11 | — | — | | separator | |
> | 12 | Clear Menu | Vaciar menú |  | action |  |

| # | English | es-419 | Shortcut | Kind | Notes |
|---|---|---|---|---|---|
| 25 | — | — | | separator | |
| 26 | Go to Folder… | Ir a la carpeta… | ⇧⌘G | action |  |
| 27 | Connect to Server… | Conectarse al servidor… | ⌘K | action |  |

Not shown in this state (in MenuBar.nib, absent from AX):

| English (nib) | es-419 (MenuBar.strings) | Nib shortcut | Why | Action |
|---|---|---|---|---|
| Open Selection | Abrir selección | ⌘↓ | hidden in nib | `cmdOpenWithDownArrow:` |
| Open Selection | Abrir selección | ⌥⌘↓ | hidden in nib | `cmdOpenWithOptionDownArrow:` |
| Cloud Storage | Almacenamiento en la nube | ⌥⇧⌘I | alternate in nib | `cmdGoToICloudProviders:` |
| iCloud Drive - Enterprise | iCloud Drive - Empresas | ⌃⇧⌘I | removed or hidden at runtime | `cmdGoToDataSeparatedICloud:` |

## 6. Window (Ventana)

Menu bar title x=361, width 70. Open menu frame: x=356, y=31, 343×425 pt.

| # | English | es-419 | Shortcut | Kind | Notes |
|---|---|---|---|---|---|
| 1 | Minimize | Minimizar | ⌘M | action |  |
| 2 | Minimize All | Minimizar todo | ⌥⌘M | alternate (hold ⌥) | Alternate of “Minimize”. Added by AppKit. |
| 3 | Zoom | Maximizar |  | action |  |
| 4 | Zoom All | Maximizar todo |  | alternate (hold ⌥) | Alternate of “Zoom”. Added by AppKit. |
| 5 | Fill | Rellenar | ⌃🌐F | action | Added by AppKit. |
| 6 | Center | Centrar | ⌃🌐C | action | Added by AppKit. |
| 7 | — | — | | separator | |
| 8 | Move & Resize | Desplazar y redimensionar |  | submenu | Icon: window with arrow. |

> **Submenu of #8 “Move & Resize” (Desplazar y redimensionar)**
> 
> | # | English | es-419 | Shortcut | Kind | Notes |
> |---|---|---|---|---|---|
> | 1 | Halves | Mitades |  | header | Section header label. |
> | 2 | Left | Izquierda | ⌃🌐← | action | Added by AppKit. |
> | 3 | Right | Derecha | ⌃🌐→ | action | Added by AppKit. |
> | 4 | Top | Superior | ⌃🌐↑ | action | Added by AppKit. |
> | 5 | Bottom | Inferior | ⌃🌐↓ | action | Added by AppKit. |
> | 6 | — | — | | separator | |
> | 7 | Quarters | Cuartos |  | header | Section header label. |
> | 8 | Top Left | Superior izquierdo |  | action | Added by AppKit. |
> | 9 | Top Right | Superior derecho |  | action | Added by AppKit. |
> | 10 | Bottom Left | Inferior izquierdo |  | action | Added by AppKit. |
> | 11 | Bottom Right | Inferior derecho |  | action | Added by AppKit. |
> | 12 | — | — | | separator | |
> | 13 | Arrange | Disposición |  | header | Section header label. |
> | 14 | Left & Right | Izquierda y derecha | ⌃🌐⇧← | action | Added by AppKit. |
> | 15 | Left & Quarters | Izquierda y cuartos | ⌃🌐⌥⇧← | action | Added by AppKit. |
> | 16 | Right & Left | Derecha e izquierda | ⌃🌐⇧→ | action | Added by AppKit. |
> | 17 | Right & Quarters | Derecha y cuartos | ⌃🌐⌥⇧→ | action | Added by AppKit. |
> | 18 | Top & Bottom | Superior e inferior | ⌃🌐⇧↑ | action | Added by AppKit. |
> | 19 | Top & Quarters | Superior y cuartos | ⌃🌐⌥⇧↑ | action | Added by AppKit. |
> | 20 | Bottom & Top | Inferior y superior | ⌃🌐⇧↓ | action | Added by AppKit. |
> | 21 | Bottom & Quarters | Inferior y cuartos | ⌃🌐⌥⇧↓ | action | Added by AppKit. |
> | 22 | Quarters | En cuartos |  | action | Added by AppKit. |
> | 23 | — | — | | separator | |
> | 24 | Return to Previous Size | Regresar al tamaño anterior | ⌃🌐R | action | Disabled. Added by AppKit. |

| # | English | es-419 | Shortcut | Kind | Notes |
|---|---|---|---|---|---|
| 9 | Full Screen Tile | Ventana en pantalla completa |  | submenu | Icon: split window. |

> **Submenu of #9 “Full Screen Tile” (Ventana en pantalla completa)**
> 
> | # | English | es-419 | Shortcut | Kind | Notes |
> |---|---|---|---|---|---|
> | 1 | Left of Screen | Parte izquierda de la pantalla |  | action | Added by AppKit. |
> | 2 | Right of Screen | Parte derecha de la pantalla |  | action | Added by AppKit. |

| # | English | es-419 | Shortcut | Kind | Notes |
|---|---|---|---|---|---|
| 10 | — | — | | separator | |
| 11 | Bring All to Front | Traer todo al frente |  | action |  |
| 12 | Arrange in Front | Traer a primer plano |  | alternate (hold ⌥) | Alternate of “Bring All to Front”. Added by AppKit. |
| 13 | Cycle Through Windows | Recorrer ventanas | ⌘< | action | Nib/US-layout shortcut ⌘`. |
| 14 | Remove Window from Set | Quitar ventana del conjunto |  | action | Disabled. Stage Manager item. |
| 15 | — | — | | separator | |
| 16 | Show Previous Tab | Mostrar pestaña anterior | ⌃⇧⇥ | action | Disabled. Added by AppKit. |
| 17 | Show Next Tab | Mostrar pestaña siguiente | ⌃⇥ | action | Disabled. Added by AppKit. |
| 18 | Move Tab to New Window | Mover pestaña a una ventana nueva |  | action | Disabled. Added by AppKit. |
| 19 | Merge All Windows | Unir todas las ventanas |  | action | Disabled. Added by AppKit. |
| 20 | — | — | | separator | |
| 21 | — | — | | separator | |
| 22 | Show Progress Window | Mostrar ventana de progreso |  | action | Disabled. |
| 23 | — | — | | separator | |
| 24 | humbe | humbe |  | checkable | Checked (✓). User data, not localized. Window list entry, one per open window. Icon: window. |

## 7. Help (Ayuda)

Menu bar title x=430, width 59. Open menu frame: x=425, y=31, 360×93 pt.

| # | English | es-419 | Shortcut | Kind | Notes |
|---|---|---|---|---|---|
| 1 | Help search field | (untitled) |  | view | Custom view with the Help search field, 40 pt tall. |
| 2 | Mac User Guide | Manual de uso de la Mac | ⌘? | action |  |
| 3 | Tips for Your Mac | Consejos para tu Mac |  | action |  |

## Left out of Fushi

Finder items Fushi does not show, and why (sweep of 2026-11-30, chrome rows
C16 and C18 in `fushi-lab/README.md`). Alternates never show on Linux, where
dbusmenu has none.

| Menu | Item | Why |
|---|---|---|
| File | Always Open With (hold ⌥) | BK has no submenu alternates; Get Info ▸ Open with ▸ «Cambiar todo…» sets the default app. |
| File | Manage Shared File… | iCloud. |
| Go | Select Startup Disk (hold ⇧) | It selects the startup disk on the Desktop, which Fushi does not draw. |
| Go | Library (hold ⌥) | Linux splits it into `~/.config`, `~/.local/share` and `~/.cache`. |
| Go | AirDrop, iCloud Drive, Shared | Apple services. |
| Go | Network (macOS only) | Drawn disabled on macOS, where Finder browses the network; on Linux it opens Fushi's Network place, GVfs's `network:///` (`platform::BROWSES_NETWORK`). |
| Window | Cycle Through Windows above Remove Window from Set | AppKit inserts its Stage Manager item right after Arrange in Front; Finder's item comes first because it is AppKit's private `_cycleWindows:`. Fushi's is the kit's own action, so the two trade places. |

## Linux extras

Items Finder does not have, which Fushi adds only while the setting that turns
the extra on is on (AGENTS.md, owner rule 7). With every extra off, the menus
are the ones above.

### Split View

Setting: Settings ▸ Visualización ▸ Extras de Linux ▸ «Habilitar vista dividida», off
by default. Both items go in View (§4), after Hide Status Bar and its own
separator. How the view works: [split-view.md](split-view.md).

| # | English | es-419 | Shortcut | Kind | Notes |
|---|---|---|---|---|---|
| 1 | Show Split View / Hide Split View | Mostrar vista dividida / Ocultar vista dividida | F3 | action | Title follows whether the split shows. |
| 2 | Pane | Panel |  | submenu | Enabled while the split shows. |
| 2.1 | Copy to Other Pane | Copiar al otro panel | ⌃⇧C | action |  |
| 2.2 | Move to Other Pane | Mover al otro panel | ⌃⇧M | action |  |
| 2.3 | Open in Other Pane | Abrir en el otro panel |  | action |  |
| 2.4 | — |  |  | separator |  |
| 2.5 | Focus Left Pane | Enfocar panel izquierdo | ⌃1 | action |  |
| 2.6 | Focus Right Pane | Enfocar panel derecho | ⌃2 | action |  |
| 2.7 | — |  |  | separator |  |
| 2.8 | Sync Other Pane | Sincronizar el otro panel | ⌃⇧S | action |  |
