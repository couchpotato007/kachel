# Power

The example shell `examples/bar` shows the battery and its time left, warns of a low battery, and has the power actions of
the system as calls (#299). It is program code: copy the package `power` and the file `battery.kl` into your own shell, and
call `power.start()` in `main`.

## What the package gives

`power.battery()` is a source: the percentage (rounded), the charge (`Charging`, `Discharging`, `Full` or `Waiting`) and the
time left, when UPower knows it. It is `None` without a battery. `power.profiles()` and `power.profile()` read the power
profiles, and `set_profile`, `suspend`, `restart`, `power_off` and `log_out` act. Each action runs its callback once, with
`Ok(())` or `Err` with one line of text.

The services are on the system bus: UPower (the display device), `org.freedesktop.UPower.PowerProfiles` and logind
(`org.freedesktop.login1`). A property read never starts a service. `start()` sends each service a ping once: the bus starts
it when it is installed, and a machine without it gives no output.

## Following the battery

`start()` follows the battery with `shell.on_change`, so a change of the percentage, the charge or the time shows at once, and
a service that stops takes the battery from the bar. When it returns, it is shown again.

The warnings are notifications of `org.freedesktop.Notifications` on the session bus, sent like any toast (app name "Power"):

- at or below 20 % while discharging: "Battery low", with the time left when it is known;
- at or below 10 %: "Battery very low", once more;
- a start at a low level warns once; from above 20 % straight to 10 % only the very low one is given;
- charging or full resets the warnings, so the next discharge warns again;
- no battery does nothing, and a battery that returns does not warn again.

The rules are pure functions with `test`s in `power/power.kl`, run by the golden case `test/bar_power`.

## Trying it without a battery

The bar shows no battery when UPower is not on the bus, and `kachel call power ...` still works. To see the battery, run the
bar with a fake D-Bus file: `tests/golden/inspect/bar_power/dbus.json` has a battery that charges, runs low, is very low, stops and
starts again, and a profiles service. Its services are marked `"bus": "system"`.

```sh
kachel run --headless --fake time=tests/golden/inspect/bar_power/clock.json --fake niri=tests/golden/inspect/bar_power/niri.json \
  --fake dbus=tests/golden/inspect/bar_power/dbus.json examples/bar
```

## Calls

`kachel call power profile NAME`, `kachel call power suspend`, `restart`, `power_off` and `log_out`. The answer does not wait for
the service: a refusal, or a service that is not there, is one line in the program log.

`log_out` runs `niri msg action quit --skip-confirmation`, because `kachel/niri` has no quit action. It is tested by a Rust test
with a stand-in `niri` on `PATH`, not by a golden case, since a real `niri msg` would end the session.

## Not there

- A click on the battery opens nothing yet: the control center comes with its own ticket. Locking the screen is a ticket of its own.
- The time left is shown as hours and minutes only; the bar does not show the time of a full battery.
- A run with the fake D-Bus shows no toast for a warning, since the fake does not deliver a call of the shell to its own object. On
  a real bus it arrives (`crates/kachel-cli/tests/power.rs`).
