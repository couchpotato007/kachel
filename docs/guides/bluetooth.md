# Bluetooth

The example shell `examples/bar` has a Bluetooth tile and a Bluetooth page in its control center (#304). The package
`bluetooth` talks to BlueZ on the system bus; it is program code, in `examples/bar/bluetooth/`. Copy the package and call
`bluetooth.start()` in `main`, as `examples/bar/main.kl` does.

## What the package gives

- `has_adapter()`, `on()` and `blocked()` tell the adapter, its power and a switch or the radio kill switch (`off-blocked`).
- `devices()`: the known devices (paired) of the adapter, connected first, then by name. Each is a `Device` with its `path`,
  `name` (its alias), `icon`, `known`, `connected`, `busy` (an action of ours runs on it) and `battery` (percent, while BlueZ
  has the battery interface of the device).
- `found()`: the new devices around while a search runs, each with a name; `searching()` tells whether our search runs.
- `problem()`: the failure of the last action, its `subject` (the device path, or `""` for the adapter) and its `text`.
- Actions, each with a callback that gets `Ok(())` or `Err` with a line of text: `set_on(on, cb)`, `connect(path, cb)`,
  `disconnect(path, cb)` and `remove(path, cb)`. A second action on a busy device is `Err("busy")`, sent nothing.
- `search()` starts the search for new devices; `stop_search()` ends it.

## Following BlueZ

`start()` follows the service `org.bluez`: its objects are read with `GetManagedObjects` when it appears, and then kept up to date
by the `InterfacesAdded` and `InterfacesRemoved` signals. When BlueZ goes, nothing is kept and no action is ours any more; a late
answer of an older read is ignored. A machine without BlueZ is silent: nothing is read, nothing is started, nothing is warned.

The rules are pure functions with `test`s in `bluetooth/bluetooth.kl`, run by the golden case `test/bar_bluetooth`.

## The rules

- A click on a known device that is not connected connects it. A click on a connected one does nothing: its line has the
  Disconnect, so one careless click does not cut off a keyboard or a mouse.
- The "..." of a device opens its line: Disconnect (or Connect), and Remove. Remove asks first ("Sure?"); the second click calls
  `RemoveDevice` with the path of the device.
- A connect may take 30 s. A failure is a text: "Bluetooth is off" (BlueZ says not ready), "not in range or switched off" (no
  answer, or the page timeout, host down, abort), else "could not connect", "could not disconnect" or "could not remove". A
  name that means the wish is already fulfilled is no problem for its own action only (already connected for connect, not
  connected for disconnect, gone for remove).
- The page shows the failures from `problem()` only: below the row of the device, or below the heading for the adapter. The
  answers of the callbacks are not shown, so a device that goes while it is busy shows nothing when its answer comes late.
- A search is a discovery of ours. It ends by Stop, after 30 s, when the adapter goes off or the page is left, or when the
  control center closes. A Stop before the answer of StartDiscovery is answered by one StopDiscovery when the answer comes.
- The search is not kept running: a discovery disturbs Bluetooth audio.
- The Bluetooth tile shows "Off", "On", the name of the one connected device, "n connected", or "Blocked".

## What it does not do

- No pairing yet: a new device is shown, quiet, and a click does nothing (#305 pairs it).
- Only the first adapter (by its object path) is used.
- No transfer of files, no profiles, no audio routing.
