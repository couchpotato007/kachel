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
- `networks()` also gives `supported` (this package can join it) and `min_password` (8 for WPA-PSK, 1 for SAE, 0 for none).
- `problem()`: the last failed action of ours, its `subject` (a network or a VPN name), its `text`, and `password`: true when the
  password was what was wrong.
- `joining()`: the network of our join of a new network, from the call to its end (connected, failed or cancelled).
- Actions, each with a callback that gets `Ok(())` or `Err` with a line of text: `set_wifi(on, cb)`, `connect(name, cb)`,
  `disconnect(cb)`, `forget(name, cb)` and `set_vpn(id, on, cb)`. `scan()` asks for a new scan and gives no answer.
- `join(name, password, cb)` joins a network that is not saved (`""` for an open one); `cancel_join()` ends our join. The
  password is a parameter only: no state, print or text holds it.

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
- A join: the key management comes from the flags of the strongest access point with the name: WPA-PSK (bit 0x100 of WPA or RSN),
  then SAE (0x400 of RSN), then OWE (0x800, no password); an open network has no security settings. Enterprise without PSK or
  SAE, and WEP, are not supported. The settings sent are the key management and `psk` only; NetworkManager fills in the rest.
- A joined network is saved by NetworkManager at once, but it stays only once it has connected: a failure, a cancel, or another
  action of ours deletes its connection. A cancel before NetworkManager's answer is undone by the late answer.
- While a join runs, its network is not known. A state 30 ends the join only after a state from 40 to 100 came for it: before
  that it is the removal of an older connection (reason 38).
- A join's failure with reason 7 gives "wrong password", with 8 or 11 "no answer; check the password" (both with `password`
  true); other reasons as above.
- The joining network is found by the name of its connection, which need not be its SSID ("Home 1" is "Home").
- A network that is not in the list any more (out of range, or no longer saved) keeps its problem: the page shows it at the
  end, as "{name}: {text}".

## What it does not do

- It does not join an enterprise network (802.1X with a user name) or a WEP network: they are "Not supported". A saved one
  connects as any other.
- It does not ask for a password that a saved connection lacks, and it does not run an agent: NetworkManager stores the password
  it is given.
- The length of a password is counted in characters, not bytes (the language has no byte length for strings): a multi-byte
  password can pass here and be refused by NetworkManager.
- Another program that asks NetworkManager for the same network (nm-applet, say) is not known to this package.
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
