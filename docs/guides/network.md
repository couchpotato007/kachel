# Network

The example shell `examples/bar` has a network button, a Wi-Fi tile and a network page in its control center (#301). The
package `network` reads NetworkManager and acts through it; it is program code, in `examples/bar/network/`, and the button is
`examples/bar/network.kl`. Copy the package and call `network.start()` in `main`, as `examples/bar/main.kl` does.

## What the package gives

- `network.link()`: `None` without NetworkManager on the system bus; else `Cable`, `Wifi({name, bars})`, `Joining(name)` or
  `Offline`. A machine on a cable is `Cable` when its wired device is connected; a VPN as the primary connection does not count.
- `has_wifi()`, `wifi_on()` and `wifi_blocked()` tell the adapter, its radio and a hardware switch.
- `networks()`: the Wi-Fi networks in range, each with its name, bars, `secured`, `enterprise`, `known` (saved), `connected`
  and `joining`. `vpns()`: the saved VPNs, each with `id`, `name`, `on` and `joining`.
- `problem()`: the last failed action of ours, its `subject` (a network or a VPN name) and its `text`.
- Actions, each with a callback that gets `Ok(())` or `Err` with a line of text: `set_wifi(on, cb)`, `connect(name, cb)`,
  `disconnect(cb)`, `forget(name, cb)` and `set_vpn(id, on, cb)`. `scan()` asks for a new scan and gives no answer.

## Following NetworkManager

`start()` follows the service on the system bus: the saved connections (read at the start, then with `shell.on_change`, so a new,
changed or deleted one shows at once), the state of each of our actions, and the states of the devices and the VPNs. When
NetworkManager goes, the lists are empty and the link is `None`; when it comes back, the values are read again.

The rules are pure functions with `test`s in `network/network.kl`, run by the golden case `test/bar_network`.

## The rules

- Connecting: a known network that is not connected is connected through its saved connection. A new network is not connected
  (see below).
- Forgetting a name deletes all its saved connections, one call each; a refusal of one is the answer of the callback.
- A VPN is switched on by activating its saved connection, and off by deactivating its active connection.
- A failed action gives a text: reason 7 "the password is missing or wrong", 53 "the network is not in range", else "could not
  connect"; a VPN with reason 9 or 10 "needs a password, which cannot be asked for here". A switch between two networks is not a
  failure: the device goes to 110, to 30 with reason 60 (the old network ends) and then to 40 and 100 (the new one).
- A VPN that is ended elsewhere, by the user, gives no text.
- The joining network is found by the name of its connection, which need not be its SSID ("Home 1" is "Home").
- A network that is not in the list any more (out of range, or no longer saved) keeps its problem: the page shows it at the
  end, as "{name}: {text}".

## What it does not do

- It does not connect a network that is not saved: "joining new networks" is #303.
- An enterprise network that is not saved is shown as "Not supported"; a saved one connects as any other.
- Hidden networks (no name) and networks whose name is not UTF-8 are left out of the list.
- VPN passwords are not asked for: a VPN that needs one says so.
- Only the first Wi-Fi adapter is used; a second adapter is not shown.
- The bar's network button is there only while `network.link()` is known, so a machine without NetworkManager shows no button.

## Trying it

The golden cases run the network on a fake NetworkManager: `tests/golden/inspect/bar_network` (the page, the states, the
actions, a timeline of a saved connection failing, and the orphaned problem), `bar_network_bare` (a cable, no Wi-Fi adapter),
`bar_network_switch` (a switch between two saved networks), and the run cases `run/bar_network_*` (the package itself, printed
values, failures, stops and links).

```sh
kachel run --headless --fake time=tests/golden/inspect/bar_network/clock.json --fake niri=tests/golden/inspect/bar_network/niri.json \
  --fake dbus=tests/golden/inspect/bar_network/dbus.json examples/bar
```
