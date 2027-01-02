#!/usr/bin/env bash
# The height of the launcher stays the same while one types: the rows are always eight rows high, so a filter that finds
# two entries, or none, does not change the frame.
source "$(dirname "$0")/lib.sh"

export KACHEL_APP_DIRS="$FAKES/apps"
mkdir -p "$TMP/fs"
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake fs="$TMP/fs"

field_surface() { insp --json find id=launcher-field | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }

insp click surface=bar-DP-1 node=#prompt >/dev/null
insp wait >/dev/null
l=$(field_surface)
rows_of() { bounds_of "$l" launcher-rows | awk '{ print $4 }'; }
full=$(rows_of)
expect_num "the rows are eight rows high at rest" "$full" "256"

insp type surface="$l" text=fi >/dev/null
insp wait >/dev/null
expect_num "two entries leave the height as it is" "$(rows_of)" "$full"

insp type surface="$l" text=zz >/dev/null
insp wait >/dev/null
expect_num "nothing found leaves it as it is too" "$(rows_of)" "$full"

finish "the height of the launcher"
