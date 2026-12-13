# Baseline performance

> **History.** These numbers predate BarrierKit's CollectionView virtualization and the December 2026 audit fixes.
> New numbers on Linux replace them after that work; until then, read them as the old state only.

## Goal

This file records how fast Fushi lists, copies, searches, draws and how much memory it takes with 10,000 items, before the VFS work of the plan. Later changes compare against these numbers with the same method.

## Reader and scope

The reader is an engineer who changes listing, file operations, search or the views and needs a before and after. The scope is one Mac and Fushi's code at one commit. Nothing here ran on Linux; the Linux rows run Fushi's Linux code paths on this Mac.

## Inputs and outputs

- Inputs: Fushi `0bcfe0d` exported with `git archive` and built with `cargo build --release` against BarrierKit's GitHub `main` at `1c355bda` (no local BK patch); generated test folders; the probes below.
- Output: this file.

## System

Mac mini (Mac16,10), Apple M4, 10 cores, 16 GB; macOS 27.2.1 (26B131). Test data on an external USB SSD with APFS. One run of each measurement is a warm run: the files were just written, so they sit in the page cache.

## How it was measured

Every folder lives in a scratch directory outside both repositories, here `$S`.

1. Test data:
   - `files10k`: 10,000 files named `archivo 00000.txt` … `archivo 09999.swift`, ten extensions in turn, 0 to 4 KB each (a Python loop).
   - `small`: 20 text files and one folder.
   - `copy-src/grande.bin`: 1 GB from `/dev/urandom` (`dd bs=1m count=1024`).
2. A timing harness, `listbench` (a scratch crate, not in the repository), compiles Fushi's own `src/folder.rs` and `src/platform/search.rs` unchanged through `#[path]`. Its `platform` module holds the macOS bodies of `display_name` and `hidden_flag` copied verbatim from `src/platform/macos/mod.rs`, plus a switch to the Linux body of `display_name` from `src/platform/linux.rs`:
   - `listbench list DIR 7 [linux]`: `folder::list(DIR, false)` seven times;
   - `listbench copy SRC DST`: the two calls `ops::copy_tree` makes for a file, `OpenOptions::new().write(true).create_new(true).open(DST)` then `std::fs::copy(SRC, DST)`;
   - `listbench clone SRC DST`: `std::fs::copy` alone, for comparison;
   - `listbench walk QUERY SCOPE`: `search::walk`, the first batch and the end.
3. The macOS search body runs `mdfind -onlyin SCOPE QUERY` (`src/platform/macos/mod.rs`, `search`). The time to its first output line was taken with a Python `subprocess` timer around that same command.
4. The release binary went into a bundle as `scripts/bench.sh` builds it (the `Info.plist` of `src/platform/macos/run.sh`, ad-hoc signed) and ran with a private `TMPDIR`, so it was its own instance.
5. `fpaint launch BIN FOLDER TMPDIR` (a Swift probe) spawns Fushi on a folder, polls the window list every 2 ms for its window, then records the window with ScreenCaptureKit and logs when content pixels appear. One second after the paint, `footprint -p PID` gives the memory (`phys_footprint`).
6. Frame time: `fpaint resize PID 3 900 920 X Y` writes the window's `AXSize` back and forth for 3 s in a part of the screen no other window covers, while [cap2](finder-behavior/probe/cap2.swift) records the window and [fa](finder-behavior/probe/fa.swift) counts the changed frames. Each `AXSize` write returns when Fushi has handled the resize, so its duration is one relayout and draw. No mouse or keyboard event was posted.

## Numbers

| Measurement | 10,000 items | Small folder | Plan target (§7) |
|---|---|---|---|
| `folder::list`, macOS body | 0.49–0.60 s (median 0.60 s; first run 1.46 s) | 0.9 ms | — |
| `folder::list`, Linux `display_name` body | 31 ms | — | — |
| Launch to window on screen | 8.3–8.8 s | 0.26–0.29 s (0.96 s on the first launch) | — |
| Launch to items painted | 8.4–8.9 s (the first captured frame already shows them) | 0.36–0.40 s | first paint of a local folder < 100 ms |
| Memory (`phys_footprint`) | 1,525–1,602 MB | 56–57 MB | — |
| One relayout and draw while resizing, icon view | 514 ms median (6 resizes in 3 s, ≈ 2 fps) | 23 ms median (125 resizes in 3 s, ≈ 45 fps) | frame < 16 ms |
| First search result, Spotlight (`mdfind`), 10,000-file scope | 100–128 ms to the first line | — | < 300 ms (Tracker) |
| Search walk (Linux fallback), 10,000-file scope | 16–22 ms, one batch at the end | — | walk of 10,000 files < 2 s |
| Copy 1 GB, Fushi's calls | 2.8–5.3 s (3 runs) | — | < 1 s with reflink |
| Copy 1 GB, `std::fs::copy` alone | 0.1–0.3 ms (an APFS clone) | — | — |

## What the numbers say

1. **The macOS list is name bound.** `NSFileManager.displayNameAtPath` for each item takes about 95 % of `folder::list`: the same walk with the Linux name body takes 31 ms.
2. **Fushi's copy never clones on macOS.** `ops::copy_tree` creates the target with `create_new` before `std::fs::copy`; on macOS `std` clones only when the target does not exist yet, so a 1 GB copy moves the data (2.8–5.3 s here) instead of cloning in 0.1 ms. On Linux `std::fs::copy` uses `copy_file_range`, which can still reflink on btrfs and XFS; that was not measured.
3. **10,000 items are the bottleneck.** The window shows only after about 8.5 s, the process holds about 1.5 GB (about 150 KB per item more than a small folder), and each relayout takes about half a second. The listing explains under 1 s of that. Where the rest goes (icons per item, tile trees, layout) was not profiled.
4. **Search is fast enough.** Spotlight's first answer comes in about 0.1 s and the walk covers 10,000 names in about 20 ms. Fushi hands results over in 100 ms batches, so a single hit shows when the search ends.

## What was not measured

- Linux: no Linux machine was available. The Linux rows run Fushi's Linux code on macOS and APFS.
- Opening a folder inside a running window (the plan's "first paint"): launch with the folder was measured instead, which adds app start-up (≈ 0.3 s with a small folder).
- Scrolling frame time: it needs scroll input, and no input events were posted. The resize relayout is the frame measured.
- A search typed in the UI up to the first painted row, and cold-cache listing (the page cache was not purged).
