# Search criteria in Finder

## Goal and scope

This file records the grammar of Finder's search criteria rows, the rows that «+» adds under the scope bar, and what Fushi builds of it. It is for the session that builds search. It covers the rows' pop-ups and values; the toolbar field, its suggestions and the scope bar are in [toolbar-buttons.md §7](toolbar-buttons.md).

Source: Finder 27.2's own strings, read from its bundle (`/System/Library/CoreServices/Finder.app/Contents/Resources/{en,es_419}.lproj/`): `SlicesStrings.strings` (the rows' grammar), `SlicesAttributeNameOverrides.strings` (attribute names), `SearchScopeSlice.strings` and `NavSaveSearch.strings`. Nothing was pressed in Finder.

## 1. Attributes

The first pop-up of a row, in the order of feature-catalogue.md's "Criteria rows" row:

| Attribute | es-419 | Spotlight attribute |
|---|---|---|
| Kind | Clase | `kMDItemContentTypeTree` |
| Last opened date | Fecha de última apertura | `kMDItemLastUsedDate` |
| Last modified date | Fecha de última modificación | `kMDItemFSContentChangeDate` |
| Created date | Fecha de creación | `kMDItemContentCreationDate` |
| Name | Nombre | `kMDItemDisplayName` |
| Contents | Contenido | `kMDItemTextContent` |
| Other… | Otro… | the attribute sheet |

## 2. Operators and values

| Attribute | es-419 row | en row |
|---|---|---|
| Kind | «Clase es» cualquiera, aplicación, archivo comprimido, documento, ejecutable, carpeta, imagen (Todas, BMP, GIF, HEIC, JPEG, PNG, TIFF), video, música, PDF, presentación, texto (Todo, Texto sin formato, RTF, HTML, XML, Código fuente), otra | «Kind is» Any, Application, Archive, Document, Executable, Folder, Image, Movie, Music, PDF, Presentation, Text, Other |
| A date | «es» en los últimos N días / meses / años, «en las últimas N semanas», exactamente, antes de, después de, hoy, ayer, esta semana, este mes, este año | «is» within last N days / weeks / months / years, exactly, before, after, today, yesterday, this week, this month, this year |
| Text | coincide con, contiene, empieza por, termina por, es igual a, no es | matches, contains, begins with, ends with, equals, is not |
| Contents | «Contenido contiene» | «Contents contains» |

Groups: «Alguna / Todas / Ninguna de las siguientes es verdadera» (Any / All / None of the following are true). Save: «Guardar» in the scope bar; the save sheet's checkbox «Agregar a la barra lateral».

## 3. Fushi

1. `search::Row` holds a row: its attribute, the operator chosen in its second pop-up (the kind, for Kind), its value and unit. `Row::keyword` writes it as the keyword `search::parse` reads, so a row and a typed keyword search alike (`kind:pdf`, `modified:>=today-14`, `name:"old notes"`, a quoted word for Contents).
2. `bars::criteria_bar` draws the rows under the scope bar: the attribute pop-up, then Kind's kinds; a date's operators with a number and unit for «en los últimos», or a `YYYY-MM-DD` field for exactamente, antes de and después de; «contiene» and a field for Name and Contents; − and + at the end. The scope bar's + adds the first row.
3. The field's suggestions (`search::suggestions`) follow the capture in [toolbar-buttons.md §7](toolbar-buttons.md): «Nombres de archivo» with «El nombre contiene “x”» and «Contenido» with «Contiene “x”»; between them «Clases» and «Etiquetas» list the kinds and tags whose names start with the text. A choice leaves a token (`search::token`): «Nombre: x», «Contenido: x», the kind's or the tag's name. The Clases and Etiquetas headers and the tokens' text were not captured in Finder, so they are not paired.
4. Guardar in the scope bar asks for a name and «Agregar a la barra lateral», on at first (Finder's `NavSaveSearch.strings`); the title is Fushi's, «Especifica un nombre para la carpeta inteligente», since Fushi has no location chooser. The search saves to `platform::saved_searches_dir` (`~/Library/Saved Searches` on macOS, `$XDG_DATA_HOME/fushi/saved-searches` on Linux); with the checkbox on, it shows under Favorites with a gear (`Preferences::saved_searches`), and opening it from there or from a view runs it again in its scope. A name in use asks the save panel's replace question («“nota.savedSearch” ya existe. ¿Quieres reemplazarlo?», AppKit's `SavePanel.loctable`). The file's keys, and how a Finder-made one opens, are in [linux-integration.md §9](../linux-integration.md#9-search), Saved searches.
5. Not built: Last opened date, Other…, the text operators besides contiene, the image and text sub-kinds, Executable and Other kinds, nested groups, and the unit-dependent «en las últimas» (the pop-up always reads «en los últimos»).
