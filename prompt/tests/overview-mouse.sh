#!/usr/bin/env bash
# The overview by mouse: a click on a window goes to it, a click on a workspace's number goes to it, the middle click closes
# the overview, and a window dragged onto another line moves there when it is dropped; nothing moves before the drop, and
# the line under the pointer is the one that is shown as the place.
source "$(dirname "$0")/lib.sh"

export KACHEL_APP_DIRS="$FAKES/apps"
# The moves and the close of a window run `niri msg` on the PATH: a fake of it writes its arguments to a log of the test.
export PATH="$FAKES/bin:$PATH"
export STAND_NIRI_LOG="$TMP/niri-msg.log"
msg() { cat "$STAND_NIRI_LOG" 2>/dev/null; }
boot() { start_shell "$ROOT" --fake niri="$FAKES/niri-seven.json" --fake time="$FAKES/clock.json"; }
boot

ov() { insp --json find id=overview-body | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }
kachel call --socket "$SOCK" overview toggle >/dev/null 2>&1
settle
o=$(ov)

read -r tx ty <<< "$(centre_of "$o" overview-win-10)"
insp click surface="$o" x="$tx" y="$ty" >/dev/null; settle
expect_in "a click on a window focuses it" "$(fake_log niri FocusWindow)" '"FocusWindow":{"id":10}'
expect_no_node "and the overview closes" "$o" "overview-body"
stop_shell

boot
kachel call --socket "$SOCK" overview toggle >/dev/null 2>&1
settle
o=$(ov)
read -r lx ly <<< "$(centre_of "$o" overview-label-2)"
insp click surface="$o" x="$lx" y="$ly" >/dev/null; settle
expect_in "a click on the number of a workspace focuses it" "$(fake_log niri FocusWorkspace)" '"FocusWorkspace":{"reference":{"Id":2}}'
stop_shell

boot
kachel call --socket "$SOCK" overview toggle >/dev/null 2>&1
settle
o=$(ov)
insp click surface="$o" x="$tx" y="$ty" button=middle >/dev/null; settle
expect_no_node "a middle click closes the overview" "$o" "overview-body"

# A drag: the window goes from line 0 to the line of workspace 2 (line 1) on release; nothing moves before it.
kachel call --socket "$SOCK" overview toggle >/dev/null 2>&1
settle
o=$(ov)
read -r tx ty <<< "$(centre_of "$o" overview-win-10)"
read -r lx ly <<< "$(centre_of "$o" overview-line-2)"
before=$(msg | wc -l)
insp pointer surface="$o" x="$tx" y="$ty" action=down >/dev/null; settle
insp pointer surface="$o" x="$(( tx + 6 ))" y="$(( ty + 6 ))" action=move >/dev/null; settle
insp pointer surface="$o" x="$lx" y="$ly" action=move >/dev/null; settle
expect_in "while the pointer is over the line, the overview shows it as the place" "$(insp --json state.get path=overview)" '"over":1'
expect_eq "nothing moves before the drop" "$(msg | wc -l)" "$before"
insp pointer surface="$o" x="$lx" y="$ly" action=up >/dev/null; settle
expect_in "the drop moves window 10 to the workspace of the line" "$(msg)" 'move-window-to-workspace --window-id 10 --focus false 2'

finish "the overview by mouse"
