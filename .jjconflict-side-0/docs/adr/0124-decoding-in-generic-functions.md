# 0124: `json.decode` in a generic function

Date: 2027-01-01 · Status: accepted (decided by the user in the M17 grilling session). The points under "Details" are proposed (decided by
Claude, for review). Amends ADR 0020 ("Consequences", third point).

## Context
`json.decode` builds the type that its call expects, and the checker writes that type down at the call. In a function that decodes into its own type
variable nothing is known there, so ADR 0020 refused it (E0323) and left the way open. `kachel/settings` (ADR 0121, point 6) needs exactly that: a
package that reads a record which only the program knows. Package state does not help, since it is never polymorphic (ADR 0090).

## Decision
**A generic function with `where serde a` may decode into `a`.** The type is passed along unseen from the call that knows it. The syntax does not
change, and a program that was valid stays valid. E0323 stays for a type that is fixed nowhere.

## Details (proposed by Claude, for review)
- It holds through several generic functions, across packages, for a function used as a value where its type is known, and on both execution backends.
- A package keeps the text of a file in its state and decodes it where it is read; its state stays monomorphic.
- How the type is passed in the interpreter is decided in the ticket. The compiled code has one version per type already.
- **How the type is passed (#339).** Nothing new is passed. An interpreter frame already has the substitution of its
  function's variables, and the expression's own `Result` type gives the decoded type in that frame. The IR keeps
  `JsonDecode { schema: None }` for such a call; the interpreter builds the schema of the frame's type once per type
  (`json::schema_of`, cached in the machine), and mono gives each instance its schema, so the JIT never sees `None`.
- **The check (#339).** For each top-level item f, D(f) is the set of the variables of f's own scheme that its body decodes
  into, directly or through a use of an item g: a use adds the variables of g's D that its instance makes of f's
  variables. D is a fixpoint over the package (recursive items included), and it is stored in the scheme, so it holds
  across packages. A variable that a decode or a use brings in and that is no variable of the item's scheme is E0323,
  at the call or at the use.
- **Schemas agree (#339).** `json::schema_of` gives the schema that sema's `json_shape` gives a call of the same type
  (an enum is entered once per instance of its arguments; `Option` is its own shape). `json_tests` compares both.
- **Messages (#339).** E0323 says what to do: annotate the place where the value is used, or give the function a type
  variable in its result with `where serde a`. The syntax, `kachel query` and the editor do not change.

## Alternatives
- **A function of the compiler for `kachel/settings` alone:** probably needs the same mechanism, hidden, and leaves every other wrapper impossible,
  for example one for the answers of `std/http`.
- **Taking the type from a default value:** an empty array or a `None` does not show the type of its parts.

## Built (#339)
The decision is built as written above (branch `m17-339`). The golden `run/json_generic` (a package `store` with a wrapper
around `json.decode`, a wrapper that calls it through another generic function, a generic function used as a value with its
type known from the annotation, a record with an option and an enum, two types in one program, the message with the path of
a wrong field) runs on both backends; `check/json_types` has the new forms of E0323 (a use that fixes nothing, a variable
that is in no type of the function, a top-level value); the unit tests of `crates/kachel-ir/src/json_tests.rs` compare
`schema_of` with the checker's schemas, also for a recursive generic enum, and give each instance its schema; the hot reload
test `a_generic_decode_follows_the_type_of_its_call_after_an_edit` changes the type of the call on a reload. The guide, LANGUAGE
and SPEC say how it is now; ADR 0020 is amended.
Not done: the interpreter builds the schema again in a compiled call that runs a dynamic component (its machine is new per
call), which costs one schema per call of such a function; nothing measured.
