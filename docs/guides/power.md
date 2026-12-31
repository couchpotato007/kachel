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
follows logind on the system bus: it asks again when logind appears, and `can` is `false` while logind is gone. A second call
does nothing. Before `start` nothing is read or sent: `battery()` is `None`, `profiles()` is empty, `available()`, `on_battery()` and `can` are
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
