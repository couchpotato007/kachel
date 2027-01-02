#!/usr/bin/env bash
# Without niri the launcher still lists the programs, and Enter closes it: the windows are none. Whether a program runs
# without niri is not shown here: `apps.start` goes through niri and answers Ok with none (FINDINGS.md, 93).
source "$(dirname "$0")/lib.sh"

export KACHEL_APP_DIRS="$FAKES/apps"
mkdir -p "$TMP/fs"
start_shell "$ROOT" --fake time="$FAKES/clock.json" --fake fs="$TMP/fs"

field_surface() { insp --json find id=launcher-field | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }

kachel call --socket "$SOCK" launcher toggle >/dev/null 2>&1
insp wait >/dev/null
l=$(field_surface)
expect_in "the programs are listed without niri" "$(insp --json find surface="$l" id=launcher-list-0-name)" '"id":"launcher-list-0-name"'
expect_in "the first program is Alacritty" "$(insp --json find surface="$l" id=launcher-list-0-note)" '"text":"terminal"'

insp type surface="$l" text=gimp >/dev/null
insp wait >/dev/null
expect_in "gimp finds the program" "$(insp --json find surface="$l" id=launcher-list-0-note)" '"text":"image editor"'
insp key surface="$l" key=Return >/dev/null
insp wait >/dev/null
expect_no_node "Enter closes the launcher without niri" "$l" "launcher-field"

finish "the launcher without niri"
