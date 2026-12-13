# CLAUDE.md

@AGENTS.md

## Branch rule (top priority)

Every commit goes **straight to `main`** and is pushed with `git push origin main`.
Do not create branches (not even `claude/...` branches of cloud sessions) or open
pull requests unless the user asks for it explicitly. `git pull --ff-only`
before each push; never `--force`.

## Commit rule (top priority)

[AGENTS.md «Commits»](AGENTS.md#commits) is the only commit rule.
