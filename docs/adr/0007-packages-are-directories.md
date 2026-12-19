# 0007: Packages are directories, three levels of visibility

Date: 2026-12-19 · Status: accepted (decided by the user)

## Context
The first spec made each file a module. Odin makes a directory a package whose files share one namespace and marks
items as file-private with `@(private="file")`.

## Decision
1. A package is a directory; its files share one namespace, and items may refer to each other across files in any
   order.
2. Visibility: `pub` (exported), no modifier (package), `local` (file; Lua's keyword with this meaning).
3. `import "path" [as name]`, always qualified access, no wildcard imports. `std/...` is the standard library,
   `kachel/...` the built-in services, other paths are relative to the project root.
4. Import cycles between packages are an error.

## Consequences
- Splitting a package into files needs no imports. Inference runs per package, by strongly connected components.
- No cycles keeps incremental checking and hot reload simple.
