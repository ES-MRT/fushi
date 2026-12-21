# Finder's preview pane

## Goal and scope

This file records Finder's preview pane (View ▸ «Mostrar vista previa», ⇧⌘P) in icon view on one Mac: its geometry, text styles, colours, values, and how it changes with the pane's height and the selection. An engineer rebuilds it 1:1 in Fushi from it. The column view's preview column shows the same content in a 203 pt column; it is in [column-view.md](column-view.md) "Preview column". The Quick Actions buttons are there too.

## Reader, inputs and outputs

- Reader: an engineer who builds Fushi's preview pane (`views::preview_pane`, `views::Preview`).
- Inputs: a lab window on a scratch folder filled by [probe/populate.sh](probe/populate.sh), plus a 3 MB file in `Fotos/Sub`; the AX probe [probe/ax.swift](probe/ax.swift); 1x captures of the lab window alone (`screencapture -l`).
- Output: this file.

## System

macOS 27.2.1 (26B131), es-419 interface, es_MX region, Dark appearance, 1x display.

## How it was measured

1. Opened the lab folder, then set icon view and bounds {40, 300, 1040, 1000} (1000 × 700) with Finder's AppleScript.
2. Showed the pane with ⇧⌘P, posted only while Finder was frontmost and AX named the lab window focused. Finder's View menu lists no items in AX until it opens, so `AXPress` on the item was not possible.
3. Selected items with `ax isel` (the icon view's `AXSelectedChildren`).
4. Read frames with `ax tree <window> 0.2.4 4`.
5. Matched each text's ink width in the capture to the system font's advance width at sizes 11–15 and four weights; every match is within 2 pt.
6. Read colours from the capture's pixels. The opaque look comes from a screenshot of an inactive Finder window, which the owner took.
7. Repeated the frames with the window 500 and 420 pt tall.

## Layout

Window 1000 × 700 pt, pane 250 pt wide. Frames are in window points.

| Part | Frame | Notes |
|---|---|---|
| Pane | x 750–1000 | A 1 pt divider at its left. |
| Toolbar band | y 0–52, over the content and the pane | While the pane shows, the toolbar keeps a band and a line at rest, with the content scrolled or not: band (51,51,52) over the content and (52,52,54) over the pane, line (62,62,63) and (69,69,72) at y=52. Without the pane (gallery view) there is neither. SwiftUI's `.inspector` does the same. Measured 2026-12-21 in a 1100 × 700 window (`fushi-lab/session-notes/2026-12-21-finder-parity`). |
| Scroll area (`previewPaneScrollView`) | (750,52) 250 × 578 | Content 10 pt in and 230 pt wide; it scrolls. |
| Picture box (`previewPaneQLPreview`) | (760,62) 230 × 302 | A folder's 230 × 230 icon centred; a text file's text; an image's picture. |
| Name | bottom edge at y=410 | One line: (760,390) 230 × 20. Two lines: (760,366) 230 × 44, then cut at the end with «…». |
| Kind and size (`sizeAndKind`) | (759,412) 232 × 18 | «Carpeta - 3.1 MB», «Texto sin formato - 2 bytes». |
| «Información» | (759,436) 78 × 18 | Images add «Mostrar más» (906,438) 85 × 16 at its right. |
| Rows | 230 × 22 from y=458, pitch 23 | Created, Modified, Last opened. Title left, value right; a hairline between rows, none after the last. |
| «Etiquetas» (Tags) | (759,537) 62 × 18 | |
| Tag field | (760,560) 230 × 33 | A token field, placeholder «Agregar etiquetas…». |
| Quick Actions band | y 630–700, 70 pt | Opaque in the content's colour. While the pane's content runs under it, a hairline in the divider's colour (63,68,61) lies on the row above it; with the content fitting, or scrolled to its end, there is none (measured 2026-11-30). |
| The pane's divider | from the toolbar's bottom to the window's bottom | Unbroken through the band: (63,68,61) beside the glass, (61,62,59) beside the band, (86,90,84) where the hairline crosses it. The path bar's two-row top line, (49,51,48) over (58,61,56), and the status bar's black top line both end at it. With or without the status bar the foot is the same: the window grows by the status bar's 28 pt. |

## Picture box and pane height

The picture box gives up height when the pane is short. The rest of the content keeps its size and scrolls.

| Scroll area height | Picture box | Folder icon |
|---|---|---|
| 578 | 230 × 302 | 230 × 230 |
| 378 | 213 × 230 | 213 × 213 |
| 298 | 213 × 192 | 192 × 192 |

A text file's box, measured on 2026-11-30 in a 1000 pt wide window: 259 at 438, 278 at 478, 297 at 518 and 302 from 578. The box takes 19 pt of every 40 pt of scroll area: `clamp(height × 19 / 40 + 51, 192, 302)`, which also gives the three rows above. At 518 (a 640 pt window) a text file's content then fits exactly, with the tag field 5 pt above the Quick Actions band; shorter, it scrolls under the band.

The content narrows to 213 pt when it scrolls, beside the scroller. With nothing to scroll the pane shows no scroller.

## Text

Everything is left-aligned except the row values, which are right-aligned.

| Text | Font | Colour |
|---|---|---|
| Name | 15 pt regular (title 3) | Label |
| Kind and size | 11 pt regular (subheadline) | Secondary |
| «Información», «Etiquetas» | 12 pt bold (callout, bold) | Label |
| Row titles | 11 pt regular | Secondary |
| Row values | 11 pt regular | Label |

## Values

- **Folder size.** The kind line ends with the folder's total, «Carpeta - 3.1 MB». A 3 MB folder showed its size at once. The owner's screenshot shows «Carpeta - 1.58 GB» for a larger folder.
- **Dates.** The list view's formatter ([list-view.md](list-view.md) "Width-adaptive format"), with the level picked per field: medium where it fits, short where it does not. In a 230 pt pane the 140 pt Last opened field holds the medium date for items dated 3, 5, 8, 40 and 200 days back and in 2025 («15 ene 2025, 12:00 pm»). The owner's pane showed a scroller, which narrows the content to 213 pt and that field to about 121 pt; there it wrote the short «27/11/26, 10:55 am». Today and yesterday stay relative at both levels, «hoy, 10:17 am». In the 203 pt preview column, a 149 pt field is medium and a 113 pt field is short.
- **Last opened** is Spotlight's `kMDItemLastUsedDate` (`mdls -raw -name kMDItemLastUsedDate`), not the file's access time. Every lab item showed the `mdls` value, 16:17 UTC, as «hoy, 10:17 am». In the owner's screenshot a folder reads «27/11/26, 10:55 am» in Finder, while a reader of the access time shows «hoy» after merely listing it.
- Some items nothing opened have a `kMDItemLastUsedDate` equal to their modification date: documento.pdf, modified on 2025-01-15, reads «15 ene 2025, 12:00 pm» in all three rows. Others have none (`mdls` prints `(null)`, as for new text files on an indexed external disk), and then Finder leaves the Last opened row out (measured 2026-11-30). Fushi shows the row only when the platform gives a date: Spotlight's on macOS, the recently-used list on Linux.
- **Several items' dates** are spans, with no time and no relative words, a thin space (U+2009) on each side of the dash: one day «30 nov 2026»; one month «29 – 30 de nov de 2026»; one year «28 de oct – 30 de nov 2026»; two years «15 de ene de 2025 – 30 de nov de 2026».

## Selections

| Selection | Pane |
|---|---|
| One item | As above. |
| An image | Adds «Mostrar más»; the band holds Rotate Left, Markup and More… ([column-view.md](column-view.md) "Quick Actions by file type"). |
| A text file | Its text in a box filling the picture box: the window background (30,30,30), a 1 pt lighter rim, rounded, an 11 pt monospaced face 6 pt in, a scroller. |
| Three items (2 files, 1 folder) | A stack (`previewPaneIcon`, 232 × 304): the items' previews in the view's order, the last upright in front, those behind tilted a few degrees; name «3 elementos»; «2 documentos, 1 carpeta - 3.1 MB»; each date a span (Values); Tags. Two documents read «2 documentos - 392 bytes»; images count as documents. |
| None | An empty scroll area 250 × 648, with no Quick Actions band. |

## Show More

Measured 2026-11-30 on the lab window (window id 7117, 1040 × 640, pane 286 pt). Items were selected through the icon view's `AXSelectedChildren` (`ax isel`), and the toggle was pressed with `AXPress`, then pressed back.

| Fact | Value |
|---|---|
| The toggle | «Mostrar más» / «Mostrar menos» (Show More / Show Less), an `AXToggle` (`showMoreLessButton`) 85 × 16 on the «Información» line, its right edge at the content's: (929,433) beside the scroller, (946,433) without it. |
| Which items | An image and a PDF; a text file has none. |
| Collapsed | An image adds «Dimensiones» (Dimensions), «1112 × 812», after Modified. A PDF adds nothing. |
| An image, expanded | Created, Modified, «Creación del contenido» (Content created), Dimensions, «Espacio de color» (Color space) «RGB», «Perfil de color» (Color profile) «Rec. ITU-R BT.2020-1; sRGB Gamma». |
| A PDF, expanded | Created, Modified, «Versión» (Version) «1.3», «Páginas» (Pages) «1», «Seguridad» (Security) «None», «Software de codificación» (Encoding software) «macOS Version 27.2.1 (Build 26B131) Quartz PDFContext». |
| Long values | They wrap, right-aligned beside a one-line title: the color profile in two lines (167 × 30), the encoder in four (109 × 58). |
| Memory | App-wide: `PreviewPaneInfoExpanded` in `com.apple.finder` went 0 → 1 on the press, and the next image and PDF opened expanded. It went back to 0 with the second press. |
| Source | Spotlight. `mdls` gives the same values (`kMDItemContentCreationDate`, `kMDItemColorSpace`, `kMDItemProfileName`, `kMDItemVersion`, `kMDItemNumberOfPages`, `kMDItemSecurityMethod`, `kMDItemEncodingApplications`), and the titles are those keys' names in `Metadata.framework`'s `schema.strings`. Security's «None» is the raw value, untranslated. |

## Show Preview Options

Measured 2026-11-30 with foto.jpg selected in the lab window. View ▸ «Mostrar opciones de vista previa» was clicked with that window in front, the panel read through AX and closed with its close button; nothing inside it was pressed. Source: [preview-options-image.png](../reference/finder-behavior/preview-options-image.png).

- A floating panel, 240 × 816, titled «Opciones de vista previa - Imagen» (Preview Options - Image): the selection's kind after the dash. It hides while Finder is not the frontmost app.
- «Mostrar datos:» (Show data:), then checkboxes 18 pt tall at a 24 pt pitch; a group's rows are indented 20 pt, and the group's own box is mixed while only some of them are on.
- For an image, with the default choices:

| Box | Rows | On |
|---|---|---|
| «Etiquetas» (Tags) | — | yes |
| «Fechas» (Dates) | Creación, Modificación, Última apertura | all |
| «Cambiar detalle» (the image's details; Finder's own string) | Creación del contenido, Dimensiones, «Resolución» (Resolution), Espacio de color, Perfil de color | Dimensions and Resolution |
| «Exif» | «Marca del dispositivo», «Modelo del dispositivo», «Modelo de lente», «Valor de apertura», «Apertura máxima», «Tiempo de exposición», «Longitud focal», «Velocidad ISO», «Flash», «Número f», «Programa de exposición», «Modalidad de medición», «Balance de blancos», «Creador del contenido», «Crédito», «Creador del contenido» (twice, as shown) | none |
| «Lugar» (Location) | — | no |
| «Mostrar acciones rápidas» (Show Quick Actions), under a separator | — | yes |

- The other kinds, read the same way with documento.pdf, nota.txt and the Fotos folder selected; every row below is off by default, Tags, the dates and Show Quick Actions on:

| Kind (panel title) | Height | Boxes after Tags and Dates |
|---|---|---|
| «Documento PDF» (PDF Document) | 527 | «General»: Palabras clave (Keywords), Procedencia (Where from), Título (Title), Autores (Authors), Descripción (Description), Versión, Páginas, Resolución, Seguridad, Creador del contenido (Content Creator), Software de codificación |
| «Texto» (Text) | 479 | «General»: Palabras clave, Procedencia; «Más» (More): Título, Asunto (Subject), Organizaciones (Organizations), Autores, Comentario (Comment), Editores (Editors) |
| «Carpeta» (Folder) | 311 | «General»: Palabras clave, Procedencia |

- The titles are Spotlight's names for `kMDItemKeywords`, `kMDItemWhereFroms`, `kMDItemTitle`, `kMDItemAuthors`, `kMDItemDescription`, `kMDItemSubject`, `kMDItemOrganizations`, `kMDItemComment`, `kMDItemEditors`, `kMDItemCreator` and the Exif keys (`schema.strings`); an image's two «Creador del contenido» are `kMDItemCreator` and `kMDItemXMPDigitalSourceType`. Dimensions, Resolution, Location, the group titles and the panel's own strings are Finder's (`LocalizableMerged.strings` `PV40`–`PV56`, `IN_MD3`, `IN_MD4`; English «Show Info:» and «Show Quick Actions» from the nib). The es-419 «Cambiar detalle» is Finder's own string for English «Image Detail».
- The rows that are on show collapsed; Show More adds the rows that are off and have a value. foto.jpg has no resolution, so collapsed it showed Dimensions alone (Show More above).
- The choices are not in `com.apple.finder`'s `defaults`: its only preview keys are `PreviewPaneInfoExpanded`, `PreviewPaneWidth`, `PreviewPaneGalleryWidth` and `ShowPreviewPane`.
- Not measured: another document's panel (a zip read «Carpeta», likely before the panel followed the selection), the panel for several items, Finder's formats for Resolution, Location and the Exif numbers, and pressing any box in Finder.

## Colours (Dark)

- In the key window the pane is glass, like the sidebar: what lies behind the window shows through it, blurred.
- In an inactive window it is opaque: pane (37,38,42) beside content (32,32,34), with a (63,64,68) divider.
- The Quick Actions band is the content colour in both states.
- Row hairlines: (70,77,78) over the glass.
- The tag field is a borderless strip in the content colour (34,36,33 beside a 37,44,36 pane); its placeholder is faint (89,90,88), the tertiary label.
- Text: the kind and the row titles are the secondary label, the values the label colour, 11 pt regular; their bolder look is the white.

## Resizing

Measured 2026-11-30 on the lab window (window id 4441) through the divider between the content and the pane (`AXSplitter`, settable `AXValue`), sidebar 211 pt.

| Fact | Value |
|---|---|
| Range | 240 to 480 pt. Setting the divider past either end stops the pane there, at 1040, 1300 and 1600 pt windows. |
| Collapse | Set to leave the pane 115 pt or less, the pane collapses (the preview hides); 130 pt stops at 240. |
| Memory | App-wide: `PreviewPaneWidth` in `com.apple.finder` follows every change (480, 420, 240 as set), so it survives a relaunch. |
| Wider window | The pane keeps its width; the content takes the rest (1040 → 1600 pt with the pane at 418: content 411 → 971). |
| Narrower window | The content gives way first, then the pane, down to 240 pt (at 960, 940, 930 pt the content held 411 and the pane went 338, 318, 308). |
| Maximum in a given window | The owner's drag stopped at 419 pt in a 1042 pt window with a 213 pt sidebar (`fushi-lab/owner-captures/15.png`), leaving the content 410. Setting the divider through AX is not held there (content 349 at 1040), so the drag's limit was not read directly; it fits the content keeping about 410 pt, and also a pane of at most 40 % of the window. |

## What could not be measured

- The «--» a folder shows while Finder counts it: the lab folder counted at once.
- The tag field focused or holding tags.
- Light appearance.
- Font sizes are inferred from widths, not read from AX.
- A drag of the divider (pointer input): which of the two rules above caps it.
