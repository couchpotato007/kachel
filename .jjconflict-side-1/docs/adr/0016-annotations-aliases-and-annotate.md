# 0016: Annotations, rigid type variables, aliases and `kachel annotate`

Date: 2026-12-19 · Status: accepted (proposed by Claude, accepted by the user 2026-12-19)

## Context
M1 ticket #10 makes annotations complete (SPEC 4, 6.2), adds structural type aliases and writes inferred
signatures back with `kachel annotate` (SPEC 11.1). The open questions were what a lower-case type variable in an
annotation means, how a partly annotated function is inferred, and how an alias keeps its name in messages.

## Decision
1. **Syntax.** Every type of SPEC 4 is accepted in annotations: row variables `{x: T | r}` and `where` clauses after the
   return type (`fn f(a: a): a where ord a`). The constraints are `num`, `eq`, `ord`, `hash` and `show`; `show` holds
   for every type and is accepted but not recorded. `serde` is not supported yet (E0101).
2. **Rigid variables.** A lower-case name in an annotation is a variable of its top-level item. It is created at its
   first occurrence and shared by the whole item, including the annotations of its body. Inside the item it is rigid:
   it is never bound to a type. A rigid variable that the body needs as a concrete type or as another rigid variable
   is `E0318`. A rigid variable needs each constraint its `where` clause declares; a missing one is `E0319`, with a fix
   that adds or extends the clause. The item is generalised over its rigid variables.
3. **Fully annotated functions** (every parameter and the return type) get their declared scheme before inference.
   Every use, also inside their component, instantiates it, so polymorphic recursion works through annotations. Other
   items are inferred as before, with their annotations as checks.
4. **Aliases.** `[vis] type Name[params] = type` is structural: the alias is expanded when it is resolved. Its body is
   resolved once, with its parameters as variables that are substituted at each use. The checker keeps a tag
   (`Ty::Alias`) on types written with an alias. The tag is transparent to unification and is removed for the IR and
   the model; messages print the alias name. An alias that refers to itself is `E0216` (one label per alias of the
   cycle). An unknown name in an alias body is `E0215`. Aliases follow the visibility and qualification of other
   items (`pkg.Point`), with `E0208` for a non-pub alias.
5. **Enum names in annotations.** An enum of an imported package is written `pkg.Name` in `kachel annotate` output,
   as the file imports it.
6. **`kachel annotate PATH [--pub] [--dry-run] [--json]`.** It analyses like `check`; with errors it prints them and
   changes nothing (exit 1). It inserts `: T` after each unannotated parameter, `: T` after the parameter list for an
   unannotated return type (`: ()` for unit), and the `where` clause after the signature. Existing annotations are not
   touched. Type variables are `a`, `b`, ...; row variables `r`, `r2`, ...; names that the item's annotations use are
   skipped. Rigid variables keep their annotation names. `--dry-run --json` prints the edits; a file is written only
   without `--dry-run`. The owned packages are those inside a path argument.
7. **Labels.** A mismatch with an annotation keeps the label "expected because of this annotation"; it points at the
   annotation itself (a parameter's type, a return type or a `let`'s type).

## Consequences
- A lower-case variable in a local `let` annotation is rigid for the whole top-level item. `let f: fn(a) -> a = ...`
  followed by two uses at different types is an error, and so is one use at a particular type. Annotate the function
  instead. This follows from rule 2; a local annotation that generalises its own variables would be a change to it.
- `where` names a variable that the signature does not use: the constraint is accepted and has no effect.
- A `local` alias is not restricted to its file (the same as enums today).
- Round trip: `kachel annotate` followed by `kachel check` gives the same diagnostics, and a second `--dry-run`
  reports no function. An enum of a package that the file does not import is written without a qualifier, so
  the result does not check; `annotate` does not add imports.
