#!/usr/bin/env bash
# The launcher by mouse: a press on the prompt opens it under the bar, typing filters the entries, a press on a row
# starts the program and closes the launcher, and the start is counted in the state file of the launcher.
source "$(dirname "$0")/lib.sh"

export KACHEL_APP_DIRS="$FAKES/apps"
mkdir -p "$TMP/fs"
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake fs="$TMP/fs"

# The launcher is a panel of its own; its field is found by its id.
field_surface() { insp --json find id=launcher-field | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }

insp click surface=bar-DP-1 node=#prompt >/dev/null
insp wait >/dev/null
l=$(field_surface)
expect_eq "a press on the prompt opens the launcher" "$([ -n "$l" ] && echo yes)" "yes"
expect_text "the launcher shows its title" "$l" "run"
expect_in "the first row is the first program by name" "$(insp --json find surface="$l" id=launcher-list-0-name)" '"text":"Alacritty"'

# Typing filters: "fi" leaves Files and Firefox, and the window of Firefox, best first.
insp type surface="$l" text=fi >/dev/null
insp wait >/dev/null
expect_in "the typed text is in the field" "$(insp --json find surface="$l" id=launcher-field)" '"text":"fi"'
expect_in "Files is the first row, with its note" "$(insp --json find surface="$l" id=launcher-list-0-note)" '"text":"file manager"'
expect_in "Firefox is the second row, with its note" "$(insp --json find surface="$l" id=launcher-list-1-note)" '"text":"web browser"'
expect_in "the window of Firefox is the third row, on its workspace" "$(insp --json find surface="$l" id=launcher-list-2-note)" '"text":"window · ws 1"'
expect_in "the new matching result is labelled as a network command" "$(insp --json find surface="$l" id=launcher-list-3-note)" '"text":"network"'
expect_in "the command kind has a visible sign" "$(insp --json find surface="$l" id=launcher-list-3-sign)" '"text":">"'

# A press on the second row starts Firefox and closes the launcher.
insp click surface="$l" node=#launcher-list-1 >/dev/null
insp wait >/dev/null
expect_in "the press starts firefox" "$(fake_log niri Spawn)" 'firefox'
expect_no_node "the launcher closes after a start" "$l" "launcher-field"
expect_in "the start is counted in the state file" "$(fake_log fs launcher.json)" 'firefox'

stop_shell
finish "the launcher by mouse"
