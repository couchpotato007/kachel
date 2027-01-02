#!/usr/bin/env bash
# While the notifications panel is open on a monitor, no toasts show on it: what comes in is in the panel's list. They show
# again, those whose time is not over, when the panel closes.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/notifications.json"
insp clock.advance by=900 >/dev/null
insp wait >/dev/null

expect_in "the toasts show before the panel opens" "$(surface_of toasts)" "panel-"
insp click surface=bar-DP-1 node=#notifications-pill >/dev/null
insp wait >/dev/null
s1=$(stage_of DP-1)
expect_in "the panel is open on the monitor" "$s1" "panel-"
expect_eq "no toast shows on the monitor while the panel is open" "$(surface_of toasts)" ""

insp key surface="$s1" key=Escape >/dev/null
insp wait >/dev/null
expect_in "the toasts show again when the panel closes" "$(surface_of toasts)" "panel-"

finish "the toasts wait while the notifications panel is open"
