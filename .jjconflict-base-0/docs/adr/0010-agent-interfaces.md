# 0010: Agent interfaces are part of every milestone

Date: 2026-12-19 · Status: accepted (decided by the user) (principle in ADR 0001; distribution over milestones decided with the user)

## Decision
1. Every CLI command has `--json` output. Diagnostics carry a stable code, spans, labels, notes and machine-applicable
   fixes; `kachel explain CODE` documents each code; each code has a golden test.
2. M1: `check`, `query` (type-at, symbols, defs, refs), `annotate`, `explain`, `run`, `test`, and
   `docs/LANGUAGE.md`, a compact reference whose examples are checked by the tests.
3. M2: `kachel render` (headless PNG plus scene tree as JSON, deterministic with bundled fonts and a CPU rasterizer)
   and an inspector socket (`tree`, `state`, `screenshot`, `click`); fake services.
4. Later: `kachel serve` and the LSP, MCP over the inspector, recording and replaying sources.

## Amendment (2026-12-23, decided by the user)
`kachel serve` is dropped: `--json` and `kachel mcp` serve the agents, and `kachel lsp` calls the checker directly (ADR 0086).

## Consequences
- More work per feature, paid back by agents that can verify their own changes without a human looking at the screen.
