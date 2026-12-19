# 0038: Headless first: the whole shell without a compositor or host access

Date: 2026-12-19 · Status: accepted (decided by the user)

## Context
Kachel shells are written mostly by agents (ADR 0001). An agent works in a container without a display, a compositor,
a GPU or the services of the user's machine. M2 already runs a shell headless (`--headless --snapshot`), drives it
through the inspector socket (tree, state, screenshot, click) and fakes niri. The user made this a rule for everything
that follows, including the GPU renderer (ADR 0037).

## Decision
1. An agent can program and inspect **the complete shell** without a compositor and without access to the host: every
   surface kind (bars, later popups, panels, OSD, lock screen), every service through a fake backend, input through the
   inspector, and rendering through the pinned software adapter of the flake.
2. **Part of "done"** (extends ADR 0010): a feature is done only when it works headless with fakes and is reachable
   through the inspector and JSON output. A feature that needs real hardware (the Wayland backend on niri) also has a
   headless counterpart that the automated tests use.
3. The scene JSON is the exact, renderer-independent truth; images are secondary.

## Consequences
- Every new service ships with a fake backend driven by a file (`--fake SERVICE=FILE`).
- New input kinds (keys, scroll, pointer motion) are inspector methods before they are Wayland events.
