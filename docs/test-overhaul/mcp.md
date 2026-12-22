# mcp

| Old case | What it checked | New case | Covered by |
|---|---|---|---|
| attach_ambiguous | With two inspector sockets in `XDG_RUNTIME_DIR`, `tools/call tree` without `--socket` or `--pid` returns error E0012 naming both sockets as `isError: true`; the message asks the user to pick one. | | |
| attach_no_shell | With no inspector socket present, `tools/call find` returns error E0011 that says to start a shell with `kachel run --headless`; `isError: true`; env `XDG_RUNTIME_DIR` points at an empty directory. | | |
| discover_modern | Protocol 2026-07-28: `server/discover` returns `supportedVersions` 2026-07-28, 2025-11-25, 2025-06-18, capability `tools`, and instructions; then `tools/list` lists the tools tree, find, state_get, state_set, screenshot, click, pointer, key, clock_advance, wait, logs, reload, reload_status, fake_log. | | |
| headless_check_error | `mcp --headless` on a program with `type Shape2 = Missing` fails at compile time with E0215 "unknown type name `Missing`" on stderr and exit 1; the `tools/list` on stdin is never answered. | | |
| headless_no_surface | `mcp --headless` on a program that only prints and opens no surface: stdout shows the print line, stderr shows E0011 "the program opened no surface", exit 1. | | |
| headless_session | Protocol 2025-11-25 on a headless bar: find `go`, click at revision 1, `wait` gives 208 ms, clock_advance 300, find `panel` after the glide, state_get `Bar` (open, clicks 1), logs `starting` and `clicked 1`, find `dot`, screenshot 16x13 PNG. Regression: ids are for find (#123). Fake time file. | | |
| headless_session_modern | The same program and calls as headless_session but under protocol 2026-07-28 with `_meta` on each request; results carry `resultType complete` and a serverInfo `_meta`; the tree call returns the revision-2 scene. Regression: ids are for find (#123). | | |
| headless_stale_revision | Click with `revision` 1 succeeds, then a second click with the same stale revision 1 returns E0034 "the tree changed since revision 1" with revision 2; state_get shows clicks 1, so only the first click counted. Regression: ids are for find (#123). | | |
| initialize_legacy | Protocol 2025-06-18: `initialize` answers with that version, serverInfo kachel 0.1.0 and tools capability; `notifications/initialized` gets no reply; `ping` returns an empty result; `tools/list` returns the tool list. | | |
| protocol_errors | Bad input gets JSON-RPC errors: non-JSON gives -32700 parse error; a non-object and a message without method give -32600; `resources/list` gives -32601; unknown tool `nope` gives -32602; 2026-07-28 without clientCapabilities and `server/discover` without `_meta` give -32602. | | |
| unsupported_version | `server/discover` with protocol 2024-11-05 returns error -32022 "Unsupported protocol version" with data listing the supported and requested versions; a 2026-07-28 request without clientCapabilities gives -32602. | | |
| usage_error | `mcp --attach 1 --headless main.kl` mixes two modes and fails with E0024 "malformed command line", prints the full usage text on stderr, and exits 2. | | |
