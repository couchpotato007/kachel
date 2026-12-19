# 0003: Vertical slice: interpreter first, Cranelift JIT later, no AOT

Date: 2026-12-19 · Status: accepted (decided by the user)

## Context
The first plan built the whole front end first (M1), execution second and a bar on niri in M4, so nothing would run for
months. It would show late whether the language feels right and whether the shell model holds.

## Decision
1. Every milestone runs end to end. M1 is the language without UI, executed by an interpreter (`kachel run`,
   `kachel test`). M2 is a first bar on niri. Within M1, every ticket goes through all stages from parsing to
   execution; there is no "front end first".
2. The interpreter works on the typed IR. The **Cranelift JIT** becomes the production backend once the semantics and
   the first bar are stable (M3); the interpreter then stays as the oracle for differential tests.
3. **No AOT.** A shell starts once per session; JIT compilation is expected to take well under a second, and hot reload
   and plugins need the JIT anyway.

## Consequences
- Early feedback on the language and the shell model; optimization waits until the semantics are settled.
- Two execution paths from M3 on; differential tests keep them in agreement.

## Amendment (2026-12-19, decided by the user)
The JIT is the only backend of the product from M3 on. The interpreter stays in the repository as the oracle for
differential tests, reachable with `--backend=interp` but not documented as a user feature. It cannot be replaced by the
JIT itself: an oracle has to be an independent, simple implementation, without monomorphization, RC insertion or
reuse, where the typical JIT errors live. See ADR 0035.
