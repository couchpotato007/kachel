#!/usr/bin/env bash
# The lid and its choices (`energy`): a choice acts only when the built-in monitor is the only one on (with an external monitor
# logind does nothing on closing the lid, and so does the choice); "lock" locks; suspend and hibernate lock first and then ask
# logind; a choice that the machine cannot do is refused in the row of the lid; a lid that logind keeps (a refused block) is
# shown as words: "set by the system".
source "$(dirname "$0")/lib.sh"

set_lid() { mkdir -p "$TMP/config/power-buttons"; printf '{"lid": "%s"}' "$1" > "$TMP/config/power-buttons/settings.json"; }
close_lid() { insp clock.advance by=1000 >/dev/null; insp wait >/dev/null; }

# With an external monitor (DP-2 beside the built-in eDP-1) the choice does nothing: logind's rule holds.
set_lid suspend
start_shell "$ROOT" --fake niri="$FAKES/niri-eDP-dock.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/power-laptop.json"
insp wait >/dev/null; close_lid
expect_not_in "with an external monitor the lid does not suspend" "$(fake_log dbus)" '"method":"Suspend"'
expect_not_in "with an external monitor the lid does not lock either" "$(cat "$FAKE_LOG")" '"command":["kachel","lock"'
stop_shell

# Alone, suspend locks first (the lock program is started), then logind is asked to suspend: the order is in the log.
set_lid suspend
start_shell "$ROOT" --fake niri="$FAKES/niri-laptop.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/power-laptop.json"
insp wait >/dev/null; close_lid
order_lock=$(grep -n '"command":\["kachel","lock"' "$FAKE_LOG" | head -1 | cut -d: -f1)
order_suspend=$(grep -n '"method":"Suspend"' "$FAKE_LOG" | head -1 | cut -d: -f1)
expect_eq "the lock program is started before the suspend is asked" "$([ -n "$order_lock" ] && [ -n "$order_suspend" ] && [ "$order_lock" -lt "$order_suspend" ] && echo yes)" "yes"
stop_shell

# The choice "lock" locks the session and asks logind for nothing.
set_lid lock
start_shell "$ROOT" --fake niri="$FAKES/niri-laptop.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/power-laptop.json"
insp wait >/dev/null; close_lid
expect_in "the choice lock starts the lock program" "$(cat "$FAKE_LOG")" '"command":["kachel","lock"'
expect_not_in "the choice lock does not suspend" "$(fake_log dbus)" '"method":"Suspend"'
stop_shell

# A choice that the machine cannot do (no hibernate here) is refused in the row of the lid, and logind is not asked.
set_lid hibernate
start_shell "$ROOT" --fake niri="$FAKES/niri-laptop.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/power-nocan.json"
insp wait >/dev/null; close_lid
expect_not_in "the machine that cannot hibernate is not asked to hibernate" "$(fake_log dbus)" '"method":"Hibernate"'
settings_call settings open power >/dev/null 2>&1; insp wait >/dev/null
expect_in "the row of the lid says the machine cannot hibernate" "$(insp find surface="$(settings_window)" type=Text)" "the machine cannot hibernate"
stop_shell

# A refused block: logind keeps the lid, and the row says so in words, with no choice to make.
set_lid lock
start_shell "$ROOT" --fake niri="$FAKES/niri-laptop.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/power-refused-take.json"
insp wait >/dev/null
settings_call settings open power >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
expect_in "a lid that logind keeps is set by the system" "$(insp find surface="$W" type=Text)" "set by the system"
expect_no_node "and has no choice of its own" "$W" "power.lid-choice"
stop_shell

finish "the lid: the choices act only alone, lock and suspend lock first, a choice the machine cannot do is refused, a refused block is words"
