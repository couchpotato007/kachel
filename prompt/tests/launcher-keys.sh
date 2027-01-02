#!/usr/bin/env bash
# The launcher by keyboard alone: it is opened by its call, the field has the focus, Up and Down and Ctrl-n move the
# choice, Enter starts it, and Escape clears the text first and closes the launcher with an empty field.
source "$(dirname "$0")/lib.sh"

export KACHEL_APP_DIRS="$FAKES/apps"
mkdir -p "$TMP/fs"
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake fs="$TMP/fs"

field_surface() { insp --json find id=launcher-field | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }
chosen() { insp --json state.get path=launcher | grep -oE '"chosen":[0-9]+' | grep -oE '[0-9]+$'; }

kachel call --socket "$SOCK" launcher toggle >/dev/null 2>&1
insp wait >/dev/null
l=$(field_surface)
expect_eq "the call opens the launcher" "$([ -n "$l" ] && echo yes)" "yes"

# The field has the focus, so the typed text goes into it, and the arrows move the choice.
insp type surface="$l" text=b >/dev/null
insp wait >/dev/null
expect_eq "the first entry is chosen" "$(chosen)" "0"
insp key surface="$l" key=Down >/dev/null
expect_eq "Down moves the choice to the second entry" "$(chosen)" "1"
insp key surface="$l" key=n mods=ctrl >/dev/null
expect_eq "Ctrl-n moves the choice on too" "$(chosen)" "2"
insp key surface="$l" key=Up >/dev/null
expect_eq "Up moves it back" "$(chosen)" "1"
insp key surface="$l" key=Up >/dev/null; insp key surface="$l" key=Up >/dev/null
expect_eq "Up stops at the first entry" "$(chosen)" "0"

# `b` finds the entries with a b, Blender first: the typed text stays in the field.
insp key surface="$l" key=Return >/dev/null
insp wait >/dev/null
expect_in "Enter starts the chosen entry" "$(fake_log niri Spawn)" 'blender'
expect_no_node "and the launcher closes" "$l" "launcher-field"

# Escape clears a typed text first, and closes the launcher only with the field empty.
kachel call --socket "$SOCK" launcher open >/dev/null 2>&1
insp wait >/dev/null
l=$(field_surface)
insp type surface="$l" text=ff >/dev/null
insp wait >/dev/null
insp key surface="$l" key=Escape >/dev/null
insp wait >/dev/null
expect_in "the first Escape clears the text" "$(insp --json find surface="$l" id=launcher-field)" '"text":""'
expect_eq "the launcher is still open after it" "$(field_surface)" "$l"
insp key surface="$l" key=Escape >/dev/null
insp wait >/dev/null
expect_no_node "the second Escape closes the launcher" "$l" "launcher-field"

# A text that finds nothing says so, and Enter starts nothing.
kachel call --socket "$SOCK" launcher toggle >/dev/null 2>&1
insp wait >/dev/null
l=$(field_surface)
insp type surface="$l" text=zzqx >/dev/null
insp wait >/dev/null
expect_text "nothing found is said in words" "$l" "nothing found"
expect_no_node "no row is shown" "$l" "launcher-list-0"
before=$(fake_log niri Spawn | wc -l)
insp key surface="$l" key=Return >/dev/null
expect_eq "Enter starts nothing when nothing is found" "$(fake_log niri Spawn | wc -l)" "$before"

finish "the launcher by keyboard alone"
