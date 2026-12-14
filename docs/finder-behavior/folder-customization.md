# Folder colour, symbols and custom icons

## Goal

Describe how Finder gives a folder a colour, a symbol or an emoji («Personalizar carpeta…», Customize Folder…) and how it gives any item a custom image icon. The doc covers where each record is stored, what survives a copy, how other Linux file managers store the same things, and what Fushi and BK need to rebuild it.

## Reader and scope

The reader is an engineer who builds Fushi's icons, the Customize Folder popover or Get Info. The scope covers:

- the popover and the menus that open it;
- how a customized folder is drawn at each size and in each view;
- the classic custom icon;
- the storage on macOS and on Linux, and a proposal for Fushi and BK.

Tags themselves are in [feature-catalogue.md](feature-catalogue.md) part D. The Get Info window is in [get-info.md](get-info.md).

## Inputs and outputs

- Inputs:
  - Finder on a lab folder: Accessibility, window captures and a few guarded clicks.
  - `xattr` on the lab items.
  - IconServices' own reader, `ISFolderIconConfiguration`, called from a probe.
  - Finder's strings and binary.
  - Source reading for the Linux file managers.
  - The owner's [malaysia-icon-theme](https://github.com/HBlanqueto/malaysia-icon-theme) and the Malaysia desktop's folder tinting.
- Outputs: this document. The captures `00`–`16` are in the `folder-custom/` folder of the sessions' shared notes, not in the repository.

## System

macOS 27.2.1 (26B131), language es-419, Dark appearance, one 2560 × 1440 display at 1x. Lab data was on an external APFS SSD; the second volume was the internal APFS disk.

## How it was measured

The shared method and the `ax` probe are in [README.md](README.md#method). This doc departs from it in one way: the popover's colour and symbol buttons are SwiftUI views that ignore `AXPress`, so five short bursts posted real clicks.

1. **Lab.** Folders `Tinte`, `Simbolo`, `Emoji`, `Etiqueta`, `Imagen`, `Referencia` (each with one file inside) and `Vacia` (empty), plus `nota.txt` and a 512 px orange PNG. Later steps added `doc.txt`, `WS`, `SinBandera`, `DosA`, `DosB` and `Gris`.
2. **Menus.** `ax` opened the context menu of each lab item with `AXShowMenu`, read it, and pressed «Personalizar carpeta…» inside the tag row with `AXPress`.
3. **Popover.** `ax tree` dumped the popover. `screencapture -l` captured it; this works while other windows cover it.
4. **Clicks.** Each burst:
   - activated Finder and checked that the front Finder window showed the lab folder;
   - posted a click only if the topmost window at that point was the lab popover or Info window;
   - put the pointer back and gave the front back to the app that had it.

   The clicks chose the tag Azul, the symbols `hand.thumbsup.fill`, `dog.fill` and `cat.fill`, the tag Verde, and the emoji 😍. They also selected the Get Info header icon. The clipboard was saved before each paste and restored after it.
5. **Records.** `xattr -l` and `xattr -px` after every change. FinderInfo flags are the big-endian `UInt16` at bytes 8–9.
6. **Reader.** A probe loaded `IconServices.framework` and called `-[ISFolderIconConfiguration initWithURL:]` on each item. Candidate xattr values were written to a scratch folder until the reader parsed one. Candidates were binary and XML plists, and JSON with several key names.
7. **Drawing.** A probe drew `NSWorkspace.icon(forFile:)` at 16, 32, 64, 128, 256 and 512 pt and measured the pixels. Finder's own icon, list and column views were captured in Dark appearance.
8. **Survival.** The customized items went through:
   - Finder `duplicate` (AppleScript), `cp -R`, `ditto` and `rsync -a`, on the same volume;
   - Finder `duplicate`, `cp -R` and `mv` onto the internal volume;
   - Finder Compress, `ditto -c -k --sequesterRsrc`, `ditto --keepParent` and `zip -ry`, then `ditto -x -k` and `unzip`.
9. **Settings.** System Settings ▸ Appearance was opened and read by AX, then quit; nothing was changed.
10. **Linux.** Source of Nautilus 45–51 and main, GVfs, Nemo, Caja, KIO, Dolphin, folder-color-switcher, Costales' folder-color and the icon themes, read at pinned commits. Every Linux fact below cites its source.
11. **Theme.** `tools/color/build.py`, `Malaysia/folder-palette.json` and the generated folder SVGs of malaysia-icon-theme at `af948bbfa`, and the portal's `folders.rs` on malaysia `main` at `58fe07c`, read without changing either repository. A script counted the palette strings in each folder SVG, matched Finder's 527 symbol names (read again by AX) against the theme's file list from `git ls-files`, and composed a few coloured figure folders with the portal's replacement for capture `16`.

## 1. Customize Folder

### Where it is offered

The item is not a menu entry. It is the button under the tag dots in the tag row (`cmdSetLabel:`, a custom view of 49 pt), where «Etiquetas…» (Tags…) is for other selections.

| Place | Selection | Button in the tag row | Source |
|---|---|---|---|
| Item context menu | one folder | «Personalizar carpeta…» | AX dump, capture `00` |
| Item context menu | one file, two folders, or a folder and a file | «Etiquetas…» | AX dump |
| File menu («Archivo») | one folder | «Personalizar carpeta…» | AX dump with Finder active |
| Toolbar Action menu («Acción») | one folder | «Personalizar carpeta…» | AX dump |
| Path bar item menu, sidebar row menu | — | not offered | AX dump |
| Get Info | — | not offered; the header icon has no AX action | AX dump |

- Strings: `LocalizableMerged.strings N160.2` gives "Customize Folder…" / «Personalizar carpeta…»; `N160` gives "Tags…" / «Etiquetas…».
- Action: `-[TBaseBrowserViewController cmdCustomizeFolderPopover:]`, validated by `validateCustomizeFolderPopover:` (Finder binary).
- The button is 137 × 18 pt at x = 39 of the menu, beside an 18 × 18 tag glyph at x = 15. It sits 28 pt below the dots.
- There is no keyboard shortcut.
- [finder-menus.md](../finder-menus.md) lists the item as hidden because AX does not show it as a menu item.

### The popover

The popover is attached to the item's icon (an `AXPopover` child of the row's `AXImage`), with its arrow pointing at the icon. In list view it opened to the right of the icon and was moved down to stay below the menu bar. Its frame is 346 × 696 pt. The content is a 320 × 670 hosting view inset 13 pt; coordinates below are inside that view.

| Element | AX | Frame (content coords) | Notes |
|---|---|---|---|
| Preview | — | folder 80 × 64 at (120, 31) | The folder as it will look; it updates live. |
| Name | `AXStaticText` `folderName` | centred, y = 116, 16 tall | The folder name. |
| Remove tags | `AXButton` `RemoveAllTagsButton` «Borrar todas las etiquetas» | 20 × 20 at (12, 147) | Tag glyph with a slash; disabled when there are no tags. |
| Colour dots | `AXButton` `tag-Rojo` … `tag-Gris`, help «Agregar etiqueta a carpeta» | 26 × 26, x = 42 + 34 n, y = 144 | Red, orange, yellow, green, blue, purple, gray. |
| More tags | `AXMenuButton` `tagOverflowMenuButton` «Agregar» | 28 × 28 at (280, 143) | A «+» circle. Its menu lists the tags without a colour (here Trabajo, Importante, Casa), a separator, then «Editar etiquetas…» and «Editar todas las etiquetas…». |
| Symbol grid | `AXScrollArea` `symbolScrollView` | 320 × 426 at (0, 203) | 6 columns of 44 × 44 buttons from x = 20. A 16 pt group heading sits above each group, with 10 pt before the next heading. |
| Clear | `AXButton` `clearButton` «Borrar» | 147 × 24 at (8, 638) | Disabled until the folder has a symbol or emoji. |
| Emoji | `AXButton` `emojiButton` «Emojis» | 147 × 24 at (165, 638) | Help «Seleccionar emoji para la carpeta». After a pick, its glyph is the chosen emoji. |

Captures: `01` (initial), `02` (blue tag and a symbol), `03` (after an emoji).

**Applied tags.** An applied colour moves to the front of the dot row. It gets a check mark and the help text «Eliminar etiqueta de la carpeta»; pressing it again removes the tag. A 16 pt gap with a thin divider separates applied dots from the rest.

**Symbol grid.** There are 527 SF Symbols in seven groups, read by scrolling the grid through AX. The counts below are lower bounds: 30 symbols fell between headings during the scroll.

| Group (es-419) | AX id | Symbols | First ones |
|---|---|---|---|
| Personas | `group-key-people` | 41 | `person.fill`, `person.2.fill`, `person.crop.circle` |
| Animales y naturaleza | `group-key-animals_and_nature` | 45 | `hare.fill`, `tortoise.fill`, `dog.fill` |
| Alimentos y bebidas | `group-key-food_and_drink` | 13 | `fork.knife`, `cup.and.saucer.fill` |
| Actividad | `group-key-activity` | 106 | `soccerball`, `baseball`, `basketball.fill` |
| Viajes y lugares | `group-key-travel_and_places` | 37 | `airplane`, `car.fill` |
| Objetos | `group-key-objects` | 174 | `pencil`, `scissors`, `ruler.fill` |
| Símbolos | `group-key-symbols` | 81 | `heart.fill`, `star.fill`, `globe` |

- Each button's identifier is the SF Symbol name, its description the symbol's spoken name, and its help «Seleccionar símbolo para la carpeta».
- The chosen symbol is `selected` and drawn on a filled blue circle with a ring (capture `02`).

**Behaviour** (clicked and read back):

1. A colour dot adds that tag to the folder at once. The popover stays open.
2. A symbol applies at once and replaces any emoji.
3. «Emojis» opens a second popover below the button: the system emoji picker. Picking an emoji applies it at once, replaces any symbol and closes the picker; the first popover stays.
4. «Borrar» removes the symbol or emoji only. Tags stay.
5. Apple's guide adds that folders that come with the Mac cannot be customized, except the home folder ([Mac User Guide](https://support.apple.com/guide/mac-help/change-icons-for-files-or-folders-on-mac-mchlp2313/mac)); not measured here.

**Emoji picker.** It is the system Character Viewer in a 346 × 470 popover (capture `04`). Inside the 320 × 444 content:

- a search field («Buscar») 300 × 28 at (10, 10);
- a grid of 36 × 38 cells at 48 pt across and 44 pt down, six per row, starting with «Usados frecuentemente»;
- a bottom bar of category buttons: Usados frecuentemente, Caras y personas, Animales y naturaleza, Alimentos y bebidas, Actividad, Viajes y lugares, Objetos, Símbolos, Banderas, then «Adelante» to symbol sets such as Letterlike Symbols and Pictographs.

**A classic custom icon blocks a symbol.** Choosing a symbol or emoji on a folder with a pasted image icon opens a 304 × 258 critical alert (capture `05`):

- text `AL15`: «Para mostrar el emoji o símbolo seleccionado, primero debes eliminar el ícono actual. Esta acción no se puede deshacer.»;
- buttons `AL15.1` «Eliminar y personalizar» (destructive, red) and `AL15.2` «Mantener ícono actual» (the default).

«Eliminar y personalizar» deletes the folder's `Icon\r` file and writes the symbol.

## 2. How a customized folder is drawn

### Colour comes from tags

The colour is the folder's **last** colour tag:

- a folder tagged [Rojo, Azul] is blue, and [Azul, Rojo] is red;
- a folder with only colourless tags keeps the default blue.

Finder tints the folder in its views even when the folder has no other customization. `NSWorkspace.icon(forFile:)` returns the tinted icon only when the folder also has the custom-icon flag (§4). Captures: `06`, `07`, `08`.

IconServices maps each tag to a system colour, `ISFolderIconConfiguration.systemTintColor`. Values are from `resolvedTintColorForAppearance:`, light / dark:

| Tag | Finder label index | IconServices tint | RGB light | RGB dark |
|---|---|---|---|---|
| Rojo | 6 | 0 `red` | 255, 56, 60 | 255, 66, 69 |
| Naranja | 7 | 1 `orange` | 255, 141, 40 | 255, 146, 48 |
| Amarillo | 5 | 2 `yellow` | 255, 204, 0 | 255, 214, 0 |
| Verde | 2 | 3 `green` | 52, 199, 89 | 48, 209, 88 |
| Azul | 4 | 7 `blue` | 0, 136, 255 | 0, 145, 255 |
| Morado | 3 | 9 `purple` | 203, 48, 224 | 219, 52, 242 |
| Gris | 1 | 13 `gray` | 142, 142, 147 | 152, 152, 157 |

- The tint enum also has teal 4, mint 5, cyan 6, indigo 8, pink 10, white 11, black 12 and brown 14; tags never use them.
- The tint keeps the folder's shading. Finder's dark-appearance icon view at 64 pt gave these front-face colours, top to bottom (capture `06`):
  - default 156, 198, 239 → 130, 174, 221;
  - Verde 145, 218, 122 → 122, 194, 97;
  - Azul 125, 154, 246 → 100, 130, 220.
- The switch is Settings ▸ Tags ▸ «Teñir las carpetas según las etiquetas», key `AppleDisableTagBasedIconTinting` ([feature-catalogue.md](feature-catalogue.md)).

**System Settings ▸ Appearance ▸ «Color de carpetas»** (Folder color) is a separate, system-wide default, not Finder's (capture `15`):

- It sits under «Estilo de íconos y widgets».
- Its pop-up offers «Automático» (the default here), Rojo, Naranja, Amarillo, Verde, Azul, Morado, Rosa, Grafito, a separator and «Elegir color…».
- The Appearance extension applies it through SkyLight (`SLSIconAppearanceTheme`, `SLSIconAppearanceTintColorName`).
- It was not changed, so how it combines with a tag tint was not measured.

### Symbol and emoji

Measured on IconServices renders at 512 pt (captures `12`, `13`, `14`), and checked against Finder's views (captures `06`–`09`):

| Fact | Value |
|---|---|
| Position | Centred on the front face: x = 0.50, y ≈ 0.56 of the icon from the top. At 512 pt the face spans y = 137–445. |
| Symbol size | Fitted to about 0.46 × 0.39 of the icon edge: `dog.fill` 236 × 198 at 512, 118 × 102 at 256. A tall symbol is narrower: `hand.thumbsup.fill` 174 × 180. |
| Symbol colour | The face colour darkened to about 85 % (light: 99, 195, 239 → 83, 166, 204), with a light inner edge: a deboss. It follows the tint, so it is darker blue on a blue folder. |
| Emoji size | About 0.32 of the icon edge (164 × 162 at 512, 82 × 82 at 256), drawn in full colour, not debossed. |
| Small sizes | Both are still drawn at 32 and 16 pt (capture `11`); at 16 pt the symbol is a few pixels wide. |
| Paper sheet | A folder drawn through a configuration (tinted, symbol or emoji) shows a white sheet between the back panel and the front face when it is not empty (y ≈ 115–135 at 512). An empty folder (`Vacia`) has no sheet. A plain folder has no sheet either way. |
| Icon box | A configured folder fills x = 4–507, y = 58–469 of 512. A plain folder fills x = 13–498, y = 63–456. |

Every view uses the same icon:

- icon view at 64 pt;
- list and column views at 16 pt;
- the path bar item;
- the Get Info header at 32 pt and its title-bar proxy icon (capture `09`);
- the popover preview.

The sidebar was not tested, because adding a folder would change the owner's sidebar.

## 3. Classic custom icon

**Set:** select the header icon in Get Info (one click), then Edit ▸ «Pegar» (⌘V) with an image on the clipboard. Measured on folders:

- With the icon selected, Edit shows «Copiar» and «Pegar» enabled. «Cortar» was enabled only on a folder that already had a custom icon (here a symbol). After a paste, Undo reads «Deshacer pegado».
- On `nota.txt` two clicks did not select the header icon, and «Pegar» stayed disabled. The file case was rebuilt with `NSWorkspace.setIcon(_:forFile:options:)` instead (§4).

**Remove:** Edit ▸ «Cortar» with the icon selected ([Mac User Guide](https://support.apple.com/guide/mac-help/change-icons-for-files-or-folders-on-mac-mchlp2313/mac); not measured here).

**Drawn as:** the pasted image scaled into the whole icon square, in every view. It ignores tag tints: the orange square stayed orange with a blue tag (captures `06`–`08`).

**Paste over a symbol:** pasting an image on a folder with a symbol deletes `com.apple.icon.folder#S` and writes `Icon\r`, without an alert. The reverse direction asks first (§1).

## 4. Storage

| What | Record | Value |
|---|---|---|
| Colour | `com.apple.metadata:_kMDItemUserTags` | Binary plist array of `"Name\nIndex"`, e.g. `["Azul\n4"]`. Finder also writes the label index into FinderInfo flag bits 1–3 (`0x0008` for blue, `0x0004` for green). |
| Symbol | `com.apple.icon.folder#S` | UTF-8 JSON, no newline: `{"sym":"hand.thumbsup.fill"}` |
| Emoji | `com.apple.icon.folder#S` | `{"emoji":"😍"}` |
| Symbol or emoji present | `com.apple.FinderInfo` (32 bytes) | flag `0x0400` (`kHasCustomIcon`), e.g. `04 08` with a blue tag |
| Folder image icon | `<folder>/Icon\r` | Empty data fork. FinderInfo type `icon`, creator `MACS`, flags `0x4010` (invisible). Resource fork with `'icns'` ID −16455; Finder's paste of a 512 px PNG built ten members (`ic04`, `ic05`, `ic07`–`ic14`), 37,120 bytes. The folder gets flag `0x0400`. |
| File image icon | the file's own `com.apple.ResourceFork` | `'icns'` −16455 and flag `0x0400` (from `NSWorkspace.setIcon`). |

Facts:

1. Of the values tried, IconServices parsed only JSON with the keys `sym` and `emoji`. Plists, other JSON keys (`symbol`, `symbolName`, `ISSymbolName`) and colour keys (`tint`, `color` and others) did not parse; the tint always comes from tags. Its in-memory form is `ISFolderIconConfiguration`: `symbolName`, `emoji`, `systemTintColor`, `folderEmpty`, `assetCatalogImageName`.
2. The `0x0400` flag is required. A folder with the `#S` xattr and no FinderInfo (`SinBandera`) is drawn plain.
3. Another program can write it. `xattr -w 'com.apple.icon.folder#S' '{"sym":"star.fill"}'` plus FinderInfo `0x0400` made Finder draw the star on `Vacia`.
4. `«Borrar»` deletes `#S` and clears `0x0400`. The tag and label bits stay. When no flag is left, FinderInfo is deleted.
5. The `#S` suffix marks the xattr syncable: `xattr_flags_from_name` returns `XATTR_FLAG_SYNCABLE`, and `xattr_preserve_for_intent` keeps it for both copy and sync (`xattr_flags.h`). FileProvider lists it with `_kMDItemUserTags` among the attributes it syncs (strings in the dyld shared cache).

Survival (`Tinte`: tag, symbol and flag; `Imagen`: `Icon\r`; `doc.txt`: resource fork):

| Operation | Result |
|---|---|
| Finder duplicate, `cp -R`, `ditto` (same volume) | all kept |
| Finder duplicate, `cp -R`, `mv` to another APFS volume | all kept |
| `rsync -a` (macOS) | all lost: no xattrs, FinderInfo or resource fork; `Icon\r` copied empty |
| Finder Compress, then `ditto -x -k` | all kept |
| Finder Compress, then `unzip` | lost. The records stay as AppleDouble files under `__MACOSX/` (`._Tinte` 326 B: FinderInfo and the xattrs; `._Icon\r` 37,240 B: the resource fork), and `Icon\r` is extracted as `Icon`. |
| `ditto -c -k --keepParent Tinte` | the folder's own records are not archived, only its children's |
| `zip -ry` | all lost; `Icon\r` stored as an empty file |

## 5. Linux equivalents

Each fact below was read in source, not run.

| File manager | Custom image | Theme icon name | Colour feature | Emblems |
|---|---|---|---|---|
| Nautilus 45–51 | GVfs `metadata::custom-icon`: a URI, or for a folder a path relative to it ([nautilus-file.c](https://gitlab.gnome.org/GNOME/nautilus/-/blob/49.0/src/nautilus-file.c#L4339-4355)); Properties writes it, folders only since 46 ([properties](https://gitlab.gnome.org/GNOME/nautilus/-/blob/49.0/src/nautilus-properties-window.c#L788-802)) | reads `metadata::custom-icon-name` with dash fallbacks (`folder-red` → `folder`); never writes it | none | reads `metadata::emblems` (stringv), draws `emblem-K` |
| Nemo 6.8 | `custom-icon` ([nemo-file.c](https://github.com/linuxmint/nemo/blob/25cc317061d708171d79a0ae5b5b39e95562829d/libnemo-private/nemo-file.c#L4385-4450)) | `custom-icon-name`, no fallback | folder-color-switcher writes `custom-icon` as a `file://` URI into a colour theme such as `Mint-Y-Red` ([source](https://github.com/linuxmint/folder-color-switcher/blob/22cbc6745fe2ade342475d7a0c29a75c7760e8ef/usr/share/nemo-python/extensions/nemo-folder-color-switcher.py#L193-245)) | `emblems` |
| Caja 1.29 | `custom-icon` ([caja-metadata.h](https://github.com/mate-desktop/caja/blob/8e1426dfa94da30d20b8d55d7876a4e4ed0c0793/libcaja-private/caja-metadata.h#L76-78)) | not read | Costales' folder-color writes `custom-icon` as a `file://` URI of the theme's `folder-<colour>` ([source](https://github.com/costales/folder-color/blob/af8dd5323c253740a0bc0a9ffea0af9e675f73ef/extension/folder-color.py#L170-205)) | `emblems`, with a Properties tab |
| Dolphin / KIO | `<folder>/.directory`, `[Desktop Entry] Icon=` a theme name, an absolute path or `./relative`; folders only ([kfileitem.cpp](https://invent.kde.org/frameworks/kio/-/blob/be4883bd816fa5737ee8cf5153936a771e8c8270/src/core/kfileitem.cpp#L1199-1231)) | the same key | Dolphin 25.08 «Set Folder Icon» writes `Icon=folder-red` and the like ([source](https://invent.kde.org/system/dolphin/-/blob/556b36b88e89f13a1ce362f8be3af3472d64fefb/src/itemactions/setfoldericonitemaction.cpp#L44-62)) | none set by the user |

GVfs storage:

- Metadata lives in binary tree files under `~/.local/share/gvfs-metadata/` ([metatree.c](https://gitlab.gnome.org/GNOME/gvfs/-/blob/cb179822b57661204d0d821cd0ace3bfaf34b806/metadata/metatree.c#L586)).
- It is written only through the D-Bus service `org.gtk.vfs.Metadata` ([interface](https://gitlab.gnome.org/GNOME/gvfs/-/blob/cb179822b57661204d0d821cd0ace3bfaf34b806/metadata/dbus-interface.xml)), which is internal to GVfs and has no stability promise found.
- It is keyed by path. Moves outside GIO (`mv`, KIO, `std::fs`) lose it ([gdaemonvfs.c](https://gitlab.gnome.org/GNOME/gvfs/-/blob/cb179822b57661204d0d821cd0ace3bfaf34b806/client/gdaemonvfs.c#L1371-1440)).
- On removable drives it stays in the user's database on that machine.

Themes and specs:

- The Icon Naming Spec has no coloured folders ([spec](https://specifications.freedesktop.org/icon-naming/latest/)).
- Breeze ships `folder-{black,blue,brown,cyan,green,grey,magenta,orange,red,violet,yellow}` ([tree](https://invent.kde.org/frameworks/breeze-icons/-/tree/af0eb77aee33c6a1b0f9ab18133e8085bc018868/icons/places/64)).
- Papirus ships 25 colours ([tree](https://github.com/PapirusDevelopmentTeam/papirus-icon-theme/tree/626182cfe885b7eb2dbb7bcae5cde6d8d1048f2f/Papirus/64x64/places)).
- Adwaita, upstream Yaru and Mint-Y ship none.
- No cross-desktop custom-icon attribute exists; the freedesktop extended-attribute list has none ([CommonExtendedAttributes](https://wiki.freedesktop.org/CommonExtendedAttributes/)).

### The Malaysia icon theme

The owner's [malaysia-icon-theme](https://github.com/HBlanqueto/malaysia-icon-theme) is the artwork for this feature (read at `af948bbfa`). Its folders already follow Finder: no outline, one drop shadow, a lit top edge and a figure pressed into the front.

| Fact | Value | Source |
|---|---|---|
| Template | One shape for every folder: a back panel, a front face, an edge shade and a white highlight line. The viewBox is 64 units, drawn at 128 px, with a `drop` shadow filter. | `tools/color/build.py` `folder()` |
| Palette | `Malaysia/folder-palette.json` has three entries. **`light`:** back `#7ebee8` → `#6cb5e1`, front `#87ccf2` → `#66b1de`, glyph `#5596bc`, highlight opacity 0.65. **`dark`:** glyph `#123b6c`, highlight 0.35. **`tinted`:** for each of the five colours, an HLS lightness and a share of the tint's saturation, with the tint's hue. | `FOLDER_PALETTE`, `palette()` |
| Figures | 50 named folders (`FOLDERS`): `folder-music`, `folder-code`, `folder-locked`… Each presses a 16 px stroke figure into the front: `translate(18 21.5) scale(1.75)`, a white copy 0.4 lower at opacity 0.45, then the glyph colour at 0.9. | `FOLDERS`, `emboss()` |
| Figure placement | Centre at (0.50, 0.555) of the icon, 0.44 of its edge. Finder's symbol sits at (0.50, 0.56) and is about 0.46 (§2). | arithmetic on `emboss()` |
| Colours | 11 plain `folder-<colour>`: red, orange, yellow, green, cyan, blue, purple, pink, brown, grey, black. All use the `tinted` spec and exist only in `Malaysia`; `Malaysia-Dark` inherits them. | `FOLDER_COLORS` |
| Dark | `Malaysia-Dark` holds the same 50 figure folders and the plain folder, in the `dark` palette. | `files("dark")` |
| Not in the theme | Finder's paper sheet in a non-empty folder; emoji. | — |

**The desktop already tints folders.** `appearance.icon_color` (System Settings › Appearance «Folder color») is Malaysia's counterpart of macOS «Color de carpetas». It gives one colour to every folder. Source: malaysia `crates/xdg-desktop-portal-malaysia/src/folders.rs` and `docs/configuration/options.md` at `58fe07c`.

1. The portal reads the installed palette.
2. It replaces the five light colours and the highlight opacity in each of the 52 listed SVGs.
3. It writes a hidden theme, `~/.local/share/icons/Malaysia-Tinted-<rrggbb>`, and publishes it as `folder-theme`.
4. The Dock follows `folder-theme`.

**Finder's colours in the theme.** All seven tag colours exist as `folder-<colour>`. The theme uses the older Apple system colours, so three differ from macOS 27's folder tints (§2):

| Colour | Theme | macOS 27 |
|---|---|---|
| orange | `#ff9500` | `#ff8d28` |
| blue | `#007aff` | `#0088ff` |
| purple | `#af52de` | `#cb30e0` |

Red, yellow, green and grey match or differ by a few units. Dolphin and Breeze name purple `folder-violet`.

**Finder's symbols in the theme.** Of the 527 symbols in Finder's grid:

- **51 match one of 28 figure folders** by the drawn object. Examples:
  - `folder-music` (music note), `folder-pictures` (photo);
  - `folder-locked` (closed lock), `folder-mail` (envelope);
  - `folder-book` (book), `folder-games` (game controller);
  - `folder-trash`, `folder-cloud`, `folder-language` (globes), `folder-tar` (box);
  - `user-home` (house), `user-desktop` (display).
- **47 more have a symbolic icon of the same object name** in `Malaysia/symbolic`: dog, cat, tree, airplane, bus, calendar… These are MacTahoe's filled shapes, not stroke figures, and no stroke source is installed.
- **33 are in BK's `Symbol`** by SF name.
- **About 400 have no counterpart.**

The list came from `git ls-files`. This volume is case-insensitive, so five case-clashing names are shadowed on disk, all app symbolics such as `org.gnome.Weather-symbolic.svg`. `git ls-files` still counts them, and no folder icon clashes.

### Composing at draw time

The proposal is that per-folder customization writes no icon files: Fushi composes the folder in memory from the theme and caches it. I checked it against the files:

1. **The replacement is clean.** Each of the 51 folder SVGs in the palette's list holds:
   - each light colour exactly once;
   - the glyph colour once, when it has a figure;
   - `stroke-opacity="0.65"` once.
2. **Colour plus figure needs no new code.** Take the installed `folder-<figure>.svg` and apply the portal's replacements for the tint: the result is the coloured figure folder, with the figure's stroke in the tinted glyph colour. Capture `16` shows it, drawn with CoreSVG for the preview, without the shadow filter.
3. **Read the base from the installed `Malaysia` theme**, not from the current theme.
   - Under a desktop tint the current folders are `Malaysia-Tinted-*`, whose colours are already replaced.
   - A per-folder tint always starts from the light file, as the portal does. A coloured folder therefore looks the same in both schemes, like `folder-<colour>`.
   - An uncoloured folder follows the scheme by plain lookup: `Malaysia`, `Malaysia-Dark`, or `folder-theme` under a desktop tint.
4. **BK draws it already.** `Image::data` takes SVG bytes, and `rasterize_svg` (`crates/bk/src/symbol.rs`) renders them with Skia's `svg::Dom`. The Dock draws these files with the same module, and `build.py` refuses shapes Skia draws wrong (`skia_unsafe()`). The cache key is (icon name, tint, size, scale).
5. **The palette maths lives once.** `Palette::replacements` already uses `ctdesign::Rgba::to_hsl` and `from_hsl`, so it can move from the portal into `ctdesign`, with a test that every listed icon takes five or six hits. The portal and Fushi both call it.
6. **An emoji goes over the raster**, as text at 0.32 of the edge, centred on the figure point. It does not go into the SVG: BK's SVG renderer has no font manager (`FontMgr::empty()`), and the theme forbids `<text>`.

Where it fails or falls short:

- **Other icon themes.** Without `folder-palette.json` there is no tint. Fushi falls back to a named `folder-<colour>` or `folder-<figure>` in the current theme (Breeze and Papirus have colours), else the plain folder.
- **Literal strings.** The replacement depends on how `build.py` writes the colours. A template change breaks every consumer silently; the shared test catches it.
- **On a coloured folder the figure reads as drawn on, not pressed in.** The `tinted` glyph lightness is 0.22 against a front of 0.66, while Finder's symbol is about 85 % of the face's brightness (§2). Capture `16` shows the difference. It is one palette value, but changing it also changes the desktop tint.
- **Symbols outside the 50 figures** have no installed stroke source.

### Storage and interoperability

| Value | Fushi's record | What other file managers get |
|---|---|---|
| Colour | Nothing new. Finder's colour is the last colour tag, kept in Fushi's tag store (`user.xdg.tags`). | colour only: the name `folder-<colour>` |
| Figure | xattr `user.fushi.folder`, holding the theme name of the figure folder (`folder-music`) | figure only: the name `folder-<figure>`. Colour and figure: `folder-<colour>`, so they lose the figure. |
| Symbol | the same xattr, holding the symbol's name on that platform (`dog.fill` on macOS, `avatar-default-symbolic` on Linux) | colour only |
| Emoji | the same xattr, holding the emoji | nothing |
| Custom image | a hidden PNG inside the folder, named in `.directory` `Icon=./…` and in GVfs `metadata::custom-icon`; a file gets GVfs only | the image |

- **The interop name** goes to two places:
  - `.directory` `Icon=`, for Dolphin, which writes the same names itself;
  - GVfs `metadata::custom-icon-name`, for Nautilus (with dash fallback) and Nemo (exact name); Caja ignores it.
- **What others can show.** A named theme icon is visible to other file managers. A free pair of colour and figure is not, unless the theme shipped every combination, which is what this design avoids.
- **No art copied.** The grid's names are Fushi's data, `data/folder-symbols.tsv`: Finder's SF names by group, and the theme's symbolic names in the same groups. macOS draws an SF name at run time; Linux reads the theme's file.
- **Reading order:**
  1. `user.fushi.folder` and the tags;
  2. otherwise `.directory` `Icon=`, GVfs `custom-icon-name` and `custom-icon` from other file managers. A `folder-<x>` name resolves through the theme.
- **Travel.** User xattrs travel with GNU `cp -a`, `mv` and `rsync -X`, but not with a plain `cp` and not to FAT or exFAT (not tested on Linux).

**The macOS build** has no Malaysia theme installed:

1. It writes Finder's records: `com.apple.icon.folder#S` with the SF name, plus FinderInfo `0x0400`.
2. `NSWorkspace` draws the folder with macOS's own art. This is the test platform only.
3. A symbol is written by its SF name; a theme figure name has no SF pair and shows only the tint.

### What belongs in the theme, not in Fushi or BK

1. **Figures for the Finder symbols the owner wants.** A `FOLDERS` row and a stroke source in `src/figures` give `folder-<figure>.svg` in both themes, with its interop name. 28 of the 50 figures already match.
2. **A `folder-violet` alias of `folder-purple`**, for Dolphin's own menu and Breeze's name.
3. **Optional:** a lighter `tinted` glyph, so a figure on a coloured folder reads as pressed in, as in Finder.
4. **Optional:** the emboss geometry in `folder-palette.json` (18, 21.5, 1.75, stroke 1.09, the lit copy), if Fushi should press a BK `Symbol` into a folder. The numbers would then live once.
5. **Optional:** Finder's paper sheet for a non-empty folder, and `FOLDER_COLORS` aligned with macOS 27's tints.

## 6. Proposal for Fushi and BK

**The folder glyph** comes from the Malaysia theme: no new art and no Apple art. It has two layers:

1. `folder.svg` or `folder-<figure>.svg` from the installed `Malaysia` theme, with the palette replacement for the tag's colour;
2. an emoji drawn over the raster, when one is chosen.

**Generic, into BK's tree:**

- `Palette` and `replacements` move from the portal into `ctdesign`, with the hit-count test. The portal and Fushi share them.
- Nothing new in `Image`. `Image::data` with SVG bytes and `rasterize_svg` already draw the result. An earlier draft of this document proposed a shading-preserving tint on `Image`; the palette does that job instead.
- An emoji over an image is an `overlay` of text (`layout/layers.rs`). It is not yet checked on Wayland.
- No emoji picker control in BK: Fushi calls the system's picker through the `platform` pair, as Finder does, and a picker of its own (the Unicode emoji list and CLDR names) is the owner's decision.

**Fushi:**

- The popover from §1. Its grid offers the platform's symbols, in Finder's groups.
- The tag-row button that reads «Personalizar carpeta…» for one folder, in the context, File and Action menus.
- The `AL15` alert.
- The Settings switch `AppleDisableTagBasedIconTinting`, drawn disabled today.
- Resolution:
  - tags give the tint;
  - `user.fushi.folder` gives the figure name or the emoji;
  - the scheme and `folder-theme` give the base of an uncoloured folder.
- The cache, and its invalidation. `icons::icon` keys on `platform::icon_revision()`, which does not change when an xattr changes. Fushi's own writes must bump it, and watched folders must react to attribute changes.
- Copies that keep user xattrs. On Linux `std::fs::copy` drops them, and tags have the same problem today.

**`platform` pair** (one name, two bodies). The JSON and the name maps are pure logic in a `cfg`-free module, with tests.

```rust
pub enum Adornment { Figure(String), Symbol(String), Emoji(String) }
/// The folder's figure (a theme folder name), symbol or emoji, if any.
pub fn folder_adornment(path: &Path) -> Option<Adornment>;
/// `None` removes it.
pub fn set_folder_adornment(path: &Path, adornment: Option<&Adornment>) -> std::io::Result<()>;
/// A PNG; `None` removes the custom icon.
pub fn set_custom_icon(path: &Path, png: Option<&[u8]>) -> std::io::Result<()>;
```

| Function | macOS body | Linux body |
|---|---|---|
| `folder_adornment`, `set_folder_adornment` | Finder's `#S` JSON (`sym` or `emoji`) and FinderInfo `0x0400` | `user.fushi.folder` through `platform::set_attribute`, plus the interop name in `.directory` and GVfs |
| `set_custom_icon` | `NSWorkspace setIcon:forFile:options:` | the hidden PNG, `.directory` and GVfs |

**Omitted or disabled:**

| Part | On Linux | Why |
|---|---|---|
| Finder symbols the theme lacks | left out of the grid; `symbolic/` offers 118 in Finder's groups (Food and Drink 5, People 9) | No Apple art; the theme draws the symbols. |
| «Emojis» picker | the button leaves a focused field to type or paste an emoji into | Malaysia ships no picker Fushi can call without a new dependency; IBus types emoji in that field with its own shortcut. |
| «Color de carpetas» | not Fushi's | The desktop's `appearance.icon_color` is the counterpart, owned by Malaysia's System Settings and portal. |
| Image icon on a file | «Pegar» disabled when GVfs is missing | GVfs is its only Linux store; KDE has none. |
| Syncing `#S` through iCloud | omitted | An Apple service. |

### What Fushi builds

Code: `src/customize.rs` (the popover), `src/folder_style.rs` (records, symbol list, composition), `data/folder-symbols.tsv` (the grid's names), `src/icons.rs` (resolution and cache), the `platform` pair above (`symbol_image`), and in BK `choices::IconPicker`, `symbol::overlay_text`, `symbol::overlay_image` and `ctdesign::FolderPalette`.

1. **Menus.** For one folder that is not a package, «Personalizar carpeta…» takes the place of «Etiquetas…» under the dots, in the item's context menu and in the File menu.
2. **Popover.** Finder's 346 × 696 frame and rows: the live preview, the name, the dots (applied ones first with a check, then a divider), «Borrar todas las etiquetas», the «+» menu (the tags with no color, «Editar etiquetas…» and «Editar todas las etiquetas…», which opens Settings ▸ Tags), the grid and «Borrar». A hairline parts the dots from the grid. The grid holds the platform's symbols in Finder's seven groups: on macOS the SF names of Finder's grid, which macOS draws at run time (`NSImage(systemSymbolName:)`); on Linux the theme's symbolic icons. A name with no artwork is left out. Each symbol is drawn at Finder's 17 pt font in Finder's gray, the chosen one white on the accent circle. A dot toggles its tag at once; a symbol applies at once.
3. **AL15.** A symbol on a folder with its own image asks first; «Eliminar y personalizar» removes the image. BK's `Alert` stacks the two buttons, as `NSAlert` does when a title does not fit half the row.
4. **Drawing.** `icons::icon` resolves the style for the four views, the path bar, the drag picture, Get Info and the popover. A color recolors the light file of the installed `Malaysia` theme; without a color, Linux looks the figure up by name in the current icon theme and macOS uses the theme's light file, as macOS's folders keep their color in both schemes, when the theme is under `$XDG_DATA_DIRS`, else Finder's records through `NSWorkspace`. A symbol is pressed into the face at (0.5, 0.56), fitted in 0.46 × 0.39 of the edge, in the face colour at 85 % (§2), by BK's `symbol::overlay_image`. An emoji is stamped at (0.5, 0.555), 0.32 of the edge.
5. **Get Info.** A click selects the header icon. Edit ▸ Paste gives the item the pasteboard's image (on Linux, folders only), Copy copies the image, and Cut copies and removes it. A pasted image drops the folder's symbol or emoji, without asking, as Finder does.
6. **Settings.** «Tint folders based on tags» works; off, no tag tints a folder.

Verified on macOS 27.2 with the theme at `af948bbfa` under `$XDG_DATA_DIRS`, in a lab instance, Dark and Light: the four views, the path bar, Get Info, the preview, the popover, AL15, Clear and remove tags. Linux was type-checked only.

**Differences left:**

- The popover points at the last press in the window, near the item, not at its icon: BK's collection views do not report an item's frame yet.
- The toolbar's Action menu has no tag row in Fushi yet, so it has no «Personalizar carpeta…».
- «Emojis» shows a focused field in its place, with Finder's `face.smiling`, then the chosen emoji, on the button; on macOS it also opens the Character Viewer (`platform::show_character_picker`), not in a popover of its own as Finder's. Undo («Deshacer pegado») is not built. The «+» menu checks an applied tag, which Finder's was not measured for, and its «Editar etiquetas…» opens Fushi's Edit Tags, which did not open in the lab at 74f1f32.
- A screen reader says a symbol's name (`music.note`, `avatar-default-symbolic`), not a translated name.
- macOS 27.2 has no symbol named `figure.pregnant`, which Finder's People group draws, so Fushi's group has 40 of Finder's 41.
- The folder face is the theme's colour, a little lighter than Finder's (green 93, 200, 118 against 55, 216, 98); the symbol keeps Finder's 85 % of it.
- Records another app writes show the next time Fushi lists the folder: an item whose status-change time moved draws again (`icons::listed`). Linux lists again at once, as inotify reports attribute changes; macOS's kqueue watch does not, so there the icon changes on the next visit.
- Fushi's sidebar draws symbols, as Finder's does; how Finder's sidebar shows a customized folder was not measured.
- Malaysia's portal keeps its own copy of the palette arithmetic; it can call `ctdesign::FolderPalette`.

## What could not be measured

- The sidebar with a customized folder, because adding one changes the owner's sidebar.
- The Get Info paste on a file: the header icon of `nota.txt` did not take the selection, so the file case was rebuilt with `NSWorkspace.setIcon`.
- Removing a pasted icon with Cut, and dragging an image onto the Get Info icon. Apple's guide documents Cut, not the drag.
- Whether the main popover closes when Finder is deactivated: it stayed open in some runs and closed with the emoji picker in another.
- How «Color de carpetas» combines with tag tints; Light appearance; Finder's exact dark-icon variant (`NSWorkspace` drew the same pixels under both appearances).
- Copies to FAT or exFAT: attaching a disk image was denied in this environment.
- Typing in the emoji search, and keyboard use of the popover.
- Anything on Linux: §5 comes from reading source.
- The composition through BK: capture `16` was drawn with macOS's CoreSVG, which skipped the shadow filter. Skia's `svg::Dom` and Fushi were not run on these files.
