#!/usr/bin/env bash
# The overview follows niri while it is open: a window that comes appears on its workspace, a window that goes is gone,
# and the cursor stays on its own window by id, even when the windows before it change their places. The events of the
# fake come 3 s and 3.5 s into the run, so the cursor is put first and the clock is moved on by hand.
source "$(dirname "$0")/lib.sh"

export KACHEL_APP_DIRS="$FAKES/apps"
start_shell "$ROOT" --fake niri="$FAKES/niri-events.json" --fake time="$FAKES/clock.json"

ov() { insp --json find id=overview-body | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }
current_pick() { insp --json state.get path=overview | python3 -c "import json,sys; d=json.load(sys.stdin); print(json.dumps(d['derived']['current']['pick']))"; }

kachel call --socket "$SOCK" overview toggle >/dev/null 2>&1
settle
o=$(ov)
# Focus window 2, then Right three times: window 5 does not exist yet, so the line is 2, 10, 11.
insp key surface="$o" key=Right >/dev/null; settle
insp key surface="$o" key=Right >/dev/null; settle
expect_eq "the cursor is on window 11 before the changes" "$(current_pick)" '{"Win": 11}'

insp clock.advance by=4000 >/dev/null; settle
expect_text "a window that comes is shown on its workspace" "$o" "arriving"
expect_no_text "a window that goes is not shown" "$o" "window 5"
expect_eq "the cursor stays on window 11, whose place has moved" "$(current_pick)" '{"Win": 11}'

finish "the overview follows niri while it is open"
