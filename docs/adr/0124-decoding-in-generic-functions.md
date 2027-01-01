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

## Alternatives
- **A function of the compiler for `kachel/settings` alone:** probably needs the same mechanism, hidden, and leaves every other wrapper impossible,
  for example one for the answers of `std/http`.
- **Taking the type from a default value:** an empty array or a `None` does not show the type of its parts.
