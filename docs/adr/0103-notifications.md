# 0103: `kachel/notifications`, the notification service of the shell

Date: 2026-12-26 · Status: accepted (decided by the user in the M13 grilling session). The points under "Details" are proposed (decided by
Claude, for review).

## Context
Programs hand their notifications to whoever owns `org.freedesktop.Notifications`. Replacing, expiring and reporting back follow a
protocol that every shell would write again.

## Decision
1. **The service does the protocol and the logic**, in Kachel on `kachel/dbus`: it accepts notifications, replaces one with the same id,
   lets them expire, and reports closing and chosen actions. **Toasts are program code** (ADR 0089 as amended).
2. **Defaults, all changeable:** a notification without a time of its own goes after 5 seconds, a critical one stays. The history has the
   last 100 and is not written to disk. "Do not disturb" sends new ones to the history only, except critical ones.
3. **Contents:** title, text, icon or picture, urgency, action buttons and a progress value.
4. **Not in M13:** an answer field, sounds, and markup. The service says that it has no markup, and removes it when it comes anyway.
5. **A click brings the program to the front.** The shell asks the compositor for an activation token at the click and hands it to the
   program before the action. This is done by the service, and the tray does the same (ADR 0105).

## Details (proposed by Claude, for review)
- A program can hold the expiry of a notification, for example while the pointer is on its toast.
- The token comes from `xdg_activation_v1` with the serial of the click and goes out as the signal `ActivationToken` before
  `ActionInvoked`. Whether niri accepts it from a surface without keyboard focus is checked in an early ticket; if it does not, the result
  is recorded here. Without a token the action is sent all the same.
- The default action (`default`) is that of the toast itself and is not listed as a button.
- Expiring takes a notification off the screen and leaves it in the history. Closing by the program that sent it removes it from both.
- Pictures are kept scaled down, so that a full history stays small.
- Title and text come from other programs: they are shown as text and never run.
- **The check (#261, niri 26.04, nested in the headless sway).** `tests/nested_niri.rs`
  (`an_activation_token_from_a_click_brings_a_window_to_the_front`) runs a bar whose box asks for a token on a click. Three runs,
  the same each time: a made-up token leaves the focus on the window `kachel.test.b`; the token of a click, used at once, focuses
  `kachel.test.a` (the bar has no keyboard focus; the request carries the serial of the press on the bar); the token of a second
  click, used 3 s later, focuses `kachel.test.a` too. Niri refused none of them. If a later niri refuses a click's token, the
  action goes out without one (point 5), and the notification has no activation. niri 26.04 has the setting
  `debug { honor-xdg-activation-with-invalid-serial }`; the setup does not set it, and its meaning is read from the name only (not checked
  with a niri that refuses).
- **The interface.** `shell.activation_token(f)` is an action (E0510 in a binding or `derived`). It calls `f` later, as a handler, with
  `Some(token)` or `None`, never during the call. It answers `None` when the call is not made while an input handler runs (click,
  key, drag, edit, submit; not hover, dismiss, close, `time.after` or the callback itself), when the compositor has no
  `xdg_activation_v1`, or when there is no serial. An empty token is `None`. Each call gets one answer, in order. A hot reload drops
  the requests of the old generation, and their answers call nothing.
- **The request.** It carries the seat and the serial of the last left press or key, and the surface of that press or key while a bar
  of the shell still has it. Headless answers `headless-token`. Each answer is one line of `--fake-log`, `{"ActivationToken":{"token":...}}`
  (`null` for none), in order, next to the actions of niri (ADR 0027).

## Built (#267)
- **The package** is `crates/kachel-std/kachel/notifications/notifications.kl` (about 600 lines, in Kachel on `kachel/dbus`, no native
  code): `start`, `defaults`, the sources `shown`, `history` and `do_not_disturb`, and the actions `set_do_not_disturb`, `hold`,
  `release`, `dismiss`, `dismiss_all` and `invoke`; `Verdict` (`Show`, `Keep`, `Drop`) is what a rule returns. The served interface
  is the one of the specification 1.2, the same as `tests/golden/run/dbus_generated/xml/notifications.xml`. The version that
  `GetServerInformation` gives is a constant (`0.1.0`): the package cannot read the version of the binary.
- **Decisions of the design, as built.** The records are one list in a `state` (a notification, its flags, its time and its timer
  number); no function is in the state. The handlers that `start` serves capture the options. A timer is `time.after` with the number
  of its record: a timer that fires with another number does nothing. The history keeps the newest first; a shown notification is
  never trimmed out of it, and at most 100 are shown.
- **Tests.** The goldens `tests/golden/run/notifications_*` (contents, time, history, limit, rules, many actions, invoke) on both
  backends, with the fake D-Bus and the fake clock; the signals and their order are read from the fake log. `tests/notifications.rs`
  runs the package on a private bus with the real `notify-send` (fifteen tests: a plain, an action, a replaced, a critical, an
  expiring, a held, a closed one, a dropped one, the introspection, hostile input, a thousand, 100,000 strings, two reloads). The
  private bus helpers are shared through `tests/common/bus.rs` with `tests/dbus.rs`.
- **Measured** (the real bus, the JIT, one run): a text of 1 MB, one call, 18 ms; a thousand notifications in a row, 0.69 s in all, the
  slowest call 4 ms; 100,000 strings of actions in one call, 0.29 s.
- **What could not be written well in Kachel.**
  - `kachel/dbus` read a long list in quadratic time; `dbus.as_list` is the fix for the reading of a list of strings (the action list
    of 100,000 strings is answered in 0.29 s now).
  - A history of 10,000 costs quadratic time on arrival: 35 s for 10,000 arrivals in the JIT, the default is 100. `place` and `trim`
    scan the whole list on each arrival. The default of 100 does not show it; no fix is made here.
  - `key` and `end` are reserved words, so the action field is `name`, not `key`.
  - Timers cannot be cancelled, so each one carries a number and does nothing when its number is no longer the record's.
  - A loop that passes its array to a function copies the array on each call.
- **Not done (open).** Pictures are read since #268 (`image-data`, `image_data`, `icon_data`; ADR 0106, "Built (#268)"). The activation token is not seen on the real bus:
  the tests run without a compositor, so the action goes out without one; the token and its order (`ActivationToken` before
  `ActionInvoked`) are proven in the headless golden only (`inspect/notifications_invoke`, the answer `headless-token`). A reload
  whose time passes during the reload is not proven on the real bus (no test can hold the reload that long), and no golden
  covers it either. The reasons of the signals (1, 2, 3) are read from the fake log, not from `notify-send`, which
  shows only the action key and the end of its wait.
