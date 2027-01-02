# 0021: std/re and the Regex type

Date: 2026-12-19 · Status: accepted (proposed by Claude, accepted by the user 2026-12-19)

## Context
M2 ticket #23 adds regular expressions for user services (SPEC 8): compile a pattern, test, find, find all, captures
by index and by name, replace and split. The dialect and the function list are fixed by the work order for the ticket.

## Decision
1. **Dialect.** The syntax of the Rust `regex` crate (version 1, a workspace dependency): Unicode classes, `(?P<name>...)`
   groups, `(?:...)`, `\d`, `\w`, `\s`. No backreferences and no lookaround; the crate rejects them with a message.
   A pattern larger than 1 MiB of compiled program is an `Err` (`RegexBuilder::size_limit`), not a panic.
2. **The type.** `Regex` is a built-in type name, like `Color`: it is written in annotations without an import. An opaque
   value with no constraint: `eq`, `ord`, `hash`, `num` and `serde` all fail (`E0310`). `show` gives `re("<pattern>")`,
   with the pattern escaped the way a string is shown.
3. **Functions** (`import "std/re"`, `re.f(...)`; the signatures are in `docs/LANGUAGE.md`):
   - `compile(pattern)` is `Result[Regex, string]`. The `Err` is the parser's message with its lines joined by a
     space, so it is one line. Compilation happens per call; there is no cache.
   - `is_match`, `find` (the text of the first match), `find_all` (the texts of all non-overlapping matches, empty
     matches included).
   - `captures`: `None` if nothing matches; otherwise an array whose index 0 is the whole match. A group that did not
     take part is `None`.
   - `named`: `None` if nothing matches; otherwise a `Map[string, string]` of the named groups that took part, in
     pattern order. A group without a name is not in the map.
   - `replace` replaces every match; `$1` and `${name}` in the replacement expand as in the crate. In a Kachel string
     these are written `$\{name}`.
   - `split` returns the parts between the matches, empty parts included, like `str.split`.
4. **Indexes.** No byte offsets in M2: a string counts Unicode scalar values everywhere else, and a regex result is text.

## Consequences
- No new diagnostic code: an invalid pattern is a value (`Err`), and the size limit is an `Err` as well.
- The E0310 note for `serde` names regexes among the values JSON cannot hold.
- A user type named `Regex` is shadowed by the built-in, as `Color` already is.
- Regexes cannot be map keys or compared; a program that needs equality compares the pattern strings it compiled from.
