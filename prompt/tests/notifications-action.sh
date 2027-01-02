#!/usr/bin/env bash
# An action on a toast is a button that sends the action name the program provided, not the label shown to the user.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/notifications.json"
insp clock.advance by=900 >/dev/null
insp wait >/dev/null
T=$(surface_of toasts)

expect_node "the action is a button on its toast" "$T" toast-2-dismiss
insp click surface="$T" node=#toast-2-dismiss >/dev/null
insp wait >/dev/null
expect_in "the click sends the action's name to its sender" "$(grep -F ActionInvoked "$FAKE_LOG")" '"dismiss"'

finish "a notification action"
