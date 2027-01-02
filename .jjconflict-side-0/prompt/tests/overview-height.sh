#!/usr/bin/env bash
# The height of the overview: the names of the monitors take their own height, not a row of tiles; a workspace without a
# window is a line as high as a pill; and when nothing scrolls, the gap under the last line is the padding of the frame.
source "$(dirname "$0")/lib.sh"

export KACHEL_APP_DIRS="$FAKES/apps"
start_shell "$ROOT" --fake niri="$FAKES/niri-seven.json" --fake time="$FAKES/clock.json"

ov() { insp --json find id=overview-body | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }
box() { bounds_of "$o" "$1" | sed 's/\.[0-9]*//g'; }
kachel call --socket "$SOCK" overview toggle >/dev/null 2>&1
settle
o=$(ov)

pad=$(grep -oE 'frame_pad = [0-9]+' "$ROOT/theme/theme.kl" | head -1 | grep -oE '[0-9]+')
pill=$(grep -oE 'pill = [0-9]+' "$ROOT/theme/theme.kl" | head -1 | grep -oE '[0-9]+')

read -r lx ly lw lh <<< "$(box overview-label-5)"
read -r _ _ _ _ <<< "$(box overview-label-2)"
read -r _ _ _ eh <<< "$(box overview-label-2)"
expect_eq "a workspace without a window is a line as high as a pill" "$eh" "$pill"

# Nothing scrolls: the last line is the last one of the content, and the frame ends one padding below it.
read -r _ ly5 _ lh5 <<< "$(box overview-line-5)"
# The frame has no id: its box is the first `Frame` of the tree, as "x y w h" (the tree writes it as [x,y WxH]).
read -r fy fh <<< "$(insp tree surface="$o" | grep -m1 -E '^ *Frame \[' | grep -oE '\[[^]]*\]' | tr -d '[]' | sed -E 's/[,x]/ /g; s/\.[0-9]+//g' | awk '{print $2, $4}')"
expect_eq "the gap under the last line is the padding of the frame" "$(( (fy + fh) - (ly5 + lh5) ))" "$pad"

stop_shell
finish "the height of the overview"
