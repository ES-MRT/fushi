# Finder Settings window

## Goal and scope

This file records Finder's Settings window (Finder ▸ Settings…, ⌘,) on macOS 27.2.1, es-419, Dark mode: its chrome, the geometry of each tab, its behavior and its strings. Fushi's `src/settings.rs` rebuilds it from these numbers. The options and their Linux mapping are rows of [feature-catalogue.md](feature-catalogue.md#a4-settings-window-finder--settings-).

## Reader, inputs and outputs

- Reader: an engineer who changes `src/settings.rs` or the behaviors its options drive.
- Inputs: Finder's window read through Accessibility (frames, roles, values), window captures at backing scale 1 (pixels are points), `Base.lproj/PreferencesWindow.nib`, `{en,es_419}.lproj/PreferencesWindow.strings`, `Localizable.strings` and `LocalizableMerged.strings`.
- Outputs: this file and the captures [settings-general.png](../reference/finder-behavior/settings-general.png), [settings-etiquetas.png](../reference/finder-behavior/settings-etiquetas.png), [settings-barra-lateral.png](../reference/finder-behavior/settings-barra-lateral.png), [settings-avanzado.png](../reference/finder-behavior/settings-avanzado.png).

Coordinates are points from the window's top-left corner; "below the toolbar" counts from the separator at y 88.

## 1. Chrome

1. Title «Configuración del Finder» (nib `1.title`, en "Finder Settings"), 13 pt bold, centered; it never changes per tab.
2. One bar (AppKit's `.preference` toolbar style): the title on the lights' row, 32 tall, and the toolbar 56 (y 32–88) on the same title bar material (dark #262627), a 1 px separator at y 88 (#2e2e30), the content from there. Corner radius 16.
3. Only Close works: minimize and zoom are disabled, there is no full-screen button, the window does not resize.
4. Toolbar tabs General, Etiquetas, Barra lateral, Avanzado (nib `258/968/260/261.label`; symbols gearshape, tag, sidebar.left, gearshape.2): 55, 62, 76 and 63 wide, 1 apart, centered. The selected tab stands on Liquid Glass as wide as the tab, from y 32, 48 tall, radius 8, light rims at its top and bottom rows and a dark edge at its sides; its icon and label are in the accent. Labels are about 11 pt; icons 20 pt (glyph y 37–57), labels y 64–73. The pointer and a held press show nothing on a tab; the glass jumps on release, with no animation (recorded 2026-11-27 with `screencapture -v`; the SwiftUI `Settings` twin behaves the same).
5. Text: 13 pt at 85 % white; secondary text 55 % white; checkboxes filled with the accent when checked.

## 2. Size per tab and behavior

| Tab | Window | Pane built by |
|---|---|---|
| General | 377 × 527 | SwiftUI |
| Etiquetas | 377 × 605 | AppKit nib |
| Barra lateral | 391 × 828 | AppKit nib |
| Avanzado | 394 × 392 | AppKit nib |

1. A tab switch resizes the window with AppKit's animation, top-left corner fixed, in about 85 ms + 0.8 ms per point of height change, ease-in-out. The pane is blank while it animates.
2. The window reopens on the tab shown last (`PreferencesWindow.LastSelection`: GNRL, SDBR, ADVD) at its last position.

## 3. General

1. Left margin 30; controls under a heading at 48. Heading 16 below the toolbar; heading to its first control 8; checkbox pitch 22; boxes 16 × 16; a block to the next heading 23; bottom margin 16.
2. «Mostrar estos elementos en el escritorio:» Discos duros, Discos externos, Discos CD, discos DVD y iPod, Servidores conectados.
3. «Las nuevas ventanas del Finder muestran:» pop-up at (48, 258), 284 × 24, a 16 pt icon before the name. Items: computer name, startup disk, separator, home, Escritorio, Documentos, Recientes, iCloud Drive, separator, Otro….
4. «Sincronizar las carpetas Escritorio y Documentos» with a 10 pt explanation; «Abrir carpetas en pestañas en vez de en ventanas» (y 402, 32 tall); «Sugerir nombres de archivos» (y 453), on, with a 10 pt explanation: «Los nombres sugeridos al renombrar, guardar y editar archivos se basan en el contenido del archivo y en los nombres de los otros archivos de la carpeta.» The window is 527 tall (AX on macOS 27.2.1, 2026-12-11). Fushi leaves out the iCloud sync (the owner's decision). The desktop items of 2 act on Linux, where Fushi draws the desktop ([desktop.md](../desktop.md)); on macOS they stay disabled. Split View, Fushi's Linux extra, lives in Visualización (§7.6).
5. «Sugerir nombres de archivos»: Finder offers a couple of names when one item is renamed, from its content and the names beside it, in a drop-down under the name field; a choice replaces the name (Apple's [Finder settings](https://support.apple.com/guide/mac-help/mchlp2803/mac) and [rename](https://support.apple.com/en-au/guide/mac-help/-mchlp1144/mac) pages, [Six Colors](https://sixcolors.com/post/2026/10/get-a-handle-on-finder-file-and-folder-names/), [Apple's forum answer](https://developer.apple.com/forums/thread/833003)). Fushi has no model and no network service: `src/suggest.rs` offers up to three names read locally, a text file's own title (its HTML `<title>`, else its first line without Markdown marks) and the next name of the folder's commonest numbered series («Informe 03.txt» after 01 and 02), in BK's `FieldEditor::text_input_suggestions` drop-down. Left out: names from what a picture shows, a PDF's or document's metadata, and suggestions in save panels.

## 4. Etiquetas

1. «Mostrar estas etiquetas en la barra lateral:» at x 27, 19 below the toolbar.
2. Table at (20, 126), 337 × 251, 1 px border, rows 20 tall with stripes that go on below the last row, no row lines. A row: 12 pt dot at x 35 (a ring for a tag without color), name at x 55, checkbox (14 × 14) at x 327.
3. Below: + / − segmented buttons, the favorite tags text (11 pt), the favorites box (61, 469, 255 × 70) with «Etiquetas…», seven 14 pt dots and «Etiquetas favoritas», then the row «Teñir las carpetas según las etiquetas» with a switch. Bottom margin 20.
4. Every row's checkbox reads mixed (AX value 2, a dash) on this Mac, as do «Discos duros» and «Almacenamiento en la nube» in Barra lateral, where it means "partly shown". Fushi reads a tag's dash as "listed while recently used" (Barra lateral ▸ Etiquetas recientes), checked as always and unchecked as never; a click steps through AppKit's mixed, on, off cycle. That meaning was inferred, not observed: changing a tag's checkbox in the owner's Finder was not allowed.
5. Strings: a new tag is «Sin título» (TG17); a taken name answers TG12; deleting asks TG13 (one tag) or TG13.1 (several), with the number of items that carry them, «Esta acción no se puede deshacer.» (TG14) and the button «Eliminar etiqueta(s)» (TG15, TG15.1); renaming and deleting rewrite every tagged item (PW34–PW41).
6. Dot colors: dark measured (Rojo (255,111,108) with a (249,72,73) rim, Naranja (255,168,96), Amarillo (255,222,88), Verde (108,219,124), Azul (90,169,255), Morado (230,101,246), Gris (171,173,176)); light not measured (the owner's appearance was not changed). `FavoriteTagNames` holds "" for «Etiquetas…», then the seven color names.

## 5. Barra lateral

1. Heading at x 27, 19 below the toolbar. Checkboxes 14 × 14 at x 41, pitch 28; the symbol centered on x 68; the label at x 81.
2. Section headers «Favoritos», «Ubicaciones», «Etiquetas»: 11 pt semibold, secondary, at x 40; a row to the next header 32, a header to its first row 23. Bottom margin 20.
3. Rows: Recientes, Compartido; Aplicaciones, Escritorio, Documentos, Descargas, Videos, Música, Imágenes; iCloud Drive, Almacenamiento en la nube, home, computer name, Discos duros, Discos externos, Discos CD, discos DVD y dispositivos iOS, AirDrop, Computadoras Bonjour, Servidores conectados, Basurero; Etiquetas recientes.

## 6. Avanzado

1. Checkboxes at x 27 (box 16 × 16 at x 28), pitch 26, 19 below the toolbar; sub-items at x 49.
2. Rows: «Mostrar extensiones de los nombres de archivo», «Mostrar avisos antes de cambiar una extensión», «… antes de eliminar de iCloud Drive», «… antes de vaciar el basurero», «Eliminar elementos del basurero después de 30 días», heading «Conservar las carpetas en la parte superior:» with «En ventanas al ordenar por nombre» and «En el escritorio».
3. The last sub-item to «Al realizar una búsqueda:» 34; the heading to its pop-up 24. Pop-up bezel 274 × 24 at (50, 348): Buscar en esta Mac, Buscar en la carpeta actual, Usar alcance de la búsqueda anterior. Bottom margin 19.

## 7. Fushi

1. `src/settings.rs` builds the four tabs with these margins and pitches; each tab's pane is as wide as Finder's, and the `ContentSize` Settings scene (BK) fits the window to it, top edge fixed, animated on macOS. The scene is `HiddenTitleBar`, so BK's `TabViewStyle::toolbar()` tabs are the window's `Preference` bar: on macOS AppKit draws the title row and the bar's material and separator, and the chosen tab is AppKit's glass; on Linux the kit draws the bar and the compositor the glass. Only close works, as in Finder.
2. A disabled row means «not yet»: options Fushi has yet to build are drawn disabled in Finder's place, text and check state, and store nothing. They are the desktop items and «En el escritorio» on macOS (Finder draws that desktop), «Mostrar extensiones…» on Linux (Linux has no hidden-extension flag; on macOS it works: `show_all_extensions`, read by the macOS `display_name` and by rename, which keeps a hidden extension out of the name field and puts it back on commit), and Discos CD, discos DVD y dispositivos and Computadoras en la red (until remote locations land). The session that builds a feature behind one enables it.
3. An option with no Linux side is left out and the next row moves up: «Sincronizar las carpetas Escritorio y Documentos», Compartido, iCloud Drive, Almacenamiento en la nube, AirDrop and «… antes de eliminar de iCloud Drive» (the owner's decision, 2026-11-30). So Barra lateral is 716 tall and Avanzado 366.
4. Etiquetas works on `user.xdg.tags`: the table lists Finder's ten tags plus every tag a walk of home finds; double-click or Return renames, + adds «Sin título», − deletes after Finder's question, a drag reorders the rows or moves a tag into, within or out of the favorites box, and the checkbox sets what the sidebar's Tags section lists. Rename and delete rewrite every tagged item on a thread. The File menu's color dots apply each color's tag by its current name; they do not follow the favorites' order yet (BK has no way to change a menu item's swatch).
5. Fushi's text departs from Finder's where an Apple name means nothing on Linux (the owner's decisions): «Buscar en esta Mac» reads «Buscar en esta computadora» (Search This Computer); «Computadoras Bonjour» reads «Computadoras en la red» (Computers on the network: the `network://` hosts); «Discos CD, discos DVD y dispositivos iOS» reads «Discos CD, discos DVD y dispositivos» (CDs, DVDs, and Devices: MTP phones and cameras too).
6. Fushi adds a fifth tab, «Visualización», after Finder's four (the owner's request, 2026-11-30); Finder sets the same defaults with ⌘J's «Usar como predeterminado», which Fushi's View Options panel also writes ([view-options.md](view-options.md#3-fushi)). «Abrir las carpetas como», «Ordenar por» («Ninguno» is icon view's free arrangement; the list and column views then sort by name), «Usar grupos» and icon view's «Tamaño de íconos» set `view_defaults`, the view of every folder without one of its own, and open windows follow it at once. A folder gets its own view only when its view changes inside it. The rest of ⌘J's options for each view are live too and bind to `view_defaults.options` (`view_options::use_field`): icon view's grid spacing, text size, label position, item info and icon preview; list view's icon size, text size, the Date Modified, Date Created, Size, Kind and Tags columns, relative dates, «Calcular todos los tamaños» and icon preview; gallery view's thumbnail size (snapped to Finder's 32, 48 and 64 pt), preview column, icon preview and file names. Column view's text size, icons, icon preview, preview column and «Ajustar tamaño de columnas…» are the app's, under `column_view`, as the panel's. A change in the pane keeps the default options the panel's «Usar como predeterminado» wrote. «Restablecer todas las carpetas…» asks first, then bumps `folder_views_reset`, and each window drops the folders' own views. Under «Extras de Linux» it holds «Habilitar vista dividida» (moved from General, the owner's decision) and «Usar una vista distinta en cada panel», enabled while the split is on: its «Panel izquierdo» and «Panel derecho» pop-ups give each pane's mode for the folders without their own view (the folder's own view wins in either pane). The pane is 394 wide; its height follows the view chosen in its segmented control and the Split View options shown.
7. Each enabled option and what reads it, checked in an isolated lab instance (its own `HOME` and `TMPDIR`, scratch files only; 2026-11-30, `fushi-lab/qa/shots/settings-behavior.txt`, pairs `settings-pane-*.png`). "Checked" means the option was set and its effect seen; "partly" names the step Accessibility could not drive.

   | Tab | Option | Key | Read by | Check |
   |---|---|---|---|---|
   | General | «Las nuevas ventanas de Fushi muestran:» | `new_windows_show`, `new_window_folder` | `Preferences::new_window_folder` (`window.rs`) | checked: Documentos makes File ▸ New Window open Documents |
   | General | the four «Mostrar estos elementos en el escritorio» | `desktop_hard_disks`, `desktop_external_disks`, `desktop_removable_media`, `desktop_servers` | `Preferences::shows_on_desktop` (`window.rs`, desktop mode) | Linux only; see [desktop.md](../desktop.md) |
   | General | «Sugerir nombres de archivos» | `suggest_file_names` | `Files::edit_name` (`window.rs`), `suggest.rs` | see §3.5 |
   | General | «Abrir carpetas en pestañas en vez de en ventanas» | `open_folders_in_tabs` | `window.rs` (⌘-double-click, File ▸ Open in New Tab / Window) | checked: on, File's Control alternate reads «Abrir en una pestaña nueva» and Fotos opens as a tab; off, it reads «… ventana nueva» and opens a second window |
   | Etiquetas | the tag table, favorites, «Teñir las carpetas…» | `tags`, `favorite_tags`, `recent_tags`, `tint_folders` | `sidebar_tags`, `color_tag_name`, `recent_with`, `folder_tints` | checked: «+» adds «Sin título», «−» asks Finder's question and deletes it, a Rojo-tagged folder is red only while tinting is on (macOS needs the Malaysia icon theme on `XDG_DATA_DIRS`). Partly: a rename needs Return in the name editor, which Accessibility cannot send |
   | Barra lateral | every place, Discos externos, Servidores conectados, Etiquetas recientes | `sidebar_*` | `Preferences::shows`, `shows_volume`, `sidebar_tags` (`sidebar.rs`) | checked: Recientes, Desktop, Basurero and external disks leave the sidebar when off |
   | Avanzado | «Mostrar avisos antes de cambiar una extensión» | `warn_before_changing_extension` | rename in `window.rs`, `info.rs` | partly: Get Info's name field takes «nota.md» through Accessibility, but it renames on Return, which Accessibility cannot send, so the question was not reached |
   | Avanzado | «Mostrar avisos antes de vaciar el basurero» | `warn_before_emptying_trash` | Empty Trash in `window.rs` | checked: on, Fushi ▸ Vaciar basurero… asks Finder's question first; off, it empties the (lab) Trash at once |
   | Avanzado | «Eliminar elementos del basurero después de 30 días» | `remove_old_trash_items` | `trash::purge` by `DeletionDate` (`window.rs`) | checked by `purge_deletes_only_items_trashed_before_the_cutoff`; macOS's `~/.Trash` keeps no `.trashinfo`, so the purge acts on Linux only |
   | Avanzado | «En ventanas al ordenar por nombre» | `folders_on_top` | the listing sort (`window.rs`) | checked: folders come first only while on |
   | Avanzado | «Al realizar una búsqueda:» | `search_scope` | `Preferences::searches_folder` (`window.rs`) | checked: «Buscar en esta computadora» starts a search on «Esta Mac», «Buscar en la carpeta actual» on the folder |
