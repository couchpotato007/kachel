#!/usr/bin/env bash
# A drag follows the pointer at each move, and back: the settings level, the volume of the control center and the seek of the
# media panel take every move of one drag, and a switch of the settings glides, so 80 ms after its click its knob is between
# its two ends. A match on a value that changes would rebuild the slider in the middle of the drag (see finding 525).
source "$(dirname "$0")/lib.sh"

# text_of SURFACE ID: the text of the node with this id, in the tree of the surface.
text_of() { insp --json tree surface="$1" | python3 -c '
import json, sys
def walk(n, i):
    if n.get("id") == i:
        return n.get("props", {}).get("text", "")
    for c in n.get("children", []):
        r = walk(c, i)
        if r is not None:
            return r
print(walk(json.load(sys.stdin)["surfaces"][sys.argv[1]]["root"], sys.argv[2]) or "")' "$1" "$2"; }
# slider_of SURFACE ID: the box of the Slider with this id, as "x y w h".
slider_of() { insp --json tree surface="$1" | python3 -c '
import json, sys
def walk(n, i):
    if n.get("type") == "Slider" and n.get("props", {}).get("id") == i:
        return n["bounds"]
    for c in n.get("children", []):
        r = walk(c, i)
        if r:
            return r
b = walk(json.load(sys.stdin)["surfaces"][sys.argv[1]]["root"], sys.argv[2])
print(b["x"], b["y"], b["w"], b["h"])' "$1" "$2"; }
# knob_x SURFACE ID: the painted x of the knob, the first child of the switch with this id.
knob_x() { insp --json tree surface="$1" | python3 -c '
import json, sys
def walk(n, i):
    if n.get("id") == i:
        return n
    for c in n.get("children", []):
        r = walk(c, i)
        if r:
            return r
k = walk(json.load(sys.stdin)["surfaces"][sys.argv[1]]["root"], sys.argv[2])["children"][0]
print(k.get("painted", k["bounds"])["x"])' "$1" "$2"; }
# slider_knob_x SURFACE ID: the painted x of the knob of a slider, whose id is ID.
slider_knob_x() { insp --json tree surface="$1" | python3 -c '
import json, sys
def walk(n, i):
    if n.get("id") == i:
        return n
    for c in n.get("children", []):
        r = walk(c, i)
        if r:
            return r
k = walk(json.load(sys.stdin)["surfaces"][sys.argv[1]]["root"], sys.argv[2])
print(k.get("painted", k["bounds"])["x"])' "$1" "$2"; }
at() { awk -v x="$1" -v w="$2" -v f="$3" 'BEGIN { printf "%d", x + w * f }'; }
# drag_steps SURFACE ID READOUT FRACTIONS...: presses the track at the first fraction, moves through the others, then back to
# the first, and prints the readout after each move of the drag (a move to the place it is at changes nothing).
drag_steps() {
  local s="$1" id="$2" ro="$3"; shift 3
  local x y w h px py f first
  read -r x y w h <<< "$(slider_of "$s" "$id")"
  first="$1"
  px=$(at "$x" "$w" "$first"); py=$(awk -v y="$y" -v h="$h" 'BEGIN { printf "%d", y + h / 2 }')
  insp pointer surface="$s" x="$px" y="$py" action=move >/dev/null; insp wait >/dev/null
  insp pointer surface="$s" x="$px" y="$py" action=down >/dev/null; insp wait >/dev/null
  # A press only picks the slider: the level changes with the first move of the drag.
  insp pointer surface="$s" x="$px" y="$py" action=move >/dev/null; insp wait >/dev/null
  for f in "${@:2}"; do
    px=$(at "$x" "$w" "$f")
    insp pointer surface="$s" x="$px" y="$py" action=move >/dev/null; insp wait >/dev/null
    echo "$(text_of "$s" "$ro")"
  done
  px=$(at "$x" "$w" "$first")
  insp pointer surface="$s" x="$px" y="$py" action=move >/dev/null; insp wait >/dev/null
  echo "$(text_of "$s" "$ro")"
  insp pointer surface="$s" x="$px" y="$py" action=up >/dev/null; insp wait >/dev/null
}
num() { grep -oE '[0-9]+' | head -1; }
# follows LABEL READOUTS...: the readouts of the moves rise at each move to the right, and the last, which is the move back
# to the left, is below the first.
follows() {
  local label="$1"; shift
  local vals=("$@") ok=yes i
  for i in $(seq 1 $((${#vals[@]} - 2))); do
    [ "${vals[$i]}" -gt "${vals[$((i - 1))]}" ] || ok=no
  done
  [ "${vals[${#vals[@]} - 1]}" -le "${vals[0]}" ] || ok=no
  expect_eq "$label follows the pointer at each move, and back" "$ok" "yes"
}

# Part 1: the level of a setting, on the look page.
settings_start
settings_call settings open look >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window); settle
mapfile -t raw < <(drag_steps "$W" look.corners-level look.corners-level-words 0.3 0.4 0.5 0.6 0.7)
v=(); for r in "${raw[@]}"; do v+=("$(echo "$r" | num)"); done
follows "the level of the corners" "${v[@]}"
# The CRT row is the eighth of the look page: a click on the row toggles its switch, and the switch glides to its other end.
sw_before=$(knob_x "$W" look.crt-switch)
insp click surface="$W" node=#settings-rows-8 >/dev/null
insp clock.advance by=80 >/dev/null
sw_mid=$(knob_x "$W" look.crt-switch)
insp wait >/dev/null
sw_after=$(knob_x "$W" look.crt-switch)
expect_eq "80 ms after its click the switch is between its ends" \
  "$(awk -v a="$sw_before" -v m="$sw_mid" -v b="$sw_after" 'BEGIN { print ((a < m && m < b) || (a > m && m > b)) ? "yes" : "no" }')" "yes"
stop_shell

# Part 2: the volume of the control center, from the panel of the bar.
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/control-dbus.json" \
  --fake audio="$FAKES/control-audio-late.json" --fake brightness="$FAKES/control-brightness.json" --fake nightlight="$FAKES/control-nightlight.json"
insp wait >/dev/null
insp click surface=bar-DP-1 node=#control-pill >/dev/null; settle
s1=$(stage_of DP-1)
read -r vx vy vw vh <<< "$(bounds_of "$s1" control-volume | sed 's/\.[0-9]*//g')"
read -r fw _ <<< "$(bounds_of "$s1" panel-frame | awk '{print int($3)}')"
sw=$(insp --json tree surface="$s1" | grep -o '"size":{"w":[0-9]*' | head -1 | grep -o '[0-9]*$')
ox=$(( sw - fw ))
cx=$(( ox + vx + vw / 2 )); cy=$(( vy + vh / 2 ))
insp pointer surface="$s1" x="$cx" y="$cy" action=move >/dev/null; insp wait >/dev/null
insp pointer surface="$s1" x="$cx" y="$cy" action=down >/dev/null; insp wait >/dev/null
cv=("$(text_of "$s1" volume-readout | num)")
for d in 12 24 36; do
  insp pointer surface="$s1" x="$((cx + d))" y="$cy" action=move >/dev/null; insp wait >/dev/null
  cv+=("$(text_of "$s1" volume-readout | num)")
done
insp pointer surface="$s1" x="$cx" y="$cy" action=move >/dev/null; insp wait >/dev/null
cv+=("$(text_of "$s1" volume-readout | num)")
insp pointer surface="$s1" x="$cx" y="$cy" action=up >/dev/null; insp wait >/dev/null
follows "the volume of the control center" "${cv[@]}"
stop_shell

# Part 3: the seek of the media panel: the knob follows the pointer at each move (the pointer is steered by nodes: the
# slider's length end is right, its place end left), and the release sends the seek.
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/media-two.json"
insp wait >/dev/null
insp click surface=bar-DP-1 node=#media-pill >/dev/null; settle
s1=$(stage_of DP-1)
seeks() { grep -c '"method":"SetPosition"' "$FAKE_LOG" 2>/dev/null; }
insp pointer surface="$s1" node=#media-slider action=move >/dev/null; insp wait >/dev/null
insp pointer surface="$s1" node=#media-slider action=down >/dev/null; insp wait >/dev/null
mk=()
for n in media-length media-now media-length; do
  insp pointer surface="$s1" node=#$n action=move >/dev/null; insp wait >/dev/null
  mk+=("$(slider_knob_x "$s1" media-slider-knob)")
done
before=$(seeks)
insp pointer surface="$s1" node=#media-length action=up >/dev/null; insp wait >/dev/null
after=$(seeks)
expect_eq "the knob follows the pointer at each move: right, left, right" \
  "$(awk -v a="${mk[0]}" -v b="${mk[1]}" -v c="${mk[2]}" 'BEGIN { print (a > b && c > b) ? "yes" : "no" }')" "yes"
expect_eq "the release of a seek drag sends a seek" "$([ "$after" -gt "$before" ] && echo yes || echo no)" "yes"
stop_shell

# Part 4: the output of the sound panel, dragged in several moves: its readout follows the pointer, and back.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake audio="$FAKES/sound-drag.json"
insp wait >/dev/null
insp click surface=bar-DP-1 node=#sound-pill >/dev/null; settle
s1=$(stage_of DP-1)
read -r vx vy vw vh <<< "$(bounds_of "$s1" sound-out | sed 's/\.[0-9]*//g')"
# The pointer counts from the surface, the tree from the panel: the panel stands at the right edge of its surface.
read -r fw _ <<< "$(bounds_of "$s1" panel-frame | awk '{print int($3)}')"
sw=$(insp --json tree surface="$s1" | grep -o '"size":{"w":[0-9]*' | head -1 | grep -o '[0-9]*$')
ox=$(( sw - fw ))
cx=$(( ox + vx + vw / 2 )); cy=$(( vy + vh / 2 ))
insp pointer surface="$s1" node=#sound-out action=down >/dev/null; settle
sv=("$(text_of "$s1" sound-out-readout | num)")
for d in 10 20 33; do
  insp pointer surface="$s1" x="$((cx + d))" y="$cy" action=move >/dev/null; settle
  sv+=("$(text_of "$s1" sound-out-readout | num)")
done
insp pointer surface="$s1" x="$cx" y="$cy" action=move >/dev/null; settle
sv+=("$(text_of "$s1" sound-out-readout | num)")
insp pointer surface="$s1" x="$cx" y="$cy" action=up >/dev/null; settle
follows "the output of the sound panel" "${sv[@]}"
stop_shell

finish "a drag follows the pointer at each move"
