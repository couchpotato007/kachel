# 0107: Reading the clock in an action, and the distance of two times

Date: 2026-12-26 · Status: proposed (decided by Claude, for review)

## Context
`kachel/notifications` (#267) holds the expiry of a notification and lets it go on with the time that was left. `std/time`
could not say how much that is: `time.now` is a source for bindings, `Time` has no arithmetic (ADR 0025, point 6), and a
handler that wants the time of an event had to keep a source open, which wakes the shell at every tick.

## Decision
1. **`time.current(): Time`** is the time now, in milliseconds. It is for handlers and `main`; in a binding or a `derived`
   value it is E0510, as `fs.read` is, because the value would go stale there: a binding uses `time.now`. It opens no source and
   no timer. A fake clock gives its virtual time.
2. **`time.between(start: Time, end: Time): Duration`** is `end - start`, negative when `end` is earlier.
   **`time.plus(t: Time, d: Duration): Time`** is the time `d` after `t`. Both are pure and allowed everywhere. An
   overflow panics as that of an int does.
3. **Functions, not operators.** `Time + Duration` would be the first operator of two different types besides the vectors;
   three functions are enough for what the services need.

## Consequences
- `Time` is the clock of the calendar: it jumps when the clock is set. A program that measures a rest limits the result to
  what it can be (`kachel/notifications` never takes more than was left).
