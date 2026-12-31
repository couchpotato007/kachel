# 0121: The system services are built in, and reach every setting

Date: 2026-12-31 · Status: accepted (decided by the user in the M16 grilling session). The points under "Details" are proposed (decided by
Claude, for review). Amends ADR 0089 ("Amended for M15") and extends ADR 0113, point 2.

## Context
In M15 NetworkManager, BlueZ, UPower and the power profiles became packages of `examples/bar`, with the rule that a package moves into Kachel
when a second shell would have to copy it. The validation shell (ADR 0123) is that second shell. The packages also cover daily use only: a
fixed address, an enterprise network or a second adapter still needs another program.

## Decision
1. **`kachel/network`, `kachel/bluetooth` and `kachel/power` are built in**, written in Kachel over `kachel/dbus`. Rust is added only where
   Kachel cannot reach. `examples/bar` uses them, and its own packages go.
2. **Their interfaces are designed anew**, not moved as they are.
3. **The measure is that no other settings program is needed** for networks, Bluetooth, power and sound (`nm-connection-editor`, `blueman`,
   `pavucontrol`). These choices are the *system settings* (GLOSSARY).
4. **`kachel/audio` gains cards, profiles and ports.** The codec of a Bluetooth headset is a profile of its card.
5. **What the system manages is not worked around.** A value that a service refuses to change or that the configuration of the system fixes
   (NixOS) is shown as read-only, with the reason.
6. **`kachel/settings` is built in (M17):** the file of a program's own settings, that is reading, checking, watching, writing, and the last good
   values of a broken file. Fields and windows stay program code. This takes back a part of "No settings system" of ADR 0089.
7. **M17 adds** `kachel/system`, `kachel/nightlight`, `kachel/polkit`, `std/http`, external monitors in `kachel/brightness`, and time zone,
   language and keyboard layout.

Not included: printers, user accounts, firmware updates, mobile broadband, file transfer over Bluetooth, iwd and systemd-networkd without
NetworkManager.

## Details (proposed by Claude, for review)
- Every list names all adapters. An action takes the adapter or the device by its identity; a short form acts on the first one.
- A package does nothing until the program starts it, and it is silent on a machine without its service.
- What is a matter of taste stays program code: the battery warnings and their levels, tiles and pages.
- Flight mode is program code over `kachel/network` and `kachel/bluetooth`, since it only switches both and remembers what was on.
- The charge limit is the one of UPower: on or off, with the limits the hardware reports. A machine without it shows none.
- logind reads its handling of the lid and the power key from a file. A program that wants its own holds logind's block for that key
  (ADR 0116) and acts itself. When the shell ends, the block ends and logind's own rule holds again.

## Alternatives
- **In Rust:** faster to start and hidden from the reader. Nothing in these services needs it, and a user could no longer read and copy them.
- **Leaving them in the example:** each shell copies about 2700 lines and fixes the same faults again.
