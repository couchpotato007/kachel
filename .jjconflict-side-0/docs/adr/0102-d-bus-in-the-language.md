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
   service needs to wait for the user (polkit). (Added in M15: ADR 0116.)
4. **Values of an open type** (`v`, `a{sv}`) are an ordinary recursive enum, `dbus.Value`, with functions that read a key of a map.
   Decoding into a record is not offered: keys such as `xesam:title` are no field names.
5. **Session bus and system bus** as a client; as a server the session bus only. (M15 serves objects on the system bus too: ADR 0116.)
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

## Built (#262)
- **The library** is zbus 6.9.0 with default features off and `default-rt` (its own runtime, `zruntime`; no tokio). The flake's
  rustc builds it (`rust-version` 1.89). It adds 17 crates to `Cargo.lock`. The body is written from `Value` by serde, with the
  `v` wrapper of a variant as zbus writes it, and read back through `Structure`: every D-Bus type goes through `check_call` and
  `answer_check` on the way in and out.
- **The real bus** (point 7) is one thread per bus, which starts and connects at the first call to it: the session bus from
  `DBUS_SESSION_BUS_ADDRESS` (else `$XDG_RUNTIME_DIR/bus`), the system bus from `DBUS_SYSTEM_BUS_ADDRESS` (else its socket). It sends
  the calls in the order the program made them and waits for all answers together, so "set A, set B" arrives as written and a silent
  service holds no thread. The connection is kept for the process and taken out when a call finds it lost. The call numbers are the
  process's, so a reply of an earlier generation finds no call of a later one.
- **A run connects by itself** at its first call unless it is headless, writes a snapshot or has any fake; the others connect with
  `--real dbus`. A call that cannot connect is `Disconnected` with the address it tried.
- **An incoming `UInt64` above the largest `int`** is the largest `int`: `int` is 64 bits signed, and the saturation is documented
  in the guide `dbus`.
- **Cost, measured on the release binary (stripped):** m13-d-bus 33.52 MiB, this build 34.92 MiB, +1.40 MiB. A run's VmRSS is about
  6.9 MB before its first call and 8.9 MB after it, +2.0 MB (three runs); a run that never calls stays at 6.2 MB.
- **Tests:** `crates/kachel-cli/tests/dbus.rs` runs a private `dbus-daemon` with a service of the test, and the golden cases never
  reach a bus (both addresses are a path that does not exist in every test process).

## Built (#263)
- **Properties, names and signals** are `property`, `names` and `on_signal` of `kachel/dbus`: sources and a handler, with the
  types of the guide `dbus`. A watch is kept by `dbus/watch.rs`: a source's cell or a handler, and the last value it sent, so
  that an equal value is no change. A value that is not well formed is none (a signal is dropped).
- **The protocol of the real bus is a state machine without I/O** (`dbus/follow.rs`): it counts the matches by their rule
  text (a match is sent at its first watch and removed at its last), asks the owner of a name (`GetNameOwner`) and reads a
  property at the owner's unique name (`Get`), never at a name that is not on the bus; it lists the names (`ListNames`). Each
  request has a number and each owner a generation, so an answer that is no longer wanted finds nothing. A signal that comes
  before its service's owner is known waits for it. `dbus/real.rs` only does the I/O: one thread per bus, which takes its
  commands in order and polls the open requests and the messages in one loop.
- **Matches and values of the real bus:** `PropertiesChanged` and `NameOwnerChanged` are matched by rule. A change with a value
  is the value; an invalidated name is read again; a read in flight is dropped by a newer change, an owner change or a lost
  connection. A service that goes gives `None` (and its name's change of owner, `NameOwnerChanged`, is the news); its return
  is read again. A property whose service does not announce its changes keeps the value it was read with.
- **Lost connections:** a lost connection gives `None` to every property and empty names, and it stays lost until the next call
  or watch makes a new connection (no timer); then every open watch makes its matches and reads again. An error answer to a
  match (`AddMatch`, `RemoveMatch`) is not a lost connection. Dropping the backend ends the watches of its generation.
- **The backend says the value a watch knows at once** (`Backend::watch`): none for a property, no names. Its later updates
  come through the loop (`News::Update`, `Action::DbusUpdate`). A source that is released ends its match (`Backend::unwatch`).
- **The fake** has `running`, the properties of interfaces, and `events` on the loop's clock (signal, set, start, stop). Its
  state and its waiting events are carried over a hot reload as those of the fake niri are. It counts the users of each match
  and logs `DbusWatch` and `DbusUnwatch` at the first and the last one; the real bus has the same matches (checked with the
  daemon's `Debug.Stats.GetAllMatchRules`).
- **Warnings:** a name that is not valid, or no bus, gives W0021 (`explain` in the registry); the no-bus warning and the
  warning of a bus that cannot be reached (with the error of its connection and its address) are once per bus of a run.
- **Output:** a run without components buffers its output, and hands it on before it waits for an event (`Evaluator::flush_output`
  at the wait), so that a program that keeps a source open shows its lines while it runs.
- **Tests:** `tests/dbus.rs` covers the real bus on a private daemon: values and changes, a service that goes and returns, names,
  signals by sender, path and name, a bus that ends, a bus that cannot be reached, a service that is not started by a read, a
  released source's match, a reload's matches, and a failed read. The fake has its cases in `tests/golden`.

## Built (#264)
- **The command** is `kachel dbus FILE.xml [--interface NAME] [--out FILE.kl]` and `kachel dbus --service NAME --path PATH [--system]`
  (the guide `dbus`). The XML is read by `roxmltree` with DTDs allowed and nothing fetched; an entity bomb is refused (E0044).
  The root is `node`, or a single `interface`, as some projects publish it.
  Only this command connects to a bus, with its own connection and a limit of 10 s (`kachel_ir::introspect`); a service that is
  not there, has no description or does not answer is E0045 with the D-Bus error.
- **The package** is written by `crates/kachel-cli/src/dbus_gen.rs` as a pure function of the interface: the same XML gives the same bytes, and a
  checked-in package is compared with the generator by a test. The helpers it needs from the library are `dbus.as_list` and
  `dbus.as_fields`; the rest is private to the file. A type with a value of its own (`v`, `h`, a dict, a type deeper than 8) is
  `dbus.Value`.
- **Names.** A keyword, a built-in of the prelude or a name the file already has takes a suffix, and the private helpers take
  `_helper` (and a number from 2) when a public name has their name; the public names are taken first, in the order methods,
  properties and their setters, signals.
- **Decided by Claude, for review:** a method with several out-arguments returns a tuple; a signal's handler gets its arguments as
  one tuple when there are several; a method or setter answer is read by one private `read_out_SIG` per distinct out-list (not per
  distinct type); the generic helpers `answer`, `property_read` and `signal_args` are private to each file.
- **Tests:** `tests/golden/dbus/` (the generated text of a made-up interface with every type and name problem, and the errors),
  `tests/golden/run/dbus_generated/` (MPRIS for the player and the root, notifications, StatusNotifierItem and dbusmenu, written by
  hand; names and types were compared with the published descriptions on 2026-12-26, and packages made from those pass `check`; their packages are checked in and run against a fake), `tests/dbus_generated.rs` (the checked-in
  packages are what the generator makes, check and format clean), and `tests/dbus.rs` (`--service` on the private bus).

- **Known limit:** items of the tray announce a change with signals of their own (`NewIcon`, `NewTitle`), not with `PropertiesChanged`,
  so the source of such a property keeps the value that was read. The tray (#271) has to read again on those signals.

## Built (#265)
- **Serving is built**: `dbus.own`, `dbus.serve` and the `dbus.owns` source, and `kachel dbus --serve`, which makes
  the serving side of a package (the guide `dbus`, "Serving"). The way back below was not needed: the two servers are in
  the language.
- **Served properties cannot be written from outside**: a `Set` by another program is `PropertyReadOnly`. The program
  sets a value with `set_property`; an equal value changes nothing, and a new one is kept and sent as
  `PropertiesChanged`.
- **One more native source**, `owns`: the state of the shell's names at once, then its changes (`Watch::Owns`).
- **Replies and signals go out in the order they were made**, through the ordered queue of each bus (`dbus/real.rs`);
  name requests and releases have an order of their own.
- **Cost**: the size of the release binary with serving is measured in #275, not here.

## Alternatives
- Rust services for the two servers and a general client: the way back if serving turns out too large (not taken).
- The compiler reads the XML at an `import`: a second kind of package, and code that nobody can read.
- A handler that gets a `reply` function: an answer can be forgotten, and the caller then waits for its time limit.

## Checked in #275 (proposed by Claude, for review)
- The limit of open calls (A1): at most 1000 method calls of a bus may be open, held or given and not answered. One more is answered
  at once with `org.freedesktop.DBus.Error.LimitsExceeded` when it wants a reply, else it is dropped. An answer frees its place.
- The fake lists only the names of its file, on purpose.

## Measured in #275 (the end of M12 against M13)
Release binaries of `4a16adb1` (M12) and `41a074d7` (M13, before the fixes of the review), in turn on the same 2-core container; the
bar on a headless sway with lavapipe, JIT, `--no-reload`, VmRSS after 5 s (three runs each); the reloads headless (two series of
10 per kind of edit, the median of each series).

| | M12 | M13 with the bar of M12 | M13 with its own bar |
|---|---|---|---|
| Binary, stripped | 35 078 456 B | 40 723 624 B | the same |
| Bar at rest, VmRSS (median of 3) | 103.9 MB | 104.2 MB | 139.8 MB; 141.3 MB with fake players |
| CPU at rest | 0 to 0.1 % | 0 to 0.2 % | 0 to 0.4 % |
| Reload, a line in `bar.kl` | 75 / 76 ms | not measured | 158 / 156 ms |
| Reload, a line in `theme.kl` | 80 / 81 ms | not measured | 164 / 163 ms |
| Reload, a new line at the top of `bar.kl` | 126 / 127 ms | not measured | 204 / 206 ms |

- **The runtime costs nothing at rest; the bar does.** With the bar of M12 both binaries use the same memory. The bar of M13 is 5126 lines
  instead of 3726, and it loads about 2700 lines of new packages (`notifications`, `tray`, `media`, `icons`, `dbus`). It needs about
  36 MB more. The interpreter shows the same (headless, one run: 50.6 MB to 89.2 MB), so it is not the machine code. The peak of
  `kachel check` grows too (33 MB to 60 MB). Which data the memory holds was not looked at.
- **The goal of ADR 0035, a reload of one changed file in under 100 ms, is missed** by the bar of M13 in this container. The extra time
  is about 80 ms for each kind of edit, so it does not depend on how much is compiled anew (29, 1 and 259 instances).
- With a player that plays, and the card closed, the bar takes no CPU at rest (one run, each second of 24). The 0.8 to 2.0 % that
  the series with fake players shows are the fades of its events, which fall into the measured time.
