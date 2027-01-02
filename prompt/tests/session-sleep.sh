#!/usr/bin/env bash
# The machine locks before it sleeps: while logind is asked to wait for a suspend, the shell holds its delay; on
# PrepareForSleep the shell starts the lock program, and it gives the delay back only when the session is locked (LockedHint).
# After the wake it takes a new delay.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/sleep.json"
insp clock.advance by=500 >/dev/null
expect_eq "the shell takes a delay at its start" "$(grep -c '"DbusCall".*"method":"Inhibit"' "$FAKE_LOG")" "1"
expect_in "the delay is held" "$(cat "$FAKE_LOG")" '"DbusHoldFd"'

insp clock.advance by=700 >/dev/null
settle
expect_in "PrepareForSleep starts the lock program" "$(cat "$FAKE_LOG")" '"Spawn":{"command":["kachel","lock","--","lock"]}'
expect_eq "the delay is still held until the session is locked" "$(grep -c '"DbusReleaseFd"' "$FAKE_LOG")" "0"

insp clock.advance by=1000 >/dev/null
settle
expect_eq "the delay is given back when LockedHint is true" "$(grep -c '"DbusReleaseFd"' "$FAKE_LOG")" "1"
order_lock=$(grep -n '"Spawn"' "$FAKE_LOG" | head -1 | cut -d: -f1)
order_release=$(grep -n '"DbusReleaseFd"' "$FAKE_LOG" | head -1 | cut -d: -f1)
expect_eq "the lock is started before the delay is given back" "$(( order_lock < order_release ))" "1"

insp clock.advance by=1000 >/dev/null
settle
expect_eq "after the wake a new delay is taken" "$(grep -c '"DbusCall".*"method":"Inhibit"' "$FAKE_LOG")" "2"

finish "the machine locks before it sleeps"
