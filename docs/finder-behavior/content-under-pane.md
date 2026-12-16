# Content under the preview pane

## Goal and scope

Finder's preview pane (View ▸ «Mostrar vista previa», ⇧⌘P) can sit over the file area: items laid out in the strip it covers show through it, blurred and tinted. This file records:

- when that happens;
- what the pane draws over the content;
- how AppKit builds it;
- how Fushi draws it.

The pane's own layout, text and values are in [preview-pane.md](preview-pane.md).

## Reader, inputs and outputs

- **Reader:** an engineer who builds BK's `SplitView` inspector or Fushi's preview pane (`views::preview_pane`).
- **Inputs:**
  - the owner's capture of the effect;
  - a lab window on a scratch folder filled by [probe/populate.sh](probe/populate.sh);
  - the AX probe [probe/ax.swift](probe/ax.swift);
  - 1x captures of that window alone (`screencapture -l`, which works while other windows cover it);
  - AppKit's documentation;
  - BK at `2bdcd91e` and Fushi at `5caefab`.
- **Outputs:** this file. The captures `20`–`25` are in the `preview-pane/` folder of the sessions' shared notes, not in the repository.

## System

macOS 27.2.1 (26B131), es-419 interface, Dark appearance, 1x display. The lab window was 1000 × 700 pt in icon view, with the pane 250 pt wide at x = 750.

## How it was measured

1. **Lab.** Opened the lab folder in its own window and placed it with AX.
2. **Placing items under the pane.** Moved single items with Finder's AppleScript `set position of item … to {x, y}`. These positions are the item's centre, in the icon view's own coordinates.
3. **Scrolling.** Set the content's horizontal scroll bar with `AXValue` (0, 0.5, 1). No scroll events were posted.
4. **Toggling the pane.** Hid and showed it with View ▸ «Ocultar vista previa» / «Mostrar vista previa», through `AXPress` on the menu.
5. **Clicks.** Short bursts brought Finder to the front for menu presses, active-window captures and three clicks. Each burst first checked that the front Finder window showed the lab folder. A click was posted only if the topmost window at that point was the lab window. The selection was read back with AppleScript.
6. **Pixels.** Read from the captures:
   - Blur: a Gaussian-blurred box was fitted to profiles through a blurred white document (72 × 92 pt when sharp).
   - Mix and tint: solved from the pane over empty content and over that document.
   - Saturation: compared a blue folder under the pane with a sharp one.
7. **Views.** Switched to list and column views with AppleScript and captured each.
8. **AppKit.** Read the NSSplitViewItem, NSScrollView and NSView references, the WWDC25 session 310 transcript, and two Apple forum answers. The links are below.

## 1. When it happens

| Fact | Value | Source |
|---|---|---|
| Views | Icon view and list view. In list view, a column wider than the clear area runs under the pane, blurred. Column view has no pane: its preview is the browser's last column, and AX gives the browser the whole window. | captures `21`, `23`; AX dump |
| Trigger | Content that reaches past the pane's edge. In icon view these are items placed right of x = 528 of the content, such as a grid laid out when the area was wider. The owner's capture is a five-column grid whose fifth column sits under the pane. | owner's capture; capture `20` |
| Reflow | Finder does not reflow the icon grid when the pane opens or closes. Hidden, the area grew to 778 pt and the grid kept its four columns. | capture `25` |
| Scroll range | A horizontal scroll bar appears. Scrolled fully right, the farthest item ends at the pane's edge, so the scroll range counts only the clear area. | capture `24` |
| Selection | It does not change what shows under the pane. With an item selected, the pane's rows sit over the blurred content, and the Quick Look box is opaque and hides what is behind it. | capture `22` |
| Window state | The same in the active and the inactive window. Over a white document the pane reads 117 active and 120 inactive (luminance). [preview-pane.md](preview-pane.md) calls the inactive pane opaque; that holds for what lies behind the window, not for content under the pane. | captures `20`, `21` |
| Left sidebar | Content is cut at the sidebar's edge. Scrolled left under it, no item pixel reached x < 222. | pixel probe |
| Window size | Measured at 1000 × 700 only. The owner's capture is the same width. The pane is 250 pt at every width ([preview-pane.md](preview-pane.md)). | — |

## 2. What is drawn

All values are for the Dark appearance, in 0–255 sRGB luminance unless stated otherwise.

| Fact | Value |
|---|---|
| Blur | Gaussian, σ ≈ 17–20 pt. Fits on the document gave 17.5 across, 17 down, and 20 at a second spot. |
| Mix | About 36 % of the blurred content shows (the fitted amplitude is 77–85 against 225 of contrast). The rest is a grey of about 42. |
| Pane over empty content | 38–39 active, 37 inactive. The content background is 30. |
| Spread | Uniform. A document 112 pt and 192 pt from the divider shows with the same amplitude (85 and 84): no fade with distance. |
| Saturation | Chroma about 1.4 times a plain mix, hue kept. A folder face of HSV (0.584, 0.39, 0.89) reads (0.583, 0.39, 0.44) under the pane; a plain mix would give saturation 0.29. |
| Edge | A hard cut at the divider (x = 750); content is sharp up to it (capture `20`). The divider is a 1 pt line, brighter than both sides: 70 over empty content, 99–115 over icons. The 3 pt just left of it darken light content by about 20 % (222 → 180) and leave the 30 background as it is. This is the vertical scroller's region (x 732–751); its exact part was not identified. |
| Bars | The scroll bars, path bar and status bar stop at the pane: vertical scroller x 732–751, horizontal scroller 221–734, path bar 227–741, status bar to 750. The toolbar spans the window. |
| Pane content | The rows sit straight on the material. Text is drawn over blurred content (capture `22`). |
| Clicks | The pane takes them. A click on the pane over a covered item selected nothing. A click on the clear half of an item that straddles the edge selected it, and a click on its covered half did not. |

## 3. How AppKit builds it

AppKit's public mechanism, from macOS 26:

1. **The content item extends under the inspector.** `NSSplitViewItem.automaticallyAdjustsSafeAreaInsets` set on the content item lays its view out under the overlaid sidebar or inspector. The view's `safeAreaInsets` then report the covered widths. Sources: [the reference](https://developer.apple.com/documentation/appkit/nssplitviewitem/automaticallyadjustssafeareainsets), [WWDC25 session 310](https://developer.apple.com/videos/play/wwdc2025/310/) at 5:24, and an Apple engineer's answer that the detail frame extends under both panes, with insets of 208 and 240 ([forum thread 821091](https://developer.apple.com/forums/thread/821091)).
2. **The scroll view keeps its scrollers and range clear.** `NSScrollView.automaticallyAdjustsContentInsets` has followed the safe area since macOS 11 ([release notes](https://developer.apple.com/documentation/macos-release-notes/appkit-release-notes-for-macos-11)). `contentInsets` insets the scrollers and headers, while the clip view stays full-size underneath ([reference](https://developer.apple.com/documentation/appkit/nsscrollview/contentinsets)). Applied sideways, this gives what §1 and §2 measured. That last step is an inference: Apple documents each half.
3. **The pane draws on top of the content.** It is the inspector item over the content's strip, with the sidebar-family glass AppKit gives `.inspector` items. Its material blurs the content beneath it within the window. In the key window it also shows what lies behind the window ([preview-pane.md](preview-pane.md)).
4. **Clicks.** AppKit hit-tests from the last subview backwards ([NSView.hitTest](https://developer.apple.com/documentation/appkit/nsview/hittest(_:))), so the pane on top takes the clicks over its strip.
5. **Finder's structure.** AX shows an outer split group (sidebar and the rest) holding an inner split group (content, status bar, path bar and preview pane). The content extends only under the inner group's pane, which fits the content being cut at the left sidebar. AX reports the scroll area as the clear area (528 pt), though it draws to the window's edge.

This is not `NSBackgroundExtensionView`. That view fills the covered area with a mirrored, blurred copy of the content's edge ([reference](https://developer.apple.com/documentation/appkit/nsbackgroundextensionview)). Finder shows the real items that lie under the pane.

## 4. In Fushi

BK's `SplitView::automatically_adjusts_safe_area_insets` lays the detail under the inspector and gives it the pane's width as the trailing safe-area inset. Fushi sets it in `src/window.rs`; the blur is drawn by the app, so it needs no compositor support. What lies behind the window shows through the pane only where the compositor draws glass (Malaysia's `limitless_effects_v1`), and a flat fill elsewhere.

## What could not be measured

- Light appearance: changing the system appearance was not done.
- Window sizes other than 1000 × 700; gallery view (the AppleScript switch did not take).
- What the 3 pt strip left of the divider is.
- Whether hidden content under the pane is reachable by keyboard selection or arrow keys: no keys were posted.
- Scrolling with a wheel or trackpad, and the pane while scrolling: no scroll events were posted.
