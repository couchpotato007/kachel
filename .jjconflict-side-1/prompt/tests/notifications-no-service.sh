#!/usr/bin/env bash
# The shell and its history panel work without a fake notification sender or notification-service fixture: no notifications
# is an ordinary empty state, not a failed shell.
source "$(dirname "$0")/lib.sh"

# The empty D-Bus fake supplies the bus adapter but no notification sender or service fixture.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/no-services.json"
expect_node "the bar has its notifications pill with no sender" bar-DP-1 notifications-pill
expect_no_node "no toast panel is opened when nothing arrived" bar-DP-1 toasts

kachel call --socket "$SOCK" panels toggle notifications >/dev/null
insp wait >/dev/null
S=$(surface_of notifications-empty)
expect_in "the empty history opens without a notification fixture" "$S" "panel-"
expect_text "the panel explains the empty state" "$S" "no notifications"
expect_eq "the empty run has no error log" "$(insp logs | grep -c '^err:' || true)" "0"

finish "notifications without a sender fixture"
