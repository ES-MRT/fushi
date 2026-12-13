# Finder micro-animations, frame by frame

## Goal

This file records how the small parts of one Finder browser window move and change, frame by frame: the toolbar search field, toolbar buttons, menus, the overflow button, the sidebar, the icon selection and rename editor, the window's active look, the path bar and the status bar. For each it gives the delay, the duration, the curve and the geometry, so BarrierKit can copy them 1:1 for Fushi and Malaysia.

## Reader and scope

The reader is an engineer who builds BarrierKit's toolbar, glass controls, sidebar, collection view and window chrome. The scope is what Accessibility actions, attribute writes, window frame changes and file-system changes can trigger in one window. Hover and real presses need a pointer and are listed at the end. The window at rest is in [finder-window.md](../finder-window.md); the toolbar width bands, the list-view row slides and the first luma captures are in [animations.md](animations.md). Where the two files disagree, this file wins: its captures are RGB at the display's full rate.

## Inputs and outputs

- Inputs: Finder windows on lab folders (Accessibility tree, ScreenCaptureKit frames), BarrierKit's motion tokens (`crates/ctdesign/tengen/tokens.json` `duration` and `spring`, `components.json`), its chapter `docs/barrierkit/14-animations.md` and its research `docs/research/macos-motion.md`.
- Outputs: this file, the probes in [probe/](probe/) and the frame strips `docs/reference/finder-behavior/micro-*.png`.

## System

macOS 27.2.1 (26B131), es-419, Dark, one 2560 × 1440 display at 1x and 180 Hz (5.56 ms per frame). The window is 1100 × 600 pt with the 222 pt sidebar unless a section says otherwise.

## How it was measured

Shared lab method and the `ax` probe: [README.md](README.md#method). `$FX` is the lab scratch directory; the probes are built from [probe/](probe/) with `swiftc -O <name>.swift -o <name>`.

1. Open a lab window in the background: `open -g "$FX/lab/fx-anim"`, then `ax resize wid:<id> 1100 600`. `wid:<id>` picks a window by its CG window id, so the probe never touches other windows.
2. Move the window into a part of the screen that no other window covers: `slot.sh <id> '<commands>'` moves it to (1300, 815), raises it, runs `wl check <id>` and moves it back afterwards. **An occluded window is redrawn at 15 to 30 Hz instead of 180 Hz**: the first search captures, made under another app's window, had frames 33 or 67 ms apart.
3. Record with [cap2.swift](probe/cap2.swift), a ScreenCaptureKit recorder derived from BarrierKit's `scripts/macos-probes/anim/cap.swift` with every event-posting function removed: `cap2 OUT w:<id> x y w h secs action…` stores the presentation time and the RGB pixels of each frame of one window (`f:<id>` captures the display with Finder's windows only, so menus and popovers show). Actions are `sh:CMD` and `s:MS`. Example: `cap2 s6e w:3888 0 0 1100 120 1.6 "sh:AXT=s6e.axt ax act wid:3888 '@AXButton=Buscar' AXPress" s:1000`.
4. Trigger with Accessibility only. `AXT=file` makes `ax act` and `ax set` log the host-clock time around the AX call; every time below is in ms from the start of that call. No mouse or keyboard event was posted.
5. Analyze with [fa.swift](probe/fa.swift): `fa info` (changed pixels per frame), `fa diff` (progress per frame against the first and last frame), `fa row`/`fa col` (luma profiles), `fa stat` (mean color in a box), `fa bbox`, `fa strip` (frames stacked, as in the strips cited). [spans.py](probe/spans.py) turns a row profile into glass capsule edges per frame (background luma 35–41, capsule fill 45; 26–33 in an active window).
6. Fit with [fit.py](probe/fit.py): t10, t50, t90 and settle (2 %), a CSS cubic-bezier with free start and duration, the ease-out family `(0, 0, x2, 1)`, and a damped spring from rest (ω0, ζ, start; also as BarrierKit's `Spring(duration = 2π/ω0, bounce = 1 − ζ)`). `Z=1` adds a critically damped fit and `W=ω0,ζ` scores a given spring. Errors are rms in the measured unit.
7. Activate Finder only for active-window facts, for under 5 s, then give the front back: [front.swift](probe/front.swift) prints the frontmost app's pid and activates a pid; Finder comes forward with `osascript -e 'tell application "Finder" to activate'`.

## Summary

Times are from the trigger (the AX call); "one frame" means the next frame already shows the final picture. Sections give the frames, the fits and the strips.

| Interaction | What changes | Motion | Curve and duration | BarrierKit today |
|---|---|---|---|---|
| Search circle → field (§1) | field width; neighbors pushed | spring | ω0 23.4, ζ 0.81 = `Spring(268 ms, bounce 0.19)`; settled ≈ 200 ms | critically damped `Spring(240 ms)`: change the damping |
| Search field → circle (§1) | field width | spring | ω0 24.7, ζ 0.85 = `Spring(255 ms, bounce 0.15)`; settled ≈ 220 ms | critically damped `Spring(170 ms)`: too fast |
| View control segmented ↔ pop-up during the morph (§1) | representation | one frame, mid-morph (59 ms open, ≈ 103 ms close) | — | — |
| Search placeholder, leading magnifier (§1) | ink | appear and vanish in one frame | — | — |
| Search trailing magnifier (§1) | opacity | fade out on open, fade in on close | ≈ 160–190 ms, t50 111 / 150 ms | missing |
| Search focus ring, active window (§1) | opacity | fades in after the morph | ease-out (0, 0, 0.58, 1), 193 ms from ≈ 210 ms | drawn at once |
| Toolbar pressed look under `AXPress` (§2) | fill +20 levels, glyph white | one frame on and off | — | matches the **hovered** veil |
| Share, Edit Tags, Back enabling (§2) | ink | one frame | — | matches |
| Edit Tags popover (§2) | scale and opacity from the arrow tip | spring, 1.3 % overshoot | ω0 20.1, ζ 0.81 = `Spring(312 ms, bounce 0.19)`; settled ≈ 455 ms | none on Linux |
| Back and Forward (§3) | content, title, inks, path bar | one frame, 34–53 ms | — | — |
| Toolbar menus open (§4) | menu window | one frame, 31–88 ms | — | matches (instant) |
| Toolbar menus close by `AXCancel` (§4) | menu window | one frame (one fade seen) | fade: ease-out ≈ 183–194 ms | no token |
| Overflow «»» appears (§5) | capsule splits off Search; glyph grows from a dot | spring for the glass edge, ease-in-out for the glyph | edge ω0 30.1, ζ 0.81 = `Spring(209 ms, bounce 0.19)`; glyph (0.40, 0, 0.58, 1) over 250 ms; settled 263–286 ms | no glass-edge token |
| Toolbar capsules gaining or losing a member (§5) | glass edge | spring | ω0 29–33, ζ 0.77–0.88 = `Spring(188–214 ms, bounce 0.12–0.23)` | no token |
| Items entering or leaving the overflow menu (§5) | items, neighbors | one frame | — | — |
| Sidebar selection (§6) | highlight | one frame, with the content | — | — |
| Sidebar section expand and collapse (§6) | rows | slide, both ways | ease-out (0, 0, 0.58, 1), 200 ms | `outline-expand` matches; `SidebarSection` (248 ms, 90° turn) and the instant collapse do not |
| Sidebar chevron (§6) | glyph | flips, no rotation | — | turns 90° |
| Icon selection (§7) | square and label pill | one frame | — | — |
| Rename editor (§7) | editor, caret | editor one frame; caret fades in | caret ≈ 230 ms; blink ≈ 1 s | — |
| Window active ↔ inactive (§8) | inks, accent | one frame, 144–217 ms | — | matches |
| Path bar (§9) | segments | one frame | — | matches |
| Status bar show and hide (§9) | window height ± 28 pt | resize | ease-out (0, 0, 0.44, 1), 182 ms | `DURATION_BASE` 250: too long |
| Icon-size slider set in code (§9) | grid, knob | one frame | — | matches |
| List disclosure expand (§10) | children, rows below | slide: the children come out from under the folder, last child first | ease-in-out cubic-bezier(0.42, 0, 0.61, 0.96), 242 ms from 24 ms | `TABLE.disclosure_open_ms` 240 with `ease_in_ease_out`: matches |
| List disclosure collapse (§10) | children, rows below | slide back under the folder | ease-out (0, 0, 0.56, 1), 202 ms from 12 ms | `TABLE.disclosure_close_ms` 200 with `ease_out_appkit`: matches |
| Items appearing and leaving, folder open, new column, gallery preview (§10) | content | one frame | — | matches |
| New tab (§11) | tab widths; the new tab grows in at the trailing end | spring | ω0 19.0, ζ 0.93 = `Spring(330 ms, bounce 0.07)`; settled ≈ 273 ms | AppKit's own bar on macOS: matches; BK's `TabBar` on Linux, `TAB_BAR` spring (330 ms, bounce 0.07, BK e92e97f6) |
| Tab closed (§11) | the tab goes in one frame; the others widen | spring | ω0 20.7, ζ ≈ 1 = `Spring(303 ms)`; settled ≈ 300 ms | AppKit's own bar on macOS: matches; BK's `TabBar` on Linux: the others widen over ≈ 370 ms (seen on macOS with the bar forced on) |

## 1. Toolbar search: circle and field

Trigger: `ax act wid:<id> '@AXButton=Buscar' AXPress` opens the field; `ax set wid:<id> '@AXList=IconView' AXFocused true` (focus moves to the icons) closes it. Finder offers no `AXCancel` on the field (`AXShowMenu`, `AXConfirm` only), so Escape could not be sent; a blur closes the empty field the same way. Captures `s6e`, `s7e` (open) and `s6c`, `s7c` (close), window inactive.

### Geometry

| State | AX | Drawn capsule at y = 26 |
|---|---|---|
| Circle | group 44 × 52 at x = 1052; `AXButton` subrole `AXSearchField` «Buscar» (Search) 38 × 38 at (1055, 7) | x 1055–1092, 38 pt |
| Field | group 248 × 52 at x = 848; `AXTextField` subrole `AXSearchField` 242 × 38 at (851, 7); children `AXButton` «buscar» 29 × 36 at x = 855 and «cancelar» (cancel) 36 × 36 at x = 1056 | x 851–1092, 242 pt |

- The capsule's trailing edge stays at x = 1092; it grows to the left.
- 242 pt is the room this 1100 pt window leaves. At 1400 pt the open field is 327 pt ([animations.md](animations.md#search)).
- Open, the View control is the 47 pt pop-up (x 567–613); closed, the 162 pt segmented control (x 656–817). Every item between the title and Search moves with the field. The title text (x 322–369) never moves.

### Opening, frame by frame

| t (ms) | Drawn |
|---|---|
| 20–56 | The capsule grows 43 → 101 pt (left edge 1050 → 992). The magnifier stays at the trailing end at its full size; the new part of the capsule is plain dark glass. Every item to the left slides left by the same amount (segmented control 651 → 593). |
| 59 | One frame: the View segmented control becomes the 47 pt pop-up, and the capsule jumps to 224 pt (left edge 869), filling the room it frees. The leading magnifier (x ≈ 862) and the placeholder «Buscar» (Search) appear at full strength (ink luma 150): **no fade**. The trailing magnifier becomes a small one, about half its size (peak luma 87). |
| 59–220 | The small trailing magnifier fades out: t50 111 ms, gone at about 220 ms. |
| 131–137 | The capsule starts growing again, 224 → 242 pt; the pop-up and its neighbors slide left 18 pt. |
| 198 | Settled: 242 pt. |

`AXPress` adds its own pressed look on top (section 2): in the 6 runs where the AX call blocked for 100 ms, the circle lit at 9 ms (fill luma 45 → 65 over the whole 36 pt disc, magnifier 96 → 255), the small trailing magnifier sat on an 18 pt lit disc, and that disc vanished in one frame at 109 ms, when the call had returned. The run whose call returned in 2.6 ms (`s7e`) shows none of it. A real click's pressed look needs a pointer.

Strips: [micro-search-expand.png](../reference/finder-behavior/micro-search-expand.png) (`s7e`, no pressed look: frames at 18, 23, 34, 56, 61, 78, 100, 133, 156 and 200 ms; zoom 2) and [micro-search-expand-axpress.png](../reference/finder-behavior/micro-search-expand-axpress.png) (`s6e`, with the pressed look: 4, 9, 21, 31, 44, 54, 59, 65, 82, 103, 137, 159, 182, 203 and 225 ms).

### Closing, frame by frame

| t (ms) | Drawn |
|---|---|
| 12–34 | The capsule shrinks 242 → 224 pt; the pop-up and its neighbors slide right. The placeholder stays. |
| 34–100 | Nothing moves. |
| 103 | One frame: the pop-up becomes the segmented control; the capsule jumps to 88–103 pt (two runs); the placeholder and the leading magnifier disappear. |
| 103–218 | The capsule shrinks to 38 pt and every item slides right with it. The trailing magnifier fades in at the same size (opacity, not scale). |
| 218 | Settled: the circle. |

Strip: [micro-search-collapse.png](../reference/finder-behavior/micro-search-collapse.png); the glyph fade at zoom 4: [micro-search-glyph-fade.png](../reference/finder-behavior/micro-search-glyph-fade.png).

### Curves

The frames fit one model. The field's own width follows a single curve between 38 and 242 pt. The toolbar lays out every frame with it. When the segmented View control no longer fits, it becomes the pop-up in one frame. While the pop-up shows, the field fills the room the pop-up frees (224 pt here), until its own width passes that room. So the visible edge holds still from 59 to 131 ms when opening, and from 34 to 103 ms when closing. The fits use only the frames where the capsule shows the field's own width (≤ 103 or ≥ 225 pt). They pool two runs and keep the first frame of each value.

| Curve | Opening (38 → 242 pt) | Closing (242 → 38 pt) |
|---|---|---|
| Progress | t10 28, t50 82, t90 135, settle 170 ms | t10 33, t50 75, t90 139, settle 179 ms |
| Spring | ω0 23.4 rad/s, ζ 0.81, from 9 ms = `Spring(duration 268 ms, bounce 0.19)`; rms 3.4 pt | ω0 24.7 rad/s, ζ 0.85, from 10.5 ms = `Spring(duration 255 ms, bounce 0.15)`; rms 2.7 pt |
| Cubic-bezier | (0.63, 0.86, 0.47, 0.90) over 173 ms from 17 ms; rms 3.1 pt | (0.56, 0.43, 0.24, 0.88) over 188 ms from 12 ms; rms 2.6 pt |
| Critically damped (ζ = 1) | best ω0 33.3, rms 5.3 pt | best ω0 30.7, rms 3.9 pt |
| Trailing magnifier | fade-out from 59 ms (peak luma 87 → 45): t10 76, t50 111, t90 177, settle 227 ms; spring ω0 30.7, ζ 0.93, from 59 ms = `Spring(duration 204 ms, bounce 0.07)`, rms 0.4; cubic-bezier (0.24, 0.17, 0.25, 0.85) over 160 ms from 62 ms, rms 0.3 | fade-in: t10 111–114, t50 150–152, t90 218–220, settle 256–258 ms; cubic-bezier (0.23, 0, 0.25, 0.94) over 191 ms from 88 ms; spring ω0 27.5–28.2, ζ 0.90–0.91 |

No frame overshoots 242 or 38 pt, although ζ ≈ 0.8 predicts about 2 pt of overshoot. The settle at whole points hides it.

### Typing, cancel and search mode

Trigger: `ax set wid:<id> '@AXTextField' AXValue qzxjv` (a string with no match), captures `s8t`, `s10t`; the window was active during `s8t`.

| t (ms) | Drawn |
|---|---|
| 15–21 | One frame: the text and the cancel button (a circled ×) appear. |
| 167 | One frame: the window enters search. Title «Buscando en “Esta Mac”» (Searching "This Mac"); View switches to list; Back enables; a 32 pt scope bar appears with «Buscar:» (Search:), «Esta Mac» (This Mac), «“fx-anim”», «Guardar» (Save) and «+»; the list header and gray placeholder rows appear. |
| 278 | One frame: the suggestions menu «Sugerencias de búsqueda» (Search suggestions), 240 × 118 under the field: «Nombres de archivo» (File names) / «El nombre contiene “qzxjv”» (Name contains "qzxjv"), «Contenido» (Contents) / «Contiene “qzxjv”» (Contains "qzxjv"). |

- `AXPress` on «cancelar» clears the text and closes the suggestions, but the window stays in search with the field open and unfocused. Back («atrás», `AXPress`) leaves search: the folder's content swaps in one frame at 56 ms, then the field closes with the same morph (pop-up to segmented at 122 ms, settled at about 240 ms).
- Strip: [micro-search-typing.png](../reference/finder-behavior/micro-search-typing.png) (before, 15, 167, 278 and 767 ms).

### Narrow window: items go to the overflow menu

At 800 pt the open field still takes 242 pt, so every item but Back/Forward goes into the «»» overflow menu (captures `s12e`, `s12c`; the window was active).

- Opening: items leave from the right, one at a time, while the field grows: Keka at 24 ms, the Share/Edit Tags/Action capsule at about 40–68 ms, Group at about 95 ms, View at about 151 ms. Each leaving capsule merges into the growing search glass (the two capsules join like drops) and its glyph shrinks away. The overflow capsule splits off at 151 ms with its "»" grown from a dot, and slides to x = 507 by 195 ms. The field reaches 242 pt at 195 ms.
- Closing: the items come back as empty glass capsules whose glyphs then fade and grow in over about 100–130 ms: View at 46 ms, Group at 68 ms, the Share/Edit Tags/Action capsule growing 38 → 113 pt from 90 to 290 ms, Keka's capsule 38 → 51 pt from 201 to 323 ms. The overflow button leaves when Keka returns. Search reaches 38 pt at 201 ms.
- Strips: [micro-search-expand-narrow.png](../reference/finder-behavior/micro-search-expand-narrow.png) (before, 7, 24, 40, 68, 96, 124, 151, 190, 212, 251 and 391 ms) and [micro-search-collapse-narrow.png](../reference/finder-behavior/micro-search-collapse-narrow.png) (before, 18, 46, 51, 68, 90, 118, 146, 179, 218, 257 and 324 ms).

### Focus ring (active window)

- The accent focus ring fades in only after the morph ends: it starts at 207–212 ms and follows Core Animation's ease-out, cubic-bezier (0, 0, 0.58, 1), over 193 ms (blue channel of the ring's top edge 70 → 134; rms 0.26). It draws 3 pt outside the field on each side (drawn span 548–795 instead of 551–792).
- On blur the ring disappears in one frame, before the field starts to shrink.

### Compared with BarrierKit

BarrierKit's `ToolbarSearch` (`crates/bk/src/compact.rs`) animates one progress value on a critically damped `Spring` of `TOOLBAR_SEARCH_EXPAND_MS` 240 ms and `TOOLBAR_SEARCH_COLLAPSE_MS` 170 ms, fitted at 60 fps on the visible leading edge.

1. **Damping**: the 180 Hz frames want an underdamped spring, ζ 0.81–0.85 (bounce 0.15–0.19), period 255–268 ms, both ways. A critically damped spring fits 1.4 to 1.7 times worse at its best ω0. BarrierKit's 170 ms collapse (t50 45 ms) runs well ahead of the measured t50 of 75 ms.
2. **The visible edge is not the curve**: the 59 ms representation swap of the View control and the hold while the field fills the freed room make the leading edge jump. Fitting that edge mixes layout with motion.
3. **Not in BarrierKit yet**: the placeholder and leading magnifier that appear with no fade at the swap, the half-size trailing magnifier that fades out on open and the full-size one that fades in on close, and the focus ring's 193 ms ease-out after the morph (BarrierKit draws `FOCUS_RING` at once). The lit circle and the 18 pt disc are `AXPress`'s pressed look, not part of the morph: do not copy them.

## 2. Toolbar buttons: pressed look, enabling, the tags popover

Window «fx-mb», 3 to 24 presses per button, inactive unless noted.

### Pressed look under `AXPress`

Trigger: `ax act wid:<id> '@AXRadioButton=visualización como lista' AXPress` (each view segment), `'@AXButton=Agregar etiquetas'` (Edit Tags with an untagged item selected), `'@AXButton=Buscar'`.

- Finder draws the pressed look only while the `AXPress` handler runs (the calls took 97–113 ms), and only in frames it commits during the handler. It turns on and off in one frame: no fade, no scale, no glass lift or squash.
- Fill: the fill under the glyph gets **20 luma levels brighter** (45 → 65 on a capsule, 65 → 85 on the selected view pill, 67 → 87 and 70 → 90 in the active look). As a gain and offset on 0–1 values this is gain 1, offset +0.078. Only fills of 45 to 70 were seen.
- Glyph: full white (252–255), even in the inactive look where it rests at 95–116.
- Shape: a capsule of about 33–35 × 28 pt (radius ≈ 14) centered on the button, 4 pt inside the 36 pt toolbar capsule; the same shape as the selected view pill. Glyph pixels and capsule edges do not move.
- Edit Tags: pressed from 61–80 ms to 117–124 ms (the call returned at 102 ms); while its popover is open the button looks normal.
- Strip: [micro-tags-press.png](../reference/finder-behavior/micro-tags-press.png) (before, pressed at 62 ms, normal at 123 ms).

### View segments

| t (ms) | Drawn |
|---|---|
| 34–112 (icons 42–58, list 62–111, columns 87–112, gallery 34–56) | One frame: the new content and the pill on the new segment (it jumps, no slide), still in the pressed fill and white ink. |
| 101–121 | One frame: the pill takes the normal selected fill (65 inactive, 67/70 active), the frame after the AX call returns. |

- The bright pill lasts 9–72 ms (23 of 24 presses): the time between the content swap and the end of the AX call. It is the pressed look, not a timed flash; [animations.md](animations.md#view-change) called it "a brighter fill for 2 frames".
- Strips: [micro-view-pill.png](../reference/finder-behavior/micro-view-pill.png) (active) and [micro-view-pill-inactive.png](../reference/finder-behavior/micro-view-pill-inactive.png).

### Disabled to enabled

| Trigger | Change |
|---|---|
| Select an item (`ax isel wid:<id> nota.txt`) | 10–22 ms after the call, one frame: Share and Edit Tags go from disabled to enabled ink (inactive luma 83 → 96, active 98 → 255), in the same frame as the icon's selection and the new path bar segment. |
| Clear the selection | 11–15 ms, one frame, back to disabled ink. |
| Open a folder | Back enables in the content-swap frame. Share and Edit Tags keep the old selection's enabled look for 110–196 ms after the swap, then disable in one frame. |
| Go back | Back disables and Forward enables in the swap frame (45–53 ms). |

- With an untagged item selected, Edit Tags' AX description becomes «Agregar etiquetas» (Add Tags); its help stays «Editar etiquetas» (Edit Tags).
- Strips: [micro-enable-inactive.png](../reference/finder-behavior/micro-enable-inactive.png) and [micro-enable-active.png](../reference/finder-behavior/micro-enable-active.png).

### Edit Tags popover

Trigger: with `nota.txt` selected, `ax act wid:<id> '@AXButton=Agregar etiquetas' AXPress`; after 1.5 s, `ax act wid:<id> 1.4.0 AXCancel` (the `AXPopover`). Capture `f:<id> 780 0 320 320` (the popover is its own window).

- The popover is an `AXPopover` child of the button, 252 × 251 at (809, 48), holding «Asignar etiquetas a “nota.txt”» (Assign tags to "nota.txt"), the tag editor field and the tag list.
- **Appear**: a uniform scale about the arrow tip (x 934.5, the button's center; y ≈ 51.5), with opacity following the scale (α ≈ s, 1 from s ≈ 0.97). It starts at 72–80 ms, passes s = 0.57 at 152 ms, reaches 1 at 263–275 ms, overshoots to **1.013** (3 pt) at 296–356 ms and settles at 452–458 ms.
- Fit over 3 runs (123 samples): spring ω0 20.1 rad/s, ζ 0.81, from 59 ms = `Spring(duration 312 ms, bounce 0.19)`, rms 0.01; t50 136, t90 206 ms. A check run on a second lab window gave ω0 20.3, ζ 0.81 (`x2`).
- **Close by `AXCancel`**: the whole popover goes in one frame, 25–31 ms after the call. A close by Escape or a click outside was not tested.
- Strip: [micro-tags-popover.png](../reference/finder-behavior/micro-tags-popover.png) (90, 123, 162, 207 and 296 ms, the last frame before the close, after the close).

### Compared with BarrierKit

| Item | Finder | BarrierKit | Verdict |
|---|---|---|---|
| Pressed scale | none | `BUTTON.pressed_scale` 1 | matches |
| Pressed fill | underlying + 20 levels, white glyph | interaction veil, `macos-liquid-glass.md` §7: hovered (0.9276, +0.0962) fits within 1.3 levels; pressed (0.9676, +0.0466) is 10 levels too dark | Finder's toolbar pressed fill is BarrierKit's **hovered** veil |
| Glass press and release curves (`macos-motion-controls.md`: release t50 68–74 ms) | not visible under `AXPress` | native glass on macOS | needs a real click |
| Segmented control, enable and disable | one frame | instant | matches |
| Popover appear | scale and opacity on `Spring(312 ms, bounce 0.19)` from the arrow tip | `POPOVER` has shape tokens only; AppKit animates it on macOS, nothing on Linux | missing on Linux; this spring is the token to add |

## 3. Back and Forward

Trigger: `ax act wid:<id> '@AXButton=atrás' AXPress` and `'@AXButton=adelante'`, between the lab root and «Fotos».

- 26 presses that navigated (2 with Finder active) and 8 on the disabled segment: **no pressed look in any**. The content, the title, both segments' enabled inks and the path bar swap in one frame, Back at 45–53 ms and Forward at 34–49 ms. Earlier frames show nothing, no pressed look and no loading state.
- The disabled segment's `AXPress` returns in 0.1 ms and changes no pixel.
- [animations.md](animations.md#back-forward-and-opening-a-folder) saw a filled circle behind the chevron for 100–106 ms in 2 of 10 presses that did not navigate; it did not happen again in 34 presses. It fits the pressed look of a handler that did not rebuild the segment.
- Strip: [micro-back-forward.png](../reference/finder-behavior/micro-back-forward.png).

## 4. Menus from toolbar controls

Window «fx-mc», 900 pt wide (700 for the overflow menu), inactive. Trigger: `ax act wid:<id> '<button>' AXPress`, then `ax act wid:<id> @AXMenu AXCancel`, recorded with an `f:` capture so the menu window shows; `ax find wid:<id> AXMenu` was empty after every run. Buttons: `@AXPopUpButton=visualización como íconos` (the view pop-up), `@AXMenuButton=Grupo` (Group), `@AXMenuButton=Acción` (Action), `@AXPopUpButton=más elementos de la barra de herramientas` (the overflow button).

| Control | Button's open look (ms) | Menu's first pixel (ms) | Close after `AXCancel` (ms) |
|---|---|---|---|
| View pop-up «Como íconos» (as Icons) | covered by the menu | 38–39 | 19–20 |
| Group «Grupo» | with the menu | 38–42 | 16–28 |
| Action «Acción» | 17–38 | 38–73 | 18–28 |
| Overflow «»» | 31–71 | 31–88 | 20–63; one run faded |

- **Open**: the menu appears whole in one frame, at full size and opacity; the next frame is identical. The button's open look may come a frame or more before the menu, never after.
- **Close**: 11 of 12 `AXCancel` closes took one frame. One overflow-menu close faded: t50 69 ms, settled at 194 ms; ease-out cubic-bezier (0, 0, 0.45, 1) over 183 ms (rms 2.1 of 89 levels), or spring ω0 24.0, ζ 0.88 (`Spring(duration 262 ms, bounce 0.12)`). What chose the fade is unknown; a real Escape, a click outside or a chosen row may fade every time.
- **Open look of the button**: the fill goes 45 → 64–66 (+19 to +20) on the whole Group capsule and the whole overflow circle; for Action, a 30 × 28 pt lighter disc centered on its "…" inside the shared capsule. On and off in one frame. This is the same +20 as the pressed look (section 2).
- Strips: [micro-menu-group.png](../reference/finder-behavior/micro-menu-group.png), [micro-menu-view.png](../reference/finder-behavior/micro-menu-view.png), [micro-menu-overflow-fade.png](../reference/finder-behavior/micro-menu-overflow-fade.png).

### Where the menu opens (window coordinates)

| Menu | Button | Menu frame | Rule |
|---|---|---|---|
| View pop-up | (571, 7) 47 × 38 | (560, 3) 143 × 106 | Over the button: the checked row (y 8–32) sits with its center 6 pt above the button's center; the menu's left edge is 11 pt left of the button. The checked row keeps the accent fill in an inactive window. |
| Group | item (625, 0) 47 × 52, capsule rim y 8–43 | (620, 47) 196 × 261 | Below: top 4 pt under the capsule's bottom rim, left edge 5 pt left of the item. |
| Action | item (754, 0) 37 × 52 | (749, 47) 269 × 272 | Same rule; it may run past the window's right edge. |
| Overflow, 700 pt window | (615, 7) 38 × 38 | (644, 13) 159 × 106 | Over the right part of the button and the Search circle: left edge 29 pt right of the button's left edge, top 6 pt below its top. |

Every menu starts its first row 5 pt below its top; rows are 24 pt; a separator is 11 pt. The menu has a 1 px dark outline and a shadow 3 px above its top edge.

### Compared with BarrierKit

- Open in one frame: matches `macos-animations.md` ("Keep the menu instant").
- Row 24 pt, top inset 5 pt and separator 11 pt match `shell.menu.item.height`, `shell.menu.panel.padding` and `shell.menu.separator` (not `menu-popover.padding` 4).
- The pop-up's placement matches chapter 05 ("the chosen row covers the button").
- BarrierKit has no close token. The one fade agrees with BarrierKit's Catalyst menu-close measurement in `uikit-animations.md` (t50 52, settle 183 ms, (0, 0, 0.35, 1) over 200 ms): about 190 ms ease-out, if a real dismissal fades.

## 5. Overflow button while the window narrows

Window «fx-mc», sidebar shown. Trigger: `ax resize` to the start width, then inside `slot.sh` one `ax set wid:<id> '' AXSize size:<w>,464`; a fast series of 29 writes in 349 ms came from a small one-process tool (`rzseq`).

### 820 → 700 pt (Share, Edit Tags, Action and Keka leave) and 810 → 790 (Keka leaves)

| t (ms) | Drawn |
|---|---|
| 41–59 | One frame: the leaving items are gone, View and Group shift left, Search is at its final x. The overflow capsule is there with its left edge at its final x (615), reaching under the Search circle; the two are separate glass shapes, no glyph yet. |
| ≈ 97–108 | The two shapes fuse into one glass blob. The "»" glyph appears as a 1–3 px dot at Search's left edge. |
| 108–142 | A neck forms between them and pinches; the top rows separate at 142 ms. |
| 142–230 | The overflow capsule's right edge comes in to 653.5 and stays. |
| 103–280 | The glyph grows from the dot to 16 × 14 pt and its center slides 23 pt left into place. Its peak luma stays 80–96: a scale, not a fade. |
| 263–286 | Last changed pixel. |

The start differs by up to 50 ms between runs (some skip the first phase); the end does not. A check run on a second lab window (`x3o`) settled at 274 ms.

| Series | Fit |
|---|---|
| Overflow capsule's right edge | t10 63, t50 95, t90 145, settle 193 ms; spring ω0 30.1, ζ 0.81 = `Spring(duration 209 ms, bounce 0.19)`, rms 0.19 pt (two runs agree) |
| Glyph center x | t50 153–189 ms; cubic-bezier (0.40, 0, 0.58, 1.01) over 250 ms from 39 ms, rms 0.10 pt, which is Core Animation's ease-in-out; other runs (0.37, 0, 0.54, 1) over 230 ms |
| Glyph scale | t50 156–161, t90 228–236 ms; cubic-bezier (0.48, 0.13, 0.54, 0.89) over 244 ms |

Strip: [micro-overflow-morph.png](../reference/finder-behavior/micro-overflow-morph.png) (before, 59, 97, 108, 131, 153, 175, 197, 220, 242, 264, 286 ms; zoom 2).

### Other glass edges on the same spring

| Change | Right edge | Fit |
|---|---|---|
| 790 → 810: Keka returns as a 38 pt circle and widens to 51 pt, its chevron sliding out | 746 → 759 | t50 95, settle 181 ms; spring ω0 29.4, ζ 0.77 = `Spring(214 ms, bounce 0.23)` |
| 790 → 780: Action leaves the shared Share/Edit Tags/Action capsule | 685 → 650 | t50 77, settle 175 ms; spring ω0 33.4, ζ 0.88 = `Spring(188 ms, bounce 0.12)` |
| 755 → 745: Edit Tags leaves; the capsule becomes Share's circle | 650 → 610 | t50 89, settle 192 ms; spring ω0 31.7, ζ 0.86 = `Spring(198 ms, bounce 0.14)` |

The leaving glyph, Search and the overflow button change in the first frame (36–42 ms); only the capsule edge animates. Strip: [micro-keka-return.png](../reference/finder-behavior/micro-keka-return.png).

### Growing back, fast resizes and an unstable band

- 700 → 820: one frame (53–75 ms): the overflow button goes and the four items return; no morph.
- A fast series of resizes: Finder draws a new frame about every 11 ms and Search follows the edge in every frame. The overflow morph runs once, when the first item leaves, and finishes while the window keeps shrinking; later leavers do not restart it.
- At 795–798 pt the toolbar oscillates every frame between "Keka as a clipped circle" and "an overflow button with no glyph", for as long as the width holds (still going after 3 s), and AX lists neither. [animations.md](animations.md#width-bands-with-the-sidebar-shown-222-pt) marked 795–799 unstable; 799 was stable here. It is a Finder layout loop: do not copy it.

### Compared with BarrierKit

- Every glass edge morph here (the overflow split, Keka widening, the shared capsule shrinking) fits ω0 29–33 rad/s, ζ 0.77–0.88, that is `Spring(duration 188–214 ms, bounce 0.12–0.23)`. No BarrierKit token carries it; `spring.expansion-omega` 25 with damping 1 is critically damped. A token of about `Spring(205 ms, bounce 0.15)` would cover all five series. The search field's own width (section 1) is the same family, a little slower.
- The glyph's scale and slide is `duration.base` 250 ms with Core Animation's ease-in-out.
- Items leaving or returning, with their neighbors, are one frame: no token.

## 6. Sidebar

Window «fx-md», 1100 × 600, inactive unless marked (active).

### Selection

Trigger: `ax select wid:<id> Aplicaciones` (sets the sidebar's `AXSelectedRows`), then «Macintosh HD» and «Descargas» (Downloads); Finder AppleScript `set target` to a lab folder clears it.

- The highlight **jumps** in one frame, at any distance (96 and 416 pt), in the same frame as the content and title swap, 51–117 ms after the call. No slide, no fade.
- Box: the row's cell, 185 × 32 pt at x = 10 (inset 10 pt from the sidebar's left edge; 32 pt is the full row pitch, so two selected rows would touch). Corner: a circle of r 8 fits; a continuous corner of r 10–12 fits better.
- Colors on the sidebar background #252629: fill #333437 inactive, #424346 (active). The selected row's label is #999a9b inactive and white (active); in the active window every sidebar icon is accent blue (#1892ff; #2aa4ff on the selected row).
- The selected label is drawn heavier: «Aplicaciones» inks 4 px wider when selected, in both states.
- Strip: [micro-sidebar-select.png](../reference/finder-behavior/micro-sidebar-select.png) (unselected, selected inactive, selected active, unselected active, unselected inactive).

### Section collapse and expand

Trigger: `ax act wid:<id> 0.0.0.11 AXShowAlternateUI` on the «Ubicaciones» (Locations) header reveals its `AXDisclosureTriangle` (18 × 21 at (178, 416); title «Ocultar» (Hide) while expanded, «Mostrar» (Show) while collapsed); `AXPress` on it collapses or expands; `AXShowDefaultUI` hides it again. The section is 6 rows, 192 pt.

| Run | First frame (ms) | Last frame (ms) | Fit of the rows' offset (0 → 192 pt) |
|---|---|---|---|
| Expand ×3 | 34–42 | 228–235 | ease-out cubic-bezier (0, 0, 0.57–0.58, 1) over 199.6–200.7 ms, rms ≤ 0.6 pt |
| Collapse ×3 | 24–39 | 219–233 | ease-out (0, 0, 0.56–0.57, 1) over 200.7–201.7 ms, rms ≤ 0.5 pt |

- Both directions use Core Animation's ease-out (0, 0, 0.58, 1) over **200 ms**. A spring fits 3 to 5 times worse. Example (expand, ms → pt): 42 → 11, 63 → 45, 91 → 81, 124 → 121, 169 → 163, 202 → 184, 230 → 192. A check run on a second lab window changed pixels from 29 to 218 ms (collapse) and from 21 to 215 ms (expand).
- Expand: in the first frame the scroll bar appears and the section below («Etiquetas», Tags) jumps to its final place; the rows come out from under the header, bottom row first, clipped at the header's bottom edge.
- Collapse: in the first frame every row label vanishes; only the icons slide up under the header, and the section below slides up 192 pt behind the last row.
- **The chevron does not rotate**: it flips between "v" and ">" in the first frame of the motion. On expand it then slides 17 pt left with the rows on the same curve (ease-out over 200 ms), because the always-shown scroll bar appears and narrows the outline; with overlay scroll bars it would not move (not tested: a system setting).
- Revealing and hiding the chevron with the alternate UI is one frame, no fade. `AXPress` brightens it for 70–80 ms (peak luma 199–208 instead of 162): the pressed look, not the motion.
- [animations.md](animations.md#sidebar) gave the collapse ≈ 182 ms; that capture lost the tail behind the header. Strips: [micro-section-expand.png](../reference/finder-behavior/micro-section-expand.png), [micro-section-collapse.png](../reference/finder-behavior/micro-section-collapse.png), [micro-section-chevron.png](../reference/finder-behavior/micro-section-chevron.png) (zoom 4).

### Compared with BarrierKit

- `duration.outline-expand` 200 ms with `ease_out_appkit` (0, 0, 0.58, 1) matches Finder's expand exactly. BarrierKit makes `OutlineView` collapse instant "as `NSOutlineView`"; Finder's sidebar collapses on the same 200 ms ease-out.
- BarrierKit's `SidebarSection` (`duration.disclosure` 248 ms, `ease_default`, a 90° chevron turn) does not match Finder's sidebar. To look like Finder it needs 200 ms ease-out both ways, a chevron that flips with no turn, labels dropped at the start of a collapse, and the section below jumping on expand and sliding on collapse.
- The selection needs no motion token: a 185 × 32 box inset 10 pt, continuous corner ≈ 8–10 pt, fills #333437 and #424346, and a heavier selected label.

## 7. Icon selection and the rename editor

### Selection

Trigger: `ax isel wid:<id> carta.rtf`, then `comprimido.zip`, then `ax isel wid:<id>` (clear).

- Select, change and clear are **one frame** each (9–24 ms after the call): the old highlight goes and the new one comes together, with no fade and no scale.
- Rounded square behind the icon: the 104 pt image frame plus 6.25 pt on each side (116.5 pt), corner r 11, fill #343536 on the content background #1e1f20, the same in both states.
- Label pill: 2 pt below the square, 17 pt tall, corner r ≈ 5 (a rounded rectangle, not a capsule), about 4–5 pt of padding beside the text; #464646 with text #e2e2e2 inactive, #4559c8 with white text (active). When Finder activates, only the pill recolors, in one frame.
- Strip: [micro-icon-select.png](../reference/finder-behavior/micro-icon-select.png).

### Rename editor

Trigger, with Finder active for 1.5–3.7 s: `ax isel wid:<id> nota.txt`, activate Finder, `ax menubar 'Archivo>Renombrar' wid:<id>` (File ▸ Rename), then give the front back. `ls` before and after showed no rename.

| t (ms) | Drawn |
|---|---|
| 29–35 | One frame: the label pill is replaced by the editor, base name «nota» selected. No growth, no fade. |
| after the selection is moved (`AXSelectedTextRange` 4, 0) | The selection highlight goes in one frame; the caret fades in over ≈ 230 ms (cubic-bezier (0.25, 0.28, 0.27, 0.98), t50 61 ms). |
| then | The caret blinks with a period of about 1.0 s; each transition arrived as 2–3 frames about 100 ms apart, too few for a curve. |
| when Finder loses the front | One frame: the editor goes and the unchanged name is committed (no rename). |

- Editor: drawn box 52 × 21 pt around the 46 × 15 AX field, ring 2–2.5 px #4a638b, inner line 1 px #6484bf, field #1e1e1e, selected text #526287, corner r ≈ 3.5; its top touches the icon square. The same colors [item-flows.md](item-flows.md#inline-rename-editor) found in an inactive window. Caret ≈ 2 × 15 px, about #5b78f2.
- `AXFocused` on the icon view returned ok but did not end editing; Return, Escape and a click elsewhere need a keyboard or pointer.
- Strips: [micro-rename-editor.png](../reference/finder-behavior/micro-rename-editor.png), [micro-rename-caret.png](../reference/finder-behavior/micro-rename-caret.png) (zoom 4).

## 8. Window active and inactive

Triggers inside `slot.sh` (captures `a2on`, `a2key`, `a2back`, `a2off`): activate Finder with `osascript`; raise another lab window of Finder (`ax raise wid:<other>`), so this one stops being key; raise this one back; give the front back to the previous app with `front <pid>`.

| Transition | Delay to the change | Motion |
|---|---|---|
| Finder activated | 217 ms after the `osascript` call starts (includes launching `osascript`) | one frame |
| Another Finder window raised | 165 ms after the AX call | one frame |
| This window raised back | 156 ms | one frame |
| Previous app activated | 144 ms after `front` starts | one frame |

What changes, inactive → active (pixels of the same frame pair):

| Part | Inactive | Active |
|---|---|---|
| Title text | rgb(93, 93, 93) | rgb(232, 232, 232) |
| Toolbar glyphs (enabled) | luma 96–116 at their brightest | 255 |
| Sidebar icons | rgb(141, 142, 144) | accent rgb(24, 143, 255) |
| Sidebar labels | luma 146 at their brightest | 255 |
| Traffic lights | all three rgb(73, 74, 77) | red, yellow, green (stills `screencapture -l`) |

- Nothing cross-fades. This matches BarrierKit's finding for AppKit controls ("tint changes in one frame; no cross-fade", `macos-motion-controls.md` §3).
- ScreenCaptureKit draws the traffic-light layer as a gray capsule, so their switch time is not measured; their colors come from window stills.
- Strip of the toolbar band, inactive then active: [micro-active-inactive-toolbar.png](../reference/finder-behavior/micro-active-inactive-toolbar.png).

## 9. Path bar and status bar

Window «fx-me», 1100 × 560, inactive. Triggers: `ax act wid:<id> @AXImage=Fotos AXOpen` (it returns −25205 but navigates), Back, Finder AppleScript `set target of Finder window id <n> to …`, `ax isel`, `set statusbar visible of Finder window id <n> to true|false`, `set pathbar visible …`, and `ax set wid:<id> @AXSlider AXValue num:<v>`. For AppleScript triggers the times count from the moment `osascript` returns.

### Path bar

- Every change is one frame: a segment appended or removed, the other segments shortened with «…» or widened back, and every segment collapsing to its icon when a very long name is selected (and back). Nothing slides, fades or interpolates its width.
- Opening a folder with `AXOpen` is the only case with a lead: the path bar shows the new folder 12–19 ms after the call and the content swaps 27–33 ms later (as [animations.md](animations.md#back-forward-and-opening-a-folder) found). Back, `set target` and selection changes draw the path bar in the same frame as the content or the selection highlight; a selection change draws 6–13 ms after the call.
- Hiding the path bar (`set pathbar visible … false`) and showing it are one frame, and the window does not change size: the scroll view takes the 30 pt. The bar is laid over the bottom of the scroll view, which shows blurred behind it.
- Strips: [micro-pathbar-open.png](../reference/finder-behavior/micro-pathbar-open.png) (before; path at 12 ms; content at 45 ms; back), [micro-pathbar-compress.png](../reference/finder-behavior/micro-pathbar-compress.png) (icon-only segments and back).

### Status bar

- **Showing or hiding it animates the window frame**: the height goes 560 ↔ 588 pt, top edge fixed, starting 38–51 ms after `osascript` returns.
- Fit over six runs (3 shows, 3 hides, 99 samples): ease-out cubic-bezier (0, 0, 0.44, 1) over 182 ms, rms 1.0 pt; t50 46 ms and t90 129 ms after the start. A spring ω0 23.1, ζ 0.86 (`Spring(duration 272 ms, bounce 0.14)`) fits as well (rms 0.93). Show and hide use the same curve; a hide's last pixel lands 55–60 ms after the rest. A check run on a second lab window (`x1s`, `x1h`) gave the same 560 → 588 over ≈ 180 ms.
- The bar neither fades nor slides. On show it sits at its final place from the first frame and the moving bottom edge uncovers it. On hide its text and slider vanish in one frame 25–27 ms after `osascript` returns, 1–2 frames before the edge moves, and the window shrinks over an empty 28 pt band.
- Do not copy two Finder artifacts: the path bar text jumps up to 6 pt while the window resizes, and the bottom icon row draws sharp over both bars for a few frames.
- Text after a selection change: one-frame swap 12–16 ms after the call, in the same frame as the highlight and the path bar. The free-space number also updates by itself, in one frame.
- Icon-size slider set by `AXValue`: the whole grid relays out at the new size and the knob jumps, in one frame 19–35 ms after the call (5 changes). Thumbnails re-render 10–70 ms later; larger ones load up to 384 ms later.
- AX quirk: after one show and hide, the hidden `statusBar` element leaves the AX tree, so `@AXSlider` finds nothing until the bar shows again.
- Strips: [micro-statusbar-show.png](../reference/finder-behavior/micro-statusbar-show.png), [micro-statusbar-hide.png](../reference/finder-behavior/micro-statusbar-hide.png), [micro-slider-jump.png](../reference/finder-behavior/micro-slider-jump.png).

### Compared with BarrierKit

- The status bar reveal is an ease-out like BarrierKit's "revealing hidden titlebars" (`DURATION_BASE` 250 ms), but shorter. `duration.outline-expand` 200 ms with `ease_out_appkit` (0, 0, 0.58, 1) stays within 1.5 pt of Finder over the 28 pt.
- The path bar (`path-control`) has no motion token, which matches. The slider set in code is instant in BarrierKit too.

## 10. Views: list disclosure, items, folders, columns and gallery

Lab folder `fxanim` (four files, the folders «Carpeta» with six files and «Otra»), a 920 × 464 window, measured 2026-11-27 with [cap2](probe/cap2.swift), Finder brought to the front for each capture as in step 7. The position fits come from the lower folder icon's row ([fit.py](probe/fit.py)).

| Trigger | Drawn | Fit |
|---|---|---|
| List view, `AXPress` on «Carpeta»'s disclosure triangle (open) | The chevron flips in one frame (38 ms). The six children slide out from under the folder's row as one block, last child first, and push the rows below 120 pt down. | 147 → 267 pt: cubic-bezier(0.42, 0.00, 0.61, 0.96) from 24 ms over 242 ms, rms 0.35 pt; t50 150 ms, settled 250 ms |
| The same triangle again (close) | The block slides back under the folder. | ease-out (0, 0, 0.56, 1) from 12 ms over 202 ms, rms 0.30 pt; settled 194 ms |
| Icon view, a file written from the shell | It appears in one frame once Finder sees it (388 ms here, the file system's delay). | — |
| Icon view, a file deleted from the shell | It goes in one frame (185 ms); the other icons stay put (the folder is not arranged). | — |
| Icon view, AppleScript `set target` to «Carpeta» | The content swaps in one frame (294 ms). | — |
| Column view, «Carpeta» selected through `AXSelectedChildren` | The next column appears in one frame once the selection takes (the AX call itself blocked 5 s). | — |
| Gallery view, the selection moved to «Carpeta» | The large preview swaps in one frame (489 ms, while Quick Look renders); no cross-fade. | — |

- Fushi, recorded the same way with → and ← on «Carpeta» (BK 22a490a3): open cubic-bezier(0.42, 0.15, 0.59, 0.98) over 219 ms, close ease-out (0, 0, 0.55, 1) over 199 ms, rms ≤ 0.6 pt; the block slides last child first. Fushi starts 95–130 ms after the key where Finder starts 12–24 ms after the AX call: the key, the folder read and the render before the first frame.

## 11. Window tabs

Lab folders `tabs/alpha`, `beta` and `gamma` (three empty folders each), a 920 × 464 window, measured 2026-11-27 with [cap2](probe/cap2.swift) (`f:<wid>`, the band y 44–88) and the AX tree. New Tab was a menu click with Finder in front; the close was `AXPress` on the tab's close button. The tab bar is AppKit's (`AXTabGroup` «Barra de pestañas»), so Fushi on macOS draws the same one ([BarrierKit chapter 8, Tabs](https://github.com/HBlanqueto/barrierkit/blob/main/docs/barrierkit/08-windows.md#tabs)).

| What | Drawn | Fit |
|---|---|---|
| The bar at rest | A 28 pt glass capsule track under the 52 pt toolbar, from the sidebar's edge (x 230; 8–9 pt past it) to x 880; tabs 24 pt tall split it evenly, unselected ones divided by hairlines. Dark, active, at mid-height: unselected tab 75, selected tab a darker capsule 62–65 with a medium-weight white label, the others' labels gray; rims 91 above and below. «+» (AX «nueva pestaña») is a 30 pt glass circle at x 884–913, 66–72 inside with a 104–108 rim. Each tab's close button (18 pt) sits at its leading edge + 4. | — |
| Hover and press | The hovered tab lightens (75 → 85) and shows its × at the leading edge, the selected tab too; the pressed «+» darkens. | one frame |
| Content with the bar | The content moves down 36 pt (icon tops 80 → 116; AppKit's safe area 52 → 88); the toolbar's hard pocket grows to the bar's bottom, y 80. | — |
| File ▸ New Tab (⌘T), Open in New Tab (⌃⌘O) | The new tab is **appended last** and selected, whichever tab was selected; it grows in from the trailing end while the others shrink. | new tab's leading edge 876 → 765 pt: spring ω0 19.0, ζ 0.93 from 758 ms, rms 0.87 pt; cubic-bezier(0.33, 0.57, 0.20, 1.00) over 358 ms, rms 0.76 pt; t50 86 ms, settled 273 ms |
| Close the selected tab | It goes in one frame; its neighbor is selected and the remaining tabs widen. | selected tab's leading edge 642 → 730 pt: spring ω0 20.7, ζ 1.03, rms 0.36 pt; t50 75 ms, settled 300 ms |
| Select a tab | One frame. | — |
| View ▸ Show Tab Bar (⇧⌘T) on one tab | A single-tab bar; AppKit saves the choice per identifier (`NSWindowTabbingShoudShowTabBarKey-com.apple.finder.TBrowserWindow`), so new windows show it too, until Hide Tab Bar removes the key. | — |

- AX `AXPress` on an unselected tab's close button did nothing (no hover). With the pointer (my own window, CGEvent, 2026-11-27): the «+» click, the hover ×, the close and a horizontal tab drag, which AppKit turned into a tear-off (the tab became a window under the pointer).
- Fushi on macOS shows AppKit's own bar: the same AX tree and geometry (tabs 24 pt, close 18 pt at + 4, «+» 30 × 30 at x 884) and the same pixels within one level (selected 62–65, unselected 75, rims 91/105); the same motion and tear-off in the same steps. Only the band behind the bar differs (Finder 43, Fushi 53): it is the toolbar's scroll pocket. Captures and clips: the tabs session's notes (`tabs-captures/`).
- On Linux BK draws the bar (BK e836d1a4): the track and «+» are glass declared to the compositor through limitless; drawn on macOS's glass to compare, it reads unselected 75, selected 63, «+» 65–77 (its track rim is brighter, 114 against 91).

## Needs a real pointer or keyboard

AX offers no hover, no mouse-down without its release, and no keys. A recording with a real pointer should look for these:

1. **Hover** on every toolbar button, menu row, sidebar row and path segment, and the sidebar chevron revealed by hovering its header: the hover fill (compare with the +20 pressed look and BarrierKit's hovered veil), its fade-in and fade-out, and any glass lens or shimmer on the 36 pt capsule.
2. **A real click**: whether the +20 pressed look lasts the whole press, including on Back and Forward; whether the release fades (BarrierKit's glass release: t50 68–74 ms, settle ≈ 370 ms) or ends in one frame as under `AXPress`; whether the capsule squashes; and whether the search morph starts at mouse-down or mouse-up.
3. **Dismissals**: Escape in the search field; Escape, a click outside or a chosen row for menus and the tags popover (the one menu fade measured, ≈ 190 ms ease-out, suggests real dismissals fade); Return, Escape and a click elsewhere in the rename editor.
4. **Modifiers and menus**: Group with the Option key held (its help text says «mantener presionada la tecla Opción para cambiar el orden», hold Option to change the order), the submenu delay (`menu.submenu.intent-ms` 210), keyboard navigation in a menu.
5. **Live resize** by dragging the window edge (AppKit's live-resize mode may lay the toolbar out differently from `AXSize` writes), dragging or clicking the icon-size slider, and the sidebar's keyboard-focus selection color.
6. Shortcuts that toggle what AppleScript toggled here: ⌘/ (status bar), ⌥⌘P (path bar), ⌘+ and ⌘− (icon size).

## What could not be measured

- **Light appearance**: every color is Dark.
- **Traffic lights**: ScreenCaptureKit draws their layer as a gray capsule, so their switch time is unknown; their colors come from stills.
- **Overlay scroll bars**: the 17 pt chevron slide in §6 comes from the always-shown scroll bar; the setting was not changed.
- **Other transitions**: Quick Look opening, window opening and closing, tabs, full screen and the column and gallery views' own motion were not triggered here.
- **Frame pacing**: Finder delivered frames every 5.6 ms in most captures but every 11 ms in some (WindowServer during resizes, the `f:` captures). The fits use the real frame times.

