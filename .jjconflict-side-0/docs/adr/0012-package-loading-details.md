# 0012: Details of package loading, checking and intrinsics

Date: 2026-12-19 · Status: accepted (proposed by Claude, accepted by the user 2026-12-19)

## Context
ADR 0007 fixes packages as directories with three visibility levels and qualified imports. Implementing it (M1
ticket #6) left several questions open. These are the answers the implementation takes.

## Decision
1. **A syntax error stops its package.** A package with a syntax error is not type-checked, and neither is a
   package that imports it (uses of its names stay silent). Its syntax errors are reported. Including the items
   of a file with errors would produce cascades of `E0201`.
2. **Import cycles.** The depth-first walk stops at the import that closes a cycle; that import is unresolved. `E0205`
   has the closing import as its primary span and labels the other imports of the cycle.
3. **Qualified access is `E0211` for non-packages.** `E0211` is not in the ticket's list. It covers an import name used
   as a value, and `.` on something that is not an imported package (a local, an item, or another expression).
4. **Import names against items.** An import name conflicts (`E0202`) only with the items the importing file can see:
   package items, and `local` items of the same file. A `local` item of another file does not conflict.
5. **Name lookup order in a file:** local variables, then the file's imports, then the package's items, then built-ins.
   A local variable therefore shadows an import. An import wins over an item of the same name only when that item is
   not visible in the file (otherwise the clash is `E0202`).
6. **Exported non-value lets stay monomorphic.** A top-level `let` that is not a syntactic value is not generalised
   (value restriction), and it is not generalised on export either. Its free variables are shared: an importing
   package instantiates them once per item, so all its uses agree on one type. For example `pub let f = id(id)`
   in package `p` gives `p.f(1)` and `p.f("s")` in an importer the error `E0301`.
7. **Node ids are package-wide.** The files of a package take consecutive id ranges, so one model per package
   serves all files.
8. **Labels in other files.** `Label` has an optional `file`, set only when the label is in another file than the
   diagnostic. Existing outputs do not change.
9. **Intrinsics.** (Superseded in part: the intrinsic table of ADR 0017 and, from M3, the native calling convention
   of ADR 0036 replace the float-only shape below.) A standard package declares an intrinsic by a table entry in `kachel-std`: name, type annotation and
   a Rust function. The type is parsed with the annotation parser and the item is `pub`. Its parameter count and types
   come from that signature. The only Rust shape for now takes any number of `float` arguments and returns a `float`
   (`fn(float, ...) -> float`); lowering panics on any other signature, since that is a bug in the table.
   `std/math` has `sqrt` and `pow` as examples.
10. **Stack frames.** The root package's functions have plain names; others have `import/path.name`, as in
    `geo/shapes.area` or `std/math.sqrt`.
11. **Standard packages are closed.** A standard package may import only `std/...` paths, which are always embedded
    (never looked up relative to the working directory); any other import is an internal error and panics. A name that
    a standard package declares both as an intrinsic and as a Kachel item also panics at load time: it is a bug in the
    standard library, not a user error.

## Consequences
- The checker works per package over all its files, with one set of diagnostics; an importing package sees the
  exported schemes of the `pub` items only.
- A package that fails to parse blocks its dependents from being checked. Users see the syntax error first.
