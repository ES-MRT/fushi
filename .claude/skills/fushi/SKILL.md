---
name: fushi
description: Use before changing Fushi, the Finder recreation on BarrierKit for the Malaysia desktop. It says what to read and the order of work when Finder needs something BarrierKit lacks.
---

# Fushi

**Goal:** change Fushi so it looks and works like Finder, as a Linux app.
**Input:** a task. **Output:** a change checked as `AGENTS.md` says.

## Read first

| For | Read |
|---|---|
| Rules, build, run and check | [`AGENTS.md`](../../../AGENTS.md) |
| Writing app code with `bk` | BarrierKit's `barrierkit-app` skill: `../barrierkit/.claude/skills/barrierkit-app/SKILL.md` ([GitHub](https://github.com/ES-MRT/barrierkit/blob/main/.claude/skills/barrierkit-app/SKILL.md)) |
| A Figma mockup of Fushi | BarrierKit's `figma-mockup` skill: `../barrierkit/.claude/skills/figma-mockup/SKILL.md` ([GitHub](https://github.com/ES-MRT/barrierkit/blob/main/.claude/skills/figma-mockup/SKILL.md)) |
| The menu bar | [`docs/finder-menus.md`](../../../docs/finder-menus.md) |
| The window | [`docs/finder-window.md`](../../../docs/finder-window.md) |
| A macOS service on Linux | [`docs/linux-integration.md`](../../../docs/linux-integration.md) |

## When Finder needs something BarrierKit lacks

1. Check the BarrierKit glossary and chapters: it may already exist.
2. If the gap is inside BarrierKit's internals or platform backends (the
   macOS menu bar, a callback on an existing control), skip to step 5.
3. Implement it in Fushi.
4. Clean and optimize it in Fushi.
5. Move it into BarrierKit, following its `AGENTS.md`: glossary row, chapter,
   recipe, `./dev.sh check`. Push BarrierKit to `main`.
6. Run `cargo update -p bk` in Fushi and rewrite Fushi's part to call
   BarrierKit.
7. Check Fushi: `cargo clippy -- -D warnings`, `cargo test`, then open the
   window.
