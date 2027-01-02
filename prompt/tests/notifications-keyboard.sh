#!/usr/bin/env bash
# The notifications history can be opened by the shell's call for a niri key, then searched and cleared with the keyboard
# alone: no click opens or operates the panel.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/notifications.json"
insp clock.advance by=900 >/dev/null
insp wait >/dev/null

kachel call --socket "$SOCK" panels toggle notifications >/dev/null
insp wait >/dev/null
S=$(surface_of notifications-list)
expect_in "the call for a niri key opens the history panel" "$S" "panel-"
expect_text "the keyboard-opened panel has its notifications" "$S" "Ann Lee: Fourth message"

# Search, clear and close the panel using only keys and text input.
insp key surface="$S" key=slash text=/ >/dev/null
insp type surface="$S" text=Tea >/dev/null
insp wait >/dev/null
expect_text "the keyboard search filters the history" "$S" "Timer: Tea is ready"
expect_eq "the panel has the height for the search" "$(texts_outside "$S" 14)" "0"
expect_no_text "the keyboard search hides other notifications" "$S" "Fourth message"
insp key surface="$S" key=Escape >/dev/null
insp key surface="$S" key=D text=D >/dev/null
insp wait >/dev/null
expect_node "the clear key asks before removing the history" "$S" notifications-ask-0
expect_eq "and the height for the question" "$(texts_outside "$S" 14)" "0"
insp key surface="$S" key=Return >/dev/null
insp wait >/dev/null
expect_text "Enter clears the history" "$S" "no notifications"
insp key surface="$S" key=Escape >/dev/null
insp wait >/dev/null
expect_no_node "Escape closes the history panel" bar-DP-1 notifications-list

finish "notifications by keyboard and call"
