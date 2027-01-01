# Bluetooth

`kachel/bluetooth` gives the Bluetooth adapters of the computer, their devices, the actions on them (on, visibility, name,
connect, trust, block), the search for new devices, and the pairing of one. It reads BlueZ over `kachel/dbus` (ADR 0121, #320, #321). A program that wants a question
of the user, such as a code to confirm, writes its own page for it; the package only asks.

## A whole program

```kachel check
import "kachel/bluetooth"
import "std/time"

fn kind_shown(k: bluetooth.Kind): bool
  match k
    bluetooth.Canceled => false
    _ => true
  end
end

fn report(r: Result[(), bluetooth.Problem])
  match r
    Ok(_) => print("done")
    Err(problem) => if kind_shown(problem.kind) then print(problem.text) end
  end
end

fn show()
  for a in bluetooth.adapters() do
    print("adapter {a.name} on {a.on}")
  end
  for d in bluetooth.devices() do
    print("device {d.name} connected {d.connected}")
  end
  for f in bluetooth.found() do
    print("found {f.name}")
  end
end

pub fn main()
  bluetooth.start()
  time.after(100ms, fn() show() end)
  time.after(200ms, fn() bluetooth.search("", report) end)
  time.after(800ms, fn() show() end)
  time.after(900ms, fn() bluetooth.stop_search("") end)
end
```

Try it with `kachel run --headless`, which never reaches a real BlueZ (see "Trying it without a Bluetooth adapter").
**Without `--headless` this program really starts a search for devices on the computer's adapter.**

## Start

`bluetooth.start()` is called once in `main`. It reads the adapters and devices that BlueZ has on the system bus, and follows
BlueZ: when BlueZ appears, its objects are read again; when it goes, nothing is kept and no action is ours any more. A hot
reload is described in "A reload" below.

The lists are empty before `start`, as they are without BlueZ. `available()` tells whether BlueZ is on the system bus. Without it every list is
empty, `adapter()` is `None`, and nothing is printed.

## What it gives

- `adapters()` lists the adapters, sorted by their object path. `adapter()` is the first one, or `None`. An `Adapter` is
  `{id, name, on, blocked, searching, visible}`: `on` is its power, `blocked` tells that a switch or the radio kill switch holds it
  (`off-blocked`), `searching` tells that a search of ours runs on it, and `visible` tells that other devices see it (BlueZ's `Discoverable`).
- `devices()` lists the paired devices of all adapters, and the blocked ones that are not paired, connected first, then by name, then
  by id. A `Device` is `{id, adapter, name, icon, kind, address, known, connected, trusted, blocked, busy, battery, signal}`: `id` is its
  object path, `adapter` the path of its adapter, `kind` a word of its icon (`headset`, `headphones`, `speaker`, `keyboard`, `mouse`,
  `gamepad`, `tablet`, `phone`, `computer`, `camera`, `printer`, `display`, else `other`), `busy` tells that an action of ours runs on it,
  `battery` is `Option[int]` (percent, while BlueZ has the battery interface of the device), and `signal` is `Option[int]` (dBm, while BlueZ
  gives one: see "Visibility, names, trust and block"). The same headset known to two adapters is two entries.
- `found()` lists the new devices that the searches found: not paired, not blocked, and with BlueZ's `Name` (a device without one is not
  listed); `clear_found()` empties the list.
- `search(adapter, callback)` and `stop_search(adapter)` search for new devices on one adapter.
- `set_on(adapter, on, callback)`, `connect(path, callback)`, `disconnect(path, callback)` and `remove(path, callback)` act.
- `set_visible(adapter, how, callback)`, `set_name(adapter, name, callback)`, `rename(path, name, callback)`,
  `set_trusted(path, on, callback)` and `set_blocked(path, on, callback)` change the visibility, the names, the trust and the block;
  see the section below.
- `pairing()`, `pair(path, callback)`, `confirm()`, `enter(code)` and `refuse()` pair a device; see "Pairing with a code".
  `allow_pairing(on, callback)` and `pairing_allowed()` let other devices pair with this computer; see "Pairings from outside".

An adapter is named by its `id`. `""` names the first adapter. A device is named by its `id` (its object path).

Each action runs its callback exactly once, with `Ok(())` or `Err(problem)`. A second action on a device that is busy is
refused with `Busy` and nothing is sent. A name that is not there is refused without a call: `no such adapter` and
`no such device`.

## Errors

A `Problem` is `{kind: Kind, text: string}`. The `text` is one line, fit to show. The `kind` is for the program to match:

| Kind | When | Text (example) |
|---|---|---|
| `Missing` | BlueZ is not on the system bus, or `start` was not called | `no Bluetooth adapter` |
| `NotAllowed` | the system or its permissions refuse | `could not connect` |
| `TimedOut` | the answer did not come in time | `could not switch on` |
| `Refused` | any other answer of BlueZ, a name that is not there, a visibility without a time, a code that is not valid or nothing to type, or allowing that failed | `Bluetooth is off`, `no such adapter`, `no such device`, `no time given`, `a PIN has 1 to 16 characters`, `a passkey is up to 6 digits`, `nothing to type`, `could not allow pairings` |
| `Blocked` | a switch or the radio kill switch holds the adapter, or the device is blocked (`connect` and `pair` refuse it) | `blocked by a switch or rfkill`, `the device is blocked` |
| `Busy` | BlueZ is busy with another action, the device is busy, a pairing runs, or a visibility of the same adapter is open | `busy` |
| `Unreachable` | the device does not answer (out of range, switched off, page timeout), or its adapter went during the action | `not in range or switched off`, `no such adapter` |
| `PairingFailed` | the pairing did not succeed | `the pairing failed`, `the device refused the pairing`, `the device did not answer`, `nobody confirmed the code`, `nobody typed the code` |
| `Canceled` | the user refused the pairing with `refuse` | `the pairing was refused` |

`Canceled` is a choice of the user, not a failure. A program shows nothing for it, as the program above does.

The texts above are the ones of the package, never the message of BlueZ (its message is only read to tell a page timeout); the rules are checked by the `test`s of `kachel/bluetooth` itself.

```
match problem.kind
  bluetooth.Missing => print("no Bluetooth here")
  bluetooth.Canceled => ()
  _ => print(problem.text)
end
```

A D-Bus error of a call is sorted into the same kinds by `kachel/dbus` (`dbus.failure`), except the ones the package names
itself above: a BlueZ that is not ready is `Refused` with `Bluetooth is off`, and no reply is `Unreachable`.

## Visibility, names, trust and block

`set_visible(adapter, how, callback)` takes `how` as `Hidden`, `Always` or `For(d)`:

- `Hidden` sets `Discoverable` to false. Nothing else.
- `Always` sets BlueZ's `DiscoverableTimeout` to 0, which BlueZ reads as no limit, and then `Discoverable` to true. The first failure ends
  the action, and the second call is not sent.
- `For(d)` does the same with the timeout `d`, rounded up to whole seconds. A time of zero or less is refused with `no time given`, nothing
  is sent, because 0 would mean always.

An adapter that is off is refused with `Bluetooth is off`, nothing sent. A second visibility of the same adapter while one is open is `Busy`,
and nothing is sent: a `Hidden` between the two calls of `Always` or `For` would be undone by the second. An adapter that goes between the two
calls ends the action with `Unreachable` (`no such adapter`). A failure says `could not change the visibility`.

The adapters are known a moment after `start`, so a program acts on a press of the user, or later as here:

```kachel check
import "kachel/bluetooth"
import "std/time"

fn visible(r: Result[(), bluetooth.Problem])
  match r
    Ok(_) => print("visible for 90 s")
    Err(problem) => print(problem.text)
  end
end

pub fn main()
  bluetooth.start()
  time.after(1s, fn() bluetooth.set_visible("", bluetooth.For(90s), visible) end)
end
```

- `set_name(adapter, name, callback)` names an adapter (`""` is the first one) as other devices see it. `""` gives the computer's own name
  back. A failure says `could not change the name`.
- `rename(path, name, callback)` gives a device its name (BlueZ's `Alias`). A failure says `could not rename`.
- `set_trusted(path, on, callback)` trusts a device, or takes the trust away (`Trusted`). A failure says `could not change the trust`.
- `set_blocked(path, on, callback)` blocks a device, or unblocks it (`Blocked`). A failure says `could not block` or `could not unblock`.
  Blocking disconnects the device: that is BlueZ's rule, not checked on a real adapter. A
  blocked device cannot be connected or paired (`Blocked`, `the device is blocked`, nothing sent) until it is unblocked. It is still listed by
  `devices()` with `blocked` true, even when it is not paired, so that a program can unblock it; `found()` does not list it.

`rename`, `set_trusted` and `set_blocked` make the device busy while they run: another action on it is `Busy`. A device or an adapter that goes
during one of these actions ends it as the other actions do (`Unreachable`, or `no such adapter` for an adapter).

`signal` is BlueZ's `RSSI`. BlueZ gives it only while a search sees the device, so a device that no search sees has `signal` `None`, and the
value is gone again when BlueZ invalidates it.

**Limit:** a pairing that another device starts is answered only while `allow_pairing(true, …)` runs (see "Pairings from outside"),
and it is tested with fakes only.

## Search

`search(adapter, callback)` starts a discovery of BlueZ on the adapter. The callback runs once: with `Ok(())` when BlueZ
began the search, else with the problem (`could not search`, with the kind of the error). A search that runs already answers
`Ok` at once and keeps its 30 s limit. The devices that it finds are listed by `found()`, and they stay listed after the
search, until `clear_found()` or until BlueZ forgets the device.

A search ends by `stop_search(adapter)`, after 30 s, when the adapter goes off or BlueZ goes, and when a pairing starts (a
discovery disturbs a pairing). The package does not keep a search running for you: a discovery disturbs Bluetooth audio.

## Pairing with a code

`pair(path, callback)` pairs a device, usually one that `found()` lists. It stops the search of its adapter first. The device is busy
until the pairing ends. The callback runs once: `Ok(())` when the device is paired, trusted and connected, else the problem.
A device that stays paired when its connect fails is reported with the connect's problem.

While a pairing runs, `pairing()` tells the question of the device, if there is one: `Some(Pairing)` with `{id, name, code, asks, outside}`.
`code` is the six-digit number that BlueZ shows, or `""` while there is none. `asks` is a `Question`:

- `Nothing`: nothing to answer. The user waits, or types `code` on the device.
- `ConfirmCode`: the user compares `code` with the device, and answers `confirm` or `refuse`.
- `Allow`: a yes or no without a code: `confirm` or `refuse`.
- `TypePin` and `TypePasskey`: the user types the code that the device asks for, and gives it to `enter`.

`outside` is `false` for a pairing of ours (see "Pairings from outside" for the other case). `pairing()` is `None` once the user
has refused the pairing, or once BlueZ has paired the device and its connect runs.

- `confirm()` answers `ConfirmCode` and `Allow` with yes. With a question that is typed it does nothing.
- `enter(code)` answers `TypePin` and `TypePasskey`. A PIN is 1 to 16 characters; a passkey is up to 6 digits, and `000042` is 42.
  A code that is not valid is `Refused`, nothing is sent, and the question stays open. A valid code is sent once, and the question
  is gone. Without a question to type, `enter` is `Refused` with `nothing to type`.
- `refuse()` refuses any question. If no question is open, the device is told to cancel the pairing. The callback then gets `Err`
  with `Canceled`.
- A question that nobody answers is refused: after 30 s, or 55 s for a code that is typed. The pairing is cancelled, and the
  callback gets `PairingFailed` with `nobody confirmed the code` or `nobody typed the code`.
- A cancel by the device (BlueZ's `Cancel`) closes the question.
- One pairing runs at a time. A second `pair`, while one runs, gets `Busy` and nothing is sent.
- The package registers its agent with BlueZ only while a pairing runs or pairings from outside are allowed, as `KeyboardDisplay`,
  at the object path `/org/kachel/bluetooth/agent`. It unregisters the agent when neither is the case any more. While a pairing
  runs, a request of BlueZ for another device is refused.

```kachel check
import "kachel/bluetooth"
import "std/time"

fn answered(r: Result[(), bluetooth.Problem])
  match r
    Ok(_) => print("paired")
    Err(problem) => print(problem.text)
  end
end

fn question(p: bluetooth.Pairing)
  if p.asks == bluetooth.ConfirmCode then
    print("confirm {p.code} for {p.name}")
  else
    print("type {p.code} on {p.name}")
  end
end

pub fn main()
  bluetooth.start()
  time.after(1s, fn() bluetooth.pair("/org/bluez/hci0/dev_EE", answered) end)
  time.after(5s, fn()
    match bluetooth.pairing()
      Some(p) => question(p)
      None => print("no question")
    end
  end)
end
```

A page shows the question while `pairing()` is `Some`, and calls `confirm` or `refuse` from its buttons.

The limit of a refusal: a refusal that comes before BlueZ answers `Pair` does not stop BlueZ. If BlueZ pairs the device anyway,
the device stays paired but is neither trusted nor connected, and the callback says `Canceled`. `remove(path, callback)` takes
such a device away. A refusal that comes after BlueZ has answered `Pair` with success is too late: the device is trusted and
connected, and `refuse` does nothing.

A pairing code is not secret text: it stands on the other device, the user compares or types it there, and it is good once. A PIN
is 1 to 16 characters and at most 16 bytes, since BlueZ counts bytes. A paired device whose `Trusted` is off gets no service by itself:
nothing in the package connects it, and `set_trusted` gives the trust.

## Pairings from outside

A device that is not ours can start a pairing with this computer, when the computer allows it. `allow_pairing(on, callback)` allows
it, and `pairing_allowed()` tells whether it is allowed. Allowing is off at the start. `on` makes the agent of the package the default
agent of BlueZ; the callback runs once, with `Ok(())` when BlueZ accepted it, else `Refused` with `could not allow pairings`. Without
BlueZ `on` is `Missing`, and a second `on` while one is open is `Busy`. `off` ends the allowing at once, and always works. `set_visible`
and `allow_pairing` are independent: a program that lets devices find it usually uses both.

While allowing is on, a request of BlueZ for a device that is not ours opens a pairing whose `outside` is `true`. Its question is
`pairing()`: `ConfirmCode` for a code, `Allow` for a yes or no, `TypePin` or `TypePasskey` for a code to type. A request is refused
without a question, and BlueZ gets `org.bluez.Error.Rejected`, when allowing is off, when a pairing of ours runs, or when the device
is blocked. A second request of the same device is part of the same pairing.

A pairing from outside ends when:

- the user refuses it (`refuse`), or `allow_pairing(false, …)` is called before the user has said yes;
- BlueZ cancels it (`Cancel`);
- BlueZ has paired the device, and the user had said yes or typed the code: then the device is trusted (`Trusted`), and it is not
  connected. A code that was shown and not refused counts as a yes;
- the device, its adapter or BlueZ goes;
- the time of its question runs out (30 s, or 55 s for a typed code), or 60 s pass after its last request.

A yes or a typed code does not end the pairing at once: the question is gone (`pairing()` is `None`), and the pairing goes on until
BlueZ pairs the device or cancels it. The device is trusted only then, and not after a refusal.

When BlueZ goes, a pairing from outside ends, but `pairing_allowed()` stays `true`: the agent is registered again when BlueZ comes
back. A reload and a failed allowing end the allowing, so a program allows again after a reload.

This program is visible and allows pairings for three minutes. It answers nothing by itself: the user decides in a panel.

```kachel check
import "kachel/bluetooth"
import "kachel/shell"
import "std/option"

import "std/time"

state typed: string = ""
state problem: string = ""

fn told(r: Result[(), bluetooth.Problem])
  match r
    Ok(_) => print("done")
    Err(p) => print(p.text)
  end
end

fn show(text: string)
  problem = text
end

fn write(text: string)
  typed = text
end

fn send()
  match bluetooth.enter(typed)
    Ok(_) => show("")
    Err(p) => show(p.text)
  end
end

fn waits(): bool
  option.is_some(bluetooth.pairing())
end

fn clear()
  typed = ""
  problem = ""
end

component Root()
  derived pairing = bluetooth.pairing()
  derived asks = option.unwrap_or(option.map(pairing, fn(p) p.asks end), bluetooth.Nothing)
  derived name = option.unwrap_or(option.map(pairing, fn(p) p.name end), "")
  derived code = option.unwrap_or(option.map(pairing, fn(p) p.code end), "")
  Row {
    Text { text = "Bluetooth" },
    if option.is_some(pairing) then
      Panel { position = TopRight, margin = 8px, keyboard = OnDemand, padding = 12px, paint = [Fill(#334155)],
        Column { gap = 8px,
          Text { text = "{name} wants to pair {code}" },
          if asks == bluetooth.TypePin or asks == bluetooth.TypePasskey then
            TextField { text = typed, autofocus = true, width = 120px, on_change = write, on_submit = fn(t) send() end }
          end,
          if asks == bluetooth.ConfirmCode or asks == bluetooth.Allow then
            Text { text = "Yes", on_click = fn() bluetooth.confirm() end }
          end,
          Text { text = "No", on_click = fn() bluetooth.refuse() end },
          Text { text = problem },
        },
      }
    end,
  }
end

fn open_up()
  bluetooth.allow_pairing(true, told)
  bluetooth.set_visible("", bluetooth.For(180s), told)
end

pub fn main()
  bluetooth.start()
  time.after(1s, open_up)
  time.after(181s, fn() bluetooth.allow_pairing(false, told) end)
  shell.on_change(waits, fn(w) clear() end)
  shell.bar({output = "eDP-1", anchor = Top, height = 32px}, Root {})
end
```

A page of a program allows pairings only while the page is open and the adapter is visible, and it turns the allowing off when either
stops. Never call `confirm` without asking the user: whoever is near could pair with the computer. The same panel also shows the
question of a pairing of ours.

## Two adapters

`adapters()` lists every adapter. Each device has the path of its adapter in `adapter`, and an action on an adapter names it
by its `id`: `search`, `stop_search` and `set_on` take the id of the adapter (`""` is the first one). A search is one per
adapter. An adapter that comes or goes is followed: the list changes, and the searches of an adapter that goes end with
`Unreachable` (`no such adapter`) for a search that has no answer yet.

```kachel check
import "kachel/bluetooth"
import "std/time"

fn switched(r: Result[(), bluetooth.Problem])
  match r
    Ok(_) => print("switched")
    Err(problem) => print(problem.text)
  end
end

fn desk_off()
  for a in bluetooth.adapters() do
    if a.name == "Desk" then
      bluetooth.set_on(a.id, false, switched)
    end
  end
  for d in bluetooth.devices() do
    print("{d.name} is on {d.adapter}")
  end
end

pub fn main()
  bluetooth.start()
  time.after(1s, desk_off)
end
```

## Before Bluetooth goes off

Switching off a Bluetooth adapter cuts every device that is connected over it. A keyboard, a mouse or a tablet that goes
leaves the user without input, so a program asks first when one of them is connected: a device is a keyboard, a mouse or a
tablet by its `kind`; a gamepad or a headset does not count. Switching on never asks.

```kachel check
import "kachel/bluetooth"
import "std/array"
import "std/time"

-- The names of the devices that switching off the adapter `id` would cut: an input device that is connected.
fn cut_by(id: string): [string]
  let inputs = array.filter(bluetooth.devices(), fn(d) d.connected and d.adapter == id end)
  array.map(array.filter(inputs, fn(d) d.kind == "keyboard" or d.kind == "mouse" or d.kind == "tablet" end), fn(d) d.name end)
end

fn report(r: Result[(), bluetooth.Problem])
  match r
    Ok(_) => ()
    Err(p) => print(p.text)
  end
end

fn switch_off(id: string)
  let names = cut_by(id)
  if len(names) > 0 then
    print("{names[0]} is connected over Bluetooth and will stop working.")
  else
    bluetooth.set_on(id, false, report)
  end
end

pub fn main()
  bluetooth.start()
  time.after(500ms, fn() switch_off("/org/bluez/hci0") end)
end
```

The check is done by the program, before the call: nothing is sent while it asks. A program that asks keeps the question
until the answer, and drops it when the device goes. The example above prints the question; a panel shows it with "Switch off"
and "Cancel" buttons.

## A reload

A hot reload runs `main` again. `start` sets the handlers again and reads again, and it ends what the old run still had open:

- the actions that are open lose their callbacks: a reload gives no answer to them;
- a pairing from outside that is open is refused, and the allowing is off: a program allows again after a reload;
- a search of the old run is stopped in BlueZ (`StopDiscovery`);
- a pairing of the old run is cancelled in BlueZ (`CancelPairing`), and its agent is unregistered.

Right after a reload the package does not know yet whether BlueZ is on the bus, so the clean-up does not wait for that. The state that notes the searches and the pairing holds no callback (ADR 0053), so a reload keeps those notes.

## A fake to start from

The least fake of `kachel/bluetooth` is BlueZ on the system bus: `ObjectManager` at `/` answers `GetManagedObjects`
with the adapters and devices (the lists come from it), and each adapter and device has its own object with its properties. A
paired device is one of `devices()`. Pairing needs more: the package registers its agent with `org.bluez.AgentManager1`
at `/org/bluez`, so that interface has `RegisterAgent` and `RequestDefaultAgent`; a device's `Pair` is answered by
the file or by a `call` event (BlueZ calls the agent). The file below lists one adapter and one device; the golden case
`run/bluetooth_pairing` has the pairing.

```json
{"services": {"org.bluez": {"bus": "system", "objects": {
  "/": {"org.freedesktop.DBus.ObjectManager": {"methods": {"GetManagedObjects": {"answer": [{"Dict": ["o", "a{sa{sv}}", [
    [{"Path": "/org/bluez/hci0"}, {"Dict": ["s", "a{sv}", [[{"Str": "org.bluez.Adapter1"}, {"Dict": ["s", "v", []]}]]]}],
    [{"Path": "/org/bluez/hci0/dev_CC"}, {"Dict": ["s", "a{sv}", [[{"Str": "org.bluez.Device1"}, {"Dict": ["s", "v", []]}]]]}]
  ]]}]}}}},
  "/org/bluez/hci0": {"org.bluez.Adapter1": {"properties": {"Powered": {"Bool": true}, "Address": {"Str": "00:11:22:33:44:55"}}}},
  "/org/bluez/hci0/dev_CC": {"org.bluez.Device1": {"properties": {"Address": {"Str": "AA:BB:CC:DD:EE:FF"},
    "Alias": {"Str": "Phone"}, "Paired": {"Bool": true}, "Connected": {"Bool": false}}}},
  "/org/bluez": {"org.bluez.AgentManager1": {"methods": {"RegisterAgent": {"answer": []}, "RequestDefaultAgent": {"answer": []}}}}
}}}}
```

## Trying it without a Bluetooth adapter

A fake D-Bus file shows BlueZ with one adapter, a paired keyboard, and a headset that comes into the search. Save this as
`dbus.json` next to the program above, and `echo '{"start": "2026-12-19T10:00:00Z"}' > clock.json`:

```json
{
  "services": {
    "org.bluez": {
      "bus": "system",
      "objects": {
        "/": {
          "org.freedesktop.DBus.ObjectManager": {
            "methods": {
              "GetManagedObjects": {
                "answer": [
                  {
                    "Dict": [
                      "o",
                      "a{sa{sv}}",
                      [
                        [
                          {"Path": "/org/bluez/hci0"},
                          {
                            "Dict": ["s", "a{sv}", [[{"Str": "org.bluez.Adapter1"}, {"Dict": ["s", "v", []]}]]]
                          }
                        ],
                        [
                          {"Path": "/org/bluez/hci0/dev_AA"},
                          {
                            "Dict": [
                              "s",
                              "a{sv}",
                              [
                                [{"Str": "org.bluez.Device1"}, {"Dict": ["s", "v", []]}],
                                [{"Str": "org.bluez.Battery1"}, {"Dict": ["s", "v", []]}]
                              ]
                            ]
                          }
                        ]
                      ]
                    ]
                  }
                ]
              }
            }
          }
        },
        "/org/bluez/hci0": {
          "org.bluez.Adapter1": {
            "properties": {
              "Powered": {"Bool": true},
              "PowerState": {"Str": "on"},
              "Discovering": {"Bool": false},
              "Alias": {"Str": "Laptop"}
            },
            "methods": {"StartDiscovery": {"answer": []}, "StopDiscovery": {"answer": []}}
          }
        },
        "/org/bluez/hci0/dev_AA": {
          "org.bluez.Device1": {
            "properties": {
              "Address": {"Str": "00:11:22:33:44:55"},
              "Alias": {"Str": "Keyboard"},
              "Icon": {"Str": "input-keyboard"},
              "Paired": {"Bool": true},
              "Connected": {"Bool": true}
            },
            "methods": {}
          },
          "org.bluez.Battery1": {"properties": {"Percentage": {"Byte": 80}}}
        },
        "/org/bluez/hci0/dev_EE": {
          "org.bluez.Device1": {
            "properties": {
              "Address": {"Str": "66:77:88:99:AA:BB"},
              "Alias": {"Str": "Headset"},
              "Icon": {"Str": "audio-headset"},
              "Paired": {"Bool": false},
              "Connected": {"Bool": false},
              "Name": {"Str": "Headset"}
            },
            "methods": {}
          }
        }
      }
    }
  },
  "events": [
    {
      "after_ms": 400,
      "signal": {
        "service": "org.bluez",
        "path": "/",
        "interface": "org.freedesktop.DBus.ObjectManager",
        "name": "InterfacesAdded",
        "args": [
          {"Path": "/org/bluez/hci0/dev_EE"},
          {"Dict": ["s", "a{sv}", [[{"Str": "org.bluez.Device1"}, {"Dict": ["s", "v", []]}]]]}
        ]
      }
    }
  ]
}
```

```sh
kachel run --headless --fake time=clock.json --fake dbus=dbus.json main.kl
```

The output is the list of the adapter and the keyboard, the search (`done`), and at 800 ms the list again with the headset
under `found`. The fake answers the calls it has; a method it does not have is an error, and a service it does not have is
`Missing`.

## What is not checked on real hardware

The tests run on fakes of BlueZ and on a private bus, never on a real adapter. Not checked on real hardware:

- a real search and its audio: how long a discovery takes to find a device, and what it does to a headset that plays;
- a real pairing with a device: the codes that BlueZ shows, the 30 s and 90 s limits against a real device, and the
  trust and the connect after a pairing;
- two adapters on real hardware: the package is tested with two fake adapters, and what a second real adapter does (its
  name, its switch, a radio kill switch that holds one of them) is not seen;
- the radio kill switch and a switch that blocks an adapter on a real laptop;
- the visibility of a real adapter: how long BlueZ keeps `Discoverable` with a timeout, and what another device sees;
- a pairing that another device starts, and the time of its question, against a real device (see "Pairings from outside");
- a block of a connected device on a real device: that it disconnects, and the rename of a real device;
- a real mouse or keyboard: its pairing, and the battery that it reports, as the devices of BlueZ give it.
