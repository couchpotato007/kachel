# Network

`kachel/network` gives the network of the computer through NetworkManager: its adapters, wired and Wi-Fi, each with its state;
the Wi-Fi networks around each Wi-Fi adapter; the saved VPNs; the details of a connected adapter; and the actions on them. It
reads NetworkManager over `kachel/dbus` (ADR 0121, #301, #303, #323). A program that wants a question of the user, such as a
password that NetworkManager asks for, writes its own page for it; the package only asks.

## A whole program

```kachel check
import "kachel/network"
import "std/time"

fn show()
  for a in network.adapters() do
    print("adapter {a.name} wifi {a.wifi} connection {a.connection}")
  end
  for n in network.networks() do
    print("network {n.name} bars {n.bars}")
  end
end

pub fn main()
  network.start()
  time.after(100ms, fn() show() end)
  time.after(200ms, fn() network.scan() end)
  time.after(800ms, fn() show() end)
end
```

Try it with `kachel run --headless`, which never reaches a real NetworkManager (see "Trying it without NetworkManager").
**Without `--headless` this program really asks NetworkManager for a new scan of the Wi-Fi adapter.**

## Start

`network.start()` is called once in `main`. It reads NetworkManager on the system bus and follows it: when NetworkManager
appears, its objects are read again; when it goes, the lists are empty, the link is `None` and nothing is kept. Before `start`
the lists are empty as well, and `available()` is false. A hot reload is described in "A reload" below.

## What it gives

- `adapters()` lists every wired and Wi-Fi adapter, in NetworkManager's order. An `Adapter` is `{id, name, wifi, status, connection}`:
  `id` is its device path (the key of every `_on` function below), `name` its interface (`wlan0`, `eth0`), `status` an
  `AdapterStatus` (`Unmanaged`, `Unavailable`, `Idle`, `Connecting`, `Connected`), and `connection` the network it is on, or the
  name of its connection, `""` for none. A bridge or a similar device is not listed.
- `details(adapter)` gives `Some(Details)` only while the adapter is `Connected`: `addresses` (IPv4 first, then IPv6, as
  `192.168.1.5/24`), `gateways`, `dns`, `speed` (Mbit/s; for Wi-Fi the bit rate), `signal` (percent, Wi-Fi only), `band`
  (`2.4 GHz`, `5 GHz` or `6 GHz`, Wi-Fi only) and `hardware` (the hardware address). A value that is missing is empty or `None`.
- `link()`: `None` without NetworkManager on the system bus; else `Cable`, `Wifi({name, bars})`, `Joining(name)` or `Offline`.
  A machine on a cable is `Cable` when its primary connection is wired; else the first connected Wi-Fi adapter gives `Wifi`.
- `has_wifi()`, `wifi_on()` and `wifi_blocked()` tell about the Wi-Fi adapters, their radio and a hardware switch.
- `networks_on(adapter)` (and `networks()` for the first Wi-Fi adapter) gives the Wi-Fi networks in range of one adapter, each with
  `name`, `bars`, `secured`, `enterprise`, `known` (saved), `connected`, `joining`, `supported` (this package can join it) and
  `min_password` (8 for WPA-PSK, 1 for SAE, 0 for none).
- `vpns()` gives the saved VPNs, each with `id` (its settings path), `name`, `on` and `joining`.
- `joining_on(adapter)` (and `joining()`) is the network of our join on that adapter, from the call to its end.
- `issue()` is the last action of ours that failed after NetworkManager had accepted it: `{subject, adapter, problem}`, where
  `subject` is a network's or a VPN's name, `adapter` the adapter's id (`""` for a VPN), and `problem` a `Problem`. It stays until
  the next action on that adapter (or VPN).
- Actions, each with a callback that gets `Ok(())` or `Err(Problem)`. Every one has a form for one adapter with `_on`:
  `join(name, password, cb)` and `join_on(adapter, name, password, cb)` join a network that is not saved (`""` for an open one);
  `connect(name, cb)` and `connect_on(adapter, name, cb)` connect a saved one; `disconnect(cb)` and `disconnect_on(adapter, cb)`
  disconnect; `cancel_join()` and `cancel_join_on(adapter)` end our join. `forget(name, cb)` deletes the saved connections of a
  name; `set_vpn(id, on, cb)` switches a VPN; `set_wifi(on, cb)` switches the radio of all Wi-Fi adapters.
- `scan()` and `scan_on(adapter)` ask for a new scan. They give no answer: a refusal has nothing to show.
- The password is a parameter only: no state, print or text holds it.

## Errors

A failed action gives a `Problem`: its `kind` and its `text`, one line that a program can show. The kinds are values of `Kind`:

- `Missing`: NetworkManager is not on the bus, or `start` was not called. No call is made.
- `NoAdapter`: no such adapter, or a Wi-Fi action on a cable adapter. No call is made.
- `NotFound`: no such network, saved connection or VPN. No call is made.
- `Password`: the password is wrong (NetworkManager's reason 7), or it does not fit the network before a call (too short, or not 64
  hex digits for a key). Its text says so: "wrong password" for the answer.
- `Unsupported`: an enterprise network (a user name is needed) or a WEP network. The text says why. No call is made.
- `Canceled`: another action, or `cancel_join`, ended the action. A program shows nothing for it.
- `NotAllowed`, `TimedOut`, `Refused`: the answer of the call, sorted by the kinds of `kachel/dbus`; `Refused` is any other refusal.

A join that NetworkManager does not connect is undone: its new connection is deleted, so a failure or a cancel keeps nothing
saved. A second action on the same adapter ends the open one of that adapter, and only that one: the join on another adapter goes on.

## Adapters

With two or more adapters the bar's page lists a line for each, and a click on a line chooses the adapter: the networks, the join,
the connect, the disconnect, the cancel and the scan then act on it. Nothing chosen means the first Wi-Fi adapter. A cable can be
chosen too; its page shows the details and a Disconnect, and no list. A program does the same with the `_on` forms, and gets the
adapters from `adapters()`.

## Details

The bar's page has a row "Details" for the chosen adapter while it is connected. It is closed at first; open, it shows a line for
each value the adapter has: Address, Gateway, DNS, Speed, Signal, Band and Hardware. A value that is missing has no line, and a
cable has no signal and no band.

## The rules

- A known network that is not connected is connected through its saved connection; a new one is joined (see below).
- A join: the key management comes from the flags of the strongest access point with the name: WPA-PSK (bit 0x100 of WPA or RSN),
  then SAE (0x400 of RSN), then OWE (0x800, no password); an open network has no security settings. Enterprise without PSK or
  SAE, and WEP, are `Unsupported`. The settings sent are the key management and `psk` only; NetworkManager fills in the rest.
- A joined network is saved by NetworkManager at once, but it stays only once it has connected: a failure, a cancel, or another
  action on its adapter deletes its connection. A cancel before NetworkManager's answer is undone by the late answer.
- While a join runs, its network is not known. A device state 30 ends the join only after a state from 40 to 100 came for it.
- A join's failure with reason 7 is `Password` with "wrong password", with 8 or 11 "no answer; check the password" (also
  `Password`); other reasons give a text as well.
- A failed action gives a text: a switch between two networks is not a failure.
- Forgetting a name deletes all its saved connections, one call each; a refusal of one is the answer of the callback.
- A VPN is switched on by activating its saved connection, and off by deactivating its active connection. A VPN that needs a
  password is `Refused` for now: the secret agent is not in this package.
- The joining network is found by the name of its connection, which need not be its SSID ("Home 1" is "Home").
- The problem of an adapter is shown only on that adapter: on the bar's page, the issue of another Wi-Fi adapter is not shown.
  A VPN's issue is shown always.

## A reload

`start()` may run again after a hot reload. It sets its handlers again and reads NetworkManager again. The joins that are not
connected yet are undone (their new connection is deleted), and the open actions lose their callbacks without a call: they
belong to the program before the reload, and a callback that printed would print in the wrong place. Its limit: a join whose
`AddAndActivateConnection` was not answered when the reload came cannot be undone, since its connection's path is not known yet.

## What it does not do

- It does not ask for a password that a saved connection lacks, and it does not run an agent: NetworkManager stores the password
  it is given. A VPN that needs a password says so.
- It does not join an enterprise network (802.1X with a user name) or a WEP network: they are `Unsupported`. A saved one connects
  as any other.
- The length of a password is counted in characters, not bytes (the language has no byte length for strings): a multi-byte
  password can pass here and be refused by NetworkManager.
- Another program that asks NetworkManager for the same network (nm-applet, say) is not known to this package.
- Hidden networks (no name) and networks whose name is not UTF-8 are left out of the list.
- `scan` has no callback: a refusal is not reported.
- The bar's network button is there only while `network.link()` is known, so a machine without NetworkManager shows no button.

## Trying it without NetworkManager

The golden cases run the package on a fake NetworkManager: `tests/golden/run/network_values` (the values of every adapter and
network, the details, and a change on the timeline), `tests/golden/inspect/bar_network_adapters` (the page with four adapters:
the lines, the choice, a join on the second Wi-Fi adapter that fails, a cable with its details open and closed), and
`tests/golden/inspect/bar_network` (the page with the networks, the states, the actions, and the orphaned problem). Each fake is a
`dbus.json` with the objects of NetworkManager and the events on the fake clock; it is the same format as the fakes of `kachel/bluetooth`.

```sh
kachel run --headless --fake time=tests/golden/inspect/bar_network_adapters/clock.json \
  --fake niri=tests/golden/inspect/bar_network_adapters/niri.json \
  --fake dbus=tests/golden/inspect/bar_network_adapters/dbus.json examples/bar
```

## What is not checked on real hardware

The golden cases and the package tests use the fake only: no real NetworkManager, no real adapter, and no private bus. The
behaviour against a real NetworkManager (its answers to a join of a real network, the reasons it gives for a real failure, and the
details of a real Wi-Fi adapter) is not checked here.
