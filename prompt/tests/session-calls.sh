#!/usr/bin/env bash
# The calls of the session: `kachel call session lock` starts the lock program at once, and `kachel call session suspend`
# asks logind to suspend at once, without a question and without opening the menu.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/session.json"

insp call target=session name=lock >/dev/null
expect_in "the call lock starts the lock program of the shell" "$(cat "$FAKE_LOG")" '"Spawn":{"command":["kachel","lock","--","lock"]}'
expect_eq "the call lock does not open the menu" "$(surface_of session-menu)" ""

# logind answers what the machine can do a moment after the start; the call asks for the suspend after that.
settle
insp call target=session name=suspend >/dev/null
settle
expect_in "the call suspend asks logind to suspend" "$(cat "$FAKE_LOG")" '"method":"Suspend"'
expect_eq "the call suspend does not open the menu" "$(surface_of session-menu)" ""

finish "the calls of the session"
