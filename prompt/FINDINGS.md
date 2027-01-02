# Findings

What Kachel lacked, or made hard, while `prompt` was written from its documentation alone (ADR 0123). One entry per finding, in the order
they were met; a number is never used again. An entry that is met once more gets a line "Again:" with the place, not a second entry.

- **Kind:** `bug` (it does not do what its documentation says), `missing`, `awkward` (it works, but is hard to write or to read), `docs` (a gap,
  an error, or a text that was misunderstood), `tooling`.
- **Weight:** `blocker` (a user story cannot be met even with a detour, or Kachel itself breaks a budget), `high`, `medium`, `low`.

The form of an entry:

    ## 1. A short sentence that says what was wrong
    Kind: missing · Weight: high · Ticket: #360 · Issue: none

    What was wanted, what happened, and which page of the documentation was read.

        -- as it is
        ...
        -- as it should be
        ...

A `bug` or a `blocker` also has an issue, which the main session opens. A finding that lies with the writer and not with Kachel says so.
