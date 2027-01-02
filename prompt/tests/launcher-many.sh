#!/usr/bin/env bash
# Many entries: 200 programs and one with a very long name. At most eight rows are shown, the rest scroll with the choice,
# a long name is cut with an ellipsis, and a text that finds nothing says so.
source "$(dirname "$0")/lib.sh"

APPS="$TMP/apps"
mkdir -p "$APPS"
for i in $(seq -w 1 200); do
  printf '[Desktop Entry]\nType=Application\nName=Program %s\nGenericName=tool number %s\nExec=program%s\n' "$i" "$i" "$i" >"$APPS/program$i.desktop"
done
cp "$FAKES/apps/longname.desktop" "$APPS/"
export KACHEL_APP_DIRS="$APPS"
mkdir -p "$TMP/fs"
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake fs="$TMP/fs"

field_surface() { insp --json find id=launcher-field | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }
chosen() { insp --json state.get path=launcher | grep -oE '"chosen":[0-9]+' | grep -oE '[0-9]+$'; }

kachel call --socket "$SOCK" launcher toggle >/dev/null 2>&1
insp wait >/dev/null
l=$(field_surface)
expect_no_node "at most eight rows are shown" "$l" "launcher-list-8"
expect_node "eight rows are shown" "$l" "launcher-list-7"

# The long name is cut with an ellipsis, and its row is not cut beyond it.
expect_in "the long name is cut with an ellipsis" "$(insp --json find surface="$l" type=Text)" 'An extremely long program name th…'

# Down moves past the eighth row, and the list moves with the choice.
for i in $(seq 1 9); do insp key surface="$l" key=Down >/dev/null; done
insp wait >/dev/null
expect_eq "nine Downs choose the tenth entry" "$(chosen)" "9"
expect_in "the row at the top is now the third entry, as the list moved" "$(insp --json find surface="$l" id=launcher-list-0-note)" '"text":"tool number 002"'
expect_in "the tenth entry is the last row shown" "$(insp --json find surface="$l" id=launcher-list-7-note)" '"text":"tool number 009"'

# A text that finds nothing is said so.
insp type surface="$l" text=qqzz >/dev/null
insp wait >/dev/null
expect_text "nothing found is shown in words" "$l" "nothing found"

finish "many entries and long names"
