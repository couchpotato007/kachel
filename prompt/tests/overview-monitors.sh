#!/usr/bin/env bash
# A window dragged onto a numbered workspace of the other monitor goes there in two steps, as niri counts the index on the
# monitor of the window: first the window goes to that monitor, then to the index. A refusal of niri is told in the
# overview, and the second step does not run after a refusal.
source "$(dirname "$0")/lib.sh"

export KACHEL_APP_DIRS="$FAKES/apps"
export PATH="$FAKES/bin:$PATH"
export STAND_NIRI_LOG="$TMP/niri-msg.log"
boot() { start_shell "$ROOT" --fake niri="$FAKES/niri-seven.json" --fake time="$FAKES/clock.json"; }
ov() { insp --json find id=overview-body | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }
msg() { cat "$STAND_NIRI_LOG" 2>/dev/null; }

boot
kachel call --socket "$SOCK" overview toggle >/dev/null 2>&1
settle
o=$(ov)
read -r tx ty <<< "$(centre_of "$o" overview-win-2)"
read -r lx ly <<< "$(centre_of "$o" overview-line-5)"
insp pointer surface="$o" x="$tx" y="$ty" action=down >/dev/null; settle
insp pointer surface="$o" x="$(( tx + 6 ))" y="$(( ty + 6 ))" action=move >/dev/null; settle
insp pointer surface="$o" x="$lx" y="$ly" action=move >/dev/null; settle
expect_eq "nothing is sent to niri before the drop" "$(msg)" ""
insp pointer surface="$o" x="$lx" y="$ly" action=up >/dev/null; settle
expect_eq "the window goes to the other monitor first" "$(msg | sed -n 1p)" "msg action move-window-to-monitor --id 2 DP-2"
expect_eq "and then to the index of its workspace on that monitor, without the focus" "$(msg | sed -n 2p)" "msg action move-window-to-workspace --window-id 2 --focus false 2"
stop_shell

# A refusal of the first step is told in the overview, and the second step does not run.
rm -f "$STAND_NIRI_LOG"
export STAND_NIRI_MODE=refuse
boot
kachel call --socket "$SOCK" overview toggle >/dev/null 2>&1
settle
o=$(ov)
read -r tx ty <<< "$(centre_of "$o" overview-win-2)"
read -r lx ly <<< "$(centre_of "$o" overview-line-5)"
insp pointer surface="$o" x="$tx" y="$ty" action=down >/dev/null; settle
insp pointer surface="$o" x="$(( tx + 6 ))" y="$(( ty + 6 ))" action=move >/dev/null; settle
insp pointer surface="$o" x="$lx" y="$ly" action=move >/dev/null; settle
insp pointer surface="$o" x="$lx" y="$ly" action=up >/dev/null; settle
expect_eq "a refused move is not followed by the second step" "$(msg | wc -l)" "1"
expect_text "the overview says that the window was not moved" "$o" "could not move the window: niri: no such action"
unset STAND_NIRI_MODE
stop_shell

# A refused close is told as well: `x` on a window.
rm -f "$STAND_NIRI_LOG"
export STAND_NIRI_MODE=refuse
boot
kachel call --socket "$SOCK" overview toggle >/dev/null 2>&1
settle
o=$(ov)
insp key surface="$o" key=x >/dev/null; settle
expect_text "a refused close is told in the overview" "$o" "could not close the window: niri: no such action"
unset STAND_NIRI_MODE
stop_shell

finish "the moves of the overview between monitors"
