# 0074: MCP server (`kachel mcp`)

Date: 2026-12-22 · Status: proposed (decided by Claude, for review). Implements #123 (M5-16) of the M5 spec (#106). Builds on
the inspector socket of ADR 0031 (with its amendments for `find`, the revision and the reload), the sockets of ADR 0032 and
the agent-first rule of ADR 0010.

## Context
An agent drives a shell through `kachel inspect`, one process per request. An MCP client (Claude Code, the API) wants the
same methods as tools in one long-running server, so that a session of clicks, waits and screenshots is one connection.
SPEC 11.5 named the server; M5 needs it for the agent loop of the sample bar.

## Decision
1. **Command line.** `kachel mcp [--attach PID | --socket PATH]` serves a running shell, and `kachel mcp --headless PATH
   [--backend=jit|interp] [--fake SERVICE=FILE]... [--fake-log FILE] [--no-reload]` serves a headless shell that the server
   starts. Mixing the two, a missing value or an unknown flag is the usual usage error (E0024, exit 2).

2. **Attached mode looks the shell up at every call.** `resolve_socket` (ADR 0031) runs per tool call, not at startup. The
   server starts without a shell, survives a restart of the shell, and a missing or ambiguous shell is a tool error with
   E0011 or E0012, the messages of `kachel inspect`.

3. **Headless mode is a child process, not the program in-process.** A deviation from SPEC-level wording of the ticket,
   recorded here: the program's own prints and its diagnostics would share the protocol's stdout, and both modes then share
   one path. The server starts `kachel run --headless --inspect-socket SOCKET [...] PATH`, where SOCKET is the default
   socket of the server's own pid, so `kachel inspect --pid` reaches it too. Its stdin is null and its stdout is the
   server's **stderr**: a deviation from the plan to make it null. `run` prints check diagnostics on stdout, so a null stdout
   would hide the reason a shell does not start. The server waits for the socket (60 s at most); a child that exits first
   gives its exit code, and a child that exits 0 without a socket is E0011 ("the program opened no surface").

4. **Lifetime.** The child is killed and reaped and its socket file removed when the server ends at the end of stdin (a
   guard). The child gets `PR_SET_PDEATHSIG` = SIGKILL, so a killed server (no cleanup) leaves no shell behind. The socket
   of a killed server stays as a file; `kachel inspect` skips it, since its pid is gone (ADR 0032).

5. **Two protocol eras, both spoken.** A request whose `params._meta` names `io.modelcontextprotocol/protocolVersion` is
   modern: only `2026-07-28` is accepted (-32022 with `supported` and `requested` in `data` otherwise), the client
   capabilities must be present (-32602), and every result is complete (`resultType`, `_meta` with the server info, and
   `ttlMs` and `cacheScope` for the lists and `server/discover`). Any other request is legacy: `initialize` answers with the
   client's version when it is `2025-11-25` or `2025-06-18` (else `2025-11-25`), `ping` answers `{}`, and no modern fields are
   added. Both eras are spoken because clients of either kind exist in use; the server does not pick one for the session.
   Legacy requests need no `initialize` first. `server/discover` without `_meta` is -32602.

6. **No library.** The protocol subset is small (initialize, ping, tools/list, tools/call, discovery), and the official Rust
   SDK `rmcp` brings tokio and an async runtime into a binary that is meant to start fast. The messages are written by hand
   on `serde_json` (which the crate already has). `libc` is the one new dependency, for `PR_SET_PDEATHSIG`.

7. **Messages.** One compact JSON object per line on stdin and stdout, flushed after each answer. Notifications (no `id`) are
   never answered. A line that is not JSON is -32700 with a null id; a message without a string `method` is -32600 (with its
   `id` when it has one, else null); an unknown method is -32601 "no method `X`"; a blank line is skipped. Requests are
   answered one after another on one thread: a request cancelled by the client still runs to its end.

8. **Tools.** Fourteen tools, one table in `mcp.rs`, in the order `tree`, `find`, `state_get`, `state_set`, `screenshot`,
   `click`, `pointer`, `key`, `clock_advance`, `wait`, `logs`, `reload`, `reload_status`, `fake_log`. Each calls the inspector
   method of the same name with the tool's `arguments` as its params, on one connection per call (ADR 0031). A `.` of the
   method becomes `_` in the tool name, because the Claude API allows no dot in a tool name. `inputSchema` is an object
   schema with `additionalProperties: false`; the properties are those the method reads, and `required` lists only what
   the method always needs (`click` needs `x` and `y` or `node`, which the description says).

9. **Results and errors.** A success is one text content item with the compact JSON of the method's result, and
   `isError: false`. `screenshot` is an image item (`image/png`, base64) and a text item `{"w":..,"h":..}`. No
   `structuredContent`: it would repeat the same JSON, twice the tokens for every answer. A failure is `isError: true` with
   one text item holding the error's `data` object when it has one (so `code`, `message` and extras such as `revision`
   survive, E0034 included), else `{"code": "E0025", "message": ...}` as `kachel inspect` does. A socket or lookup failure
   is `{"code", "message"}` of its diagnostic. An unknown tool name is a protocol error (-32602 "Unknown tool: X"), not a
   tool error.

10. **Instructions.** `initialize` and `server/discover` carry one constant of at most six lines: what the server drives,
    the workflow `find`, `click` with its `revision`, `wait`, `screenshot`, the E0034 rule, and `kachel doc guide inspector`.

## Consequences
- The diagnostics of the inspector are the same codes as on the command line: an agent reads E0034 and the current
  `revision` from the tool error and retries.
- `reload` in headless mode keeps the child running (the socket stays across the reload, ADR 0031 point 5). Its timings are
  not part of the goldens: `tests/mcp.rs` checks the generation and `ok`.
- The goldens `tests/golden/mcp/` cover the protocol (discovery, legacy, errors, usage) and a headless session on the
  interpreter and the JIT (`headless_session`, `headless_session_modern`, `headless_stale_revision`, `headless_check_error`,
  `headless_no_surface`, `attach_no_shell`, `attach_ambiguous`). The golden harness pipes a case's `stdin` file to the
  command. `tests/mcp.rs` covers attach by pid and as the only shell, the late shell, every tool reaching a method, the
  stdout of a program that prints, the end of the shell on stdin's end and on SIGKILL, and `reload`.
- The `USAGE` of `kachel` gains the `mcp` line; `tests/golden/usage` is blessed for it.

## Deviations
- The headless shell is a child process, and its stdout goes to the server's stderr (point 3).
- Not in the ticket: a method-less message gets -32600 even without an `id`, since the protocol names no answer for it.
