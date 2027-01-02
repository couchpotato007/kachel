#!/usr/bin/env bash
# The bar hides itself (the setting, off by default): after 800 ms without the pointer the bar slides out and leaves a strip of
# 2 px at its edge; the pointer at the edge brings it back; a panel that opens on its monitor keeps it; `kachel call bar toggle`
# shows it until the next call. Off, the bar has no clock for hiding.
source "$(dirname "$0")/lib.sh"

export XDG_CONFIG_HOME="$TMP/config"
mkdir -p "$XDG_CONFIG_HOME/bar" "$XDG_CONFIG_HOME/kachel"
echo '{"modules":[],"position":"top","hide":true}' > "$XDG_CONFIG_HOME/bar/settings.json"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
# The bar's place: the painted top of the clock text, a leaf that moves with the ground. Its place is read from the paint, not
# from the layout, which does not move.
pill_y() { painted_of bar-DP-1 clock | awk '{ print $2 }'; }
base=""
ground_y() { awk -v b="$base" -v y="$(pill_y)" 'BEGIN { printf "%.1f", y - b }'; }

base=$(pill_y)
expect_num "the bar ground fills its surface" "$(painted_of bar-DP-1 bar-ground | awk '{ print $3 }')" "1920"
expect_num "the bar shows at the start" "$(ground_y)" "0.00"

# The ground moves with its translation: the painted place is read, the layout place does not move.
# The pointer comes to the bar, then leaves it: the bar goes out after 800 ms. Hovering another monitor must not cancel its timer.
insp pointer surface=bar-DP-1 x=960 y=18 action=move >/dev/null; insp wait >/dev/null
insp pointer surface=bar-DP-1 x=960 y=-4 action=move >/dev/null; insp wait >/dev/null
insp clock.advance by=400 >/dev/null
expect_num "the bar is still there 400 ms after the pointer left" "$(ground_y)" "0.00"
insp pointer surface=bar-DP-2 x=960 y=18 action=move >/dev/null; insp wait >/dev/null
insp clock.advance by=1000 >/dev/null; insp clock.advance settle=true >/dev/null
expect_num "the bar slid out, and a strip of 2 px stays" "$(ground_y)" "-34.00"

# The pointer at the edge brings it back.
insp pointer surface=bar-DP-1 x=960 y=18 action=move >/dev/null; insp wait >/dev/null
insp clock.advance by=500 >/dev/null; insp clock.advance settle=true >/dev/null
expect_num "the pointer at the edge brings the bar back" "$(ground_y)" "0.00"

# A panel opened on the monitor keeps the bar, and the bar stays while the panel is open.
insp pointer surface=bar-DP-1 x=960 y=-4 action=move >/dev/null; insp wait >/dev/null
insp click surface=bar-DP-1 node=#control-pill >/dev/null; insp wait >/dev/null
insp clock.advance by=1200 >/dev/null; insp clock.advance settle=true >/dev/null
expect_num "a panel open on the monitor keeps the bar" "$(ground_y)" "0.00"
insp click surface=bar-DP-1 node=#control-pill >/dev/null; insp wait >/dev/null

# `kachel call bar toggle` shows the bar until the next call.
kachel call --socket "$SOCK" bar toggle >/dev/null 2>&1; insp wait >/dev/null
insp pointer surface=bar-DP-1 x=960 y=-4 action=move >/dev/null; insp wait >/dev/null
insp clock.advance by=1200 >/dev/null; insp clock.advance settle=true >/dev/null
expect_num "a call shows the bar and the pointer leaving keeps it" "$(ground_y)" "0.00"
kachel call --socket "$SOCK" bar toggle >/dev/null 2>&1; insp wait >/dev/null
expect_num "the next call hides it again" "$(ground_y)" "-34.00"

stop_shell
finish
