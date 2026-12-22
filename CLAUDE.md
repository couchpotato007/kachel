# Kachel

A small, statically typed, Lua-like language with Hindley-Milner inference and native speed, built for agent-written
desktop shells on Wayland, niri first, including monitor management. Binary `kachel`, files `.kl`, crates `kachel-*`.
The folder is still called `sprache/`; the user renames it.

**Start here:** `docs/STATUS.md` (where we are, what is next), then `docs/SPEC.md`, `docs/adr/` and `GLOSSARY.md`.

**Guiding principle (user):** the language stays minimal (Odin's approach: built-ins instead of user abstractions);
the effort goes into services, i.e. the connections to niri, D-Bus, PipeWire, CLI tools.

## Working with the user
- The user writes in German; answer in German.
- Everything in the repo is English: code, comments, docs, specs, tickets, commit messages. Only the discussion notes in
  `.scratch/*.md` (names, notes, research) are German.
- Make design decisions yourself and record them as ADRs with `Status: proposed (decided by Claude, for review)`
  instead of stopping to ask. Decisions the user made are `accepted (decided by the user)`.
- **Only Haiku agents may be used, whatever a skill says.** Every subagent runs on Haiku (`model: "haiku"` on every
  Agent call, `claude --model haiku` for Claude instances, the same for agents a skill starts). A skill that forks
  itself or starts agents that cannot be set to Haiku (e.g. `code-review`) is not called: do that work in a Haiku agent
  or inline instead. Haiku does the legwork, not the decisions: give it a precise work order and check its report.

## Development
- Toolchain only via the flake: `nix develop -c cargo test` (the flake is created in the first M1 ticket).
- **Resources:** the user's machine has 8 cores and 15 GB RAM. Only **one** cargo process at a time: never parallel builds,
  never several implementer agents that each build, never `cargo` outside the devshell (it links with mold). The golden
  cases run in parallel, one thread per core; the whole suite takes about 100 s. Prefer `cargo test -p <crate>`.
- **Stay inside the working directory:** run cargo through `.agent-notes/dev.sh [-C WORKTREE] cargo ...` (untracked; it puts
  `CARGO_HOME`, `CARGO_TARGET_DIR`, `TMPDIR` and `XDG_CACHE_HOME` under the checkout and holds a lock, so only one cargo runs).
  Worktrees go to `.worktrees/`, work orders and notes to `.agent-notes/` (both untracked, listed in `.git/info/exclude`).
- **Golden cases are cut by theme (ADR 0080):** new behaviour becomes an expectation in the fitting theme case (`expect`:
  `out.json #id bounds.x = 33`, `step:NAME #id painted.x = 164`), with an id on the node and a comment that names the
  behaviour. A new case only for a new theme, or when a process of its own is needed (a panic, a start error, other flags,
  an error that hides another). Full snapshots only in the `*_format` cases, PNGs only for a kind of paint; in `check/`
  the variants of a code share a program. Every case runs on both execution backends. Blessing never writes `expect`.
- Commit only when the user asks.

## Agent skills

### Issue tracker
GitHub Issues in `couchpotato007/kachel` via `gh`; one parent issue per milestone spec, tickets as sub-issues with
native "blocked by" dependencies. See `docs/agents/issue-tracker.md`.

### Triage labels
The five default labels (`needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`). See
`docs/agents/triage-labels.md`.

### Domain docs
Single-context: `GLOSSARY.md` and `docs/adr/` at the root. See `docs/agents/domain.md`.

## Agent-first rule (ADR 0010)
A feature is done only when an agent can inspect it: JSON output, a stable diagnostic code with an `explain` text, a
golden test, and an entry in `docs/LANGUAGE.md` once that exists.
