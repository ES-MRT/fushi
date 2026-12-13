# BarrierKit gaps

## Goal and scope

This file lists what Finder needs and BarrierKit (BK) still lacks, and the
order in which each gap moves into BK. It is the single list of pieces that
move into BK. The Linux spec behind each piece is in
[`linux-integration.md`](linux-integration.md); this file only names its BK
side. A gap leaves the list in the commit that closes it; BK's glossary and
chapters then describe it.

## Reader

The engineer who closes a gap in Fushi or in BK.

## Inputs and outputs

- **Inputs:** `src/`, BK's tree at the rev in `Cargo.lock`, and BK's naming
  rule ([How names are chosen](https://github.com/HBlanqueto/barrierkit/blob/main/docs/barrierkit/20-glossary.md#how-names-are-chosen)).
- **Outputs:** the "Pending" table and the order of work.

## Pending

Each proposed name follows BK's rule: the SwiftUI name first, then the AppKit
name without `NS`, then plain English. "BK" means the gap is inside BK's
internals or a backend and goes straight into BK. "In Fushi" means Fushi
already does it and the piece waits to move (step 5 below).

| Gap | Where Fushi needs it | Proposed BK name | Status |
|---|---|---|---|
| FileManager1 client | Other apps' "Show in Finder" ([§6](linux-integration.md#6-orgfreedesktopfilemanager1)) | `activate_file_viewer_selecting` (AppKit `NSWorkspace.activateFileViewerSelecting(_:)`), one `ShowItems` call | BK. The server stays in Fushi. |
| FileTransfer key in drags and the clipboard | Files handed to sandboxed apps ([§7](linux-integration.md#7-file-operations-and-live-updates)) | No new name: `application/vnd.portal.filetransfer` beside the file types in `platform/linux/clipboard.rs` | BK. |
| Trash | Move to Trash, Put Back, Empty Trash ([§2](linux-integration.md#2-trash)) | A `trash` module with `trash_item` (Foundation `FileManager.trashItem(at:resultingItemURL:)`) | In Fushi: `src/platform/trash.rs`. |
| MIME type and comment | Kind, Group By Kind, search `kind:` ([§3](linux-integration.md#3-file-type-and-icons)) | `UTType` (SwiftUI and Foundation `UTType`) | In Fushi: `src/platform/mime.rs`. |
| Desktop entries, `mimeapps.list`, launch with a token | Open, Open With ▸, Change All… ([§5](linux-integration.md#5-open-open-with-default-apps)) | `urls_for_applications`, `open_with` (AppKit `NSWorkspace.urlsForApplications(toOpen:)`, `open(_:withApplicationAt:configuration:)`) | In Fushi: `src/platform/desktop_entry.rs`, `src/platform/mimeapps.rs`. |
| User dirs | Desktop, Documents and Downloads in Favorites ([§1](linux-integration.md#1-sidebar-favorites-locations-recents-trash)) | `ctappearance::xdg::user_dirs` (Foundation `FileManager.url(for:in:appropriateFor:create:)`) | In Fushi: `src/platform/xdg.rs`. |
| Recents writer | Recents and Go ▸ Recents ([§1](linux-integration.md#1-sidebar-favorites-locations-recents-trash)) | `note_new_recent_document_url` in `document.rs` (AppKit `NSDocumentController.noteNewRecentDocumentURL(_:)`) | In Fushi: `src/platform/recents.rs`. |
| Task with a cancellable answer | Listings, search, recents and Open With off the UI thread, the newest request winning, in stages on a pool that serves the folder on screen first | `use_task` (SwiftUI `.task(id:)`) | In Fushi: `live::use_answer`, `live::use_listing`, `src/pool.rs`. |
| Sandbox runner | PDF pages and thumbnailers run in bubblewrap with a memory cap ([§4](linux-integration.md#4-thumbnails-and-quick-look)) | A `sandbox` module that runs a program on one file, read-only, with a private output dir | In Fushi: `run_sandboxed` in `src/platform/linux.rs`. |
| Command undo | Undo of file operations ([§7](linux-integration.md#7-file-operations-and-live-updates)) | `UndoManager::register_undo` (AppKit `NSUndoManager.registerUndo(withTarget:handler:)`) | In Fushi: `src/ops.rs`. |

## Order of work

This is `AGENTS.md` owner rule 2, applied to one row of "Pending".

1. Search BK's glossary and chapters for the concept. It may exist already.
2. If the status says "BK", go to step 5.
3. Implement it in Fushi.
4. Clean and optimize it in Fushi.
5. Move it into BK, or write it there, following BK's `AGENTS.md`: glossary
   row, chapter, recipe, `./dev.sh check`. Push BK to `main`.
6. Run `cargo update -p bk` in Fushi and rewrite Fushi's part to call BK. The
   Fushi commit names the BK change.
7. In the same commit, delete the row from "Pending".
