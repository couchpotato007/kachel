#!/usr/bin/env bash
# The rules per program: a silent program keeps its notifications without counting them, a program with "no toast" keeps
# them in the history only, and "no history" leaves them nowhere, so they are not on the screen and not in the list. The
# settings page lists the programs and changes a rule by a click, and the file of the user keeps it.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/config/notifications"
printf '%s' '{"rules": [{"app": "music", "mode": "silent"}, {"app": "clock", "mode": "no toast"}, {"app": "chat", "mode": "no history"}]}' \
  >"$TMP/config/notifications/settings.json"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/notifications.json"
insp clock.advance by=900 >/dev/null
insp wait >/dev/null

T=$(surface_of toasts)
expect_text "a normal program's notification shows" "$T" "Fourth message"
expect_no_text "a silent program's notification does not show" "$T" "Now playing"
expect_no_text "a program with no toast does not show" "$T" "Tea is ready"
expect_no_text "a program with no history is on no screen" "$T" "Server is down"
expect_text "the bar counts the unread ones: the mail and the timer, not the silent song" bar-DP-1 "• 5"

insp click surface=bar-DP-1 node=#notifications-pill >/dev/null
insp wait >/dev/null
P=$(surface_of notifications-list)
expect_text "the history keeps the notification of the silent program" "$P" "Now playing: A song without a default action"
expect_no_text "a program with no history has no row" "$P" "Server is down"

# The settings page lists the programs with their modes; a click on a row moves its mode to the next one and keeps it.
settings_call settings open notifications >/dev/null
insp wait >/dev/null
W=$(settings_window)
expect_text "the rules page lists the programs" "$W" "clock"
expect_text "with the mode of each" "$W" "no toast"
insp click surface="$W" node=#settings-rows-0 >/dev/null
insp wait >/dev/null
expect_in "a click moves the first program to the next mode, and the file keeps it" \
  "$(cat "$XDG_CONFIG_HOME/notifications/settings.json")" '{"app":"mail","mode":"no toast"}'

# The same setting can be changed without a mouse: Tab enters the settings and Right advances its mode.
settings_call settings open notifications >/dev/null
insp wait >/dev/null
W=$(settings_window)
insp key surface="$W" key=Tab >/dev/null
insp key surface="$W" key=Right >/dev/null
insp wait >/dev/null
expect_in "the keyboard changes a program's mode too" \
  "$(cat "$XDG_CONFIG_HOME/notifications/settings.json")" '{"app":"mail","mode":"silent"}'

finish "the rules per program"
