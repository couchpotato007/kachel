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

### The pattern of a service (#317)
`kachel/power`, `kachel/bluetooth` and `kachel/network` look the same from outside:
- `start()` is called once in `main`; a second call does nothing. Before it the package reads and sends nothing.
- `available(): bool` tells whether the service is on the bus. Without it every list is empty, every value is `None` or `false`, and nothing is
  printed.
- What the service knows is a function without side effects, which a binding follows (`battery()`, `devices()`). An item of a list has its identity as
  a field, and an action takes that identity.
- An action has its callback last, `fn(Result[(), Problem]) -> ()`, and runs it exactly once, also when the service is not there or goes.
- `Problem` is `{kind: Kind, text: string}`. `Kind` is an enum of the package, for the program to match; `text` is one line, fit to show. Every package has
  `Missing` (no such service), `NotAllowed` (the system or its permissions refuse), `TimedOut` and `Refused` (any other answer), and adds its own.
- `kachel/dbus` sorts an error once for all of them: `dbus.failure(error)` gives the enum `Failure` with these four.
- What ends later than its action, such as a connection that fails after it was accepted, is a field or a source of the package, not a second call
  of the callback.
- A question to the user (secret, code) is a source that is `Some` while it is open, with functions to answer and to refuse it.
- Words, warnings, formats of a time and thresholds are program code.

`kachel/power` after #317: `battery()`, `on_battery()`, `profiles()`, `profile()`, `set_profile(name, callback)`, the enum `Step` (`Suspend`, `Hibernate`, `Restart`,
`PowerOff`) with `can(step)` and `run(step, callback)`. Logging out ends niri and not the machine, so it stays in the program.

## Built (#317)
- `can` is kept in the package: logind is asked at `start` and each time it appears on the bus; while it is gone, `can` is false.
- `set_profile` without the profiles service is `Missing` and sends nothing, since no profile is known then.
- `examples/bar`: the warnings of the battery are its package `warnings`, logging out is in `session`. Hibernate acts at once, as Suspend does; with it the
  session buttons take two rows.
- Measured before and after (release builds side by side, `examples/bar` of each, medians with ranges):

| | before | after |
|---|---|---|
| first frame, nested niri, 10 runs, ms | 790 (757 to 955) | 796 (760 to 1710) |
| reload of a bar line to the first frame, headless, 10 reloads, ms | 197 (186 to 226) | 211 (204 to 228) |
| reload of a bar line to the compiled code, ms | 366 (348 to 410) | 396 (375 to 427) |
| VmRSS at rest, 3 runs, MB | 141 (140 to 144) | 143 (143 to 145) |
| RssAnon at rest, MB | 97 (96 to 97) | 98 (96 to 98) |

## Built (#318)
- **`start` runs again after a hot reload.** The state of a package is kept and its handlers are not (ADR 0090, point 4), so a guard such as `if not started` leaves a
  reloaded program without signals. `start` therefore sets every handler and reads again on each call, and ends what a page had asked for. That holds for every service. A
  program that watches something while a page is open starts that watch in `main` when the page is open already: `shell.on_change` tells only later changes.
- `batteries()` are the power supplies of type battery that are present and have a percentage; `peripherals()` are the other devices with a battery. A value that UPower
  does not know (0, or a threshold of 0 or above 100) is None.
- The charge limit is UPower's `EnableChargeThreshold`: on or off. The thresholds themselves are the system's.
- logind has no signal for the list of its inhibitors, so `blockers()` is asked every 5 s, and only while `watch_blockers(true)` is on. It is empty while logind is gone.
- `kachel call` answers at once and logind does not, so the bar shows the blockers on its power page and not as a call.

## Built (#319)
- **`take` is a wish that outlives logind.** `take(what)` asks logind for `Inhibit("handle-lid-switch" | "handle-power-key", "Kachel", why, "block")` (`man logind.conf`: a block on these makes logind do
  nothing for the switch; `org.freedesktop.login1.policy` gives an active local user `allow_active` "yes" for both, and `allow_any` "no", so a normal user may take them) and holds the
  descriptor with `dbus.hold`. A wanted switch stays wanted: when logind goes the descriptor is released and forgotten, `take_problem` says `Missing`, and when logind comes back
  each wanted switch is asked again, once. An answer that comes after `give_back`, or after a later take, is not held (a generation of the take).
- **`start` forgets the blocks of the old run** (wanted, descriptor, problem), and it releases nothing: a reload closes the descriptors of the old program (ADR 0116, "a hot reload
  of the edited source closes the held descriptors"; `examples/bar/sleep/sleep.kl` says the same of its delay), and the new `main` takes them anew.
- **`lid_closed()` reads `dbus.property`**, a source that follows logind. On a real bus its first value comes after `start`, so a program that acts on a closing remembers the last value and acts only
  on the change from `Some(false)` to `Some(true)`: None to `Some(true)` is the start or logind's return. `shell.on_change` does not tell the value it starts with.
- **niri takes the power key itself** (`src/main.rs` and `src/input/mod.rs` of niri, its own block on `handle-power-key` at its start, before the binds). Only with
  `input { disable-power-key-handling }` the key reaches a bind, such as `XF86PowerOff allow-when-locked=true { spawn "kachel" "call" "power" "key"; }`; without the block
  logind would power off, so the shell takes the block when it wants the key. The guide (`docs/guides/power.md`) has the lines.
- The bar's settings `lid` and `power_key` (`"system"`, `"nothing"`, `"lock"`, `"suspend"`): `system` gives the switch back, the other words take it. A closed lid acts once
  per closing, and only while the block is held; the start and logind's return are not a closing.

## Built (#320)
- **The agent is registered only while a pairing runs.** `pair` serves the agent object `/org/kachel/bluetooth/agent` and calls `RegisterAgent` (`DisplayYesNo`); the pairing's end
  calls `UnregisterAgent`. Opening the Bluetooth page registers nothing, and the watch of the bar that did it is gone.
- **Reload, first rule: the clean-up in `start` does not wait for the bus names.** After a reload `dbus.names` is still empty, so `start` ends the old pairing (`CancelPairing`,
  `UnregisterAgent`) and the old searches (`StopDiscovery`) without the test "BlueZ is on the bus". The state that notes them is the condition: `gone` clears both when BlueZ goes.
- **Reload, second rule: a state that `start` needs holds no function (ADR 0053).** The searches and the pairing are kept in states whose types hold no callback (`Search`, `Pend`);
  the callbacks live in `works` and `waiting`, which `start` only clears. A reload keeps the notes, and the open actions lose their callbacks.
- **`Canceled` is a kind.** The user refused the pairing (`refuse`): the callback gets `Canceled` with "the pairing was refused", which a program shows as nothing. Any other reason of
  ours to end a pairing is `PairingFailed`.
- **The bar's page has one line per adapter.** The chosen adapter is named by its id in `search`, `stop_search` and `set_on`; a device shows the name of its adapter. With one adapter the
  page looks as before.

## Built (#321)
- **Visibility is two calls of BlueZ, and the timeout is 0 for no limit.** `set_visible` with `Always` or `For(d)` first sets `DiscoverableTimeout` (0 gives no limit, so `Always` is 0),
  then `Discoverable` true; a failure of the first ends it. `For` rounds up to whole seconds; a time of zero or less is `Refused` with `no time given`, nothing sent. A second
  visibility of the same adapter while one is open is `Busy`, because a `Hidden` between the two calls would be undone by the second.
- **A blocked device is listed, unpaired or not.** `devices()` lists the paired devices and the blocked ones, so that a program can unblock an unpaired one; `found()` leaves
  blocked devices out, and `connect` and `pair` refuse them with `Blocked` (`the device is blocked`) without a call.
- **`signal` is BlueZ's `RSSI`, and only while a search sees the device.** An invalidated `RSSI` (a `PropertiesChanged` that names it without a value) is no signal.
- **The limit of a visible computer.** The package registers its agent only while a pairing of its own runs. A pairing that another device starts finds no agent of this program,
  and BlueZ decides it; the package does not answer it. This is not tested against a real BlueZ.
- **The bar's detail part (decided by Claude, for review).** One device's detail part is open at a time, below its row; "Details" in the line of buttons opens it. It holds the kind, the
  address, the battery, Trusted as a switch (a paired device only), and Block or Unblock. It closes when the page is left and when BlueZ forgets the device, by a watch of `main`;
  a device that comes back does not open it again. A blocked device has no Connect; a device that is not paired has only Unblock. Renaming is not in the bar.
- **The bar's visibility button (decided by Claude, for review).** It acts on the chosen adapter: "Visible for 3 min" is `For(180s)`, and "Visible" while the adapter is visible hides it.

## Built (#322)
- **`Question` says what the user does.** A pairing's `asks` is `Nothing`, `ConfirmCode`, `Allow`, `TypePin` or `TypePasskey` (was a bool). A typed code goes to `enter`, which checks it
  (a PIN of 1 to 16 characters, a passkey of up to six digits) before anything is sent; an invalid one is refused and the question stays open.
- **Pairings from outside are off by default.** `allow_pairing` makes the agent the default agent of BlueZ, and only while it is on is a request of a device that is not ours asked; else it
  is refused without a question. A second device while a pairing of ours runs is refused.
- **One owner of the agent's registration.** The agent is registered while the allowing is on or a pairing of ours runs, and unregistered when the last need ends, so each
  registration has one `UnregisterAgent`. A reload ends the allowing and what is open; a failed allowing ends the allowing.
- **Services only after the yes, trust after `Paired`.** A pairing from outside is trusted only when BlueZ has paired the device and the user said yes, typed a code, or a code was
  shown and not refused. A question ends after 30 s (55 s for a typed code), a pairing after 60 s without a request; BlueZ's `Cancel` and the end of the device end it too.
- **A pairing code is not a secret (decided by Claude, for review).** It stands on the other device, the user compares or types it there, and it is good once. So the
  field of the bar is not `secret`, and the inspector shows the code that is typed. A program that wants it hidden sets `secret = true` on its field (ADR 0119).
- **The bar decides in one place (decided by Claude, for review).** The allowing is wanted while the Bluetooth page is open and the chosen adapter is visible, or a pairing from outside
  is shown; a change of that value calls `allow_pairing`, once more at a start. A program that lets devices find it uses `set_visible` and `allow_pairing` both.

## Built (#323)
- **The network page lists the adapters.** With two or more adapters (wired ones included, even unplugged) the page has a line per adapter; a click chooses it, and the
  networks, join, connect, disconnect, cancel and scan act on it through the `_on` forms. Nothing chosen means the first Wi-Fi adapter. A cable can be chosen: its page shows
  the details and Disconnect. Details are a row for the chosen connected adapter, closed at first, last in the page. With one adapter there are no lines;
  without a Wi-Fi adapter the details are those of the first connected one. An adapter gets its line once its name is read.
- **One open action per adapter or VPN.** A new action ends the open one of its adapter only (a join that is not connected is undone). `cancel_join_on` ends only a join.
  Callbacks of ended calls run after the new action has registered its call, so a callback that starts an action loses nothing.
- **Reload: `start` drops the open calls without running their callbacks**, and undoes the joins that are not connected; the limit: a join whose answer was not
  there when the reload came cannot be undone, since its connection path is not known.
- **New refusals are values of `Kind`, not diagnostic codes**, as in #320: `Missing`, `NoAdapter`, `NotFound`, `Password`, `Unsupported`, `Canceled`, plus the
  sorted `NotAllowed`, `TimedOut`, `Refused`. Their text is given by `Problem.text`.
- **`scan` has no callback**: a refusal has nothing to show.
- **The bar's issue is shown on its adapter only**; a VPN's issue always.
- **Tests and limits**: the tests use the fake NetworkManager of the golden cases and `kachel test`; no private bus is used for `kachel/network`. The old package
  `examples/bar/network/` is deleted; its run cases go on as `run/network_calls`, `_failures`, `_join`, `_join_refused`, `_link`, `_list` and `_stop`.

## Built (#325)
Status: proposed (decided by Claude, for review).
- **A saved connection is a record.** `kachel/network` reads a connection's settings as `Profile` (addresses, gateway, DNS servers, search domains, routes,
  the two "ignore automatic" flags, the method, the MTU) and writes the profile back as a whole with `save_profile`. The record never holds the raw settings;
  `stamp` is made from the known fields and compared at the save, so a change of another program is not overwritten (`Changed`). `profile_on(adapter)` gives the
  active connection's path. Files: `kachel/network/address.kl` (texts to addresses, the rules of `check_profile`, the refusals of a faulty profile) and
  `kachel/network/profile.kl` (reading, the dictionary that is written, `save_profile`).
- **What is written keeps what is not known.** The dictionary is the one of the save's own read, with only the known fields changed: every other setting, key and
  type stays (an address's `label`, a route's `table`, an unknown setting). Facts this rests on (NetworkManager 1.48.0 source): `GetSettings` has no secrets and
  `Update` replaces all settings, but keeps stored secrets when the argument has none; in `ipv4` and `ipv6` NM sends `addresses`/`address-data`, `routes`/`route-data`
  and `dns`/`dns-data` twice, and when both come back NM takes the old ones, so the written dictionary has only the new fields (without this, every change is lost).
  Before NM 1.42 only `dns` is sent: an old `dns` field is kept when the profile has no DNS list and only another field changes.
- **A save that has ended writes nothing.** The callback runs once; a `GetSettings` answer that comes after the end (NM leaving, a reload) sends no `Update`.
  Two saves of one connection at once: the second is `Canceled` at once. A save that changes nothing sends no `Update`.
- **Access is a value.** `MayChange`, `AsksAdmin` (NM asks for an administrator's password itself) or `ReadOnly(reason)`: the permission `no`, or the external flag
  (bit 8 of `Flags`, made by another program). Without an answer to `GetPermissions` the save is tried and NM decides.
- **Faults are checked before anything is sent.** `check_profile` names a fault by a stable field (`ipv4.dns.2`, `mtu`) and a line of text. A DNS server or search
  domain that the profile already had is not checked again by its syntax, so NM's own values are not refused while the form is open; a new one is.
- **A change takes effect at the next connect.** `Update` does not change a running connection; this package does not apply it, and #326 adds the apply and the undo.
- **The bar's details show a DNS line** for the active connection: servers and "Only these" (the flag of IPv4; IPv6 keeps its own until the button is pressed, then both get the same), Save, a fault under the field while typing, the note
  "Takes effect at the next connect". The form holds its typed text while the profile is read again; the profile is read when the details open, after a save, and every
  15 s while the details are open, where a new active connection is read and the form takes its servers (the typed text is kept otherwise).
- **Tests**: package tests in `kachel/network` (`test` blocks), `crates/kachel-cli/tests/network.rs` (the argument of `Update`, each refusal, the ends of a save),
  `network_agent.rs` on a private bus (`a_reload_during_a_save_sends_no_second_update_and_the_next_save_works`, `a_reload_after_a_save_keeps_the_package_working`),
  goldens `run/network_profile` and `run/network_profile_refused` (both backends) and `inspect/bar_network_dns` (fake NM with the settings of one connection).
  Not checked on real hardware: a real NM's answer to `Update`, and a connection with addresses and routes that NM has set by DHCP.

## Built (#331)
- **Flight mode is program code over `kachel/network` and `kachel/bluetooth`** (`examples/bar/flight/flight.kl`; the guide `docs/guides/network.md`, "Flight mode",
  has a whole program). It remembers in `kachel-bar/flight.json` what was on (Wi-Fi, and the ids of the adapters that were on): the record is written before the calls
  are sent, and it is read once at the start, without any call. When every switch-off is refused, flight mode is off again. While calls are not answered a further press does nothing and the tile says "Switching": the radios' states are not true yet, and a quick off after on would leave them off.
- **The warning of ADR 0122, point 5, is program code** (`flight.cutting`, and `control.kl`'s question): a keyboard, a mouse or a tablet that is connected over an adapter
  which a switch-off would turn off. The question is one state (`cut_ask`: "", "flight" or an adapter id) with the text derived from it and the devices; it goes when no such device
  is left, and the state goes with it. Switching on never asks. The guide `docs/guides/bluetooth.md` has "Before Bluetooth goes off" with the check by `kind`.
- **Not done by the package (decided by Claude, for review):** the fake D-Bus does not apply a `Set` of a call, so the golden case `inspect/bar_flight` scripts the answers of BlueZ and
  NetworkManager as `set` events of its file. Golden `inspect/bar_flight` (both radios, the question of the tile, of the page and of the flight tile, the keyboard that goes),
  `inspect/bar_flight_remembered` (a restart: the file says on, both radios are off); `inspect/bar_bluetooth_adapters` (Desk's switch, no device connected to it, no question).
  Not checked on real hardware: a real keyboard that a switch-off drops, and the order of the calls in NetworkManager and BlueZ.

## Alternatives
- **In Rust:** faster to start and hidden from the reader. Nothing in these services needs it, and a user could no longer read and copy them.
- **Leaving them in the example:** each shell copies about 2700 lines and fixes the same faults again.

## Built (#328)
Status: proposed (decided by Claude, for review).
- **A hotspot is one saved connection of this package.** It is found by its fixed uuid (`spot_uuid`), not by its id: the id is the name the connection was given (`Kachel hotspot` when it is made, set
  only on creation), so a renamed hotspot stays ours and a copy (another uuid) is not. `open_hotspot` only
  makes or updates it: the settings are read, the fields of the hotspot are changed (`ipv4` shared, `ipv6` ignored, the access point, the band, the
  security), and every other key stays. An update without a password that changes nothing sends no `Update`; with a password it always does, since the
  stored password cannot be compared. Another access point of the machine is not a hotspot of this package and is not a known Wi-Fi network.
- **One radio, one role.** A hotspot on an adapter ends its Wi-Fi client (`EndsWifi(name)`, shown before Start), and a running hotspot is not a link to a
  network: `link()` is the cable or the client of another adapter, else offline. Only one hotspot runs at a time: another adapter is refused while one runs.
- **Ability is a value without a call.** `hotspot_ability` gives `Able`, `EndsWifi` or `Unable(reason)`, and the checks come in a fixed order, the first
  that applies is the reason. The permission `wifi.share.protected` is read by `GetPermissions` at start and when NetworkManager comes back, and again on
  `CheckPermissions`; until it is read the reason is "the permissions are not read yet", never `Able`.
- **Open twice and close while starting (decided by Claude).** A second open while the hotspot starts is refused (`Refused`, "already starting"); an open
  while it is on updates it and activates it again. A close while it starts ends the open action: a call with no answer yet gets `Canceled`, and its late
  answer undoes the connection (a new one is deleted, an activated one is deactivated). A close of a started one is `DeactivateConnection` of its connection, and only of the device's active connection when that one is
  ours: the user's Wi-Fi on the same adapter is not touched, also while an `Update` of the hotspot is unanswered.
- **A reload undoes a starting hotspot** like a join: its new connection is deleted, and its active connection is deactivated
  (`DeactivateConnection` of the work's active path). The device is not disconnected: `Device.Disconnect` would block NetworkManager's autoconnect,
  so the user's Wi-Fi would not come back after a close, a failure or a reload. A hotspot that is on is not touched by a reload.
- **Sharing that fails** (device reasons 18 and 19) is the issue of the adapter, with "sharing the connection failed"; a first hotspot that failed is deleted.
- **The password is an argument of the calls only.** It is in no state, problem, issue or print; the bar's field is the one state that holds it, cleared on
  Start and when the page is left. The secret field of the bar shows dots.
- **Tests:** `crates/kachel-cli/tests/network_hotspot.rs` checks the close during an unanswered `Update`, the close and the reload of a starting hotspot,
  the second adapter, the password in bytes, the uuid identity, the `Update` arguments, the password in no output or error, the permission `no`, and
  a saved hotspot in range as no known network. Not covered: the placeholder of the bar's password field (the inspector does not show it), and the
  password in the inspector's answers (only the bar golden checks its field).
- **Not checked on real hardware:** a hotspot that a phone joins, the RSN or WPA proto of a real adapter, and the sharing with dnsmasq and the firewall.

## Built (#327)
Status: proposed (decided by Claude, for review).
- **Hidden and enterprise networks are joins of `network/enterprise.kl`**, with the `Work` and the calls of `network.kl`: `join_hidden(adapter, name,
  security, callback)` and `join_enterprise(adapter, name, login, callback)`. `""` is the first Wi-Fi adapter. A second join while one is unanswered
  and a cancel during it behave as with `join`, and a test shows it for an enterprise join.
- **The security of a hidden network is the user's choice**, as no access point tells it: `Security` has `NoPassword`, `WpaPassword`, `SaePassword` and
  `Login`. The variant names avoid those of `Key` and `Kind` of the package (`Sae` and `Password` are taken there).
- **`Login` has the fields of NetworkManager's 802-1x** (`private_key`, since `key` is a word of the language). The file paths are `file://` and the path
  with one trailing 0 byte (`\u{0}` in a string).
- **Faults and warnings are pure.** `login_problems` has the fields `user`, `password`, `certificate`, `key`, `authority` and `inner`; a missing password is
  `Password`, the other faults `Invalid`. `login_warnings` has "The server is not checked" for `Unchecked` and for the system's authorities without a domain.
- **Decided by Claude, for review: NetworkManager's reasons for a failure.** From `handle_8021x_or_psk_auth_fail` (NetworkManager 1.58.1): 7 (no secrets) and
  8 (disconnected) and 11 (supplicant timeout) of a login are `Password` with "the user name, password or certificate is wrong", since NetworkManager does not
  tell a certificate apart; 9 and 10 are `Refused` with "could not connect"; 53 is `NotFound` for a hidden or an enterprise join. No new kind.
- **`join` of an enterprise network** is still `Unsupported`, with the text that names `join_enterprise`.
- **The secret agent refuses a question of an enterprise join** as it does for WPA-PSK: the join's connection path is the one of its `Work`.
- **The bar (decided by Claude, for review).** A click on an enterprise network opens its line: a user name field above the password, the warnings of the
  login below it, Connect and Cancel. The row "Hidden network" is the last row of the list. Connect closes the line and clears the password; the user name
  stays for a second try. The hidden row clears its password on the join and its name once NetworkManager took it, and a second press
  meanwhile does nothing: without the password it would join an open network of that name.
- **Not checked on real hardware:** a real 802.1X login (PEAP, TTLS or TLS) with a real server, the certificate reasons of a real supplicant, and a hidden
  network that a real adapter finds.

## Built (#333)
Status: proposed (decided by Claude, for review).
- **The fields.** `Profile` gains `autoconnect`, `priority`, `metered`, `hardware` (an Option: None for a type without one) and `proxy`; `name` is written
  (not empty). A default is written by dropping the key. `assigned-mac-address` is read first, and `cloned-mac-address` only where it is absent (NetworkManager
  1.58.1 reads the deprecated key as a missing-key fallback); a write drops `cloned-mac-address`. `OtherHardware` and `OtherProxy` keep a text the package does not
  know (`preserve`, a PAC script) as it is. A proxy is a method of 1 with a PAC address (`Script`), else `Discover`; NetworkManager has no fixed host and port.
- **Trials.** `try_profile` starts a trial only when a field that touches the link changed (addresses, DNS, routes, MTU, hardware: `reapply`). A name,
  a priority, `autoconnect`, `metered` or a proxy is a plain save. Decided by Claude, as the simplest rule that keeps ADR 0122's trial for the link only.
- **Copy, remove, add, password.** One open call with the owner "connection settings" serves all four: a second one while the first is unanswered is `Canceled` at
  once, and so is a change of a connection that is being saved or tried. The copy gets a new `connection.uuid` from `/proc/sys/kernel/random/uuid`, since NetworkManager
  refuses a connection without one; a copy with the uuid of a hotspot is not a hotspot (it has another uuid), and a renamed one keeps its uuid and stays one.
  `set_password` reads the raw settings right before its `Update` (no stamp: the password is not part of the profile), refuses a connection without a WPA-PSK or
  SAE key, and writes `psk-flags` 0 (as "Save" of a question does): with a flag of 1 or 2 NetworkManager would keep nothing of the new password. Its length is
  `password_fault` (bytes, as for a hotspot). A save or a trial of a profile is `Canceled` while a change of connections is open, so an older read cannot overwrite
  the password's write.
- **Connect by kind.** `connect_with` sends a VPN by its path (the adapter is ignored), a cable or Wi-Fi network to its adapter, and our hotspot as a hotspot
  action (`mark_spot`, the same checks and failure rules as `open_hotspot`).
- **The list.** `connections()` reads the saved connections: cable, Wi-Fi, hotspot (from #328, by its uuid) and VPN. The `name` of each is its connection id
  (not the SSID); the path is `id`. A hotspot of another program is not listed.
- **Tests.** Package tests in `address.kl`, `profile.kl` (the write-back keeps unknown keys, drops `cloned-mac-address`) and `settings.kl` (a renamed hotspot stays
  one, a copy is not one). Golden `run/network_settings` (fake; refusals, the double copy, copy, remove, add cable, the save of the new fields, the list) and
  `inspect/bar_network_settings` (the two rows of the details; the `Update` arguments in the fake's log). The sample bar shows "Connect automatically" (On or Off) and
  "Metered" (cycles Guess, Yes, No: it has three values, so it is not a switch).
- **Review fixes (same ticket).** The name is the connection id for every kind; a press on the bar's "Connect automatically" or "Metered" waits for the profile's
  re-read (`network_setting_busy`), so a second press is not sent with the profile from before the first.
- **Not done:** the bar's "Connect automatically" and "Metered" are not in the cable page of a hotspot.
  Not checked on real hardware: whether NetworkManager accepts `assigned-mac-address` `stable-ssid` on a cable.

## Built (#329)

WireGuard and OpenVPN are in `kachel/network` (`wireguard.kl`, `vpn.kl`). A WireGuard file is read the way NetworkManager reads a
wg-quick file, and a save writes the record into the stored connection. The OpenVPN import is the one program that the package
asks for: nmcli, which only the real bus backend starts, and only in a run that is not headless. The call goes to the service
`org.kachel.Nmcli`; the fake answers it from its file. The kinds `NoPlugin` and `NoProgram` are new. Golden `run/network_wireguard`,
`run/network_openvpn`, `inspect/bar_vpn_import`; `crates/kachel-cli/tests/network_vpn.rs` (the fake log holds the kept secrets and no
output does; a fake bus, no bus and a headless run never start nmcli); the package tests of the file reader and of the save.
Not checked on real hardware: a WireGuard tunnel, an OpenVPN connection with its plugin, and a password question of a VPN.
Status: proposed (decided by Claude, for review).

## Built (#354)
Status: proposed (decided by Claude, for review).
- **The layouts are niri's.** `kachel/niri` lists `keyboard_layouts()` (index, name as niri gives it, such as `English (US)`, and the
  current one), and follows niri's `KeyboardLayoutsChanged` and `KeyboardLayoutSwitched`, which were refused before.
  `switch_keyboard_layout(index, callback)` sends `SwitchLayout` with `Index`; an index niri does not list is refused with nothing sent.
  A call made before niri has reported its layouts waits for them (the first switch of a program is sent, not lost), and the callback
  gets `the connection to niri ended before it reported its keyboard layouts` when the connection ends first, or `niri has no keyboard
  layouts` when there is no connection. The callback runs exactly once. niri's answer to a switch is not waited for (a refusal is
  `W0005`), which is a limit. The configuration of niri is not edited.
- **Caps Lock is read from the kernel's LEDs, polled only while followed.** The source is
  `/sys/class/leds/*::capslock/brightness`, which needs no rights. Waiting without polling was checked in the kernel's sysfs ABI
  (`Documentation/ABI/testing/sysfs-class-led`): the `brightness` attribute has no `poll()` and no uevent; only `brightness_hw_changed`
  supports `poll()`, for hardware-driven changes of some LEDs, and it is not the Caps Lock LED's. The input-LED document could not be
  read (HTTP 404), so the check rests on the ABI alone. Hence: a thread reads the LEDs every 150 ms and lists them again every 2 s
  (a keyboard that is plugged in or out is found within 2 s), and it reports only a change to the loop. The first cell that follows the
  light reads it once and starts the thread; the last one ends it (`kachel-ir/src/keyboard/service.rs`). A run without a follower reads
  nothing and polls nothing; a unit test shows that. Several keyboards are one light: on when any is on.
- **Cost (CPU of one run):** measured alone (`q.py --alone`), a release build, in the nested niri (`scripts/nested-niri.sh`), not headless,
  with `KACHEL_LEDS_DIR` of two lights. A bar that shows Caps Lock and a `shell.on_change` on it, against the same bar without the package;
  CPU time (utime plus stime, `/proc/PID/stat`) from 5 s to 35 s: 1 clock tick (10 ms) with the package, 0 without. The run with the package
  had 38 threads, the one without 37 (the poller), was alive at 35 s, and printed `light on` and `light off` at the two changes of the file.
  The resolution is 10 ms, so the cost is at most about 0.03 % of one core; it is one run, and a longer window would give a finer number.
  The measurement is `scratchpad` only (not in the repo).
- **The fake and the stand-in.** `--fake keyboard=FILE` gives `{"caps_lock": bool}` (absent or null: no keyboard light) and scripted
  changes in `events` (`after_ms`). `KACHEL_LEDS_DIR` names a stand-in directory of LEDs. A hot reload carries the light and the steps of
  the fake that still wait, as `kachel/brightness` does (ADR 0114). `--real keyboard` does not exist: a run that is not headless reads
  the LEDs of the machine by default, and a headless run reads none unless a fake is given.
- **The bar's OSD shows both (decided by Claude, for review).** A change of the layout's name shows it when niri lists two or more layouts;
  a change of Caps Lock shows "Caps Lock on" or "Caps Lock off". Neither shows at the start. The note replaces the track and the
  symbol of the OSD's row (their width is 0 then), so the row's one `Text` carries the text. The note is 120 px wide; `English (US)` is
  estimated at about 80 px at 12 px type, not measured (the tree shows the box, not the text).
- **Diagnostic `W0033`** (`W0032` belongs to #347): the system refuses the polling thread; the light then stays as it was.
- **Tests**: unit tests in `kachel-ir/src/keyboard` (stand-in directories: none, one, two keyboards, one that comes, one that goes, broken
  content; the thread reports a change and a keyboard that comes later; nothing is read or polled without a follower; a fake's light).
  Socket tests in `crates/kachel-cli/tests/niri_socket.rs` against the mock niri: the first switch waits for the layouts and is sent
  (red before the fix, with the waiting switched off: `niri has no keyboard layouts`); a switch without a socket gets its error at once;
  a connection that ends first gives one error. The fake log (`niri_fake.rs`): an accepted switch is logged, a refused index is not.
  Golden cases: `run/keyboard_layouts` and `run/keyboard_caps_lock` (fakes), `inspect/bar_keyboard` (the OSD with a layout switch, Caps
  Lock on and off, and the switch back to `English (US)`). A reload keeps the light and its waiting step
  (`hot_reload.rs`, `caps_lock_and_its_waiting_step_go_on_across_a_reload`, both backends).
- **Not checked on real hardware**: a real keyboard's LEDs on the user's machines, and niri's own answer to a layout switch.

## Built (#344)
Status: proposed (decided by Claude, for review).
- **`kachel/system` is two sources, `cpu(every)` and `memory(every)`**, returning `Cpu` (`load` and `cores`, 0.0 to 1.0) and `Memory` (bytes; `used` is
  `MemTotal - MemAvailable`, `swap_used` is `SwapTotal - SwapFree`). Files: `kachel/system/system.kl`, the native side in `kachel-ir/src/system`.
- **No `start` and no `available()`.** The pattern of the services does not fit a reading: it has no bus that can be absent. A source opens by its first
  reader, and None says that there is nothing: no backend (a headless run without `--fake system=FILE`), a missing or broken file.
- **Measurements are shared by key** (kind and interval; an interval under 100 ms counts as 100 ms). Two readers with one interval read the same samples; another
  interval has its own previous sample, so each load is over its own interval.
- **One thread, only while a reader is there.** It starts at the first reader, sleeps on a condition variable until the next sample is due, and ends when no key is
  wanted or its run is gone (a hot reload). The event loop gets `(key, value)` from a channel and writes the cells only when the value differs from the one shown.
- **The processor's samples.** None until two samples exist; the second comes after the interval or 250 ms, whichever is shorter, then the interval. A failed read, a
  counter that ran backwards (a suspend) or a change in the number of cores starts the processor again, so that sample is None. A load is clamped to 0.0 to 1.0.
  `iowait` counts as idle; `guest` is already inside `user`. The memory has its value with the first sample.
- **The fake**: `--fake system=FILE` has `cpu` and `memory` with scripted events as `--fake brightness=FILE` has them. The readers see the values at their own
  interval under the fake clock, and the first sample of a fake reader comes when it opens (the 250 ms rule is for the kernel's counters only). A reload keeps the
  values and the waiting events. `KACHEL_PROC_DIR=PATH` names the stand-in for `/proc` (`stat`, `meminfo`).
- **The real reading is the default of a run that is not headless**, like the other real services. A headless run without a fake gives None; `--real`
  takes no `system` (its message lists the services and is an expectation of the golden cases).
- **Diagnostics**: none is new. A broken `/proc` gives None without output; the fake file uses E0513, as the brightness file does.
- **Decided by Claude, for review**: the bar's line "CPU 12 %  RAM 41 %" is `ControlLoad` in its own part of `examples/bar/control.kl` and reads the sources
  only while the control panel is open (it is built with the panel).
- **Cost (measured)**: a release build of `kachel-cli`, one headless run of a bar that reads `cpu(1s)` and `memory(1s)`, for 30 s: 5 ticks of CPU (utime 1,
  stime 4; 50 ms, about 0.2 % of a core). The same run without any reader: 0 ticks. One measurement, with the startup of the run inside it. The
  run used the real reading through a switch that only the measuring build had; a run that is not headless takes the same path.
- **Tests**: `kachel-ir` units in `system::reading` (the two files, loads, counter resets, broken values), `system::series` (None until two samples, the
  250 ms gap, a value only when it changes, a failed read), `system::fake` (the file and its checks), `system::service` (the thread reads a stand-in
  directory and its changes; no reader, no read; a reader starts the thread and its end stops it; a key is shared by its interval). Golden `inspect/system`
  (a fake with two intervals, a null, a change of memory) on both backends.
- **Not checked on real hardware**: the processor's load against `top` on a machine that suspends, and a real bar with the panel open for a long time.

## Built (#347)
Status: proposed (decided by Claude, for review).

`kachel/nightlight` is built in: `set(kelvin: int, over: Duration)` (1000 to 10000 K, 6500 K neutral), `off()`,
`temperature(): Option[int]` and `problem(): Option[Problem]`, with `Problem = {kind: Kind, text: string}` and `Kind = Missing | Taken`.
The native parts are in `crates/kachel-ir/src/nightlight/` (`ramp.rs`, `wayland.rs`, `service.rs`, `fake.rs`). The guide is
`docs/guides/nightlight.md`. Golden cases: `inspect/nightlight` (fake, clicks, taken and free outputs), `inspect/nightlight_no_fake`
(headless: Missing, nothing touched), `inspect/nightlight_reload` (a click's set survives a reload of a program that imports the package; the give-back at a reload without it is in
`crates/kachel-cli/tests/hot_reload.rs`),
`inspect/bar_nightlight` (the sample bar's switch and its problem line), all on both backends.

Decisions (by Claude):
- The white point is a fit of the Tanner Helland curve, with the gains normalised to 1.0 at 6500 K, and the largest gain at 1.0. There is
  no separate sRGB step: the ramp is the gamma table as it is.
- The glide is linear in Kelvin in steps of at most 50 ms, and only when the ramp changes. A new `set` starts from the value shown.
- The thread owns the gamma controls and the glide. It has its own Wayland connection, as `kachel/idle` does, and it exists from the
  first `set` on. `off` destroys the controls.
- The gamma table is written to a memory file, and the file is set to position 0 before it is sent: niri reads from the position it
  receives, and wlroots reads at 0.
- A control that the compositor fails (`failed`) is `Taken` for that output. The other outputs are set. A `set` while an output is taken
  is wanted, and the problem stays until a `set` finds the output free. A new output gets the wanted temperature at once.
- Without a compositor that offers the manager, nothing stays wanted: `temperature()` is None, and the problem is Missing.
- A hot reload keeps the thread and the controls. A carried night light is given back at once when the reloaded program does not use the
  package. A program uses it when an operation of the package is compiled into it, or a file of the program imports
  `kachel/nightlight` (`Program::uses_nightlight`, static as `uses_clipboard`, so a click's set counts too).
- `--fake nightlight=FILE` gives the outputs, whether another program holds them, whether the manager is missing, and the scripted
  changes. Its actions are in `kachel inspect fake.log service=nightlight`. `--fake-log` writes no nightlight lines.
- The warning W0032 gives the reason of a problem once in a run. The sample bar's "Night light" switch (4000 K, glide 2 s) has its problem
  line below it, and its tile is hidden without a display, so the existing bar goldens do not change.

Checked on the nested compositor (`scripts/nested-niri.sh`, never the user's session):
- niri, nested: the manager is not offered, so the problem is Missing and W0032 says so. The niri source (`gamma.txt` and
  `niri.txt` in the scratch folder of #347) registers the manager only for the TTY backend, that is a real display, and leaves out
  restricted clients: `is_tty && !restricted` in `GammaControlManagerState::new`.
- sway, which hosts niri: the manager is offered, and its headless output refuses the control at the first `set`. The problem is Taken,
  and W0032 says so once. The protocol does not tell whether another program holds the colours or the output has no gamma.

Not tested, for the user's acceptance on a real display: real colours on a display, the glide's timing, a hot reload and the give-back of
the colours, a monitor that is plugged in later, and a real `failed` from another program holding the colours.

## Built (#348)
Status: proposed (decided by Claude, for review).

`kachel/nightlight` follows the sun or fixed times. The pure part is `crates/kachel-std/kachel/nightlight/sun.kl`: `sun(at, latitude, longitude): Sun`
(`Rises(Time, Time)`, `AlwaysUp`, `AlwaysDown`), `night(at, plan): bool` and `next_change(at, plan): Option[Time]`, with `Plan = Place(float, float) | Times(int, int)`.
The sun is NOAA's formula (rise and set, zenith 90.833 degrees); `acos` is `atan2(sqrt(1 - x²), x)`, as `std/math` has no `asin` or `acos`.
`follow(plan, day, night, over)`, `unfollow()`, `following(): bool` and `until(): Option[Time]` are in `nightlight.kl`.

Decisions (by Claude):
- **The core works in UTC milliseconds of a day** (`day_of`, the tests' unit), with the offset of the local day passed in. The solar noon that is
  taken is the one nearest the local noon, so a place at 180 degrees gets the local day. The public functions get the instant's UTC milliseconds
  and its offset from `time.format(at, "%Y-%m-%d %H:%M:%S%.3f %z")` and return `Time`s by `time.plus` from `at`: Kachel has no constructor
  of a `Time` from an integer, and the sub-second part is kept, so that a timer and the sun agree to the millisecond.
- **Tests with values from a published table**: the US Naval Observatory's API (aa.usno.navy.mil, Rise and Set, fetched 2027-01-01), checked
  within 2 minutes. Berlin, Sydney, Quito, Tromsø (the sun stays up in June and down in December), Taveuni at ±180°, Berlin on both changes of
  summer time. The times of the table are local; the tests turn them into UTC with the table's offset.
- **The user's switch holds until the next change**: a `set` or `off` of the program during a follow sets `held` until the next change
  (`hold_end_at`, with `hold_has_end`). The hold is kept in simple values (bool, Time), and `until()` is read by bindings.
  Amended by the review (#356), proposed: an `Option` in a state does tell its change to a binding. A state `Option[int]` and a state
  `Option[record]`, from None to Some, from Some to Some and from Some to None, gave the bindings and a `derived` the new value in the
  interpreter; the JIT was not checked in that probe (a scratch bar, default run), so the older note (#351) is taken out.
- **A glide only when the timer was on time**: a change glides over `over` when the check runs within 2 s of the time the timer was armed for
  (`armed_at`, `armed_for`); a sleep or a jump moves the wall clock away from that, and then the right temperature is set at once.
- **The wake-up (cost)**: a timer is armed for the next change or 60 seconds, whichever is sooner, and only while `follow` is on. Nothing
  monotonic is a wall-clock source here: the runtime has no `timerfd` on `CLOCK_REALTIME` (checked: `event.rs`, `services.rs`, `zone.rs`, no
  `CANCEL_ON_SET`), and a monotonic timer does not run in a sleep. So the check of the wall clock runs once a minute. **Cost: one wake-up
  a minute while a plan is followed**, against one at each change if a clock-set source existed. Not measured on a machine. A later
  `timerfd` source would remove the minute check (not planned here: a new native part, to be reported first).
- **The same generation rule**: each check arms its timer with the generation of its `follow`; an `unfollow` or a `follow` with another plan
  ends the older timers (`generation`).
- **The set temperature is the truth**: the plan compares what it wants with `temperature()` and sets only a difference. Off (6500 K or more) is
  reached by a glide to 6500 K, and the colours are given back at its end.
- **The midnight sun**: a day without a set is light for the twelve hours on both sides of its solar noon, so it is never night in it.
- **A follow with the same plan** (a reload, `start` again) starts a new generation and applies only a change; the light does not flash.
- **Fake clock events** (ADR 0025, "Built (#348)"): the clock of a golden can jump (`to`) and change its zone (`tz`).

The sample bar: `kachel call bar sun` follows the sun at Berlin, and the control center's tile says "By the sun", or "Off until 15:53" after
a click on it (golden `inspect/bar_sun`).

Golden `inspect/nightlight_follow` (both backends): the start at 19:00 UTC in Berlin, the sunset at 19:34 (glide over 2 s, the check of the next
minute found it), the user's set at 19:40 that holds until the sunrise at 02:43, the jump of the wall clock to 20:30 at 04:00 (night at once, no glide),
the zone change to Asia/Tokyo at 04:10 (the held time is shown in it at once), and the sunrise of the next day (the glide to 6500 K, then the give-back).

Not done or not checked: a `Times` plan across a change of summer time is not tested (the conversion of a local minute to an instant is
written and read, the golden uses a UTC zone); a hot reload that carries the jump and the zone is a unit test of `Fake::carried`, not a
golden; nothing on a real display or on a real sleep.

## Built (#345)
Status: proposed (decided by Claude, for review).
- **Five more sources, the same pattern**: `graphics(every)`, `temperatures(every)`, `fans(every)`, `traffic(every)` and `disks(every)`. Each is an
  array (empty when there is nothing), keyed by kind and interval, measured only while a reader is there. The records are in `kachel/system/system.kl`:
  `Graphics` (`load` and the memory as options: what the driver does not tell is None), `Temperature` (`name`, `part`, `celsius`, `high`, `critical`),
  `Fan`, `Traffic` (bytes per second) and `Disk` (`path`, `device`, `kind`, `total`, `used`, `available`).
- **Sources**: `/sys/class/drm/cardN/device` (`vendor`, `device`, the driver from the link `driver`, `gpu_busy_percent` and `mem_info_vram_*` of amdgpu);
  `/sys/class/hwmon/*` (`name`, `tempN_input`/`_label`/`_max`/`_crit`, `fanN_input`/`_label`); `/proc/net/dev` without `lo`, rates from the difference of two
  samples over their real time; `/proc/self/mountinfo` with `statvfs`. `KACHEL_SYS_DIR=PATH` names the stand-in for `/sys` next to `KACHEL_PROC_DIR`.
- **A sleeping card is not woken**: `power/runtime_status` is read first on every sample; `suspended` gives None for load and memory, and the sensors of
  the card (hwmon) leave the lists. amdgpu wakes its card for both (`amdgpu_pm.c` of Linux 6.12, `pm_runtime_get_sync`). A card that is awake when the
  reading starts may stay awake while somebody reads it, as each reading counts as use; so these sources belong in a panel, not in a bar that always shows.
- **Names and parts**: a small table in Rust (`k10temp Tctl` and `coretemp Package id N` → Processor; `amdgpu edge/junction/mem` → Graphics, Graphics hot spot,
  Graphics memory; `nvme Composite` → SSD); else the label, else the driver. `part` is a word of the fixed set (`PARTS` in `sensors.rs`). A graphics card's name is
  the device's name from `pci.ids` (its bracketed marketing name) when the file is there, else the vendor's name, with the card number when there are two.
  Two of one name get a number each.
- **Values that cannot be true are left out**: a temperature below -50 or above 200 degrees, and exactly 0 degrees (a sensor that reports nothing); a limit that
  is impossible is None. A fan with a negative speed is left out; a fan without a label is "Fan N".
- **Traffic**: the list holds the adapters that have a rate in this sample. A new adapter, or one whose counter went back, has none until the next sample; an
  adapter that is gone leaves the list. The time between two samples is the real time (seconds since the first sample of the program).
- **Disks**: a device under `/dev/`, a zfs or btrfs pool and a network file system (nfs, nfs4, cifs, smb3) are disks; tmpfs, overlays, images (squashfs, erofs,
  iso9660), fuse and `/nix/store` are not. A device mounted twice is one disk at its shortest path. Each `statvfs` runs on a worker of its own; one reading waits one second in all for the answers,
  and a mount whose call still runs is not asked again (a busy set shared by the readings). The disks have a thread of their own, so a hung network disk holds
  up neither the other kinds nor the end of the program (the process exits without joining it). The blocking case is a unit test with an injected call.
- **Intel has no load**: i915 and xe give no busy value of the whole card in sysfs. `/proc/<pid>/fdinfo` has the use per client (`drm-engine-*`, `drm-total-*`,
  `Documentation/gpu/drm-usage-stats.rst`), which a user reads only for the own processes. The counters of the whole card are perf events, and measuring the
  whole system needs `perf_event_paranoid` at 0 or below, or `CAP_PERFMON` (`Documentation/admin-guide/perf-security.rst`). The `mem_info_vram_*` files are
  amdgpu's. Hence load and memory are None for Intel. i915 and xe have hwmon temperatures and fans on some cards (`sysfs-driver-intel-{i915,xe}-hwmon`), shown
  as sensors of the part `graphics`. NVIDIA's driver is not asked, nothing is started. Checked in the kernel's documents, not on an Intel card.
- **Fake**: `--fake system=FILE` has the five lists with scripted events; a list that an event names replaces the whole list, `null` clears it. The file is
  checked as a whole (E0513): a part outside the set, a load outside 0.0 to 1.0, a temperature outside -50 to 200, used above total.
- **Bar**: the control panel shows "GPU … %  disk … %" in the Sound row, beside "CPU … RAM …" (`ControlDevices` in `examples/bar/control.kl`, read only while the
  panel is open). Decided by Claude, for review.
- **Cost (measured with `q.py --alone`, release build)**: 30 s of a headless run with real readers, all seven kinds at 1 s: 68 ms of CPU (user 37 ms, system 31 ms),
  against 12 ms for the same bar without a reader. The measuring build had a temporary switch that a headless run does not have (`--real system` is refused,
  as the golden case expects); the switch was removed again before the commit.
- **Tests**: `kachel-ir` units in `system::graphics` (names, cards on a stand-in `sys`, a sleeping card, an Intel card, impossible values), `system::sensors`
  (the table, parts, limits, impossible values, fans, duplicate names), `system::traffic` (parsing, rates, new and gone adapters), `system::disks` (mount table,
  escapes, a hung call with an injected function, the busy set, `statvfs` of `/`), `system::series` and `system::fake` (the lists, events, checks), and
  `system::service` (a disks reader gets the stand-in mount table). Golden `inspect/system`: the fake's lists with readers at 100 ms and 1 s, the events, on both
  backends. The guide `docs/guides/system.md` has a check block that `doc_examples` runs.
- **Not checked on real hardware**: the graphics of a desktop with two AMD cards, the temperatures and fans of the user's boards, the traffic of a Wi-Fi adapter
  that sleeps, a network disk that hangs.

## Built (#346)
Status: proposed (decided by Claude, for review).
- **`kachel/system` has a third source, `processes(every)`**, returning `[Process]` by number: `id` (`ProcessId = {pid, start}`, with `start` field 22 of
  `/proc/PID/stat`), `name`, `command`, `user`, `cpu` and `memory` (resident bytes from `statm`). The code is in `kachel-ir/src/system/processes.rs`.
- **The share is of the machine.** `cpu` is the ticks of the process (user and system) since the last sample over the ticks of the whole machine since then
  (`stat`'s first line, all processors): 1.0 is every core busy. The first sample has 0.0 and is there at once. The interval is at least 500 ms
  (`MIN_PROCESSES_MS`); the readers of one interval share one measurement, as for the other sources.
- **What the list leaves out.** A kernel thread (an empty command line) and a zombie are left out; a process that ends while it is read is left out without
  a word. `command` is the arguments joined by spaces, cut at 300 characters on a character boundary, control characters shown as `?`. `name` is `comm`, or
  the file name of the first argument when `comm` is cut at 15 characters. `user` is the name from `/etc/passwd`, or the number.
- **Stop and force are two actions, `stop(id, done)` (SIGTERM) and `force(id, done)` (SIGKILL).** The name `end` was planned and is not possible: `end` is a
  reserved word of the language (`KEYWORDS` in `kachel-syntax`), so the action is `stop` (decided by the coordinator of M17 on the report of the ticket).
  `done` runs at once, once, with `Ok(())` or a `Problem` of kind `Gone`, `NotAllowed` or `Refused`; `Ok` means the signal was sent.
- **A signal is checked by number and start.** A pidfd is opened first (`pidfd_open`), then the start of `/proc/PID/stat` is read and compared, then
  `pidfd_send_signal` is called. A different start, or a zombie, is `Gone`. Pid 1, pid 0 and below, and the own process are `NotAllowed` without a signal.
- **A headless run signals nothing.** Without a fake the answer is `Refused`; the real backend exists only in a run that is not headless (`real_system`).
  With `--fake system=FILE` the file lists `processes`: a signal to one of them takes it off the list (a `stubborn` one stays after `stop`, a `protected`
  one is `NotAllowed`), and each accepted signal is logged as `{"Process":{"pid","start","signal"}}` with `--fake-log` and `fake.log service=system`.
- **Not in a binding (E0510)**, as the other actions. The message of E0010 for `--fake-log` and its explain text name `system` now.
- **No new diagnostic**: the fake file's errors are E0513, as the rest of the file's.
- **Sample bar**: `examples/bar/processes/processes.kl`, `ProcessList`, shows the five busiest processes as the last part of the control center, so
  nothing above it moves. The rows change places while a user aims, so the first click only asks; a process that stays after the stop has
  "Force". Golden `inspect/bar_control`.
- **Cost (measured)**: `cargo test` (a debug test build, not a release build) of the reads of `/proc` with the shares worked out, for 30 s on this machine,
  with 49 to 51 processes: at 1 s, 30 reads and 0.067 s of CPU time (about 0.2 % of one core); at 3 s, 10 reads and 0.023 s (about 0.08 %).
  The measurement is the ignored test `system::processes::tests::measure_cost` (`cargo test -p kachel-ir measure_cost -- --ignored --nocapture`).
- **Tests**: `kachel-ir` units in `system::processes` (the stat line from the last bracket, the user, the command and its cut, the name rule, the share,
  a stand-in directory with a thread and a zombie left out, a real signal only to a `sleep` that the test starts, a start that differs, a zombie,
  the guards); `system::fake` (the list and its checks, stop and force, a protected one not logged). Golden `inspect/system` (the list of four, the
  stop, the stubborn stop and force, the refusals, the fake log) on both backends.
- **Not checked on real hardware**: the list of a real desktop under load against `top`, a stop of a real program that ignores SIGTERM, and the bar
  panel with the list open for a long time.

## Settled for M17 (decided by the user in the grilling session of 2027-01-01)
- **Language and formats are shown, not changed.** This takes back a part of point 7. The time zone and the network time can be changed where the system allows it.
- **Another polkit agent is not pushed out.** A session has one agent; when there is one already, the package says so as a `Kind` of its own.
- **The state of Caps Lock** is added, read only while a program follows it.
- **The spectrum of the sound** is added (ADR 0113, amended), and the clock follows the system's zone (ADR 0025, amended).
- **`kachel/settings` rests on ADR 0124**, and `std/http` is ADR 0125.
- **The cost of the built-in packages comes first (#337):** the sample bar goes back to its M15 values, and a package that a program does not use costs next to nothing.

## Built (#351): `kachel/polkit`, the question for a password
Status: proposed (decided by Claude, for review).

- **Package.** `kachel/polkit` (Kachel over `kachel/dbus`) serves `org.freedesktop.PolicyKit1.AuthenticationAgent` at
  `/org/kachel/polkit/agent` on the system bus and registers it for the session of the run (`unix-session`, the locale). Only
  calls from polkit's unique name are served (`GetNameOwner`, read by `start`). Questions wait in order; a `BeginAuthentication`
  is answered when its question has ended: `Cancelled` for a cancel of the user or of polkit, `Failed` after three wrong passwords.
- **The program of a question** is the process of `polkit.subject-pid` in the details (the program that wants the rights), else the one of
  `polkit.caller-pid` (the service that asks polkit for it: for `systemctl` that is systemd itself).
- **Two links to the helper, in this order:** the environment variable `KACHEL_POLKIT_HELPER=PATH` (a socket when the path is one,
  else a program), then the socket `/run/polkit/agent-helper.socket`, then the programs `polkit-agent-helper-1` in
  `/run/wrappers/bin`, `/usr/lib/polkit-1` and `/usr/libexec`. A headless run without the variable has no helper: a question is
  shown, and an answer gives `Missing` ("polkit's helper is not here").
- **Protocol (from polkit's source, `polkitagenthelper-pam.c` and `polkitagentsession.c`).** The program is started with the user
  as its argument; its stdin gets the cookie line first, then one line per answer. The socket gets the user line, then the cookie
  line. The helper prints `PAM_PROMPT_ECHO_OFF <text>`, `PAM_PROMPT_ECHO_ON <text>`, `PAM_ERROR_MSG <text>`, `PAM_TEXT_INFO <text>`
  (the text is C-escaped, and is unescaped like `g_strcompress`), then `SUCCESS` or `FAILURE`. Each prompt waits for one answer.
  **Not verified:** the socket's reply lines follow the same format (no real helper was run, and none is to be run in tests).
- **When a conversation opens.** The conversation with the helper opens when its question is asked (`open_talk`), not at the
  answer. Each attempt is a new helper, and each of its events carries its attempt number, so an event of an older one changes
  nothing. The prompt is the helper's text as it came (for PAM this is `Password: `, with the space).
- **Answers.** An answer is one line. An answer with a line end or a NUL is refused (`Refused`, "the answer has a line end or a
  NUL"), and the question stays open. An answer before the helper asks is refused ("polkit's helper asks for nothing yet"). The
  answer is written once; the native buffer is overwritten with zeros after the write, and a refused one is overwritten too.
- **Three tries.** A `FAILURE` shows "the password is wrong" and starts the helper again; after three wrong passwords the question
  ends with `Failed`. The helper is stopped when a question ends, and its child is reaped by its worker.
- **`END`.** A helper that ends without `SUCCESS` or `FAILURE` ends the conversation with the status in a message
  ("polkit's helper ends without an answer (status ...)"). It is not restarted: the question stays open with that message, and
  the user can cancel it.
- **A conversation does not hold the fake clock.** A live talk is not "busy" for the loop: a fake clock that waited for the next line
  would also stop the inspector that gives the answer. This was the hang that the tests showed (#351, the blocker of part 3).
- **Session.** `XDG_SESSION_ID` first. When it is empty, logind's `Display` of the user (`(so)`, the id first) is asked with a call
  (`org.freedesktop.DBus.Properties.Get`); a property read with `dbus.property` is None until it is read, so it cannot answer at the
  registration. The session the agent registered with is kept for its unregistration.
- **Problem.** `polkit.problem()` is an `Option[Problem]` in one state. The int detour of the WIP is removed: a state with an enum
  inside tells its changes (probe `enumprobe`, both backends: "refused same" and "changed refused same").
- **Secrets.** The password is in the program's typed field and in the call of `answer`, then in the native buffer and the helper's
  stdin. It is in no output of the program, no bar text, no tree, no `state.get`, no inspector log and no bus log (the test checks
  these; the golden case types no password). A Kachel string cannot be overwritten: the copy in the program is freed, not wiped.
- **Decided:** the hot reload undoes the old registration first (`UnregisterAuthenticationAgent`), since polkit keeps it for the bus
  connection. The open question of the old run is answered by the runtime with one error, as for the network agent.
- **Left out:** the real helper (not run here); the typed password in the golden (`type`, secret dots); the choice of accounts
  (#352); the answer of the dialog's own buttons in a golden (the integration test does them).

## Built (#352): `kachel/polkit`, accounts and further steps
Status: proposed (decided by Claude, for review).

- **The accounts.** `Question` gets `users: [User]` (`{uid, name, label}`), the accounts that polkit named in the identities:
  the own account first when it is among them, then polkit's order. Groups and unknown kinds of identity are left out, a double one is there once. The
  label is the name, or "uid N" for an account without one (such an account is kept, with the name ""). `user` stays: the
  account the helper is started for, at first the first of `users` (the own account when it is among them; root when it is not;
  the own user when there is none).
- **`choose(id, uid): Option[Problem]`.** The helper that runs ends, and a new one starts for the named account. The error, the
  note, the wrong passwords and the busy check start again. An account that polkit did not name is refused (`Refused`, "polkit
  did not name this account"), and the conversation stays. It works in any step, also while a `Wait` runs, and choosing the
  account that is already chosen restarts the helper (the way back after an `END`). Decided: a choice during a check ends the
  check; its answer is lost, and the password is not sent again.
- **`Step`.** `Secret(text)` is a hidden prompt (`PAM_PROMPT_ECHO_OFF`), `Shown(text)` a shown one (`PAM_PROMPT_ECHO_ON`), and
  `Wait(text)` no field at all. `Wait("")` is the step before the helper says anything, and the step while an answer is checked.
  `prompt` is gone from `Question` (M17 is not released: the sample bar and the guide follow the change).
- **The helper's lines.** `PAM_TEXT_INFO` sets `note`; while the step is a `Wait` it is also the step's text, so a fingerprint
  shows its text without a field. `PAM_ERROR_MSG` sets `error`. Both stay until the user's next answer or the choice of another
  account; neither takes the question off the screen, and a later line of the same kind replaces the earlier one. A prompt sets the
  step. `SUCCESS` ends the question (also in a `Wait`: a fingerprint needs no answer); `FAILURE` starts the helper again, as
  before; the error is the helper's own text of this attempt where it gave one, else "the password is wrong" after an answer, else "the authentication failed".
  A failed fingerprint that goes on to a password in the same conversation shows its error and note before the prompt.
- **Several prompts.** Each prompt waits for its own answer (`awaiting`). An answer without an open prompt goes nowhere (`Refused`).
- **One line.** A text of the helper is one line: a control character becomes a space, and the text is cut at 300 characters
  (`talk::one_line`, in the reading of the line, so every text of the helper is cut).
- **Secrets.** An answer with shown input is a secret as well: the same path as the password, and it is in no state except the
  program's typed field (the tests check the bar, the tree, `state.get`, the log and the output after the answers).
- **Tests.** `tests/polkit.rs` on the stand-in helper (both a program and a socket): two accounts and a change between them, an
  unnamed account refused, a fingerprint that succeeds without a field, a fingerprint that fails and goes on to the password (its
  error and note), a password and a code with shown input, a cancel and a choice during a `Wait`, and a reload in a `Wait`. The
  stand-in plays back a scenario file (`Wait`, prompts, `SUCCESS`, `FAILURE`). The golden `inspect/polkit` shows the dialog with
  a second account (uid 4242, without a name) and no field while the helper is not there.
- **Left out:** a real fingerprint reader and the real helper (not run here; the fingerprint is not checked on real hardware, and
  the guide says so). No new compile diagnostic: the new refusals are runtime `Problem`s with a text, as the other ones of this
  package.

## Built (#353)
Status: proposed (decided by Claude, for review)

- **`kachel/region`** is the package for the time zone, the network time and the language (systemd's `timedate1` and `locale1`
  over `kachel/dbus`, the system bus). It follows the pattern of a service (above): `start()`, `available()`, `Problem` with
  `Kind`, an action with a callback that runs exactly once.
- **The values are kept, not read by a property source.** `dbus.property` does not start a service, and it goes to `None` while
  the service is idle. The package reads with `GetAll` (a call, which starts the service on demand) and keeps the values in
  states. `available()` is true once timedate1 answered, and stays so when the service stops.
- **`NTPSynchronized` is read again** at `start`, after a set, and at each `PropertiesChanged` of timedate1 or locale1: it sends
  no change signal of its own.
- **A zone that the configuration fixes is known before a call.** On NixOS the zone is set by `time.timeZone`, and the next
  activation puts the configured zone back, so a change that `SetTimezone` accepts is undone. NixOS writes `FILE.mode` beside each
  `environment.etc` file that is not a plain link (`nixos/modules/system/etc/etc.nix`); `/etc/localtime` is one. The package looks
  once, at `start`, for `/etc/static/localtime.mode`. If it exists, `zone_fixed()` gives the reason, and `set_zone` answers
  `Fixed` without a call, before any question to the user.
- **The refusals that say the system fixes a value are `Fixed`** (not worked around): a read-only file system (`Read-only file
  system`, the write of the zone link fails on an immutable `/etc`), `NTP not supported` (systemd's `SetNTP` without an NTP unit),
  and `not supported on NixOS` (older systems). A network time whose `CanNTP` is false is `Fixed` without a call, once timedate1
  has answered.
- **Where this was read.** systemd's `src/timedate/timedated.c` (`SetTimezone` refuses an unknown zone with `INVALID_ARGS`,
  "Invalid or not installed time zone"; a write failure is "Failed to set time zone: %m"; `SetNTP` refuses with "NTP not
  supported"; polkit actions `org.freedesktop.timedate1.set-timezone` and `.set-ntp`). NixOS: the `FILE.mode` marker in
  `nixos/modules/system/etc/etc.nix` and the absence of the old systemd patch, as checked in nixpkgs master with systemd 262 (the
  coordinator's check, in `.agent-notes/wo-353b.md`). NOT checked here: the exact text of a real NixOS refusal, and any real
  change: no real `timedate1`, `locale1`, `timedatectl` or `localectl` was reached on this machine, and nothing was checked on
  real hardware.
- **The clock follows** (#338): the private-bus test `crates/kachel-cli/tests/region.rs` has a stand-in of timedate1 and locale1 on
  a private bus. The program sets the zone, the call reaches the stand-in, and the test then plays systemd: it points the system's zone link (`KACHEL_LOCALTIME`) at the new zone, changes the property and announces
  `PropertiesChanged`; the clock text and `region.zone()` follow.
- **Tests.** Golden cases on the fake bus (`run/region`, `run/region_fixed`, `run/region_refused`, `run/region_absent`), with
  `--fake fs=` for the NixOS marker (present, or absent as in `plain/`); the package's own `test` blocks check the parsing of the
  locale entries and the refusal texts.
- **The bar** shows the zone and whether the network time is on, in the date tooltip of the clock (below the date, only while the
  pointer is over the clock, and only when timedate1 answers). The sample bar calls `region.start()` in `main`.
- **A diagnostic**: no new code; `Problem` texts only, as in #317 and #322.
- **Not decided here**: a settings page with the zone list, and setting the language or the formats (both are out of scope).

## Built (#340): `kachel/settings`
Point 6 is built as written: `kachel/settings` (`crates/kachel-std/kachel/settings/settings.kl`) takes the reading, checking,
following, writing and the last good values of a program's file; the API is `Plan`, `file`, `start`, `current`, `change`,
`broken`, `write_problem`, `on_broken` and `replace_broken`, as the ticket gives it. Two pure natives of `kachel-rt` do the text:
`merge_raw` (the file over the encoded defaults, unknown fields kept, a text that is no object given back as it is, so that
`json.decode` reports it) and `write_raw` (the text of a write against the encoded values before and next: unknown fields at every
depth, an edit by hand the watch has not told yet, and the text of a kept value are kept; a top-level field equal to its default
goes). Both are shared by the interpreter and the JIT. The decoding is in generic functions (ADR 0124).

Decided by Claude, for review:
- A `null` is a value: for a field that is not an option it is a mistake that names the field. The sample bar took `null` as the
  default before; its file reader is not changed by #340, and #341 decides it.
- A nested record is one value: it must be complete in the file. The sample bar keeps its stages flat (`battery_lock` and
  `battery_lock_minutes`); a program that wants `{"on": ..., "minutes": ...}` writes the record as a nested value.
- The state is per file path, in a `Map` of records of plain values and `Option`s of text (no function in it). A binding follows a
  `Map` and the `Option` fields of its records: the sample check (a top-level `Option` in a state, read by a binding) shows the change.
- A changed value is written against the text in use when the file still has it (a write of the program that has landed, whose answer
  has not come), else against the text last read from the file (`saved`). So two changes in one handler, or two quick clicks, are both
  kept, and an edit by hand that the watch has not told yet is kept where the change does not touch it. Red first:
  `inspect/settings`, handler `there` (away from the default and back) and two clicks without an advance.
- A failed write keeps the values in use; the file text stays as it was, so the next change writes the fields again.
- A broken file refuses `change` before the check of the new values; `replace_broken` writes over it only on the user's request.
- The package has no `test` blocks: a standalone test file cannot see the natives. The tests are the Rust table
  (`natives/settings_tests.rs`), the golden cases `inspect/settings`, `inspect/settings_missing` and `inspect/settings_broken` on
  both backends, and the hot reload test `a_settings_file_is_followed_across_a_reload`.
- The missing file and the text of the file system's reason are tied by the golden `inspect/settings_missing`: `fs.read` of a file
  that is not there must give the reason the package tests for.

Not checked: a real editor that writes the file in its own way (a rename, a temporary file), a real config directory, a read-only
file of a NixOS home (the write problem is shown on the fake file system only).


## Built (#341): the sample bar keeps its settings with `kachel/settings`
`examples/bar/settings/settings.kl` has no reading, checking, watching or writing of its own any more. It says its settings in one
flat record, `Settings`, with the field names of the file, the defaults, and one `check` with the messages of #306 in the same
order. The package gets `Plan` (`kachel-bar/settings.json`, the defaults, `check`), and one `derived in_use` is the source of the
values in use. The functions the rest of the bar calls (`current`, `problem`, `write_problem`, `read`, `follow`, `start`,
`replace_broken`, the setters) stay, each one line on the package, so the windows and the services are not changed. No package
was changed; what the package does not give (an inspect step that sets a refused write) is named below.

Decided by Claude, for review:
- The record is flat, as the file is: a stage is two fields (`battery_lock` and `battery_lock_minutes`). `Stage` stays as the view
  of the window and the idle rules (`stage_in`, `with_stage`).
- A field that the bar does not know stays in the file, in its place, through a change in the window (`inspect/bar_settings`:
  `theme` and the nested `layout`).
- A field that the file did not have comes last, in the order of the record (the package's rule). So a written file can list its
  fields in another order than before: the texts of `inspect/bar_settings` and `run/bar_settings` changed for that reason; the
  names and the values are the same. A file of an earlier version reads as before (`test` "a file with every field as the old bar
  wrote it gives the same values").
- `null` is a mistake that names its field, as in #340. The bar never wrote `null`.
- The inspect step `state.set ... write_trouble` of `inspect/bar_settings_broken` is gone: the write problem is the package's
  state, which an inspect step cannot set. The refused write itself is in `run/bar_settings_refused`; the window's note of a refused
  write has no golden now (the fake file system refuses a write only below a directory that the program made).

Not checked: the window on a real bar, a settings file that an editor writes in its own way, and a real configuration directory.
