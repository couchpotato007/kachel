# 0097: A reload does again only what an edit changed

Date: 2026-12-25 · Status: proposed (decided by Claude, for review). Closes the open question of ADR 0091. Amends ADR 0053 (reload
time) and 0058 (when memory is given back).

## Context
ADR 0053 wants a reload under 100 ms. `examples/bar` had grown to 986 lines and took 150 to 200 ms. Measured by phase (medians in ms,
release, JIT, headless, a container with two cores):

| | line in `bar.kl` | line in `theme.kl` |
|---|---|---|
| read and parse | 4 | |
| check all packages | 57 | 81 |
| lower | 20 | |
| make and check the shader functions | 18 | |
| monomorphize | 10 | 14 |
| compile (29 instances, 1 instance) | 28 | 29 |
| start, and giving memory back | 26 | |

No phase was the problem alone. Several did the same work many times.

## Decision
1. **The checked packages are kept from one reload to the next** (`kachel_sema::analyze_again`). A package is checked again when
   something its check reads has changed: the path and text of its files, the position of its item ids, or the check of a package it
   imports. Its diagnostics are kept with it. The rule is by package, not by function, so it needs no analysis of dependencies.
2. **A package that reads other files is always checked** (shaders, pictures, fonts): its text does not say whether they changed.
3. **Importers of a changed package are checked again**, also when its exported types stayed the same. To compare exports would save up
   to 15 ms here, but their positions are in the messages of the importers.
4. **A parsed file is kept** when its text and its first node id are the same, and **a shader function** when its WGSL is the same.
5. **The cache is empty until the first reload.** A shell that is never edited pays nothing.
6. **After a reload, memory is given back once**, after the first frame, and not before it as well (ADR 0058): giving it back took part
   of the time the user waits.
7. Work that was done repeatedly is done once, for `kachel check` and the first start as well:
   - The checker copied a whole type at each level of a walk over it. It borrows now.
   - Positions are looked up in a table of lines instead of from the start of the file.
   - The program was copied for each shader function and each compilation. It is copied only when it has functions that run on
     the interpreter (ADR 0050).
   - An instance key was the hash of a debug text, made twice. It is the hash of the function itself, made once
     (`kachel_ir::hash_function`; its patterns name every field, so a new field cannot be forgotten).

## Consequences
Medians of ten reloads each, same machine, before and after:

| | before | after |
|---|---|---|
| a line in `bar.kl` | 162 ms | 66 ms |
| a line in `theme.kl` | 149 ms | 51 ms |
| a new line at the top of `bar.kl` (156 instances) | 200 ms | 100 ms |
| `kachel check examples/bar` | 99 ms | 45 ms |

- The first reload of a run fills the cache and takes 80 to 120 ms.
- The process holds about 2.5 MB more after a reload (VmRSS 27.0 and 29.5 MB).
- A new line at the top of a file moves every position in it, so all its functions are compiled again. That is now the largest part (48 ms).

## Alternatives
- Check single functions again: finer, but the checker infers types over groups of functions, and most of the time was elsewhere.
- Check packages in parallel: the container and small machines have few cores, and the work itself was unnecessary.
- Another memory allocator: a dependency that would hide the copies instead of removing them.
