#!/usr/bin/env bash
# The overview by keyboard alone: the arrows move the cursor over the windows of a line and over the lines, Enter goes to
# the window or the workspace, `x` closes the window, Shift with Up or Down moves the window to the line beside it, `/`
# searches the titles and the workspaces, `?` shows the keys, and Escape goes back and closes it.
source "$(dirname "$0")/lib.sh"

export KACHEL_APP_DIRS="$FAKES/apps"
# The moves and the close of a window run `niri msg` on the PATH: a fake of it writes its arguments to a log of the test.
export PATH="$FAKES/bin:$PATH"
export STAND_NIRI_LOG="$TMP/niri-msg.log"
msg() { cat "$STAND_NIRI_LOG" 2>/dev/null; }
# A run of the shell starts from the fake of niri in its file: the focus that an action sets stays in that run only, so
# each part that looks at the focus starts a run of its own.
boot() { start_shell "$ROOT" --fake niri="$FAKES/niri-seven.json" --fake time="$FAKES/clock.json"; }
boot

ov() { insp --json find id=overview-body | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }
spot() { insp --json state.get path=overview | python3 -c "import json,sys; s=json.load(sys.stdin)['derived']['spot']; print(s['line'], s['col'])"; }
line_of() { spot | awk '{print $1}'; }
col_of() { spot | awk '{print $2}'; }

kachel call --socket "$SOCK" overview toggle >/dev/null 2>&1
settle
o=$(ov)

# The lines of DP-1 come first (ws 1, 2, 3), then DP-2's (4, 5): Down moves to the next line, Up back.
insp key surface="$o" key=Down >/dev/null; settle
expect_eq "Down moves the cursor to the next line" "$(line_of)" "1"
insp key surface="$o" key=Up >/dev/null; settle
expect_eq "Up moves it back" "$(line_of)" "0"
insp key surface="$o" key=Up >/dev/null; settle
expect_eq "Up stops at the first line" "$(line_of)" "0"

# Right goes along the windows of the line: window 2 is first, then 10.
insp key surface="$o" key=Right >/dev/null; settle
expect_eq "Right moves to the next window of the line" "$(col_of)" "1"
insp key surface="$o" key=Left >/dev/null; settle
expect_eq "and Left comes back" "$(col_of)" "0"

# Home and End go to the first and the last window of the line: window 2, and window 15 of workspace 1.
pick() { insp --json state.get path=overview | python3 -c "import json,sys; d=json.load(sys.stdin); print(json.dumps(d['derived']['current']['pick']))"; }
insp key surface="$o" key=End >/dev/null; settle
expect_eq "End goes to the last window of the line" "$(pick)" '{"Win": 15}'
insp key surface="$o" key=Home >/dev/null; settle
expect_eq "Home goes to the first window of the line" "$(pick)" '{"Win": 2}'

# Enter on a window focuses it and closes the overview.
insp key surface="$o" key=Right >/dev/null; settle
insp key surface="$o" key=Return >/dev/null; settle
expect_in "Enter focuses the chosen window" "$(fake_log niri FocusWindow)" '"FocusWindow":{"id":10}'
expect_no_node "and the overview closes" "$o" "overview-body"

# An empty workspace is a line of its own: Enter focuses the workspace.
stop_shell; boot
kachel call --socket "$SOCK" overview open >/dev/null 2>&1
settle
o=$(ov)
insp key surface="$o" key=Down >/dev/null; settle
insp key surface="$o" key=Return >/dev/null; settle
expect_in "Enter on an empty workspace focuses it" "$(fake_log niri FocusWorkspace)" '"FocusWorkspace":{"reference":{"Id":2}}'

# `x` closes the window under the cursor, by niri's own command with its id.
stop_shell; boot
kachel call --socket "$SOCK" overview open >/dev/null 2>&1
settle
o=$(ov)
insp key surface="$o" key=Right >/dev/null; settle
expect_eq "a fresh opening: Right goes to window 10, the next one of the line" "$(spot)" "0 1"
insp key surface="$o" key=x >/dev/null; settle
expect_in "x asks niri to close window 10" "$(msg)" 'close-window --id 10'

# Shift with Down moves the window to the workspace beside it, without taking the focus along; the cursor stays on it.
insp key surface="$o" key=Left >/dev/null; settle
insp key surface="$o" key=Down mods=shift >/dev/null; settle
expect_in "Shift-Down moves window 2 to the workspace below, without the focus" "$(msg)" 'move-window-to-workspace --window-id 2 --focus false 2'
expect_eq "the cursor is still on the moved window: line 0" "$(line_of)" "0"

# `/` searches the titles and the workspace names; the cursor goes to the best match.
insp key surface="$o" key=Down >/dev/null; settle
insp key surface="$o" key=slash text=/ >/dev/null; settle
expect_node "the search field is shown with the focus" "$o" "overview-field"
insp type surface="$o" text=brow >/dev/null; settle
expect_eq "the cursor goes to the best match: the browser, on line 0" "$(line_of)" "0"
expect_eq "and it is its first cell" "$(col_of)" "0"

# Escape clears the search first; the second one closes the overview.
insp key surface="$o" key=Escape >/dev/null; settle
expect_no_node "the first Escape ends the search" "$o" "overview-field"
expect_node "the overview is still open" "$o" "overview-body"

# `?` shows the keys in words; Escape goes back from them.
insp key surface="$o" key=question text=? >/dev/null; settle
expect_text "? shows the keys" "$o" "/: search; ?: these keys; escape: back"
insp key surface="$o" key=Escape >/dev/null; settle
expect_text "Escape leaves the keys, and the lines are shown again" "$o" "browser"
insp key surface="$o" key=Escape >/dev/null; settle
expect_no_node "the second Escape closes the overview" "$o" "overview-body"

finish "the overview by keyboard alone"
