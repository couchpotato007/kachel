# Region

`kachel/region` gives the time zone and the network time of the computer, and its language and formats. It reads and changes
systemd's `timedate1` and reads `locale1`, over `kachel/dbus` on the system bus (ADR 0121, #353). A program that wants the
zone in its own panel writes that panel itself; a zone list of a settings page is program code.

## A whole program

```kachel check
import "kachel/region"
import "std/time"

fn report(r: Result[(), region.Problem])
  match r
    Ok(_) => print("zone set")
    Err(problem) => print(problem.text)
  end
end

pub fn main()
  region.start()
  region.load_zones()
  -- The services answer a moment later: the values are empty until then.
  time.after(200ms, fn()
    print("zone {region.zone()}, network time {region.network_time()}")
    print("language {region.language()}")
    print("formats {len(region.formats())}")
    region.set_zone("Europe/Berlin", report)
  end)
end
```

## What it reads

- `start()` is called once in `main`. Before it the package reads and sends nothing. A second call (a hot reload) reads again.
- `available()` is true once timedate1 has answered. The services are started by the bus on demand and stop when idle; a
  service that stops is not "missing", and the values stay.
- `zone()` is the zone of the system, such as `Europe/Berlin`, and `zones()` the names the system knows. `load_zones()` asks
  for them once; the list is long, so a program asks when it shows the list.
- `network_time()` tells whether the network time (NTP) is on, `can_network_time()` whether the system allows changing it, and
  `synchronized()` whether the clock is synchronized. `NTPSynchronized` sends no change signal, so the package reads it again
  at `start`, after a set, and whenever timedate1 says that a property changed.
- `language()` is the language (`LANG`, such as `de_DE.UTF-8`) and `formats()` the `LC_*` values that are set, each as a
  `Format` with `name` and `value`. Language and formats cannot be set here.

## What it changes

- `set_zone(name, callback)` and `set_network_time(on, callback)` call timedate1 with `interactive`, so polkit may ask the user:
  the limit is a minute. The callback runs exactly once.
- The value a binding shows changes when timedate1 announces the change, not when the call is answered.
- An empty zone name is `Invalid` and sends nothing. Before `start` the answer is `Missing`.

## When the system fixes a value

The configuration of the system can fix the zone, and a refusal is not always the reason:

- On NixOS a zone set with `time.timeZone` is written by the configuration, and the next activation puts it back. The file
  `/etc/static/localtime.mode` marks this (NixOS writes a `.mode` file beside every `environment.etc` file that is not a plain
  link). Then `zone_fixed()` gives the reason, and `set_zone` answers `Fixed` with that text without a call, before any question
  to the user.
- A refusal whose text says the file system is read-only (an immutable `/etc`) is `Fixed` too, and so is a refusal that says
  "NTP not supported" for the network time. `can_network_time()` being false means the network time is `Fixed` without a call.
- A refusal that the system does not explain is `Refused` or `NotAllowed`, with the text of the service. Nothing is worked around.

The kinds of `Problem.kind` are `Missing` (no service, or `start` was not called), `NotAllowed` (polkit or the permissions refuse),
`TimedOut`, `Refused`, `Fixed` (the system fixes the value; the text gives the reason) and `Invalid`.

## Tests

The golden cases run on `--fake dbus` and `--fake fs`, so no real service and no real `/etc` is read; `--fake-log` writes the
calls of a run.
The private-bus test of the package uses a stand-in of timedate1 and locale1, and shows that a clock follows the zone the
stand-in announces.

## What is not checked on a real system

Not checked on a real system: a real change of the time zone with its administrator question, and the exact text with which a real NixOS
refuses a change.
