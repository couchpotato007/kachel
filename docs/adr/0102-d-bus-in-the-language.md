# 0102: D-Bus in the language, as client and server

Date: 2026-12-26 · Status: accepted (decided by the user in the M13 grilling session). The points under "Details" are proposed (decided by
Claude, for review). Extends ADR 0008 (point 2), which named clients only.

## Context
Notifications, media players and the tray all speak D-Bus, and so do the network, bluetooth and battery services of a later control center.
A notification service and a tray host must also *answer* calls. Finished services in Rust would make every new service a change in Rust.

## Decision
1. **D-Bus is a general capability**, the package `kachel/dbus`: call methods, read properties and signals as sources, own a name, answer
   methods and send signals. The services of M13 are written in Kachel on top of it (ADR 0089 as amended).
2. **Types come from a command.** It turns introspection XML, from a file or from a running bus, into an ordinary `.kl` file that is checked
   in. There is no new kind of import, and `kachel check` does not depend on the running system.
3. **A served method answers directly:** its handler returns `Ok(value)` or `Err(error)`. There is no later reply. It can be added when a
   service needs to wait for the user (polkit).
4. **Values of an open type** (`v`, `a{sv}`) are an ordinary recursive enum, `dbus.Value`, with functions that read a key of a map.
   Decoding into a record is not offered: keys such as `xesam:title` are no field names.
5. **Session bus and system bus** as a client; as a server the session bus only.
6. **A name that is taken is not taken away.** The shell warns, goes on, and takes the name over when it becomes free.

## Details (proposed by Claude, for review)
- The integer types of D-Bus are `int` in Kachel; a value that does not fit on the way out is an error of the call. Object paths and
  signatures are strings that are checked when they are sent.
- An array of bytes stays an opaque value on the native side. Pictures come as raw pixels, and an array of `int` would be many times larger.
- A call is asynchronous like every slow operation (ADR 0008, point 4) and has a time limit. A source follows its service: when the
  service goes, the value is absent, and when it returns, the source reads it again.
- A panic in the handler of a served method answers the caller with an error and leaves the shell running.
- Owned names stay owned across a hot reload.
- `--fake dbus=FILE` gives services, properties and scripted events, and calls that programs make to the shell. What the shell calls,
  answers and sends goes to `--fake-log`. A headless run never connects to the real bus of the user unless it is told to.

## Alternatives
- Rust services for the two servers and a general client: the way back if serving turns out too large.
- The compiler reads the XML at an `import`: a second kind of package, and code that nobody can read.
- A handler that gets a `reply` function: an answer can be forgotten, and the caller then waits for its time limit.
