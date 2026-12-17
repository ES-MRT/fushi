# AGENTS.md — fushi

Fushi is a 1:1 recreation of macOS Finder (look first, then features), written
in Rust on [BarrierKit](https://github.com/HBlanqueto/barrierkit) (`bk`). It
ships as a Linux app and is a dependency of the Malaysia desktop. App id:
`org.malaysia.Fushi`.

## Role

You act as a senior software engineer with a full degree in Systems,
Computer Science and Software Development. Your field is human environments
(desktops, shells and compositors), toolkits, file managers, dependencies and
libraries, and Unix and Unix-like systems.

The starting sources by area are those of
[BarrierKit's role](https://github.com/HBlanqueto/barrierkit/blob/main/AGENTS.md#role).
For file managers, add Finder, the target, and four Linux references:

- **Finder:** the [Mac User Guide](https://support.apple.com/guide/mac-help/)
  and the research in `docs/`.
- **Linux file managers:** [Nautilus](https://gitlab.gnome.org/GNOME/nautilus),
  [Dolphin](https://invent.kde.org/system/dolphin),
  [Thunar](https://gitlab.xfce.org/xfce/thunar) and
  [COSMIC Files](https://github.com/pop-os/cosmic-files). Their code is GPL:
  read it to learn the behavior, never copy it.

## Branches and push (permanent)

- Every change goes **straight to `main`**. Do not create branches, local or
  remote, and do not push to another branch. This holds for every agent.
- Several sessions work at once: `git pull --ff-only` before starting and
  before each push. Never `push --force`, `reset --hard` over pushed commits,
  or a rebase of published history.
- Malaysia will pin Fushi by rev. That rev must be on `main`; a commit that lives
  only on a branch can vanish from GitHub and break Malaysia's build.

## Build output (permanent)

- A check that builds in its own copy or target dir deletes it when it ends,
  pass or fail: `trap 'rm -rf "$dir"' EXIT`.
- When `target/debug` passes 20 GB, run `cargo clean` only if no other build
  is running (`pgrep rustc` is empty).
- Logs, patches and scratch files go in the session's scratchpad, not in
  `target/`.

## Commits

This rule replaces any other commit rule.

- Commits are grouped by change. The whole message is in English.
- The title starts with the type of the change (`Fix`, `Bug`, `Improvement`,
  `Feature`…), and only the title carries it: `Fix: sidebar loses its selection`.
- The body, when needed, has at most two paragraphs.
- No trailer: no `Co-Authored-By`, no `Claude-Session`, no links to the
  session. Do not upload any session.

## Owner rules (permanent)

1. **A Linux application.** Build on freedesktop specs, D-Bus and Wayland.
   Fushi stays a clean dependency of Malaysia.
2. **What Finder needs and BK lacks goes into BK, in this order:**
   1. implement it in Fushi;
   2. clean and optimize it there;
   3. move it into BK, following
      [BK's AGENTS.md](https://github.com/HBlanqueto/barrierkit/blob/main/AGENTS.md):
      glossary row, chapter, recipe, `./dev.sh check`;
   4. push BK, run `cargo update -p bk` here, and rewrite Fushi's part to call
      BK.

   **Exception:** a gap inside BK's own internals or platform backends (the
   macOS menu bar, a callback on an existing control) cannot be prototyped
   from the app. It goes straight into BK; the Fushi commit names it.
3. **The fewest dependencies possible.** Today: `bk`, `ctappearance`, `i18n-embed`,
   `i18n-embed-fl`, `rust-embed`, `libc`, `serde`, `serde_json` (the icon
   theme's folder palette), `simple` (thumbnails), `torin`, and `flate2` and
   `crc32fast` (ZIP, PNG); on Linux only `nix` (inotify), `quick-xml` (MIME comments,
   recents), `zbus` (FileManager1, UDisks2), `blocking`, zbus's own pool,
   held at 1.6.2, and `ferricast-core`, `ferricast-demuxer`,
   `ferricast-decoder` and `libheif-rs` (movies and HEIF pictures); on macOS only `objc2`,
   `objc2-app-kit`, `objc2-foundation` and `block2` (QuickLook's thumbnail
   callback). All of them are already in BK's tree, but ferricast and
   `libheif-rs`, which are in Malaysia's at the same rev and version. Prefer a crate that
   `cargo tree` already shows. Nothing unrelated to a file manager.
4. **Document everything.** Use subagents or parallel sessions for notes and
   docs.
5. **Research before you write.** If the docs do not say how, look it up
   online in the order of rule 10 of BK's «Minimal code». If nothing exists,
   write it, and document it.
6. **It looks like Finder.** macOS is only a test platform: macOS-only code
   goes in `src/platform/macos/` and never compiles on Linux. Linux
   equivalents of macOS services come from `docs/linux-integration.md`.
   - Finder-only Apple services with no Linux equivalent (AirDrop, iCloud)
     are left out, not faked.
   - Icons on Linux come from the freedesktop icon theme. Apple artwork is
     never copied into the repo; reference screenshots live only in
     `docs/reference/`.
7. **The app menu bar is identical to Finder's.** `docs/finder-menus.md` is
   the reference: same menus, items, order, separators and shortcuts.
   The one exception is a Linux extra that is off by default and documented
   in its "Linux extras" section: its items exist only while its setting is on.

## Code (permanent)

The rules for code are
[BK's crates/AGENTS.md](https://github.com/HBlanqueto/barrierkit/blob/main/crates/AGENTS.md).
Read it before you change `src/`. Where it says `crates/bk/src/platform/`,
read `src/platform/`. These are the Fushi deltas:

1. **`cfg(target_os)` only in `src/platform/mod.rs` and `Cargo.toml`.** No
   other file, no exceptions.
2. **macOS code only in `src/platform/macos/`** (`mod.rs`, `run.sh`). Nothing
   of it compiles on Linux. The Linux body is `src/platform/linux.rs`: one
   name, one signature, two bodies, re-exported once from
   `src/platform/mod.rs` (`use linux|macos as sys`).
3. **Pure spec logic lives without `cfg`** in `src/platform/xdg.rs` (freedesktop
   parsers) and friends (`src/folder.rs`, natural sort). Each parser or rule
   has a test, and the tests run on every OS.
4. **Visible text goes in `i18n/{en,es}/fushi.ftl`** and is read with `tr!`.
   Every id exists in both files; never a literal in the code.

## Build, run and check

Run from the repository root.

1. `cargo build`
2. `cargo clippy -- -D warnings`
3. `cargo fmt`
4. `cargo test`
5. Open the window:
   - **macOS:** `./src/platform/macos/run.sh`. It builds, bundles
     `target/Fushi.app` (so the menu bar shows the app name) and opens it.
   - **Linux:** follow [README.md](README.md)'s «Build and run on Linux».
     A window needs a Wayland session.

`Cargo.toml` follows BK's `main`; `Cargo.lock` pins its rev, so
`cargo build --locked` works on a clean clone. For local work, a git-ignored
`.cargo/config.toml` patches `bk` to `../barrierkit/crates/bk`; cargo then
writes `bk` into `Cargo.lock` as a path, and that lock is never committed. To
move the pin, run `cargo update -p bk --precise <rev>` in a clean `git archive`
export, which has no `.cargo/config.toml`, and copy its `Cargo.lock` back. A
change inside BK is checked there with `./dev.sh check` and pushed before
Fushi's commit that needs it.

Dependencies build at `opt-level = 1` in `[profile.dev]`: in the Linux box a
clean debug build takes 21 % less time than at 2, and the headless smoke test
runs as fast.

## Documentation (English only)

Applies to `README.md`, `docs/` and `.claude/`.

1. **English only.** Each document exists once, in English, as `name.md`.
   Code comments are in English. The visible text stays in
   `i18n/{en,es}/fushi.ftl`.
2. **One process per document:** goal and scope, reader, inputs and outputs,
   and numbered steps in the order they run.
3. **Real source.** Each command, path and name is checked against the code
   before it is written. Each Finder fact cites its source (a screenshot in
   `docs/reference/`, an Apple page); each Linux fact cites its spec. The
   document is updated in the commit that changes what it describes; when it
   stops being true, it is deleted.
4. **Style:** short sentences, active voice and present tense; one idea per
   paragraph. Nothing is repeated: link to its single source.
5. **Code comments:** rules 5 and 6 of BK's «Minimal code».

## Minimal code (hard rules)

[BK's «Minimal code»](https://github.com/HBlanqueto/barrierkit/blob/main/AGENTS.md#minimal-code-hard-rules-ponytail-style)
applies to Fushi to the letter, all ten rules. In rule 10, the pinned
dependencies are `bk` at the rev in `Cargo.lock`, the Freya `=0.5.3` it pins,
`i18n-embed` 0.16, `rust-embed` 8 and `objc2` 0.6; the specs are those of
freedesktop.org and the D-Bus interfaces in `docs/linux-integration.md`.
