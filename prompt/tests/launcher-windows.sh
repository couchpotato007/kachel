#!/usr/bin/env bash
# The open windows are entries of the launcher too: a window is found by its title or its app id, and Enter focuses it.
source "$(dirname "$0")/lib.sh"

export KACHEL_APP_DIRS="$FAKES/apps"
mkdir -p "$TMP/fs"
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake fs="$TMP/fs"

field_surface() { insp --json find id=launcher-field | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }

insp click surface=bar-DP-1 node=#prompt >/dev/null
insp wait >/dev/null
l=$(field_surface)
insp type surface="$l" text=brow >/dev/null
insp wait >/dev/null
expect_in "the window is the first row: its title starts with the text, on its workspace" "$(insp --json find surface="$l" id=launcher-list-0-note)" '"text":"window · ws 1"'
expect_in "Firefox, the program, is the second row: only its generic name matches" "$(insp --json find surface="$l" id=launcher-list-1-note)" '"text":"web browser"'

insp key surface="$l" key=Return >/dev/null
insp wait >/dev/null
expect_in "Enter on the window focuses it, by its id" "$(fake_log niri FocusWindow)" '"FocusWindow":{"id":2}'
expect_no_node "and the launcher closes" "$l" "launcher-field"

# A window is also found by its app id, which is its title's fallback when it has none.
insp click surface=bar-DP-1 node=#prompt >/dev/null
insp wait >/dev/null
l=$(field_surface)
insp type surface="$l" text=fire >/dev/null
insp wait >/dev/null
expect_in "the window is found by its app id" "$(insp --json find surface="$l" id=launcher-list-1-note)" '"text":"window · ws 1"'

finish "the windows in the launcher"
