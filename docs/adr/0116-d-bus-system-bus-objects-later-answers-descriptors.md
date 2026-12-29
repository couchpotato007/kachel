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

## Alternatives
- **`bluetoothctl` and `systemd-inhibit` as processes:** a pairing dialogue over the text of a CLI tool is fragile, and `std/proc` cannot end
  a process, so the delay could not be released.
- **Native packages for BlueZ and logind:** would solve it twice and leave the next service with the same gap.
