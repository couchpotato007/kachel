#!/usr/bin/env bash
# The sound page at its smallest window (640 by 400) in each density, with no program, three and twenty programs, long names
# among them: no node reaches past the right edge of the window, and each program is one row. The pictures of the page at 860
# by 640 and at 640 by 400 are written to PICTURES (when it is set).
source "$(dirname "$0")/lib.sh"

PICTURES="${PICTURES:-}"

# A fake of the sound with N programs: the devices and cards of sound-many, and N streams, the names of 60 characters.
fake_with() {
  python3 - "$FAKES/sound-many.json" "$1" "$TMP/audio-$1.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
n = int(sys.argv[2])
d["streams"] = [{"id": 70 + i, "app": f"Program number {i:02d} with a name of sixty characters to cut abc", "binary": f"prog{i}",
                 "icon": "", "volume": 0.5, "device": 40} for i in range(n)]
json.dump(d, open(sys.argv[3], "w"))
PY
  echo "$TMP/audio-$1.json"
}

# check_page PROGRAMS DENSITY: opens the sound page at 640 by 400 in that density, and checks its fit and its rows.
check_page() {
  local n=$1 d=$2 W
  mkdir -p "$TMP/config/kachel"
  printf '{"look": {"density": "%s"}}' "$d" > "$TMP/config/kachel/settings.json"
  start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake audio="$(fake_with "$n")"
  insp wait >/dev/null
  settings_call settings open sound >/dev/null; insp wait >/dev/null
  W=$(settings_window)
  insp window surface="$W" action=resize width=640 height=400 >/dev/null; settle
  expect_eq "$n programs, $d: the page fits the window" "$(overflow_of "$W")" ""
  expect_eq "$n programs, $d: each program is one row" \
    "$(insp --json find surface="$W" type=Text | grep -o '"id":"sound.program.[0-9]*-name"' | sort -u | wc -l | tr -d ' ')" "$n"
  # A name keeps a width to be read in, the labels stand in one column and the sliders in one of their own.
  if [ "$n" -gt 0 ]; then
    expect_eq "$n programs, $d: a name has 60 px at least" \
      "$(bounds_of "$W" sound.program.70-name | awk '{ print ($3 >= 60) ? "yes" : "no, " $3 " px" }')" "yes"
    expect_eq "$n programs, $d: a program's name stands under the other labels" \
      "$(bounds_of "$W" sound.program.70-name | cut -d' ' -f1)" "$(bounds_of "$W" sound.output-name | cut -d' ' -f1)"
    expect_eq "$n programs, $d: the sliders of the programs stand in one column" \
      "$(for i in $(seq 70 $((69 + n))); do bounds_of "$W" "sound.program.$i-level" | cut -d' ' -f1; done | sort -u | wc -l)" "1"
  fi
  expect_eq "$n programs, $d: the word volume is not cut" "$(bounds_of "$W" sound.volume-name | awk '{ print ($3 >= 48) ? "yes" : "no, " $3 " px" }')" "yes"
  if [ -n "$PICTURES" ] && [ "$d" = roomy ]; then
    insp screenshot surface="$W" --out "$PICTURES/sound-$n-640.png" >/dev/null
    insp window surface="$W" action=resize width=860 height=640 >/dev/null; settle
    insp screenshot surface="$W" --out "$PICTURES/sound-$n-860.png" >/dev/null
  fi
  stop_shell
}

for n in 0 3 20; do
  for d in compact normal roomy; do
    check_page "$n" "$d"
  done
done

finish "the sound page fits the smallest window with none, three and twenty programs"
