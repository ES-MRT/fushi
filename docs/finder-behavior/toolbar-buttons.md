# Toolbar buttons

## Goal and scope

This file records what each button of Finder's browser toolbar opens and does, and what Fushi does instead on Linux. It covers the default items (Back/Forward, View, Group, Share, Edit Tags, Action, Search) and the palette's (New Folder, Delete, Connect, Get Info, Eject, Preview, Path, Quick Look). The toolbar's look, overflow and customization are in [finder-window.md](../finder-window.md#toolbar), [animations.md](animations.md) and [micro-animations.md](micro-animations.md).

## Reader

The engineer who builds Fushi's toolbar and the actions behind it.

## Inputs and outputs

- **Inputs:** a lab Finder window on scratch folders at 920 × 440 pt, read through Accessibility with [probe/ax.swift](probe/ax.swift) on 2026-11-30 (`AXPress` opens a button's menu or popover, `AXShowMenu` is a secondary click); Finder's `LocalizableMerged.strings` keys `TL*` and `TL_HELP_*`; [linux-integration.md](../linux-integration.md).
- **Outputs:** one section per button below, and the captures `docs/reference/finder-behavior/toolbar-buttons-*.png`.

## Method

1. Fill a lab folder with a text file, a PNG, a PDF and two folders, one of them empty ([README.md](README.md#method)).
2. Open it in its own Finder window, in list view so `AXSelectedRows` can select.
3. For each button, select nothing, one file, one folder and three files, press it, dump the menu (`AXMENU_ALL=1` shows ⌥ alternates and hidden rows) and capture Finder's windows right of the sidebar.
4. Close each menu with `AXCancel`, or close the window when the menu is not in the AX tree (the share menu).

What Accessibility cannot do: hold a modifier, type into a field, or click a row inside a popover. Those facts are marked **(not measured)**.

## 1. Back/Forward

- **Click:** moves one folder back or forward in the window's history.
- **Long press or secondary click** (`AXShowMenu` on a segment): a menu below the segment, its left edge on the segment's. Back lists the folders behind, nearest first; Forward lists those ahead, nearest first. Each row has the folder's 16-point icon and its name. A disabled segment has no menu. Capture: [toolbar-buttons-back-history.png](../reference/finder-behavior/toolbar-buttons-back-history.png).
- **Fushi:** the same, with BK's `IconButton::menu` and `History::back_list`, `forward_list` and `go`.

## 2. View

- **Pop-up** (the item at 920 pt): Como íconos, Como lista, Como columnas, Como galería, the current one checked; the menu opens with the checked row over the button. No icons, no shortcuts.
- **Fushi:** already the same, as a four-segment control while the bar has room.

## 3. Group

- **Click:** a pull-down below the button: Ninguno, separator, Nombre, Clase, Aplicación, Fecha de última apertura, Fecha en que se agregó, Fecha de modificación, Fecha de creación, Tamaño, Etiquetas; the current one checked.
- **⌥ click:** the help text says it changes the sort instead (`TL_HELP_ARNG`). **(not measured)**
- **Fushi:** the same rows; only Ninguno, Clase and Etiquetas work, as Fushi groups by kind and tags only. With ⌥ held (Alt on Linux) a press opens View ▸ Sort By's rows instead (BK `MenuButton::alternate_items`), without a check on the current order.

## 4. Share

- **Click** (enabled with a selection): a menu under the button. A header shows the item's thumbnail, its name and "kind · size". Then AirDrop, Mail, Mensajes, Notas, Freeform, Diario, Recordatorios, a separator, Copiar and Editar extensiones…. Capture: [toolbar-buttons-share-file.png](../reference/finder-behavior/toolbar-buttons-share-file.png). The menu is not in Finder's AX tree.
- **Linux:** the portals have no share sheet; the Email portal takes attachments ([linux-integration.md §12](../linux-integration.md#12-airdrop-icloud-and-share)).
- **Fushi:** Correo (BK's `portal::compose_email`, enabled when every selected item is a file), a separator, and Copiar (the items to the clipboard, as ⌘C). AirDrop, Messages, Notes, Freeform, Journal, Reminders and Edit Extensions are Apple services and are left out. The header shows the item's picture, its name without the extension (a `.desktop` launcher's app name, as Finder names an app) and «kind · size», the menu as wide as that line (for several items a count and their total size, not seen in Finder), and the menu hangs centred under the button (BK `MenuItem::with_detail`, `MenuButton::centered`, `menu::pop_up_centered`). File ▸ «Compartir…» opens the same menu under the toolbar's Share button (BK `menu::pop_up`); Manage Shared File… shares through iCloud and is left out.

## 5. Edit Tags

- **Click** (enabled with a selection; its AX name becomes «Agregar etiquetas»): a 252 × 251 popover under the button. Capture: [toolbar-buttons-tags-file.png](../reference/finder-behavior/toolbar-buttons-tags-file.png).
  - Title, 17 pt from the top: «Asignar etiquetas a “nota.txt”», or «Asignar etiquetas a 3 elementos».
  - A 218 × 27 token field (AX «editor de etiquetas») with the tags the items share.
  - A 226 × 162 list of 19-point rows: the seven favorite tags with their dots, then «Mostrar todo…» with a two-circle icon.
  - On the capture the visible card is 252 × 238 under a 13-point arrow; the field's bezel spans 242 pt, 24 pt from the top; rows start 63 pt down, each with a 10-point dot 18 pt in and its name 32 pt in. AX frames include the arrow and differ from these.
- **Behavior** (not measured; Apple's [Tag files](https://support.apple.com/guide/mac-help/tag-files-and-folders-mchlp15236/mac)): a row adds its tag to every item; typing a name and Return adds a new tag; Show All lists every tag.
- **Fushi:** the same popover (`src/edit_tags.rs`), opened by the button, File ▸ Tags… and the overflow menu. Tags go to `user.xdg.tags` ([linux-integration.md §8](../linux-integration.md#8-tags-and-comments)). The field does not filter the list as the user types.

## 6. Action

- **Click:** a pull-down whose rows follow the selection. Captures: [nothing selected](../reference/finder-behavior/toolbar-buttons-action-none.png), [one file](../reference/finder-behavior/toolbar-buttons-action-file.png), [three files](../reference/finder-behavior/toolbar-buttons-action-several.png).
  - **Nothing selected:** Nueva carpeta, Abrir en una pestaña nueva, Pegar elemento (with something to paste) · Obtener información, Vista rápida de “carpeta” · Usar grupos, Ordenar por ▸, Mostrar opciones de visualización · Importar desde iPhone ▸.
  - **One file:** Nueva carpeta, Abrir, Abrir con ▸, Pegar elemento · Transferir al basurero · Obtener información, Renombrar, Comprimir “nota.txt”, Duplicar, Crear alias, Vista rápida, Copiar · the tag dots, Etiquetas… · Usar grupos, Ordenar por ▸, Mostrar opciones de visualización, Mostrar opciones de vista previa · Importar desde iPhone ▸ · Servicios ▸.
  - **One folder:** Abrir en una pestaña nueva in place of Abrir and Abrir con, and Personalizar carpeta… after Etiquetas….
  - **Several:** Nueva carpeta con la selección (3 elementos) first, Renombrar…, and Comprimir without a name.
  - ⌥ alternates in AX: Abrir siempre con esta app, Abrir en una ventana nueva, Pegar elemento exactamente, Mostrar inspector, Obtener resumen de información, Duplicar exactamente, Presentación de diapositivas, Copiar como ruta de acceso.
- **Fushi:** the same rows by selection. Import from iPhone (Continuity Camera) and Services have no Linux standard and are left out ([linux-integration.md §13](../linux-integration.md#13-eject-burning-and-services)); the ⌥ alternates stay out as in the context menus (`menus.rs` `bare`); Show View Options opens the View Options panel; Show Preview Options opens the Preview Options panel.

## 7. Search

- **Click:** the circle grows into a 242-point field and pushes items into the overflow menu ([micro-animations.md §1](micro-animations.md)).
- **Typing:** a «Sugerencias de búsqueda» menu under the field: «Nombres de archivo» with «El nombre contiene “fxq”», a separator, «Contenido» with «Contiene “fxq”». [Capture](../reference/finder-behavior/toolbar-buttons-search-suggestions.png).
- **Results:** the title reads «Buscando en “Esta Mac”»; a 32-point scope bar shows «Buscar:», «Esta Mac» and «“carpeta”», then Guardar and +. [Capture](../reference/finder-behavior/toolbar-buttons-search-scope.png).
- **Narrow:** the bar is an `NSStackView` that detaches views by visibility priority (`Finder.app/Contents/Resources/Base.lproj/SearchScopeSlice.nib`, macOS 27): the scope buttons first (100), then Guardar (150), then «Buscar:» (200); + always stays. When the buttons go, the controller (`stackView:willDetachViews:` in the Finder binary) shows a scope pop-up of 60 to 85 points, with its title cut at the tail.
- **Fushi:** the field, the title and the scope bar exist (`bars.rs` `scope_bar`), with + and its criteria rows ([search.md](search.md)). While the field holds text, BK's `ToolbarSearch::search_suggestions` shows «Nombres de archivo» / «El nombre contiene “x”», the kinds and tags whose names start with the text, and «Contenido» / «Contiene “x”» (`search::suggestions`); a choice becomes a token in the field (`ToolbarSearch::tokens`, `search::token`). Narrowed, the bar drops its views in Finder's order through BK's `ViewThatFits`, with an 85-point pop-up in place of the scope buttons.

## 8. Palette items

Their behavior comes from their help strings and the menu command each one runs; adding them to Finder's toolbar would change it for every window, so they were not pressed.

| Item | Finder (`TL_HELP_*`) | Fushi |
|---|---|---|
| New Folder | Creates a folder here (`NFLD`) | New Folder |
| Delete | Moves the selection to the Trash (`TRSH`) | Move to Trash |
| Connect | Connects to a server (`CNCT`) | Disabled: no client without GIO ([linux-integration.md §11](../linux-integration.md#11-connect-to-server)) |
| Get Info | Shows the selection's info (`INFO`) | Get Info |
| Eject | Ejects disks and unmounts servers (`EJCT`) | Eject, through UDisks2 |
| Preview | Shows or hides the preview pane (`PTGL`) | View ▸ Show Preview |
| Path | Shows where the folder is (`PATH`) | A pull-down of the folder and its parents, as the title's menu |
| Quick Look | Shows the items in Quick Look (`QUIK`) | Quick Look, of the folder while nothing is selected |
| AirDrop, Burn, iCloud | Apple services | Left out |
| Keka | A third-party app's item | Left out |

Fushi's palette lists them in Finder's order and draws Finder's glyphs: Path `list.bullet.indent` with ▾, New Folder `folder.badge.plus`, Connect `display`, Get Info a plain `info` (BK `Symbol::ListBulletIndent`, `FolderBadgePlus`, `Display`, `Info`), from the Customize Toolbar capture in [feature-catalogue.md B3](feature-catalogue.md#b3-toolbar).

## 9. Secondary click on the bar

On empty bar space the toolbar's menu lists Ícono y texto, Sólo íconos, Sólo texto, separator, Personalizar barra de herramientas… ([feature-catalogue.md B3](feature-catalogue.md#b3-toolbar)). On an item AppKit adds «Eliminar elemento» (Remove Item, AppKit `Toolbar.loctable`) above it, which takes the item off the bar; Fushi does the same (BK). The title's path menu also opens on a ⌘-click (Ctrl on Linux). **(not measured: needs a pointer click)**
