# 0116: D-Bus: objects on the system bus, later answers, held descriptors

Date: 2026-12-29 · Status: accepted (decided by the user in the M15 grilling session). The points under "Details" are proposed (decided by
Claude, for review). Extends ADR 0102, points 3 and 5.

## Context
The control center of M15 is Kachel code over `kachel/dbus` (ADR 0089, "Amended for M15"). Three things are out of its reach:
- BlueZ asks an *agent* to confirm a pairing. The agent is an object that the shell serves on the **system bus**; `serve` works on the session
  bus only.
- That answer comes from the user, seconds later. A served method has to answer when its handler returns.
- logind delays a suspend for as long as a program holds the **file descriptor** it answered. A received descriptor is dropped today and reaches
  the program as `Fd(0)`.

## Decision
1. **Objects can be served on the system bus**, without owning a name there. A name on the system bus needs a policy of the system, and
   nothing in M15 needs one.
2. **A served method may answer later**, exactly once.
3. **A program can hold a descriptor that a call answered, and release it.** It cannot read, write or send it.
4. All three are general capabilities of `kachel/dbus`, not features for Bluetooth or logind.

## Details (proposed by Claude, for review)
- The functions that exist keep their form and mean the session bus, so no program changes.
- A handler that answers later gets the call and a function to answer with. A second answer is ignored with a warning. A caller that has
  gone gets nothing.
- A hot reload answers the open calls with an error, because their handlers belong to the old program. A change to compiled code (ADR 0110)
  keeps them.
- A held descriptor is an opaque value. It is closed when the program releases it, at a hot reload and at the end of the process. A change
  to compiled code keeps it.
- `--fake dbus` covers the three: a call to an object on the system bus, an answer that comes later, and a descriptor in an answer. The log names
  its release.

## Built (#297)
- The interface is: `serve_on(bus, path, interface, later)`, `set_property_on`, `emit_on`, and the
  type `LaterMethod` whose `handle` gets the call and `answer`. `serve`, `set_property` and `emit` keep their form and mean the
  session bus. The natives take the bus as their first argument (`serve_raw`, `set_property_raw`, `emit_raw`) and two are new:
  `serve_later_raw` and `answer_raw`.
- `answer` counts once; a second answer gives W0023 `a second answer of a call is ignored`, and names neither the member
  nor the path (so no map of answered calls grows). A panic before the answer gives `Failed`.
- Found: the open calls are held per bus by the thread of that bus (`state.rs`, 1000 at most, `LimitsExceeded` over it).
  The caller that has gone gets the answer dropped by the bus, with no warning.
- Found: a reload of the edited source answers every open call with `org.freedesktop.DBus.Error.Failed` in
  `take_fakes`, before the old connection is detached, so the thread does not hold the call again.
- Found: when the connection of the system bus is lost, `BusState::lost` drops the calls given to the generation,
  and their answers are dropped without a warning. The served object stays in the loop, under its old path. The unique name
  changes, and the object is reached again only once a call or a watch makes the connection (`ensure` runs on those commands,
  not on serving). Nothing re-registers the object for the service: the service must do it. The test
  `a_call_on_the_system_bus_after_a_lost_connection_reaches_the_new_bus` ends the system bus, starts it again at its address,
  and checks that the program's next call on it reaches the registrar of the new bus.

## Alternatives
- **`bluetoothctl` and `systemd-inhibit` as processes:** a pairing dialogue over the text of a CLI tool is fragile, and `std/proc` cannot end
  a process, so the delay could not be released.
- **Native packages for BlueZ and logind:** would solve it twice and leave the next service with the same gap.
