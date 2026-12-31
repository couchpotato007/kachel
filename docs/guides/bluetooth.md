# Bluetooth

`kachel/bluetooth` gives the Bluetooth adapters of the computer, their devices, the actions on them, the search for new
devices, and the pairing of one. It reads BlueZ over `kachel/dbus` (ADR 0121, #320). A program that wants a question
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
  `{id, name, on, blocked, searching}`: `on` is its power, `blocked` tells that a switch or the radio kill switch holds it
  (`off-blocked`), and `searching` tells that a search of ours runs on it.
- `devices()` lists the paired devices of all adapters, connected first, then by name, then by id. A `Device` is
  `{id, adapter, name, icon, known, connected, busy, battery}`: `id` is its object path, `adapter` the path of its adapter,
  `busy` tells that an action of ours runs on it, and `battery` is `Option[int]` (percent, while BlueZ has the battery
  interface of the device). The same headset known to two adapters is two entries.
- `found()` lists the new devices that the searches found: not paired, and with BlueZ's `Name` (a device without one is not
  listed); `clear_found()` empties the list.
- `search(adapter, callback)` and `stop_search(adapter)` search for new devices on one adapter.
- `set_on(adapter, on, callback)`, `connect(path, callback)`, `disconnect(path, callback)` and `remove(path, callback)` act.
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
| `Refused` | any other answer of BlueZ, or a name that is not there | `Bluetooth is off`, `no such adapter`, `no such device` |
| `Blocked` | a switch or the radio kill switch holds the adapter | `blocked by a switch or rfkill` |
| `Busy` | BlueZ is busy with another action, the device is busy, or a pairing runs | `busy` |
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

## Search

`search(adapter, callback)` starts a discovery of BlueZ on the adapter. The callback runs once: with `Ok(())` when BlueZ
began the search, else with the problem (`could not search`, with the kind of the error). A search that runs already answers
`Ok` at once and keeps its 30 s limit. The devices that it finds are listed by `found()`, and they stay listed after the
search, until `clear_found()` or the next search of that adapter.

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
  if p.asks then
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

fn switched(r: Result[(), bluetooth.Problem])
  match r
    Ok(_) => print("switched")
    Err(problem) => print(problem.text)
  end
end

pub fn main()
  bluetooth.start()
  for a in bluetooth.adapters() do
    if a.name == "Desk" then
      bluetooth.set_on(a.id, false, switched)
    end
  end
  for d in bluetooth.devices() do
    print("{d.name} is on {d.adapter}")
  end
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
- the radio kill switch and a switch that blocks an adapter on a real laptop.
