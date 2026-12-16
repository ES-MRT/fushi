# Finder's first window for a new user

## Goal and scope

This file records what Finder shows in its first window for a brand-new user on macOS 27.2, before anything is changed: the window's size and place, the folder, the view and its options, the sidebar, the toolbar and the bars, and the Settings defaults behind them. It compares each value with what Fushi shows on its own first run, so the differences can be routed. It records; it changes no code.

## Reader

An engineer who sets Fushi's first-run defaults, and the session that routes the differences.

## Inputs and outputs

- Inputs, all read only:
  - Finder's bundle, `/System/Library/CoreServices/Finder.app`: `Resources/BrowserWindow.nib` and `Resources/Base.lproj/*.nib`, decoded from Apple's `NIBArchive` format with a throwaway parser; the binary's strings (`strings -a`).
  - The SharedFileList templates that seed a new user's sidebar lists: `/System/Library/Frameworks/CoreServices.framework/Versions/A/Frameworks/SharedFileList.framework/Versions/A/Resources/ListConfigurations/*.plist`, through `plutil -p`.
  - The new-user template, `/Library/User Template/`.
  - Apple's Mac User Guide (pages named in the rows).
  - macos-defaults.com (community; each page states a key's default and the macOS releases it was tested on, none later than Sequoia).
  - The earlier Fushi documents that read FinderKit's factory keys (`FK_StandardViewSettings`, `FK_DefaultIconViewSettings`, `FK_StandardViewOptions2`): [icon-view.md](icon-view.md), [list-view.md](list-view.md), [column-view.md](column-view.md).
  - Fushi's code at `59d6ce5` and BarrierKit's at its checkout.
- Output: this file.

Nothing was written. No user was created, no Guest session was opened, no preference file was moved or read for its values, and no Finder window was opened or changed.

## System

macOS 27.2.1 (26B131), es-419. Fushi `59d6ce5`.

## How it was researched

1. Listed `/Library/User Template/Non_localized/Library/Preferences`. It holds `.GlobalPreferences.plist` (only `AppleMiniaturizeOnDoubleClick` = false), `com.apple.screensaver.plist` and `com.apple.scheduler.plist`; there is no `com.apple.finder.plist`. A new user's Finder therefore starts from the defaults Finder registers in its code.
2. Decoded `BrowserWindow.nib`, the browser window's template.
3. Looked for the registered defaults in the binary. The key names are there (`NewWindowTarget`, `ShowPathbar`, `ShowStatusBar`, `ShowPreviewPane`, `ShowTabView`, `FinderSpawnTab`, `SidebarWidth2`, `defaultSidebarWidth`, `saveStandardViewSettingsForNewUser`…), but their values are code constants, not strings; most of the code sits in FinderKit inside the shared cache. The values were not recovered.
4. Read the SharedFileList templates for the sidebar's lists.
5. Read the Apple pages and the community pages for stated defaults.
6. Read Fushi's first-run values: `src/main.rs`, `src/window.rs`, `src/settings.rs` (`Preferences::default`), `src/view_options.rs` (`Options::default`), `src/toolbar.rs`, and BK's window placement (`crates/bk/src/platform/macos/mod.rs`).

## Certainty

- **High**: read from a file Finder or macOS ships on this Mac.
- **Medium**: an earlier Fushi document's reading of FinderKit's factory keys, or AppKit's documented behavior.
- **Low**: a community page tested on an older macOS, or Fushi's own past measurement of the owner's (changed) Finder.
- **Unknown**: needs a fresh account (below).

## Finder's first window

### Window

- `BrowserWindow.nib` holds one `NSWindowTemplate` (`TBrowserWindow`): content rect `{{75, 740}, {920, 436}}` on a design screen `{{0, 0}, {1680, 1025}}`, style mask 32783, not restorable. The content is **920 × 436 pt** (high). The window adds Finder's 52 pt toolbar band and the bars inside that content.
- The origin (75, 740) is bottom-left in screen points and puts the template's top at 1176, above that design screen. AppKit constrains a window to the visible frame, and Finder's own code places browser windows (`WindowBounds` is a key in the binary). Where the first window lands, and whether it depends on the display's size, could not be read: **unknown**.

### Folder, view and options

| Value | Finder's default | Source | Certainty |
|---|---|---|---|
| New Finder windows show | Recents. `NewWindowTarget` is registered in code; Apple's "Change Finder settings" page states no default, community guides say a new Mac opens Recents ([How-To Geek](https://www.howtogeek.com/716661/how-to-hide-or-disable-the-recents-folder-on-the-mac/)) | binary strings; Apple mchlp2803; community | low |
| View | Icon view, `FXPreferredViewStyle` = `icnv` | macos-defaults.com `fxpreferredviewstyle` (to Sonoma) | low |
| Icon size | 64 pt | [icon-view.md](icon-view.md): FinderKit's `FK_StandardViewSettings` and `FK_DefaultIconViewSettings` | medium |
| Grid spacing, text size, label position, item info, icon preview | 54, 12 pt, bottom, off, on | [icon-view.md](icon-view.md): the owner's panel with «Usar como predeterminado» disabled, so equal to his defaults; not read from the factory keys | low |
| Icon arrangement | None (free placement) | [icon-view.md](icon-view.md) two layout modes; not confirmed for a new user | low |
| List view columns and sort | Name, Date Modified, Size, Kind; sorted by Name | [list-view.md](list-view.md): `FK_StandardViewSettings > ExtendedListViewSettingsV2` | medium |
| Column width | 245 pt | [column-view.md](column-view.md): `FK_StandardViewOptions2 > ColumnViewOptions` | medium |

### Sidebar

The sidebar's lists are SharedFileList lists in `com.apple.sidebarlists`, seeded from the templates:

- `com.apple.LSSharedFileList.TopSidebarSection.plist`: `myDocuments.cannedSearch` (Recents), then `SharedDocuments.cannedSearch` (Shared). High.
- `com.apple.LSSharedFileList.FavoriteItems.plist` (`favoriteitems`): `NSSearchPathDirectory` 1 in the local domain (Applications), then 12, 9 and 15 in the user domain (Desktop, Documents, Downloads), ordered. Movies, Music, Pictures and home are not in it, so they start off. High.
- `com.apple.LSSharedFileList.FavoriteVolumes.plist` (`systemitems`): AirDrop (`nwnode://domain-AirDrop`), the computer (`NeverVisible`), iCloud Drive (`NeverVisible`), the startup disk (`file:///`), Remote Disc, the Trash; list properties `ComputerIsVisible`, `ShowEjectableVolumes`, `ShowHardDrives`, `ShowHardDrivesExceptions` and `ShowNetworkVolumes` all true. The file is high; which of these rows Finder draws, and under which heading, is **unknown**: the properties and the items' `NeverVisible` disagree for the computer, and Finder's Settings ▸ Sidebar filters on top.
- The Tags section and Recent Tags: **unknown**.
- The sidebar shows (`ShowSidebar`); its width is `defaultSidebarWidth`, a code constant: **unknown**.

### Toolbar and bars

| Value | Finder's default | Source | Certainty |
|---|---|---|---|
| Toolbar | Shown | the toolbar page treats hiding as a choice (Apple mchlp3011) | medium |
| Toolbar items | Back/Forward, the title, View, Group, Share, Edit Tags, Action, Search | [toolbar-buttons.md](toolbar-buttons.md): the owner's bar without its third-party item; Apple states no default set | low |
| Tab bar | Hidden while the window has one tab | Apple "Use tabs in windows": "choose View > Show Tab Bar" | medium |
| Path bar | Off (`ShowPathbar` = false) | macos-defaults.com `showpathbar` (to Sonoma) | low |
| Status bar | Off (`ShowStatusBar` = false) | macos-defaults.com `showstatusbar` (Sequoia) | low |
| Preview pane | Not recovered (`ShowPreviewPane` is registered in code) | binary strings | unknown |

### Settings that shape the first window

| Tab | Setting | Finder's default | Source | Certainty |
|---|---|---|---|---|
| General | Desktop: hard disks, external disks, CDs/DVDs, connected servers | off, on, on, off | macos-defaults.com (Monterey, Big Sur) | low |
| General | New Finder windows show | Recents | community (above) | low |
| General | Open folders in tabs instead of new windows (`FinderSpawnTab`) | not recovered | — | unknown |
| Sidebar | Favorites | Recents, AirDrop, Applications, Desktop, Documents, Downloads on; Movies, Music, Pictures, home off | the templates above | high for the lists |
| Advanced | Show all filename extensions (`AppleShowAllExtensions`, global) | off | macos-defaults.com (to Sonoma); Apple mchlp2304: "Filename extensions are usually hidden" | medium |
| Advanced | Warn before changing an extension | on | macos-defaults.com (to Sonoma) | low |
| Advanced | Warn before emptying the Trash | not recovered (`WarnOnEmptyTrash`) | — | unknown |
| Advanced | Remove items from the Trash after 30 days | off | macos-defaults.com (to Sonoma) | low |
| Advanced | Keep folders on top in windows | off | macos-defaults.com (to Sonoma) | low |
| Advanced | When performing a search | Search This Mac (`SCev`) | macos-defaults.com (to Sonoma) | low |
| — | Hidden files (`AppleShowAllFiles`) | off | macos-defaults.com (to Catalina) | medium |

## Fushi's first run, compared

Fushi's values are read from its code: `src/main.rs` (window), `src/window.rs` (bars, `use_app_storage` defaults), `src/settings.rs` (`Preferences::default`), `src/view_options.rs` (`Options::default`), `src/toolbar.rs` (`shows_by_default`), BK `platform/macos/mod.rs` (placement).

| Value | Finder's default | Fushi today | Certainty of Finder's value |
|---|---|---|---|
| Window content size | 920 × 436 pt | 920 × 436 pt | high |
| Window position | not known | centered (BK `window.center()`), later windows cascade from the front one | unknown |
| First folder | Recents | Recents (`new_windows_show` 4 → the pop-up's sixth choice; a saved choice keeps its key) | low |
| View | icons | icons | low |
| Icon size | 64 pt | 64 pt (ctdesign `collection.icon`) | medium |
| Grid spacing, text, label, item info, icon preview | 54, 12, bottom, off, on | 54, 12, bottom, off, on | low |
| Icon arrangement | none (free) | none (free); list and column views by Name | low |
| Column width | 245 pt | 245 pt (`views.rs` `BROWSER_COLUMN_WIDTH`) | medium |
| Sidebar | shown | shown | medium |
| Sidebar width | not known | 229 pt | unknown |
| Top of the sidebar | Recents, Shared, AirDrop | Recents | high (lists) |
| Favorites | Applications, Desktop, Documents, Downloads | Applications, Desktop, Documents, Downloads | high |
| Movies, Music, Pictures, home | off | off | high |
| Locations | not known (see Sidebar) | external disks, connected servers and Trash on; the computer and hard disks off | unknown |
| Tags | not known | the seven colors, section open, Recent Tags on | unknown |
| Toolbar | shown | shown | medium |
| Toolbar items | Back/Forward, View, Group, Share, Edit Tags, Action, Search | Back/Forward, View, Group, Share, Edit Tags, Action, Search; Path and the palette items off | low |
| Tab bar | hidden with one tab | hidden with one tab | medium |
| Path bar | off | off (`show_path_bar` false; a saved choice wins) | low |
| Status bar | off | off | low |
| Preview pane | not known | off, 250 pt wide | unknown |
| Open folders in tabs | not known | on | unknown |
| Hidden files | off | off | medium |
| Show all extensions | off | off on macOS; Linux names always show theirs | medium |
| Warn before changing an extension | on | on | low |
| Warn before emptying the Trash | not known | on | unknown |
| Remove from the Trash after 30 days | off | off | low |
| Keep folders on top | off | off | low |
| Search scope | This Mac | This Mac on macOS, This Computer on Linux (`THIS_COMPUTER`) | low |
| Desktop items | hard disks off, external on, CDs on, servers off | live on Linux; disabled on macOS | low |

The path bar was the one difference with a source behind Finder's side, a community page tested up to Sonoma; Fushi's first run hides it too now.

## What could not be known, and the check that settles it

Finder registers most of these defaults in code, so only a fresh account shows them. One check on this Mac settles every unknown row:

1. In System Settings ▸ Users & Groups, turn on the Guest User, or add a standard account. That is the owner's choice; this research did neither.
2. Log in to it, open Finder once from the Dock, and change nothing.
3. Read off:
   - the window's frame: in that account's Terminal, `osascript -e 'tell application "Finder" to get bounds of window 1'`, with the display's size from System Settings ▸ Displays;
   - the folder shown, the view, and whether the path bar, status bar, tab bar and preview pane show;
   - the toolbar's items, left to right;
   - the sidebar's sections and rows, its width (a screenshot), and the Tags rows;
   - Finder ▸ Settings: each tab's checkboxes and pop-ups;
   - View ▸ Show View Options: icon size, grid spacing, text size, label position, the checkboxes, and Sort By.
4. Log out. A Guest account erases itself at logout; delete a standard one if it was made for this.
