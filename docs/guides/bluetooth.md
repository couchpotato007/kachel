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
- `pairing()`, `pair(path, callback)`, `confirm()` and `refuse()` pair a device; see "Pairing with a code".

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
| `Refused` | any other answer of BlueZ, a name that is not there, or a visibility without a time | `Bluetooth is off`, `no such adapter`, `no such device`, `no time given` |
| `Blocked` | a switch or the radio kill switch holds the adapter, or the device is blocked (`connect` and `pair` refuse it) | `blocked by a switch or rfkill`, `the device is blocked` |
| `Busy` | BlueZ is busy with another action, the device is busy, a pairing runs, or a visibility of the same adapter is open | `busy` |
| `Unreachable` | the device does not answer (out of range, switched off, page timeout), or its adapter went during the action | `not in range or switched off`, `no such adapter` |
| `PairingFailed` | the pairing did not succeed | `the pairing failed`, `the device refused the pairing`, `the device did not answer`, `nobody confirmed the code` |
| `Canceled` | the user refused the pairing with `refuse` | `the pairing was refused` |

`Canceled` is a choice of the user, not a failure. A program shows nothing for it, as the program above does.

The texts above are the ones of the package; the rules are checked by the `test`s of `kachel/bluetooth` itself.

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

**Limit:** a visible computer is seen by other devices, but a pairing that the other device starts is not answered by this package. Its agent
is registered with BlueZ only while a pairing of its own runs (see "Pairing with a code"), so BlueZ has no agent of this program for such a
pairing and decides it itself. That is not tested against a real BlueZ here.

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

While a pairing runs, `pairing()` tells the question of the device, if there is one:
`Some(Pairing)` with `{id, name, code, asks}`. `code` is the six-digit number that BlueZ shows, or `""` while there is none.
`asks` is `true` when the user must confirm the number on both sides (`confirm`, `refuse`). When it is `false`, the number is
to be typed on the device, and the question is shown only. `pairing()` is `None` once the user has refused the pairing, or
once BlueZ has paired the device and its connect runs.

- `confirm()` answers the question with yes, and BlueZ goes on with the pairing.
- `refuse()` answers the question with no. If no question is open, the device is told to cancel the pairing. The callback
  then gets `Err` with `Canceled`.
- A question that nobody answers in 30 s is refused. The pairing is cancelled, and the callback gets `PairingFailed` with
  `nobody confirmed the code`.
- A PIN or a passkey that the device wants the user to type is not asked by the package: a request for it is refused, and
  the pairing fails with `the device wants a code that cannot be typed here`.
- One pairing runs at a time. A second `pair`, while one runs, gets `Busy` and nothing is sent.
- The package registers its agent with BlueZ only while a pairing runs, as `DisplayYesNo`, at the object path
  `/org/kachel/bluetooth/agent`. It unregisters the agent when the pairing ends. A request of BlueZ for another device than
  the one of the pairing is refused.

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

## A reload

A hot reload runs `main` again. `start` sets the handlers again and reads again, and it ends what the old run still had open:

- the actions that are open lose their callbacks: a reload gives no answer to them;
- a search of the old run is stopped in BlueZ (`StopDiscovery`);
- a pairing of the old run is cancelled in BlueZ (`CancelPairing`), and its agent is unregistered.

Right after a reload the package does not know yet whether BlueZ is on the bus, so the clean-up does not wait for that. The state that notes the searches and the pairing holds no callback (ADR 0053), so a reload keeps those notes.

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
- a pairing that another device starts while this computer is visible (see the limit above);
- a block of a connected device on a real device: that it disconnects, and the rename of a real device.
