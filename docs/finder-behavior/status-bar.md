# Finder status bar reference

## Goal

This file records Finder's status bar: when it shows, its frame, its text formats in es-419 and English, and the icon-size slider with its value-to-size mapping, so an engineer can rebuild it 1:1 in Fushi. The window anatomy is in [finder-window.md](../finder-window.md); the icon view grid is in [icon-view.md](icon-view.md).

## Reader and scope

The reader is an engineer who builds Fushi's status bar. The scope is the bar at the bottom of one browser window, in all four views.

## Inputs and outputs

- Inputs: the Finder window "fx-icon" (Accessibility tree), window screenshots, Finder's `LocalizableMerged.strings` (es-419 and English), `StatusBar.strings`, and `defaults read com.apple.finder` (read only).
- Outputs: this file and `docs/reference/finder-behavior/status-bar-*.png`.

## System

macOS 27.2.1 (26B131), es-419, Dark appearance, 2560 × 1440 at 1x (1 pt = 1 px).

## How it was measured

Shared method, probe tool and lab folder: [README.md](README.md#method).

`W` is the index of "fx-icon" in `ax wins`. The window is 1100 × 820 with the sidebar ending at x=222.

1. Read the state before: `osascript -e 'tell application "Finder" to get statusbar visible of Finder window "fx-icon"'` → false; `defaults read com.apple.finder ShowStatusBar` → key absent.
2. Read the bar while hidden: `ax tree W 0.2.1 3`.
3. Showed it under the Finder lock, with "fx-icon" checked as the main window: `ax menubar 'Visualización>Mostrar barra de estado'`. Captured `ax shot W status-bar-window.png`.
4. Set selections with Finder AppleScript (`set selection to {item "Calculadora" of target of Finder window 1}`) and read `statusBarText`.
5. Navigated the window into two lab subfolders with `set target of Finder window … to (POSIX file "…/Carpeta vacía" as alias)` (and "Fotos"), read the text, and went back.
6. Switched views with `set current view of Finder window "fx-icon" to list view | column view | flow view | icon view` and read the bar's children.
7. Swept the slider: `ax set W @AXSlider AXValue num:N` for N = 0…112, reading the first item's AX image frame and `get icon size of icon view options` after each step; read the step with `ax act W @AXSlider AXIncrement|AXDecrement`.
8. Read the strings: `plutil -p /System/Library/CoreServices/Finder.app/Contents/Resources/{es_419,en}.lproj/LocalizableMerged.strings | grep '"SB'`.
9. Hid it again with `ax menubar 'Visualización>Ocultar barra de estado'`, and checked: `statusbar visible` false, window 1100 × 820, slider back at 44.

## Visibility

- Hidden by default on this Mac. View menu: «Mostrar barra de estado» (Show Status Bar) ⌘', which toggles to «Ocultar barra de estado» (Hide Status Bar); keys `FV6` / `FV5` ([finder-menus.md](../finder-menus.md#4-view-visualización), View #21).
- **Showing it grows the window by 28 pt** (1100 × 820 → 1100 × 848). The content scroll area keeps its 740 pt height and the path bar stays where it was (y=791–820). Hiding it shrinks the window back to 820.
- Finder writes the state to `com.apple.finder` `ShowStatusBar` (1 when shown, 0 after hiding; the key did not exist before).
- While hidden, AX still reports the bar, placed just below the window's bottom edge (y=820 in an 820 pt window), as [finder-window.md](../finder-window.md#status-bar-hidden) found.

## Frame and look

[status-bar-window.png](../reference/finder-behavior/status-bar-window.png), [status-bar-icon-view.png](../reference/finder-behavior/status-bar-icon-view.png). Window-relative, status bar shown.

| Part | Value | Source |
|---|---|---|
| Bar | `AXUnknown`, identifier `statusBar`, (222,820) 878 × 28: the content column only, not under the sidebar | AX |
| Top edge | 1 pt line rgb(0,0,0) at y=820, between the path bar and the status bar | pixels |
| Background | rgb(31,31,32), the content color | pixels |
| Text | `AXStaticText` identifier `statusBarText`, 16 pt tall frame at bar top + 6; ink y = bar top + 9 to + 19 | AX, pixels |
| Text color | rgb(154,154,155), the same gray as the path bar text | pixels |
| Text alignment | centered; the ink center sits 6 pt left of the bar center (655 vs 661). The same offset holds without the slider (list view) and in the 920 pt window of finder-window.md (562 vs 568). | AX |
| Slider | `AXSlider`, description «redimensionar ícono» (resize icon; `StatusBar.strings` `22.ibExternalAccessibilityDescription`), (1003,826) 82 × 16: right edge 15 pt from the bar's right edge | AX |
| Slider track | 80 × 4 pt (x=1004–1083, y=832–835), rgb(53,53,54); filled part left of the knob rgb(96,124,245) | pixels |
| Slider knob | white, 18 × 14 (`AXValueIndicator` at (1028,827) for value 44) | AX, pixels |
| Slider centre | on the text's centre, bar top + 14; in an inactive window the filled part turns gray, rgb(101,101,102) (2026-12-21) | AX, pixels |

## Text formats

The bar shows "<count part>, <free space part>". The free space is the volume's available capacity in decimal units with the locale's decimal separator ("52.59 GB"); it changed live during the measurement (51.8–59.2 GB).

Plural rules use three keys: `_R1` "=0" picks `_V1`, `_R2` "=1" picks `_V2`, `_R3` "" (any other count) picks `_V3`.

| Situation | es-419 (observed) | English | Keys |
|---|---|---|---|
| Nothing selected, 17 items | «17 elementos, 54.2 GB disponible(s)» | 17 items, 54.2 GB available | `SB_COUNT_V3` "^0 elementos" / "^0 items" inside `SB1` "^0, ^1 disponible(s)" / "^0, ^1 available" |
| Empty folder | «0 elementos, 52.36 GB disponible(s)» | 0 items, … available | `SB_COUNT_V1` "^0 elementos" / "^0 items" (not "Ningún elemento") |
| Folder with 1 item | «1 elemento, 52.36 GB disponible(s)» | 1 item, … available | `SB_COUNT_V2` "^0 elemento" / "^0 item" |
| One of 17 selected | «1 de 17 seleccionado, 52.59 GB disponible(s)» | 1 of 17 selected, … available | `SB_1ofN_V1` "^1 de ^0 seleccionado" / "^1 of ^0 selected" (^0 = total, ^1 = 1) |
| Four of 17 selected | «4 de 17 seleccionados, 54.19 GB disponible(s)» | 4 of 17 selected, … available | `SB18` "^0 de ^1 seleccionados" / "^0 of ^1 selected" |

Other status bar keys in the same file (not seen on screen):

| Key | es-419 | English |
|---|---|---|
| `SB17` | ^0 de ^0 seleccionado | ^0 of ^0 selected |
| `SB1.1` / `SB2.1` | ^0, ^1 / ^0 | ^0, ^1 / ^0 (no free space shown) |
| `SB2` | ^0 disponible(s) | ^0 available |
| `SB1.2` / `SB2.2` | ^0, ^1 disponible(s) en iCloud / ^0 disponible(s) en iCloud | ^0, ^1 available on iCloud / ^0 available on iCloud |
| `SB1.3` | ^0, ^1 disponible(s) en iCloud, ^2 | ^0, ^1 available on iCloud, ^2 |
| `SB_iCloudDetail` | ^0 (^1) | ^0 (^1) |
| `SB3` / `SB37` | Buscando…   / Buscando ^0…   | Searching…   / Searching ^0…   (two trailing spaces) |
| `SB34` / `SB35` | tamaño mínimo de disco: ^0 / ^0 disponibles, ^1 en exceso | minimum disc size: ^0 / ^0 available, ^1 overflow (burn folders) |

## Other views

[status-bar-gallery.png](../reference/finder-behavior/status-bar-gallery.png). Same bar, same height, same text formats.

| View | Text | Slider |
|---|---|---|
| Icons | yes | yes |
| List | yes | no |
| Columns | yes | no |
| Gallery | yes; gallery always has one item selected, so it reads «1 de 17 seleccionado, …» | no |

Source: AX children of `statusBar` after each `set current view`.

## Icon-size slider

| Property | Value | Source |
|---|---|---|
| Range | `AXMinValue` 0, `AXMaxValue` 112 | AX |
| Default value | 44 = 104 × 104 pt icons on this Mac (this user's standard); the factory 64 pt is 24 | AX, View Options "104 × 104" |
| Step | `AXIncrement` / `AXDecrement` add or subtract 5.6 (112/20) from the current value: 44 → 49.6, 44 → 38.4 | AX |
| Continuous | any value can be set; the icon size snaps (table below) | AX |
| Live | each change re-lays out the grid at once; the View Options «Tamaño de íconos:» slider (same 0–112 range) shows the same value | AX |
| Shown in | icon view only | AX |

The slider value 44 is 104 pt, this user's standard icon size. The factory default, 64 pt, is slider value 24 (see [icon-view.md](icon-view.md#default-state)).

### Value to icon size

Lower half, 0–56: **icon = 4 × round((16 + 2 × value) / 4)**, rounding halves up. It matches every point measured: 0 → 16, 1 → 20, 2 → 20, 3 → 24, 5.6 → 28, 8 → 32, 11.2 → 40, 16.8 → 48, 22.4 → 60, 24 → 64, 28 → 72, 33.6 → 84, 39.2 → 96, 44 → 104, 45 → 108, 47 → 112, 50.4 → 116, 56 → 128.

Upper half, 56–112: the size grows faster with each step, from 128 to 512, in multiples of 4.

| Value | Icon (pt) | Value | Icon (pt) |
|---|---|---|---|
| 56 | 128 | 84 | 272 |
| 57 | 140 | 86 | 284 |
| 58 | 144 | 89.6 | 304 |
| 60 | 148 | 90 | 312 |
| 61.6 | 152 | 95.2 | 348 |
| 62 | 156 | 96 | 356 |
| 64 | 164 | 100 | 392 |
| 66 | 176 | 100.8 | 392 |
| 67.2 | 180 | 104 | 428 |
| 70 | 192 | 106.4 | 448 |
| 72.8 | 204 | 108 | 468 |
| 74 | 212 | 110 | 488 |
| 78.4 | 236 | 112 | 512 |
| 80 | 244 | | |

From 58 to 100, icon ≈ 137.75 + 3u + u²/16 with u = value − 56 (±2 pt); above 104 the measured sizes run up to 10 pt larger than that curve. Source: AX image frames and `get icon size of icon view options` after each `ax set`.

## What could not be measured

- **Dragging the slider or clicking the track.** Needs the mouse; only AX value changes were tested.
- **⌘+ / ⌘− step.** «Aumentar / Reducir el tamaño de los íconos» are hidden menu items; no key could be posted.
- **Narrow windows.** How the text truncates or hides when the bar is too short was not tested.
- **Searching, iCloud and burn-folder variants.** Their strings are listed from the strings file only.
- **Light appearance.** Colors are Dark mode only.
