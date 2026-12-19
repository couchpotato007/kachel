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
- **Resources:** the container has 2 cores and 4 GB RAM, and `/tmp` is RAM. Only **one** cargo process at a time:
  never parallel builds, never several implementer agents that each build, never `cargo` outside the devshell (it sets
  `CARGO_TARGET_DIR` on disk and limits jobs). Prefer `cargo test -p <crate>`.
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
