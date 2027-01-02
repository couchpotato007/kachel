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

## Built (#269)
- **The toasts of the sample bar** are `examples/bar/toasts.kl`, a file of the bar's package (no import): `Toasts { output }` is a
  `Panel` on the focused output, and the bar shows it only there and while a notification is shown (`open_on`). The panel takes no
  room in the bar and cuts nothing: its surface is the cards with a margin for the shadows.
- **Decisions, as built.** At most five toasts are on the panel (`most_toasts`); the critical ones come first, then the others in
  the order `shown()` gives, and the rest are counted as "+N more" (`toasts-more`). A toast's height is computed from its content
  (`toast_height`), so a leaving toast glides its height to nothing and the ones under it move up. A text is cut into at most three
  lines of 46 characters, or of 38 beside a picture or icon (the text column is 266 px there), and the last line ends in "…"; a
  line that is still too wide for its column is cut by the layout (`min_width = 0px`, `shrink = 1`, in a `Row` that takes the column's
  width, ADR 0081). Hovering a toast holds its time (`state held`); the hold is released on leave, when the focus moves to another
  output, and when the held toast is no longer among the five (`shell.on_change`).
- **Headless panels move in place** (ADR 0073, *Changed in #269*): a toast that changes the height of the panel keeps the panel's
  name, so `panel-N` changes only when the panel really closes (the last toast gone, or the focus on another output).
- **Tests.** The golden `tests/golden/inspect/bar_toasts` (both backends; the fake D-Bus `dbus.json`, the fake clock, the focus on
  HDMI-A-1 and back): appearing, the five at most, the hold, the leave, the close reasons and the order of the fake log (the token before
  the action). The unit tests of the package (`kachel test examples/bar`) cover the lines, the height and the order of `visible`.
  The existing bar goldens run with an empty fake D-Bus (`tests/golden/inspect/bar_no_notifications.json`), so the warning of the
  missing bus is not printed there. `kachel-ui` has a test for the in-place resize (`a_panel_that_grows_keeps_its_name_and_its_hover`).
- **On a nested niri (#269, Part B).** `the_sample_bar_shows_toasts_on_a_nested_niri` (`tests/nested_niri.rs`) shows the toasts on the
  setup's own bus: a `notify-send` toast whose button ends it with its key, a critical toast with a picture that is replaced and clicked
  (the token comes before the action and focuses the window), and a withdrawn one that takes its panel with it. It passed three runs in a row.
- **Seen in the record strips** (`kachel inspect record`, 8 frames over 400 ms, on the golden's timeline): a new toast slides in from
  the right and fades in over about 224 ms, with nothing overlapping. When a toast with another one below leaves (here `Six`, closed
  by its sender), the card below moves up with the shrinking box, in the same 200 ms. The box of the leaving toast shrinks, its
  card keeps its height and fades, so the card below covers the lower part of it on the way; a clip would avoid this and would
  cut the shadows, so it stays. The last toast to leave
  fades out with its panel (opacity 1 to 0.02 in 176 ms) and nothing moves.
- **Not done or open.** The button labels have `min_width = 0px, shrink = 1` but sit in a box of their natural width, so a label that is
  too wide is not cut (the buttons are short; a cut needs a width on the button). The text lines are cut to the column by the layout, not
  by the count of characters: a wide script can still use more pixels in 38 characters than a narrow one.

## Built (#270)
- **The history of the sample bar** is `examples/bar/history.kl`, a file of the bar's package: a `Bell` between the theme buttons and
  the clock, and `History { output }`, a `Panel` in the corner of the toasts. The bell of an output opens its history, closes it when it
  is open there, and only one history is open at a time (`history_on`). Opening it releases the held toast (`release_held`), and the
  toasts of that output are not shown while it is open (`open_on`, `history_shown_on`).
- **The news.** `news` is one flag for all outputs: an entry that came after `seen`, or any entry before the first look. Opening and
  closing the history set `seen` to the time now, so the dot is gone on both bells when the history is open.
- **Waiting.** `notifications.waiting(id)` (the service, one source): the record exists, is kept and the sender was not told that it
  closed. A click on an entry runs its default action only while it waits (and has one), and closes the history; the entries that do
  not wait have no hover look, but every entry is a stop of Tab, so that Delete reaches it.
- **Decisions, as built.** An entry is 356 px wide with a height computed from its content (`entry_height`: 20 px of padding, the app
  name 14, the title 16, 15 for each text line, 28 for the buttons while it waits), so an entry that leaves glides its height to nothing
  (`exiting`), and the ones under it move up, as a toast does. The text is cut to two lines (`lines`, the same cut as a toast's); the
  title and the lines have `max_width` of the text column (312 px, 262 px beside a picture), so a long title is cut inside the card.
  The age is `age(from, now)`, from a clock of one minute (`time.now(60s)`) inside the panel, so nothing ticks while it is closed; it
  therefore lags up to a minute behind the true time. The list is a `Scroll` of at most 480 px. The switch is a row whose knob glides.
- **Tests.** The golden `tests/golden/inspect/bar_history` (both backends, two outputs, the fake D-Bus `dbus.json`): the dot, the
  history on one output with the toasts gone, the order and the ages, the click of a waiting entry (token, action, close), the scroll,
  the glide of a dismissal, "do not disturb" by its switch, a quiet entry without a toast, a critical one with a toast, Escape, a theme
  change reaching the open panel, Tab and Delete, "Clear all", and the fake log. The unit tests of `examples/bar` cover `age` at the
  borders (59 s, 60 s, 59 min, 60 min, 23 h, 24 h). `waiting` has an expectation in `tests/golden/run/notifications_time`.
- **An entry is one element** whether it waits or not: with one element for each case, a notification whose time ended in the open
  panel was a new element, so the old one glided out beside it and the focus went. A click on one that does not wait does nothing.
- **On a real compositor.** `the_sample_bar_shows_toasts_on_a_nested_niri` goes on with the history: the bell opens it in place of the
  toasts, the switch turns "do not disturb" on, a quiet notification is in the history only, and a click on a waiting entry sends
  `ActivationToken` before `ActionInvoked` and closes the panel.
- **The focus after Delete.** Tab goes on from the place of the entry that left (ADR 0101, point 2), so it reaches the one that moved up.
- **Open.** The dot is global, not per output.

## Checked in #275 (proposed by Claude, for review)
- Point 4 (markup) removes markup from the text only. The specification gives markup to the body alone, so a title such as `a < b`
  is shown as it came.
- A timer of a notification whose entry was replaced is not cancelled: it does nothing when it ends, and ends by itself.
