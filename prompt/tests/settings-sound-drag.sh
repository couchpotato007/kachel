#!/usr/bin/env bash
# The sliders of the sound page by mouse: a drag of the output's volume and of a program's volume follows the pointer at each
# move (the readout shows the level the drag holds), and back; a report of the service in the middle of a drag does not pull
# the readout back.
source "$(dirname "$0")/lib.sh"

num() { grep -oE '[0-9]+' | head -1; }
# follows LABEL READOUTS...: the readouts rise at each move to the right, and the move back to the left is below the first.
follows() {
  local label="$1"; shift
  local vals=("$@") ok=yes i
  for i in $(seq 1 $((${#vals[@]} - 2))); do
    [ "${vals[$i]}" -gt "${vals[$((i - 1))]}" ] || ok=no
  done
  [ "${vals[${#vals[@]} - 1]}" -le "${vals[0]}" ] || ok=no
  expect_eq "$label follows the pointer at each move, and back" "$ok" "yes"
}

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake audio="$FAKES/sound-many.json"
insp wait >/dev/null
settings_call settings open sound >/dev/null; settle
W=$(settings_window); settle

# The output's volume: a drag over five places, then back to the first.
mapfile -t raw < <(drag_steps "$W" sound.volume-level sound.volume-level-words 0.3 0.4 0.5 0.6 0.7)
v=(); for r in "${raw[@]}"; do v+=("$(echo "$r" | num)"); done
follows "the output's volume" "${v[@]}"

# A program's volume: the same drag, on the row of the first program.
mapfile -t raw < <(drag_steps "$W" sound.program.70-level sound.program.70-level-words 0.3 0.4 0.5 0.6 0.7)
v=(); for r in "${raw[@]}"; do v+=("$(echo "$r" | num)"); done
follows "the volume of a program" "${v[@]}"

# A report of the service during a drag does not pull the readout back to the service's level.
read -r x y w h <<< "$(slider_of "$W" sound.volume-level)"
px=$(at "$x" "$w" 0.5); py=$(awk -v y="$y" -v h="$h" 'BEGIN { printf "%d", y + h / 2 }')
insp pointer surface="$W" x="$px" y="$py" action=move >/dev/null; insp wait >/dev/null
insp pointer surface="$W" x="$px" y="$py" action=down >/dev/null; insp wait >/dev/null
px=$(at "$x" "$w" 0.6)
insp pointer surface="$W" x="$px" y="$py" action=move >/dev/null; settle
held=$(text_of "$W" sound.volume-level-words)
insp clock.advance by=61000 >/dev/null; settle
expect_eq "a report of the service during a drag does not pull the readout back" "$(text_of "$W" sound.volume-level-words)" "$held"
insp pointer surface="$W" x="$px" y="$py" action=up >/dev/null; settle
expect_in "the release sends the level it ends at" "$(fake_log audio)" '"AudioVolume":{"id":40'

finish "the sliders of the sound page by mouse"
