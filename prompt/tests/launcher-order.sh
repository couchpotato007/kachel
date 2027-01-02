#!/usr/bin/env bash
# What is used comes first: a program that was started lifts among the ones that match about as well, and the counts
# are kept over a restart: the file that a start writes is the one the next run reads.
source "$(dirname "$0")/lib.sh"

export KACHEL_APP_DIRS="$FAKES/apps"
STATE="$TMP/fs/home/user/.local/state/prompt/launcher.json"
mkdir -p "$(dirname "$STATE")"

# The counts of an earlier run: Gimp was started five times, at the time of the clock.
now=$(date -u -d 2027-01-02T14:32:00Z +%s)
printf '[{"id":"gimp","score":5.0,"at":%s}]' "$now" >"$STATE"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake fs="$TMP/fs"
first_row() { insp --json find id=launcher-list-0-note | grep -oE '"text":"[^"]*"' | head -1; }
field_surface() { insp --json find id=launcher-field | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }

kachel call --socket "$SOCK" launcher toggle >/dev/null 2>&1
insp wait >/dev/null
l=$(field_surface)
expect_in "with an empty field the program used most comes first" "$(insp --json find surface="$l" id=launcher-list-0-note)" '"text":"image editor"'
insp key surface="$l" key=Return >/dev/null
insp wait >/dev/null
expect_in "Enter starts Gimp" "$(fake_log niri Spawn)" 'gimp'
expect_in "and the count of Gimp is written to the file of the launcher" "$(fake_log fs launcher.json)" 'gimp'
stop_shell

# The next run reads the file that the run wrote: the text of its last write to the file of the launcher.
python3 - "$FAKE_LOG" "$STATE" <<'PY'
import json, sys
text = None
for line in open(sys.argv[1]):
    try:
        write = json.loads(line).get("WriteFile")
    except ValueError:
        continue
    if write and write["path"].endswith("launcher.json"):
        text = write["text"]
if text is not None:
    open(sys.argv[2], "w").write(text)
PY
expect_in "the run wrote the counts to the state directory" "$(cat "$STATE")" '"id":"gimp"'

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake fs="$TMP/fs"
kachel call --socket "$SOCK" launcher toggle >/dev/null 2>&1
insp wait >/dev/null
l=$(field_surface)
expect_in "after a restart Gimp is still the first row" "$(insp --json find surface="$l" id=launcher-list-0-note)" '"text":"image editor"'
expect_text "the first row is Gimp, by its name" "$l" "Gimp"

finish "the uses are counted and kept"
