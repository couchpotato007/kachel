# Bluetooth

The example shell `examples/bar` has a Bluetooth tile and a Bluetooth page in its control center (#304), where a new device
is paired too (#305). The package `bluetooth` talks to BlueZ on the system bus; it is program code, in
`examples/bar/bluetooth/`. Copy the package and call `bluetooth.start()` in `main`, as `examples/bar/main.kl` does.

## What the package gives

- `has_adapter()`, `on()` and `blocked()` tell the adapter, its power and a switch or the radio kill switch (`off-blocked`).
- `devices()`: the known devices (paired) of the adapter, connected first, then by name. Each is a `Device` with its `path`,
  `name` (its alias), `icon`, `known`, `connected`, `busy` (an action of ours runs on it) and `battery` (percent, while BlueZ
  has the battery interface of the device).
- `found()`: the new devices around, each with a name. The list is filled while a search runs and stays listed after it, until
  `close_agent()` (BlueZ removes such devices itself after a while); `searching()` tells whether our search runs.
- `problem()`: the failure of the last action, its `subject` (the device path, or `""` for the adapter) and its `text`.
- Actions, each with a callback that gets `Ok(())` or `Err` with a line of text: `set_on(on, cb)`, `connect(path, cb)`,
  `disconnect(path, cb)` and `remove(path, cb)`. A second action on a busy device is `Err("busy")`, sent nothing.
- `search()` starts the search for new devices; `stop_search()` ends it.
- Pairing (#305): `pairing()` is the pairing of ours that runs, if any: its `path`, `name`, `code` ("" while there is none),
  and `asks` (the user must confirm the code; otherwise the code is to be typed on the device). `pair(path, cb)` pairs a
  device, `confirm()` and `refuse()` answer the question of BlueZ, and `open_agent()` and `close_agent()` open and close the
  agent (see "Pairing" below).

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
- A search is a discovery of ours. It ends by Stop, after 30 s, when the adapter goes off or the page is left, when the
  control center closes, or when a pairing starts (a discovery disturbs a pairing). A Stop before the answer of StartDiscovery
  is answered by one StopDiscovery when the answer comes.
- The search is not kept running: a discovery disturbs Bluetooth audio.
- The Bluetooth tile shows "Off", "On", the name of the one connected device, "n connected", or "Blocked".

## Pairing

A click on a new device of the search pairs it. The row says "Pairing", and the block below it shows the question of the
device, or the code to type on it, with its buttons. One pairing runs at a time; a second one is refused with "busy".

- The agent is the object `/org/kachel/bluetooth/agent` on the system bus. It is served once, and registered with BlueZ
  (`RegisterAgent`, capability `DisplayYesNo`) when the Bluetooth page is shown on an open panel. A watch in `examples/bar/main.kl`
  opens and closes it with the page, so every way out (Escape, back, a click outside, the output or the adapter going) ends it.
  BlueZ that comes back while the page is open is registered again. The default agent is not taken (`RequestDefaultAgent` is not
  called): BlueZ then asks us only for pairings that we start.
- The agent accepts a request only for the device that the user clicked, while that pairing runs. Every other request, and every
  request while the page is not shown, is refused with `org.bluez.Error.Rejected`, and shows nothing.
- A confirmation (`RequestConfirmation`) shows the six-digit code, with Confirm and Refuse. Nothing has the focus by itself, so
  a Return key does not confirm. Nobody answers for 30 s: the question is refused, the pairing is cancelled, and the row says
  "nobody confirmed the code".
- A passkey (`DisplayPasskey`) and a PIN (`DisplayPinCode`) are shown, not asked: the code to type on the device, and a Cancel.
  A request for a PIN or a passkey to type (`RequestPinCode`, `RequestPasskey`) is always refused, because nothing here types a
  code; the row then says "the device wants a code that cannot be typed here".
- `RequestAuthorization` for our device is answered at once (the click was the consent). `AuthorizeService` is answered for our
  device or a device that is paired already.
- Refuse, Cancel and Escape refuse the question (or cancel the pairing) and tell no problem: a refusal is the user's choice. A
  device that cancels or refuses the pairing tells its text under its row: "the device cancelled the pairing", "the device
  refused the pairing", "the device did not answer", "the pairing failed", "not in range or switched off", "Bluetooth is off", else
  "could not pair".
- A paired device is trusted (`Trusted` is set), then connected as a known one is. It stays paired when the connect fails; the
  connect's problem is then shown under its row.
- Escape while a pairing shows its question or its code refuses it first; the next Escape leaves the page. Closing the panel
  during a pairing cancels it (`CancelPairing`) and unregisters the agent.

The rules are pure functions in `bluetooth/bluetooth.kl` too; they run in `test/bar_bluetooth`. The pairing runs on a fake BlueZ
in `run/bar_bluetooth_pairing` (the answers of the agent and the calls to BlueZ) and `inspect/bar_bluetooth_pair` (the page).

## What it does not do

- A code that is typed here: a PIN or a passkey is only shown, and a request for one is refused.
- Only the first adapter (by its object path) is used.
- No transfer of files, no profiles, no audio routing.
