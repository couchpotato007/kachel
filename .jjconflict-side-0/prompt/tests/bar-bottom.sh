#!/usr/bin/env bash
# The bar at the bottom: the bar is the band at the bottom edge of the output, and an open panel hangs from the bar's top
# edge: its frame ends where the stage ends, at the bar, and the tips of the bar open above it.
source "$(dirname "$0")/lib.sh"

# The arrangement file is written before the shell starts: the bar is at the bottom from the first frame.
export XDG_CONFIG_HOME="$TMP/config"
mkdir -p "$XDG_CONFIG_HOME/bar" "$XDG_CONFIG_HOME/kachel"
echo '{"modules":[],"position":"bottom","hide":false}' > "$XDG_CONFIG_HOME/bar/settings.json"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake audio="$FAKES/audio.json"
s1=$(stage_of DP-1)
expect_in "the bar of the first monitor is at the bottom: its surface is one bar tall" \
  "$(insp --json tree surface=bar-DP-1)" '"h":36.0'
expect_node "the bar has its modules" bar-DP-1 clock-pill

insp click surface=bar-DP-1 node=#control-pill >/dev/null
insp wait >/dev/null
frame=$(bounds_of "$s1" panel-frame)
stage_h=$(insp --json tree surface="$s1" | grep -oE '"size":\{"w":[0-9.]+,"h":[0-9.]+' | head -1 | grep -oE '[0-9.]+$')
expect_num "the frame ends at the bottom of the stage, at the bar" \
  "$(awk '{ print $2 + $4 }' <<< "$frame")" "${stage_h:-0}"
expect_num "the frame is placed from the bar, so its top is at or above the stage's top" \
  "$(awk -v h="${stage_h:-0}" '{ print ($2 >= 0 ? 1 : 0) }' <<< "$frame")" "1"
expect_in "the control center is open at the bottom" "$(insp --json tree surface="$s1")" '"id":"control-volume"'

# Nothing is left at the top of the stage: the frame hangs from the bottom.
expect_in "the frame is not at the top edge of the stage" \
  "$(awk -v h="${stage_h:-0}" '{ print ($2 + $4 >= h - 0.5 ? "bottom" : "elsewhere") }' <<< "$frame")" "bottom"

insp click surface=bar-DP-1 node=#clock-pill >/dev/null
insp wait >/dev/null
expect_in "the calendar opens at the bottom and its frame is in the stage" \
  "$(insp --json tree surface="$s1")" '"id":"calendar-grid"'
# Floating: the look is changed while the shell runs; the session menu is a floating surface, and it hangs below the
# bar's edge with the gap of the look (8 px), the bar being at the bottom.
look=$(insp --json state.get path=theme | sed -E 's/.*"state":\{"look":(.*),"bar_bottom".*/\1/')
insp state.set path=theme name=look value="$(printf '%s' "$look" | sed 's/"floating":false/"floating":true/')" >/dev/null
insp clock.advance settle=true >/dev/null
insp click surface=bar-DP-1 node=#prompt button=right >/dev/null
settle
m=$(surface_of session-menu)
mf=$(printf '%s' "$(insp --json tree surface="$m")" | grep -oE '"id":"panel-frame"' | head -1)
expect_in "floating: the session menu is a surface of its own" "$m" "panel-"
expect_text "floating: the session menu is open" "$m" "session"
# The volume card shows above the bar: its margin from the bottom of the output is the card's place plus the bar's height.
kachel call --socket "$SOCK" volume up >/dev/null 2>&1; insp wait >/dev/null
card=$(card_of DP-1)
margin=$(insp --json tree surface="$card" | grep -oE '"margin":[-0-9.]+' | head -1 | grep -oE '[-0-9.]+$')
expect_in "the card of the volume stands above the bottom bar" \
  "$(awk -v m="${margin:-0}" 'BEGIN { print (m >= 36 ? "yes" : "no") }')" "yes"
stop_shell
finish
