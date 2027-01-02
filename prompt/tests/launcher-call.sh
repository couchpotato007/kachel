#!/usr/bin/env bash
# `kachel call launcher` opens, toggles and closes the launcher on the monitor that has the focus, and a press on the
# prompt of another monitor opens it there instead: one launcher is open at a time.
source "$(dirname "$0")/lib.sh"

export KACHEL_APP_DIRS="$FAKES/apps"
mkdir -p "$TMP/fs"
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake fs="$TMP/fs"

field_surface() { insp --json find id=launcher-field | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }
output_of() { insp --json tree surface="$1" | grep -oE '"output":"[^"]*"' | head -1 | grep -oE '"[^"]*"$' | tr -d '"'; }

expect_in "the launcher is a command of the shell" "$(kachel call --socket "$SOCK" --list 2>&1)" "launcher toggle"
expect_in "and it has open and close" "$(kachel call --socket "$SOCK" --list 2>&1)" "launcher open"

kachel call --socket "$SOCK" launcher toggle >/dev/null 2>&1
insp wait >/dev/null
l=$(field_surface)
expect_eq "the call opens it on the focused monitor" "$(output_of "$l")" "DP-1"
expect_eq "and nowhere else" "$(insp --json find surface=bar-DP-2 id=launcher-field | grep -c '"matches":\[{')" "0"

kachel call --socket "$SOCK" launcher toggle >/dev/null 2>&1
insp wait >/dev/null
expect_eq "a second call closes it" "$(field_surface)" ""

kachel call --socket "$SOCK" launcher open >/dev/null 2>&1
kachel call --socket "$SOCK" launcher open >/dev/null 2>&1
insp wait >/dev/null
l=$(field_surface)
expect_eq "open opens it, and a second open keeps it open" "$(output_of "$l")" "DP-1"
kachel call --socket "$SOCK" launcher close >/dev/null 2>&1
insp wait >/dev/null
expect_eq "close closes it" "$(field_surface)" ""

# The prompt of the second monitor opens the launcher there; a press on the prompt of that monitor closes it again.
insp click surface=bar-DP-2 node=#prompt >/dev/null
insp wait >/dev/null
l=$(field_surface)
expect_eq "a press on the prompt of DP-2 opens the launcher on DP-2" "$(output_of "$l")" "DP-2"
insp click surface=bar-DP-2 node=#prompt >/dev/null
insp wait >/dev/null
expect_eq "a second press on that prompt closes it" "$(field_surface)" ""

# A press outside the launcher closes it, and the press is not passed on to the bar.
insp click surface=bar-DP-1 node=#prompt >/dev/null
insp wait >/dev/null
expect_eq "the prompt of DP-1 opens it again" "$(output_of "$(field_surface)")" "DP-1"
insp click surface=bar-DP-2 node=#clock >/dev/null
insp wait >/dev/null
expect_eq "a press outside the launcher closes it" "$(field_surface)" ""

finish "the launcher by calls and by the prompt"
