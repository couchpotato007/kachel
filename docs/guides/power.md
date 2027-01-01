# Power

`kachel/power` gives the battery of the computer, the power profiles, and the actions of logind: suspend, hibernate, restart
and power off. It reads UPower, the profiles service and logind over `kachel/dbus` (ADR 0121, #317). A program that wants the
warnings of a low battery writes them itself; they are a matter of taste.

## A whole program

```kachel check
import "kachel/power"
import "std/option"
import "std/time"

fn report(r: Result[(), power.Problem])
  match r
    Ok(_) => print("done")
    Err(problem) => print(problem.text)
  end
end

pub fn main()
  power.start()
  match power.battery()
    Some(b) => print("battery at {b.percent} %")
    None => print("no battery")
  end
  print("profile {option.unwrap_or(power.profile(), "unknown")}")
  -- logind answers the questions of `start` a moment later, so `can` is asked after that.
  time.after(100ms, fn()
    if power.can(power.Suspend) then
      power.run(power.Suspend, report)
    end
  end)
end
```

Try it with `kachel run --headless`, which never reaches a real service (see "Trying it without a battery"). **Without `--headless` this program
really suspends the computer**, a moment after its start.

## Start

`power.start()` is called once in `main`. It pings UPower and the profiles service, asks logind what the machine can do, and
follows logind on the system bus: it asks again when logind appears, and `can` is `false` while logind is gone. A reload
runs `main` again and `start` sets the handlers again (ADR 0090, point 4); a second call in one run sets them twice, which does
no harm. Before `start` nothing is read or sent: `battery()` is `None`, `profiles()` is empty, `available()`, `on_battery()` and `can` are
`false`.

`power.available()` tells whether UPower is on the system bus. Without it every value is empty, `None` or `false`, and nothing
is printed.

## What it gives

- `battery()` is `Option[Battery]`: the percentage (rounded), the charge (`Charging`, `Discharging`, `Full` or `Waiting`) and the
  time left, when UPower knows it. It is `None` without a battery and while UPower has not told its values yet.
- `on_battery()` tells whether the computer runs on battery.
- `profiles()` and `profile()` read the power profiles; `set_profile(name, callback)` sets one. A name that is not in `profiles()`
  is refused without a call.
- `can(step)` tells whether the machine can do a `Step`: `Suspend`, `Hibernate`, `Restart` or `PowerOff`. A question to the user
  counts as yes.
- `run(step, callback)` does the step. Logind may ask the user, so the limit is a minute.

Each action runs its callback exactly once, with `Ok(())` or `Err(problem)`.

## Errors

A `Problem` is `{kind: Kind, text: string}`. The `text` is one line, fit to show. The `kind` is for the program to match:

- `Missing`: the service is not on the bus, or `start` was not called;
- `NotAllowed`: the system or its permissions refuse (a policy, or access denied);
- `TimedOut`: the answer did not come in time;
- `Refused`: any other answer, such as a service that says no.

```
match problem.kind
  power.Missing => print("no power service here")
  power.NotAllowed => print("the system does not allow it")
  power.TimedOut => print("the service did not answer")
  power.Refused => print(problem.text)
end
```

The names of the errors are sorted by `kachel/dbus`: `dbus.failure(error)` gives the same four kinds for any call.

## Trying it without a battery

A fake D-Bus file shows a battery and logind without a real system. Save this as `dbus.json` next to the program above, and
`echo '{"start": "2026-12-19T10:00:00Z"}' > clock.json`:

```json
{
  "services": {
    "org.freedesktop.UPower": {
      "bus": "system",
      "objects": {
        "/org/freedesktop/UPower/devices/DisplayDevice": {
          "org.freedesktop.UPower.Device": {
            "properties": {"IsPresent": {"Bool": true}, "Percentage": {"Double": 18.0}, "State": {"UInt32": 2},
                           "TimeToFull": {"Int64": 0}, "TimeToEmpty": {"Int64": 1500}}
          }
        },
        "/org/freedesktop/UPower": {"org.freedesktop.UPower": {"properties": {"OnBattery": {"Bool": true}, "DaemonVersion": {"Str": "1.2"}}}}
      }
    },
    "org.freedesktop.UPower.PowerProfiles": {
      "bus": "system",
      "objects": {
        "/org/freedesktop/UPower/PowerProfiles": {
          "org.freedesktop.UPower.PowerProfiles": {"properties": {"ActiveProfile": {"Str": "balanced"}, "Profiles": {"Array": ["a{sv}", []]}}}
        }
      }
    },
    "org.freedesktop.login1": {
      "bus": "system",
      "objects": {
        "/org/freedesktop/login1": {
          "org.freedesktop.login1.Manager": {
            "methods": {"CanSuspend": {"answer": [{"Str": "yes"}]}, "Suspend": {"answer": []}}
          }
        }
      }
    }
  }
}
```

```sh
kachel run --headless --fake time=clock.json --fake dbus=dbus.json main.kl
```

The output is `battery at 18 %`, `profile balanced` and `done`. A `Suspend` on this file is answered by the fake, so nothing
suspends. The fake answers the calls it has; a method it does not have is an error, and a service it does not have is `Missing`.

## Warning of a low battery

A program warns once when the battery goes at or below 20 % while it discharges. It keeps the state itself and follows the
battery with `shell.on_change`:

```kachel check
import "kachel/power"
import "kachel/shell"
import "std/option"

state warned = false

fn discharging(c: power.Charge): bool
  match c
    power.Discharging => true
    _ => false
  end
end

fn check(b: Option[power.Battery])
  match b
    Some(bat) => if discharging(bat.charge) and bat.percent <= 20 then
      if not warned then print("battery low: {bat.percent} %") end
      warned = true
    else
      warned = false
    end
    None => ()
  end
end

pub fn main()
  power.start()
  check(power.battery())
  shell.on_change(power.battery, check)
end
```

Charging, full or no battery clears `warned`, so the next discharge warns again. A toast of `kachel/notifications` can replace the
`print`.

## Batteries and peripherals

UPower's devices are read at `start`, and then followed by `DeviceAdded` and `DeviceRemoved`. `batteries()` lists the batteries of
the computer, `peripherals()` the devices that are not power supplies of it (a mouse, a keyboard, a headset, a phone, ...). Both
are sorted by name and then by id, and empty without UPower and before `start`.

- A `Pack` is a battery: its `id` (the object path), `name` (the model, else the native path), `percent`, `charge`, `left`, and
  `health` (the capacity in percent), `cycles`, `watts` and `limit`. The values UPower does not know are `None`.
- A `Peripheral` is `{id, name, kind, percent, charge}`; `kind` is a `PeripheralKind` (`Mouse`, `Keyboard`, `Headset`, `Headphones`,
  `Phone`, `Tablet`, `Controller`, `Pen` or `Other`). Its `percent` is `None` when UPower says the level is unknown.

```kachel check
import "kachel/power"
import "std/option"

pub fn main()
  power.start()
  for p in power.batteries() do
    print("{p.name}: {p.percent} %")
  end
  for q in power.peripherals() do
    match q.percent
      Some(v) => print("{q.name}: {v} %")
      None => print("{q.name}: no level")
    end
  end
end
```

`battery()` is still the battery of the computer as the display device of UPower, and it is the one the bar shows.

## The charge limit

A battery has a charge limit when UPower says it supports one. `Pack.limit` is `Option[Limit]`: `on` tells whether it is set, and
`start` and `stop` are the thresholds in percent (`None` when they are zero or over 100); the bar writes one of them alone as
"up to 80 %" (stop) or "from 40 %" (start). `set_limit(id, on, callback)` switches it
through UPower. An id that is not a battery with a limit is refused without a call, and the callback runs once.

Without `--headless` this program **really changes the charge limit** of every battery that has one. Try it with
`kachel run --headless` first.

```kachel check
import "kachel/power"
import "std/option"

fn answered(r: Result[(), power.Problem])
  match r
    Ok(_) => print("limit changed")
    Err(p) => print(p.text)
  end
end

pub fn main()
  power.start()
  for b in power.batteries() do
    match b.limit
      Some(l) => power.set_limit(b.id, not l.on, answered)
      None => print("{b.name} has no limit")
    end
  end
end
```

## Profiles, and what holds the machine awake

- `limited()` is `Option[string]`: the reason the profile is limited now, as a short text ("lap detected", "high operating
  temperature"), or the words of the service. `None` when it is not limited.
- `holds()` lists the programs that hold the power profile: a `Hold` is `{app, profile, reason}`.
- `blockers()` lists the programs that keep the machine awake (logind's inhibitor locks): a `Blocker` is `{who, why, what, strict,
  pid}`. `what` is what is kept (`["sleep", "shutdown"]`, `["idle"]`), and `strict` is true for a block (a delay only waits for a
  while). logind has no signal for this list, so `watch_blockers(on)` asks it at once and then every 5 seconds, and only while it is
  on. `watch_blockers(false)` empties the list. While logind is gone the list is empty; when logind comes back and the watch is on,
it is asked at once. A page turns it on while it is open and off when it closes. The answer comes later
  than the call, so read the list in a later handler, not right after `watch_blockers(true)`.

```kachel check
import "kachel/power"
import "std/option"

pub fn main()
  power.start()
  match power.limited()
    Some(text) => print("limited: {text}")
    None => print("not limited")
  end
  for h in power.holds() do
    print("{h.app} holds {h.profile}: {h.reason}")
  end
  power.watch_blockers(true)
  power.watch_blockers(false)
end
```

Without logind nothing is sent for the blockers, and the list stays empty.

## A fake to start from

The least fake of `kachel/power` is UPower on the system bus: its root answers `EnumerateDevices` with the battery
paths (`ao`), and a battery has `Type` 2 and its `Percentage`. The charge limit is four properties of the battery,
`ChargeThresholdSupported`, `ChargeThresholdEnabled`, `ChargeStartThreshold` and `ChargeEndThreshold`, and the
method `EnableChargeThreshold`, which `set_limit` calls. The file below has one battery with a limit; a program that calls
`set_limit` on it gets its answer. The golden case `run/power` has the full fake.

```json
{"services": {"org.freedesktop.UPower": {"bus": "system", "objects": {
  "/org/freedesktop/UPower": {"org.freedesktop.UPower": {
    "properties": {"OnBattery": {"Bool": false}},
    "methods": {"EnumerateDevices": {"answer": [{"Array": ["o", [{"Path": "/org/freedesktop/UPower/devices/battery_BAT0"}]]}]}}}},
  "/org/freedesktop/UPower/devices/battery_BAT0": {"org.freedesktop.UPower.Device": {
    "properties": {"Model": {"Str": "Laptop battery"}, "NativePath": {"Str": "BAT0"}, "Type": {"UInt32": 2},
      "PowerSupply": {"Bool": true}, "IsPresent": {"Bool": true}, "Percentage": {"Double": 84.0}, "State": {"UInt32": 2},
      "ChargeThresholdSupported": {"Bool": true}, "ChargeThresholdEnabled": {"Bool": false},
      "ChargeStartThreshold": {"UInt32": 40}, "ChargeEndThreshold": {"UInt32": 80}},
    "methods": {"EnableChargeThreshold": {"answer": []}}}}
}}}}
```

## The lid and the power key

logind does what the lid and the power key say unless a program holds a block on the switch: `take(what)` asks logind for
`Inhibit("handle-lid-switch" | "handle-power-key", "Kachel", why, "block")` and keeps the descriptor, and while the block is held
logind does nothing for that switch. `give_back(what)` closes the descriptor and logind's rule holds again. A normal user of a
local session may take both blocks without a question. `taken(what)` tells whether the block is held now, and `take_problem(what)`
tells why it is not while it is wanted (`Missing` while logind is not on the bus, else the refusal of logind as a text). `Switch`
is `Lid` or `PowerKey`. `lid_closed()` is logind's `LidClosed`, `None` before `start` and without logind.

```kachel check
import "kachel/power"
import "kachel/shell"

fn lid_text(): string
  match power.lid_closed()
    Some(true) => "closed"
    Some(false) => "open"
    None => "unknown"
  end
end

pub fn main()
  power.start()
  -- The block holds logind's lid switch: logind does nothing when the lid closes. This program only tells the change.
  power.take(power.Lid)
  shell.on_change(power.lid_closed, fn(_) print("the lid is {lid_text()}") end)
end
```

This program does not act on the lid at all: it holds the switch and prints when the lid changes. It is a program of the shell,
so it is checked, not run. The lid's change is the value of `lid_closed`: `shell.on_change` runs its handler on each change, not
for the value at the start. Only a change from open to closed is a closing (`None` to closed, at the start or when logind comes
back, is not). A program that acts on a closing takes the block while it wants that rule, and gives it back when it does not.

The block is a wish that outlives logind's presence: when logind goes, the descriptor is released and the switch is not held,
while the program still wants it, and `take_problem` says `Missing`; when logind comes back, the wanted switch is asked again.
A hot reload closes the descriptors of the old program, and the new `main` takes its blocks anew: `start` forgets the blocks
of the old run, so nothing of it is believed to be held. The block ends with the process, also when it is killed, since the
kernel closes the descriptor; the rule of logind holds again then.

The power key needs niri's configuration as well. niri takes the power key itself and suspends when it is pressed, before its
binds run. Only when niri leaves the key free, a bind may act on it, and then logind would power the machine off unless a block
is held. Put this into niri's configuration:

```kdl
input {
    disable-power-key-handling
}

binds {
    XF86PowerOff allow-when-locked=true { spawn "kachel" "call" "power" "key"; }
}
```

Without these lines niri suspends by itself when the key is pressed, and the bind is never reached.

## What is not checked on real hardware

The tests run on a fake UPower and a fake logind, never on a real battery. Not checked on real hardware: that a real battery
accepts the charge limit of `EnableChargeThreshold`, which start and end thresholds it takes, and whether the limit is still
set after a restart of the computer or of UPower.
