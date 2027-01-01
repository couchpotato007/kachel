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
  password is `Refused`, unless the program is the secret agent (see "Questions for a password").
- The joining network is found by the name of its connection, which need not be its SSID ("Home 1" is "Home").
- The problem of an adapter is shown only on that adapter: on the bar's page, the issue of another Wi-Fi adapter is not shown.
  A VPN's issue is shown always.

## Questions for a password

NetworkManager asks its secret agent for a secret when a saved connection lacks it, or when its last one was wrong. The program is
that agent when it calls `on_question(f)` after `start()`, in `main`: `f` runs once for each question, when the question is the open
one and the running handler has ended.
Without `on_question` no agent is registered. A second call replaces `f`; `stop_questions()` refuses the open questions and
unregisters the agent.

A `Question` is `{id, kind, subject, fields, message, again, saves}`. `subject` is the name of the network or the VPN; `fields` are
the secrets asked for, each `{name, label}` (`psk` with the label "Password" for Wi-Fi, `password` and `private-key-password`
("Key password") for 802.1X, a VPN's names as they are); `message` is the server's message of a VPN, or `""`; `again` says that
the last secret was wrong; `saves` says that NetworkManager keeps the secrets of the connection now, which is where a choice starts.
`kind` is `WifiSecret`, `EnterpriseSecret` or `VpnSecret`.

The program answers with `answer(id, values, keep, cb)`: one value per field, in order. `keep` is `Save` (NetworkManager stores the
secrets) or `AskEachTime` (NetworkManager asks again next time). `cb` gets `Ok(())` once the values are handed to NetworkManager;
`Err(Password)` when a value does not fit (for `psk` the rules of the password length), and the question stays open. `refuse(id)`
answers that the user gives no secret. Kachel keeps no value: the arguments of `answer` are the only place where it is.

```kachel check
import "kachel/network"
import "kachel/shell"
import "std/option"

state asked: Option[network.Question] = None
state typed: string = ""

fn ask(q: network.Question)
  asked = Some(q)
end

fn forget()
  typed = ""
  asked = None
end

fn done(r: Result[(), network.Problem])
  match r
    Ok(_) => forget()
    Err(p) => print("not accepted: {p.text}")
  end
end

fn connect()
  match asked
    Some(q) => network.answer(q.id, [typed], network.Save, fn(r) done(r) end)
    None => ()
  end
end

fn cancel()
  match asked
    Some(q) => network.refuse(q.id)
    None => ()
  end
end

component Dialog()
  Text { text = option.unwrap_or(option.map(asked, fn(q) q.subject end), "") }
  TextField { id = "network-password", text = typed, secret = true,
    on_change = fn(t) typed = t end, on_submit = fn(t) connect() end }
end

pub fn main()
  network.start()
  network.on_question(ask)
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Dialog {})
end
```

Try it with `kachel run --headless`, which never reaches a real NetworkManager. The `TextField` is `secret = true`: the screen
shows dots, and the inspector holds no value.

Which questions come: Wi-Fi with WPA-PSK or SAE (the key `psk`), 802.1X with a password or a private key's password (not LEAP),
and a VPN's secrets. A WEP network, LEAP and other settings get no answer: NetworkManager then asks the next agent. A request that
does not allow a dialog (no interaction) gets no answer either, and neither does a network that a join of this package is making
(the join has its own password line). A caller that is not NetworkManager is refused.

Questions wait in order: `question()` is the open one, the next opens when it ends. A question for the same connection and setting
as one that is open or waiting ends the old one (NetworkManager gets `AgentCanceled`), and the new one takes its place at the end.

A question ends with an answer or a refusal; with NetworkManager's `CancelGetSecrets` (`AgentCanceled`); 115 s after it came
(`NoSecrets`, before NetworkManager's own 120 s); with NetworkManager leaving the bus; with `stop_questions()`; or with a reload, which
answers the open one with an error and does not keep its callback.

The agent registers under the identifier `kachel.network`, and NetworkManager accepts one program under it: a second one is
refused, and `answers_questions()` stays `false` in it. `answers_questions()` is `true` once NetworkManager has accepted the agent.

The choice "ask every time" has a limit. NetworkManager keeps the secrets of a connection in its store until the connection is
active; only then does this package set the flag to "ask", with an `Update` of the connection. Until that, the secret is in
NetworkManager's store also for "ask every time".

## A reload

`start()` may run again after a hot reload. It sets its handlers again and reads NetworkManager again. The joins that are not
connected yet are undone (their new connection is deleted), and the open actions lose their callbacks without a call: they
belong to the program before the reload, and a callback that printed would print in the wrong place. Its limit: a join whose
`AddAndActivateConnection` was not answered when the reload came cannot be undone, since its connection's path is not known yet.

## Addresses, DNS and routes

A saved connection is read as a `Profile` and written back as a whole. `profile_on(adapter)` gives the settings path of the
connection that is active on an adapter (`""` without one). `read_profile(id, cb)` reads one: `id` is its settings path,
`cb` gets `Ok(profile)` or a `Problem`. A profile has `ipv4` and `ipv6`, each an `Ip` with `method` (`Automatic`, `DhcpOnly`
for IPv6, `Manual`, `LinkLocal`, `Shared`, `Off`, `Ignored` for IPv6, or `OtherMethod(text)` for a method this package does not
know), `addresses` (`Address` with `address` and `prefix`), `gateway` (`""` for none), `dns`, `search`, `routes` (`Route` with
`dest`, `prefix`, `next_hop` and `metric`), `ignore_auto_dns` and `ignore_auto_routes`. `mtu` is `None` for a connection type
without one, and `0` is automatic. `access` says what may change: `MayChange`, `AsksAdmin` (an administrator's password is
asked for at the save), or `ReadOnly(reason)`, with the reason as one line, for a connection that only an administrator may
change or that another program made.

`check_profile(p)` gives the faults of a profile as a list of `Fault`s, without any call. `field` is a stable name (`ipv4.dns.2`,
`ipv6.addresses.1`, `ipv4.gateway`, `mtu`); `text` is one line that names the field in words, such as "IPv4 DNS server 2: 1.2.3
is not an IPv4 address". Address texts are read by `address_from(text)` (`192.168.1.5/24`, `192.168.1.5 255.255.255.0`, `fd00::5/64`)
and written by `address_to(a)`.

`save_profile(p, cb)` writes the profile. The callback is called once. It gives `Err` without a call to NetworkManager when:

- the profile is `ReadOnly` (`NotAllowed`, with the reason as the text);
- `check_profile` has a fault (`Invalid`, with the first fault's text);
- the connection was changed by another program since it was read (`Changed`: "another program changed the connection
  meanwhile"). Read the profile again and save the new values again;
- NetworkManager is not running or `start` was not called (`Missing`), or it leaves during the save;
- a save of the same connection is still open (`Canceled`, at once).

Otherwise the profile is written and the callback gets `Ok`. Nothing is written when nothing of the profile differs from the
connection. A save that has ended writes nothing, even when NetworkManager's answer comes late.

What is written: the fields this package knows (addresses, gateway, DNS servers, search domains, routes, the two "ignore
automatic" flags, the method and the MTU). Everything else stays as NetworkManager gave it: an unknown key in `ipv4` or `ipv6`,
a setting this package does not know, a route's `table` or an address's `label`. An address or route that was there keeps its
other entries, as long as its address and prefix (or its destination, prefix and next hop) stay the same. A DNS server or a
search domain that the profile had is not checked again by its syntax, so a server that NetworkManager accepts is kept.

NetworkManager writes the old fields (`addresses`, `routes`, `dns`) next to the new ones (`address-data`, `route-data`,
`dns-data`), and takes the old ones when both come. This package writes only the new ones. DNS servers in `dns-data` need
NetworkManager 1.42 or newer. An older NetworkManager sends only `dns`: when the profile has no DNS list, that old `dns` field
is kept when only another field changes, so a change of the MTU does not lose the servers.

`save_profile` does not change a running connection: its change takes effect at the next connect. A change that should take effect
now is made with `try_profile` and undone unless the program keeps it (see "Trials: a change that goes back").

```kachel check
import "kachel/network"
import "std/array"

fn on_read(r: Result[network.Profile, network.Problem])
  match r
    Ok(p) => add_server(p)
    Err(e) => print("cannot read: {e.text}")
  end
end

fn on_saved(r: Result[(), network.Problem])
  match r
    Ok(_) => print("saved: it takes effect at the next connect")
    Err(e) => print("not saved: {e.text}")
  end
end

fn add_server(p: network.Profile)
  let next = {p with ipv4 = {p.ipv4 with dns = array.concat(p.ipv4.dns, ["9.9.9.9"])}}
  for f in network.check_profile(next) do
    print("{f.field}: {f.text}")
  end
  network.save_profile(next, fn(r) on_saved(r) end)
end

pub fn main()
  network.start()
  for a in network.adapters() do
    let id = network.profile_on(a.id)
    if id != "" then
      network.read_profile(id, fn(r) on_read(r) end)
    end
  end
end
```

**Without `--headless` this program really writes the DNS servers of the active connection of every adapter (a new server is
added to the list, it is not replaced).** It takes effect at the next connect of that connection.

The bar's network page shows the DNS servers of the active connection in the details of a connected adapter, with "Only these",
Apply and Save (both families: an entry that the profile has in IPv4 stays in IPv4, a new one with a colon goes to IPv6). Apply is a
trial (see below); Save takes effect at the next connect.

## Trials: a change that goes back

`try_profile(p, cb)` writes a profile like `save_profile` does, with the same checks and refusals, and then applies it to the
adapters on which the connection is active. The change is a trial: it goes back after 15 s unless the program keeps it with
`keep_trial(cb)`. `take_back(cb)` undoes it at once. A connection that is not active on any adapter, or a profile without a change,
is saved as `save_profile` saves it: nothing is applied and nothing is undone.

While a trial runs, `trial()` gives `{id, name, left, survives}`: `left` is the whole seconds left (15 at once, counting down one a
second), and `survives` says whether the change also goes back when the program ends. `trial_problem()` is the problem of a way back
that failed; the next trial clears it. Without a trial `keep_trial` and `take_back` give `NotFound`; a second `try_profile` while a
trial is open, or a `save_profile` of the same connection, gives `Canceled`.

How the change goes back depends on the permission of NetworkManager's checkpoints (`checkpoint-rollback`, ADR 0122):

- With the permission `yes` the change is made under a NetworkManager checkpoint. NetworkManager rolls it back after 15 s by itself,
  also when the program ends; keeping destroys the checkpoint, taking back rolls it back. A checkpoint is not asked for with `auth`
  (that would ask for a password to undo the change) and not when the permission is `no`.
- Without a checkpoint the old settings are kept, and they are written back and applied again when the trial ends or is taken back.
  A program that ends within the 15 s leaves the new settings in place.

A reload of the program (`network.start` again) does not end a trial that runs: it goes on with what is left of its 15 s. A change that
was still being applied goes back at once. A NetworkManager that leaves during a trial ends it; without a checkpoint the new settings
stay, and `trial_problem()` says so.

Right after the start the adapters may not be read yet. `try_profile` then gives `Missing` and sends nothing, because it cannot tell
whether the connection is active: try again in a moment.

A change that cannot be applied leaves nothing changed: the callback gets the problem, and a checkpoint is destroyed. When
NetworkManager refuses a keep, its checkpoint is already gone, so it has rolled the change back: the trial ends and `keep_trial`
gets the refusal.

The example below really changes the DNS servers of the connection on `Settings/7` when it runs without `--headless`: the change
is applied, and it goes back after 15 s unless the program keeps it (it keeps it after 2 s).

```kachel check
import "kachel/network"
import "std/time"

fn on_tried(r: Result[(), network.Problem])
  match r
    Ok(_) => show_left()
    Err(e) => print("not applied: {e.text}")
  end
end

fn show_left()
  match network.trial()
    Some(t) => print("keep these settings? back in {t.left} s")
    None => print("applied, no trial is open")
  end
end

fn on_kept(r: Result[(), network.Problem])
  match r
    Ok(_) => print("kept")
    Err(e) => print("not kept: {e.text}")
  end
end

fn on_read(r: Result[network.Profile, network.Problem])
  match r
    Ok(p) => network.try_profile({p with ipv4 = {p.ipv4 with dns = ["9.9.9.9"]}}, fn(r2) on_tried(r2) end)
    Err(e) => print("cannot read: {e.text}")
  end
end

pub fn main()
  network.start()
  time.after(1s, fn() network.read_profile("/org/freedesktop/NetworkManager/Settings/7", fn(r) on_read(r) end) end)
  time.after(2s, fn() network.keep_trial(fn(r) on_kept(r) end) end)
end
```

The trial runs in the bar too: "Apply" in the DNS line tries the servers, and the page above its questions shows "Keep these settings?
Back in N s" with "Keep" and "Take back".

## Flight mode

Flight mode switches Wi-Fi and every Bluetooth adapter off, and brings back what was on when it is switched off. It is not
part of the package: a program writes it over `network` and `bluetooth`, and remembers in a file what was on, so that a
restart of the program still brings it back. Nothing is sent at the start: NetworkManager and BlueZ keep their own state.

```kachel check
import "kachel/bluetooth"
import "kachel/network"
import "std/array"
import "std/fs"
import "std/json"
import "std/time"

-- Flight mode: whether it is on, whether Wi-Fi was on when it began, and the ids of the Bluetooth adapters that were on.
type Record = {on: bool, wifi: bool, bluetooth: [string]}

let file = "{fs.state_dir()}/my-shell/flight.json"
let none: Record = {on = false, wifi = false, bluetooth = []}

-- The record of the last run, read before the first frame; a missing or broken file is flight mode off.
let remembered: Record = recall(fs.read(file))
state record: Record = remembered
-- The switches that are not answered yet.
state pending: int = 0

fn recall(text: Result[string, string]): Record
  match text
    Ok(t) => decoded(t)
    Err(_) => none
  end
end

fn decoded(t: string): Record
  let r: Result[Record, string] = json.decode(t)
  match r
    Ok(v) => v
    Err(_) => none
  end
end

fn remember()
  fs.write(file, json.encode(record), written)
end

fn written(r: Result[(), string])
  match r
    Ok(_) => ()
    Err(why) => print("the flight mode is not remembered: {why}")
  end
end

fn report_net(r: Result[(), network.Problem])
  pending = pending - 1
  match r
    Ok(_) => ()
    Err(p) => print(p.text)
  end
end

fn report_bt(r: Result[(), bluetooth.Problem])
  pending = pending - 1
  match r
    Ok(_) => ()
    Err(p) => print(p.text)
  end
end

-- Counted before the call, since an answer may come at once.
fn switch_wifi(on: bool)
  pending = pending + 1
  network.set_wifi(on, report_net)
end

fn switch_bluetooth(id: string, on: bool)
  pending = pending + 1
  bluetooth.set_on(id, on, report_bt)
end

-- Flight mode on remembers what is on and writes it first; off brings back what was remembered and is off now.
-- Nothing is done while switches are under way: what `wifi_on` and the adapters say is not true yet.
fn flight_set(on: bool)
  if on != record.on and pending == 0 then
    if on then
      let ids = array.map(array.filter(bluetooth.adapters(), fn(a) a.on end), fn(a) a.id end)
      record = {on = true, wifi = network.wifi_on(), bluetooth = ids}
      remember()
      if record.wifi then switch_wifi(false) end
      for id in ids do switch_bluetooth(id, false) end
    else
      record = {on = false, wifi = record.wifi, bluetooth = record.bluetooth}
      remember()
      if record.wifi and not network.wifi_on() then switch_wifi(true) end
      for a in bluetooth.adapters() do
        if not a.on and array.contains(record.bluetooth, a.id) then switch_bluetooth(a.id, true) end
      end
    end
  end
end

pub fn main()
  -- A reload drops the callbacks that are under way.
  pending = 0
  network.start()
  bluetooth.start()
  time.after(100ms, fn() flight_set(true) end)
  time.after(1000ms, fn() flight_set(false) end)
end
```

The record is written before the calls are sent, so a shell that ends in between still knows what was on. A switch that is
refused is printed here; a real program shows it. Flight mode stays on when the user switches Wi-Fi on by hand meanwhile: that
radio then stays as it is when flight mode goes off.

## Hidden networks

A hidden network does not send its name, so the scan does not show it. `join_hidden(adapter, name, security, callback)` joins it by
its name: `adapter` is the Wi-Fi adapter's id (`""` for the first one), and `security` is what the user chose, since no access point
tells it: `NoPassword` (open, or OWE), `WpaPassword(password)`, `SaePassword(password)`, or `Login(login)` (see "Enterprise networks").
The name is 1 to 32 bytes, and the passwords are checked as for `join`; a problem is sent back before any call.

The connection is a join like `join`: it stays saved only once it has connected, and a failure, a cancel or another action
on its adapter undoes it. NetworkManager's reason 53 (the network is not in range) is `NotFound`, with "the network is not in range".

```
network.join_hidden("", "Cafe", network.WpaPassword(password), fn(r) print("hidden {outcome(r)}") end)
```

The sample bar has the row "Hidden network" under the list: a name, a password and Join.

## Enterprise networks

An enterprise network (802.1X, `WPA-EAP`) needs a login. `network.login` is the login with the usual defaults: PEAP with MSCHAPv2,
the system's certificate authorities and no domain. Set the fields that differ:

- `method`: `Peap`, `Ttls` or `Tls`. PEAP and TTLS take `user` and `password`; `inner` is the inner method (`Mschapv2`, `Gtc`, or `Pap`
  for TTLS only). `anonymous` is the outer identity, optional.
- `authority`: `System` (the system's certificate authorities), `File(path)` (one certificate file, an absolute path) or `Unchecked`.
  `domain` is the name the certificate must match, optional.
- `Tls` takes `user` (the identity, optional), `certificate` and `private_key` (absolute paths of the client certificate and its key),
  and `key_password` when the key is encrypted.

`join_enterprise(adapter, name, login, callback)` joins a network the scan shows. `login_problems(login)` gives the faults (a field
name and a text) without any call: a missing user name, password, certificate or key, a path that is not absolute, and PAP in PEAP.
`login_warnings(login)` gives the warnings to show: "The server is not checked" for `Unchecked` and for the system's authorities
without a domain (any certificate of a public authority is accepted), and a PAP password in a tunnel that is not checked.

```
network.join_enterprise("", "Office", {network.login with user = "anna", password = password}, fn(r) print("office {outcome(r)}") end)
```

A failure has the kind `Password` when NetworkManager's reason is 7, 8 or 11: "the user name, password or certificate is wrong". It
does not say which, since NetworkManager does not tell a certificate apart from a password. A reason 9 or 10 (the supplicant could not
start the login, for example a certificate file it cannot read) is `Refused` with "could not connect".

A join of this package answers no question: while an 802.1X join runs, NetworkManager's request for its password gets no answer from
this program (ADR 0122). The password is in the arguments of the call only; no state, problem, warning or print holds it.

The bar's Office line (a click on an enterprise network) has a user name field above the password, and the warnings of the login in the
quiet colour below it. The user name stays while the line is open; the password is cleared on Join and on leaving the page.

`join` of an enterprise network is still `Unsupported`, with the text that names `join_enterprise`.

## Hotspot

The computer can share one Wi-Fi adapter as an access point with a password: `hotspot_ability(adapter)` tells whether it can, and
`open_hotspot(adapter, {name, password, band}, cb)` starts it. `adapter` is the adapter's id (`""` for the first Wi-Fi adapter).
`hotspot()` is the hotspot: the one that is on or starting, else the saved one, with `{id, adapter, name, band, on, starting}`.
`close_hotspot(cb)` ends it; the saved connection stays. A join on the adapter of an open hotspot ends the hotspot too:
NetworkManager deactivates it for the new connection of that device, and its saved connection stays (not checked on real hardware).
`hotspot_bands(adapter)` lists `Any`, `Ghz2` and `Ghz5` for the bands the adapter names.

`hotspot_ability` gives `Able`, `EndsWifi(name)` (it can, but the adapter is on the Wi-Fi network `name`, which ends: one radio does one
role), or `Unable(reason)` with the reason as one line. It reads only and sends nothing. Before the adapter and the permission are read
it is `Unable`, never `Able`.

`open_hotspot` checks before any call, in this order: the name is 1 to 32 bytes; the password is 8 to 63 bytes, as NetworkManager counts them (`""` keeps the
password of the saved hotspot); the adapter is a Wi-Fi one that `hotspot_ability` allows (else `Unsupported` with the reason); the band
is one of the adapter's; no hotspot runs on another adapter, and none is starting on this one. A second press while it starts is
refused ("the hotspot is already starting"); a press while it is on changes the name or password and starts it again. The saved hotspot
is one connection of this package, found by its uuid (its name is the id it was given, `Kachel hotspot` when it is made, so a renamed one
stays ours and a copy is not): it is updated and activated, or added and activated. A failure
after NetworkManager accepted it is `issue()`; a first hotspot that failed is deleted again. `close_hotspot` while it starts cancels the
open action: a call without an answer yet gets `Canceled`, and its late answer is undone.

The password is an argument only: no state, problem, issue or print holds it. The permission to share is `wifi.share.protected`
(`GetPermissions`): with `no`, the ability is `Unable`.

```kachel check
import "kachel/network"

fn opened(r: Result[(), network.Problem])
  match r
    Ok(_) => print("the hotspot is up")
    Err(p) => print("no hotspot: {p.text}")
  end
end

pub fn main()
  network.start()
  match network.hotspot_ability("")
    network.Able => network.open_hotspot("", {name = "Kachel", password = "a long secret", band = network.Any}, fn(r) opened(r) end)
    network.EndsWifi(name) => print("this would end the Wi-Fi network {name}")
    network.Unable(reason) => print("no hotspot: {reason}")
  end
end
```

**Without `--headless` this program really opens a hotspot on the first Wi-Fi adapter.**

The sample bar's Wi-Fi page has a "Hotspot" row at its end, for the chosen Wi-Fi adapter: Open shows the name and the password field
(a secret field), and Start. "Ends the connection to NAME" shows above Start when it ends a network; a reason shows in place of the
button when the adapter cannot. The row is hidden while the adapter does not report its capabilities.

Not checked on real hardware: a phone that joins the hotspot, the RSN or WPA settings of a real adapter, and the sharing (dnsmasq and
the firewall) on a real machine. The golden cases are `run/network_hotspot` (a fake NetworkManager with the hotspot, the reasons, a
sharing failure and a close) and `inspect/bar_hotspot` (the row).

## Other settings of a connection

`kachel/network` reads and writes these fields of a saved connection through `save_profile` (and `try_profile` for a change
that touches the link): the name (`connection.id`), `autoconnect` (absent is on), `autoconnect-priority` (-999 to 999, 0 is
the default), `metered` (`Guess`, `Yes`, `No`), the hardware address (`Default`, `Real` = `permanent`, `Random`, `Stable`,
`PerNetwork` = `stable-ssid` for Wi-Fi only, or a fixed `Address`), and the proxy: `NoProxy`, `Discover` (automatic, by WPAD),
`Script` (automatic with a PAC address). NetworkManager has no fixed proxy host and port, so none can be set. A PAC script is
kept as `OtherProxy`. The hardware address is written to `assigned-mac-address` and the deprecated `cloned-mac-address` is
dropped when it is written.

The connections are listed by `connections()`: a cable, a Wi-Fi network, a hotspot (ours, by its uuid) and a VPN, each with
whether it is active. The `name` of every one is its connection id (`connection.id`, the name NetworkManager shows), not the SSID
of a Wi-Fi network; the path is `id`.

```kachel check
import "kachel/network"

fn saved(r: Result[(), network.Problem])
  match r
    Ok(_) => print("saved")
    Err(p) => print("not saved: {p.text}")
  end
end

fn changed(r: Result[network.Profile, network.Problem])
  match r
    Ok(p) => network.save_profile({p with autoconnect = false}, fn(s) saved(s) end)
    Err(p) => print("not read: {p.text}")
  end
end

pub fn main()
  network.start()
  for c in network.connections() do
    print("{c.name} {c.kind} active={c.active}")
  end
  network.read_profile("/org/freedesktop/NetworkManager/Settings/7", fn(r) changed(r) end)
end
```

**Without `--headless` this program really turns off "connect automatically" on the connection `Settings/7`.** Run it with
`kachel run --headless` first: it never reaches a real NetworkManager.

- `copy_connection(id, name, callback)` saves a copy under a new name with a new uuid and gives the new path. The copy has no
  password: NetworkManager does not return secrets, so the copy asks for one when it connects (through the secret agent).
- `remove_connection(id, callback)` deletes a saved connection. It asks nothing: the program asks first.
- `add_cable(name, callback)` and `add_cable_on(adapter, name, callback)` add a wired connection with automatic addresses, bound
  to no adapter or to an adapter by its interface name.
- `connect_with(id, adapter, callback)` activates a saved connection of any kind. A Wi-Fi network or a cable goes to `adapter`
  (`""` is no adapter, `NoAdapter`). A VPN is activated by its path, and the adapter is ignored (`""` is allowed). Our hotspot is a
  hotspot action: its adapter must be able to share, only one hotspot runs, and a second press while it starts is refused as
  "the hotspot is already starting", exactly as `open_hotspot`; its failure is the hotspot's (`close_hotspot` and the reload follow
  the hotspot rules).
- `set_password(id, password, callback)` sets the Wi-Fi password of a saved network without joining it again. The password is
  WPA-PSK or SAE text of 8 to 63 bytes (`password_fault`, as for a hotspot: NetworkManager counts bytes). Its flags (`psk-flags`)
  are written as 0, so NetworkManager stores the password itself: a flag of 1 (an agent owns it) or 2 (ask each time) would
  keep nothing of the new one, as "Save" of a question does. The password is in no state, print or problem text. A connection
  without a WPA key is `Invalid`.

A second copy, remove, add or password while the first one is unanswered is `Canceled` at once and changes nothing: the changes
of connections share one open call. A copy, remove or password of a connection that is being saved or tried is `Canceled` too,
and so is a save or a trial (`save_profile`, `try_profile`) while a password or another change of connections is open: the
password's read would be overwritten by an older one.

## VPN

A saved VPN is listed under "VPN" on the network page, and `set_vpn(id, on, cb)` switches it; `id` is the connection's settings
path, as for the other connections. `vpns()` lists the saved VPNs with `on` and `joining`.

An import adds a connection and does not activate it; the callback gets the settings path of the new connection.

- `import_vpn(path, cb)` takes the kind from the ending: `.ovpn` is OpenVPN, `.conf` is WireGuard. Another ending is `Invalid`.
- `import_openvpn(path, cb)` takes `.ovpn` or `.conf` and lets nmcli import the file. The call goes to the service `org.kachel.Nmcli`
  (`docs/guides/dbus.md`, "Fakes and the real bus"), which starts `nmcli connection import type openvpn file PATH` only in a run that
  talks to the real system bus and is not headless; nmcli is stopped after 9 s. `~/` is the home directory. A missing plugin is
  `NoPlugin`, a missing nmcli is `NoProgram`, and a file that nmcli refuses is `Refused` with nmcli's first line.
- `import_wireguard(path, cb)` reads a `NAME.conf` file the way NetworkManager reads a wg-quick file: the name is the
  file's name without `.conf` (at most 15 bytes); keys may be written in any case; `#` comments, several values
  separated by commas, and `Table`, `PreUp` and the like are read as NetworkManager reads them; `Address` and `DNS` are
  also split at white space, as wg-quick does, where NetworkManager reads one word (`DNS = 10.8.0.1 corp.example` gives
  a server and a search domain); an address without a prefix is /32 or /128. A fault names its line, as in `line 7:
  AllowedIPs: 10.0.0.300/32 is not an address`. A key is in no text, no fault and no problem. Two peers with one public
  key are a fault at the second `PublicKey` line, and in a record at `peers.2.public_key`.
  `add_wireguard(w, cb)` adds a record; a saved connection of the same name is `Refused`.
- `read_wireguard(id, cb)` gives the record without its secrets: `private_key` and the preshared keys are `""`.
  `save_wireguard(id, w, cb)` writes the record into the stored connection: the IP settings, DNS, search domains, route table, MTU,
  the ports and the peers. Everything the record does not name stays as NetworkManager has it. A connection that is up is `Refused`:
  take it down to change it. An empty secret keeps the stored one, so a preshared key is removed only by removing its peer, and a
  changed public key needs its preshared key again. A secret that is given is stored with its flags at 0.

A second import, add or save of a connection while one is open is `Canceled`, and the other changes of connections wait for it (the
same rule as copies and removals). NetworkManager leaving ends an open one with `Missing`; a reload drops it.

An OpenVPN connection asks for its password through the agent, as a Wi-Fi network does (see "Questions for a password"). The fields of
a VPN are the names that its `secrets` hints give. A VPN whose plugin is not installed, when it is activated (`set_vpn`, or a connect
of it), is `NoPlugin`, and its text names the plugin.

The sample bar lists the VPNs on its network page, with a row "Import a VPN": a path to a `.ovpn` or `.conf` file and "Import".
The golden cases are `run/network_wireguard`, `run/network_openvpn` and `inspect/bar_vpn_import`; the bus is tested in
`crates/kachel-cli/tests/network_vpn.rs`.

What is not there: no generation of WireGuard keys, no editing of OpenVPN settings, no other VPN types (IPsec, PPTP), and the package
does not read the certificate or key files that an OpenVPN file names: nmcli decides what it keeps.

Not checked on real hardware: a WireGuard tunnel that comes up, an OpenVPN connection with a real plugin, and a real password question
of a VPN.

## What it does not do

- It does not ask for a password by itself: NetworkManager asks its secret agent, and only a program with `on_question` answers
  (see "Questions for a password"). It stores no password: NetworkManager does.
- It applies a change to a running connection only as a trial (`try_profile`) that goes back unless it is kept. `save_profile` takes
  effect at the next connect. Addresses, routes and the MTU are read and saved by `save_profile` and `try_profile`, but the bar's page
  changes only the DNS servers and "Only these".
- It does not join a WEP network, and it does not store or change the login of an enterprise network: a join with `join_enterprise` keeps
  its connection only once it has connected, and `join` of an enterprise network is `Unsupported` (see "Enterprise networks"). A saved
  enterprise network connects as any other.
- It writes a saved connection only in these ways: `save_profile` (see "Addresses, DNS and routes"), the flag that asks
  for a secret in "Questions for a password", `set_password`, and `copy_connection`, `add_cable` and `remove_connection` (see "Other settings
  of a connection"). It never deletes a setting or a key that it does not know.
- The length of a password is counted in bytes (`dbus.bytes_len`), as NetworkManager counts it; a multi-byte password is
  checked by its bytes. A Wi-Fi password is written with `psk-flags` 0 (see "Other settings of a connection").
- Another program that asks NetworkManager for the same network (nm-applet, say) is not known to this package.
- Nothing of "Hidden networks" and "Enterprise networks" is checked on real hardware: no 802.1X server and no hidden access point.
- Hidden networks (no name; `join_hidden` joins one) and networks whose name is not UTF-8 are left out of the list.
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

## A fake to start from

The least fake of `kachel/network` is NetworkManager on the system bus: its root with `Devices` and the active
connection, one Wi-Fi device in state 100 (`State`) with its `ActiveAccessPoint`, and the access point and the active
connection that name it. `link()` needs that active access point. With `network.start()` and one tick, the file below
makes `link wifi Home 3`. The golden cases `run/network_link` (events, more networks) and `run/network_wireguard`
have the full fakes.

```json
{"services": {"org.freedesktop.NetworkManager": {"bus": "system", "objects": {
  "/org/freedesktop/NetworkManager": {
    "org.freedesktop.NetworkManager": {"properties": {
      "WirelessEnabled": {"Bool": true},
      "Devices": {"Array": ["o", [{"Path": "/org/freedesktop/NetworkManager/Devices/1"}]]},
      "ActiveConnections": {"Array": ["o", [{"Path": "/org/freedesktop/NetworkManager/ActiveConnection/1"}]]},
      "PrimaryConnection": {"Path": "/org/freedesktop/NetworkManager/ActiveConnection/1"},
      "PrimaryConnectionType": {"Str": "802-11-wireless"}}},
    "org.freedesktop.DBus.Properties": {"methods": {"Set": {"answer": []}}}
  },
  "/org/freedesktop/NetworkManager/Devices/1": {
    "org.freedesktop.NetworkManager.Device": {"properties": {
      "DeviceType": {"UInt32": 2}, "State": {"UInt32": 100},
      "ActiveConnection": {"Path": "/org/freedesktop/NetworkManager/ActiveConnection/1"}}},
    "org.freedesktop.NetworkManager.Device.Wireless": {"properties": {
      "AccessPoints": {"Array": ["o", [{"Path": "/org/freedesktop/NetworkManager/AccessPoints/1"}]]},
      "ActiveAccessPoint": {"Path": "/org/freedesktop/NetworkManager/AccessPoints/1"}}}
  },
  "/org/freedesktop/NetworkManager/AccessPoints/1": {
    "org.freedesktop.NetworkManager.AccessPoint": {"properties": {
      "Ssid": {"Bytes": "SG9tZQ=="}, "Strength": {"Byte": 70}, "Flags": {"UInt32": 1},
      "WpaFlags": {"UInt32": 0}, "RsnFlags": {"UInt32": 256}}}
  },
  "/org/freedesktop/NetworkManager/ActiveConnection/1": {
    "org.freedesktop.NetworkManager.Connection.Active": {"properties": {
      "Id": {"Str": "Home"}, "Type": {"Str": "802-11-wireless"},
      "Connection": {"Path": "/org/freedesktop/NetworkManager/Settings/1"}, "State": {"UInt32": 2}}}
  }
}}}}
```

## What is not checked on real hardware

The golden cases and the package tests use the fake only: no real NetworkManager, no real adapter, and no private bus. The
behaviour against a real NetworkManager (its answers to a join of a real network, the reasons it gives for a real failure, and the
details of a real Wi-Fi adapter) is not checked here. Enterprise Wi-Fi (802.1X) against a real RADIUS server, with its login and
its certificate check, and a hotspot that a real phone joins are not checked either (see "Enterprise networks" and "Hotspot").
