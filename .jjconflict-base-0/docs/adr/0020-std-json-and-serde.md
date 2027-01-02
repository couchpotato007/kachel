# 0020: std/json and the serde constraint

Date: 2026-12-19 · Status: accepted (proposed by Claude, accepted by the user 2026-12-19)

## Context
M2 ticket #22 adds the `serde` constraint (SPEC 6.5) and `std/json` (SPEC 8): `json.encode(v)` and
`json.decode(s)`, where decoding builds a value of the type the call expects. SPEC asks for the mapping of enums and
records to JSON to be decided here.

## Decision
1. **The constraint.** `serde` holds for `int`, `float`, `bool`, `string`, `()`, `Length`, `Duration`, `Color`, tuples,
   records, arrays, maps with string keys, and enums (the prelude's `Option` and `Result` too), whenever all their parts
   hold. It does not hold for functions, for ranges, or for a map with another key type. A violation is the ordinary
   E0310 with "serde" in the message. Users write it in `where` clauses like the other constraints.
2. **Encoding.** `json.encode(v: a): string where serde a` works from the value alone. It prints compact JSON.
3. **Decoding.** `json.decode(s: string): Result[a, string] where serde a` is type-directed. The checker records the
   type each call expects, and the call is lowered to a decoding with that type. A type that still has a variable
   after inference of the enclosing function is E0323, unless the variable is one of the enclosing function's own type
   variables (amended by ADR 0124). `json.decode` used other than as a callee is E0324.
4. **Mapping.**
   - `int` and `float` are JSON numbers. Decoding an `int` needs an integral number in the range of `i64`; a `float`
     takes any number. A non-finite `float` encodes as `null`; decoding `null` as `float` fails.
   - `bool` and `string` are themselves; `()` is `null`.
   - `Length` is a number (pixels), `Duration` an integer (milliseconds), `Color` a string `#rrggbbaa` in lower case.
     Decoding also takes `#rrggbb` (alpha `ff`).
   - Tuples and arrays are JSON arrays; a tuple decodes only with its exact length.
   - `Map[string, a]` is an object in insertion order.
   - A record is an object with its keys in label order (the order the checker prints fields). Unknown keys are
     ignored on decode.
   - `Option[a]` is its own shape: `None` is `null`, `Some(x)` is `x`. In a record field, `None` is left out when
     encoding, and a missing key or `null` decodes to `None`. A `Some(None)` field is not a round trip: it encodes as
     `null` and decodes as `None`.
   - Any other enum, `Result` included, is externally tagged: a variant without payload is its name as a string; with
     one payload `{"Name": v}`; with several `{"Name": [v1, v2]}`.
5. **Decode errors.** `Err` carries the path of the first mismatch, `$` for the root, `.field` and `[index]` for the
   parts: `$.workspaces[2].id: expected int, got string`. The `got` part names the JSON kind (`null`, `bool`,
   `number 1.5`, `string`, `array`, `object`). Invalid JSON text gives `$: invalid JSON at line L column C: <reason>`.
   A missing field that is not an `Option` gives `<path>: missing field <name>`.
6. **Implementation.** `serde_json` parses and prints; the `preserve_order` feature keeps object keys in document
   order, which a `Map` needs. The enum shapes of the decoded type are a finite table: a recursive enum refers to its
   own entry by index.

## Consequences
- Codes: E0323 the type decoded by `json.decode` must be known, E0324 `json.decode` must be called.
- The parser accepts `serde` in `where` clauses; the E0101 message lists it.
- Generic wrappers around `json.decode` (a function that decodes into its own type variable) were refused here (E0323).
  Amended by ADR 0124 (#339): such a wrapper is possible, and the type is passed along from the call that knows it.
- A `Map` key of type `string` inside an otherwise unknown type is decided when the call is checked, so a variable key
  becomes `string` at that point.
