#!/usr/bin/env bash
# The session menu by mouse: a right click on the prompt of the bar opens it as a floating surface titled "session", with
# its rows; a click on a row runs it; a press outside closes it. Hibernate is there because the machine can hibernate.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/session.json"

expect_eq "the menu is closed at the start" "$(surface_of session-menu)" ""

insp click surface=bar-DP-1 node=#prompt button=right >/dev/null
settle
m=$(surface_of session-menu)
expect_in "a right click on the prompt opens the menu as a surface of its own" "$m" "panel-"
expect_text "the menu has the title session" "$m" "session"
for row in lock "log out" suspend hibernate restart "power off"; do
  expect_text "the menu has the row $row" "$m" "$row"
done
expect_text "the note of lock is its key" "$m" "l"
expect_in "the menu is on the first monitor, where the prompt is" "$(insp --json tree surface="$m")" '"output":"DP-1"'

# A click on the row of suspend runs it: logind is asked to suspend, and the menu closes when the answer comes.
insp click surface="$m" node=#session-list-2 >/dev/null
settle
expect_in "the row suspend asks logind to suspend" "$(cat "$FAKE_LOG")" '"method":"Suspend"'
expect_eq "the menu closes when the suspend is done" "$(surface_of session-menu)" ""

# A click on the row of lock starts the lock program of the shell, through the compositor, and closes the menu.
insp click surface=bar-DP-1 node=#prompt button=right >/dev/null
settle
m=$(surface_of session-menu)
insp click surface="$m" node=#session-list-0 >/dev/null
settle
expect_in "the row lock starts the lock program of the shell" "$(cat "$FAKE_LOG")" '"Spawn":{"command":["kachel","lock","--","lock"]}'
expect_eq "the menu closes after lock" "$(surface_of session-menu)" ""

# A press outside the menu closes it.
insp click surface=bar-DP-1 node=#prompt button=right >/dev/null
settle
expect_in "the menu is open again" "$(surface_of session-menu)" "panel-"
insp click surface=bar-DP-1 x=700 y=4 >/dev/null
settle
expect_eq "a press on the bar beside it closes the menu" "$(surface_of session-menu)" ""

finish "the session menu by mouse"
