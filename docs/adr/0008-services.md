# 0008: Built-in services in Rust, primitives for user services, no FFI, no async

Date: 2026-12-19 · Status: accepted (decided by the user)

Amended by ADR 0093: `fs.read` reads a small file directly (point 4 has this exception). Extended by ADR 0102: programs can also serve on D-Bus.

## Context
The value of a shell lies in its connections to the system (niri, D-Bus services, PipeWire, CLI tools). Writing all of
them in the language would need a C FFI with pointers, layout control and callbacks: the complexity the language must
avoid. Writing all of them in Rust would make every new service a Rust change.

## Decision
1. A **service** offers **sources** (reactive values, event streams) and **actions**. Core services are written in
   Rust and imported from `kachel/...`.
2. The language gets a few generic primitives for user services: processes (argv only, one-shot and line streams),
   `std/str`, `std/re`, JSON via `serde`, later sockets, file watching and D-Bus clients generated from
   introspection XML. Wrappers around CLI tools are first-class user services.
3. No C FFI.
4. No `async`, `await` or coroutines. A slow operation is a source that yields `Async[a]` (`Pending` or
   `Done`), or an action with a callback.
5. Every built-in service has a fake implementation for headless rendering, tests and agents.

## Consequences
- The language stays small; the effort goes into the service layer.
- Sequential multi-step work is written as chained callbacks or as state machines; parallelism in the style of BEAM
  is a possible later extension.
