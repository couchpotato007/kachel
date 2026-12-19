# 0001: A language for agent-built Wayland shells, niri first

Date: 2026-12-19 · Status: accepted (decided by the user)

## Context
The user wants a minimal, statically typed, Lua-like language with Hindley-Milner inference that runs at native speed,
and wants to build a full desktop shell with it, on the level of Noctalia and DankMaterialShell (now Dux Modular Shell).
Research (`.scratch/recherche.md`): both shells outgrew QML alone. Noctalia v5 is native C++23 with Luau plugins; Dux
splits into a Go daemon and a QML UI. Noctalia does not offer monitor management and, according to the user, will not.
The user expects most code to be written by agents.

## Decision
1. The language serves one domain: desktop shells for Wayland tiling compositors. **niri** is the first and reference
   compositor.
2. **Agent-first architecture:** compiler, renderer and running shell are built to be queried and driven by an agent
   (JSON diagnostics and queries, headless rendering, live inspection over MCP, mockable and recordable sources).
3. **Monitor management** (modes, scale, position, profiles, persistence to niri's config) is a first-class feature.
4. One language for core, widgets, configuration and plugins.

## Consequences
- The UI runtime and system integration are the larger part of the work (Noctalia depends on about 30 libraries); the
  language is perhaps a fifth of it. The milestones put the language first because everything else is written in it.
- Agent tooling is built alongside every feature, not added at the end. A feature is not done until an agent can
  inspect it.
