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
insp window surface="$w" action=resize width=640 height=400 >/dev/null; settle
insp click surface="$w" node=#sound.devices-fold >/dev/null; settle
# At the smallest window the choices of the page end inside its scrolled part, also with the long names of the profiles.
edge() { bounds_of "$w" "$1" | awk -v e="$(bounds_of "$w" settings-page | awk '{ print $1 + $3 }')" '{ print ($1 + $3 <= e) ? "yes" : "no, at " $1 + $3 }'; }
expect_eq "the profile choice ends inside the page" "$(edge sound.profile.30-choice)" "yes"
expect_eq "the output choice ends inside the page" "$(edge sound.output-choice)" "yes"

finish "the long lists of the sound"
