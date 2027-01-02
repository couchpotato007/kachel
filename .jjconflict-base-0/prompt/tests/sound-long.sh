#!/usr/bin/env bash
# The sound panel with eight outputs shows five rows, and the row with the focus is always among them: the list goes along with
# the keys, and Enter chooses the row that is lit. On the page a card with many profiles wraps them inside the page.
source "$(dirname "$0")/lib.sh"

python3 - "$TMP/many.json" <<'PY'
import json, sys
devices = [{"id": 40 + i, "name": f"out{i}", "title": f"Output {i}", "volume": 0.4, "default": i == 0} for i in range(8)]
profiles = [{"index": i, "name": f"p{i}", "title": f"Analog Surround {i} Output", "available": True} for i in range(9)]
card = {"id": 30, "name": "card", "title": "Card", "profile": 1, "profiles": profiles}
json.dump({"devices": devices, "streams": [], "cards": [card]}, open(sys.argv[1], "w"))
PY
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake audio="$TMP/many.json"
insp wait >/dev/null
insp click surface=bar-DP-1 node=#sound-pill >/dev/null; settle
s1=$(stage_of DP-1)
expect_text "the list starts at the chosen output" "$s1" "Output 0"
expect_no_text "the last output is not in view yet" "$s1" "Output 7"
insp key surface="$s1" key=End >/dev/null; settle
expect_text "End brings the last output into view" "$s1" "Output 7"
insp key surface="$s1" key=Up >/dev/null; insp key surface="$s1" key=Return >/dev/null; settle
expect_in "Enter chooses the row with the focus" "$(fake_log audio)" '"AudioDefault":{"id":46}'

settings_call settings open sound >/dev/null; settle
w=$(settings_window)
# The window is 720 px wide: each profile ends inside it.
for i in 0 1 2 3 4 5 6 7 8; do
  expect_eq "profile $i ends inside the page" "$(bounds_of "$w" "sound-profile-30-$i" | awk '{ print ($1 + $3 <= 720) ? "yes" : "no, at " $1 + $3 }')" "yes"
done

finish "the long lists of the sound"
