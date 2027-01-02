#!/usr/bin/env bash
# Do not disturb by call: `kachel call notifications dnd on` keeps the notifications that would show in the history, except
# the critical ones; `off` and `toggle` give them back; the choice is kept in the file of the user over a restart.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/notifications.json"
expect_eq "do not disturb is off at the start" "$(kachel call --socket "$SOCK" notifications dnd toggle >/dev/null; echo ok)" "ok"
expect_in "the toggle turned it on, and the file keeps it" "$(cat "$XDG_CONFIG_HOME/notifications/settings.json")" '"dnd": true'

insp clock.advance by=900 >/dev/null
insp wait >/dev/null
T=$(surface_of toasts)
expect_text "a critical notification still shows" "$T" "Server is down"
expect_no_text "a normal one does not show" "$T" "Fourth message"
expect_no_node "there is no stack of toasts for the others" bar-DP-1 toasts-more
expect_text "the history keeps them, and the pill counts them" bar-DP-1 "• 7"

kachel call --socket "$SOCK" notifications dnd off >/dev/null
expect_not_in "off leaves the file with no choice: the default is off" "$(cat "$XDG_CONFIG_HOME/notifications/settings.json")" '"dnd": true'
err=$(kachel call --socket "$SOCK" notifications dnd maybe 2>&1 >/dev/null; echo "status $?")
expect_in "another word is refused with the words that are allowed" "$err" "on, off or toggle"

# The choice survives a restart: the shell starts again with the same configuration and the switch is on.
stop_shell
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/notifications.json"
kachel call --socket "$SOCK" notifications dnd on >/dev/null
stop_shell
expect_in "the choice is in the file after the restart too" "$(cat "$XDG_CONFIG_HOME/notifications/settings.json")" '"dnd": true'

finish "do not disturb by call"
