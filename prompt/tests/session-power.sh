#!/usr/bin/env bash
# What the machine refuses: the row is left out when logind says the machine cannot do it, and an answer that logind refuses
# is shown in the menu, in words, where it happened. Without logind there are only lock and log out.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/session-no-hibernate.json"
insp call target=session name=toggle >/dev/null
settle
m=$(surface_of session-menu)
expect_no_text "hibernate is left out where the machine cannot hibernate" "$m" "hibernate"
expect_text "suspend is there" "$m" "suspend"
insp call target=session name=toggle >/dev/null
settle
expect_eq "the menu closes with the second call" "$(surface_of session-menu)" ""
stop_shell

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/session-refused.json"
insp call target=session name=toggle >/dev/null
settle
m=$(surface_of session-menu)
key() { insp key surface="$m" key="$@" >/dev/null; }
key s
key Return
settle
expect_text "the refusal of logind is shown in the menu, in words" "$m" "logind refused: not allowed"
expect_eq "the menu stays open on a refusal" "$(surface_of session-menu)" "$m"
stop_shell

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json"
insp call target=session name=toggle >/dev/null
settle
m=$(surface_of session-menu)
expect_text "without logind the menu has lock" "$m" "lock"
expect_text "and log out" "$m" "log out"
expect_no_text "without logind there is no suspend" "$m" "suspend"
expect_no_text "without logind there is no restart" "$m" "restart"
expect_no_text "without logind there is no power off" "$m" "power off"
expect_no_text "without logind there is no hibernate" "$m" "hibernate"

# Hibernate where the machine allows it: the letter h chooses the row, and Enter asks logind to hibernate.
stop_shell
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/session.json"
insp call target=session name=toggle >/dev/null
settle
m=$(surface_of session-menu)
insp key surface="$m" key=h >/dev/null
insp key surface="$m" key=Return >/dev/null
settle
expect_in "hibernate, where allowed, asks logind to hibernate" "$(cat "$FAKE_LOG")" '"method":"Hibernate"'
expect_eq "and the menu closes" "$(surface_of session-menu)" ""
stop_shell

finish "what the machine refuses"
