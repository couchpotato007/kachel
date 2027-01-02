#!/usr/bin/env bash
# The notifications panel: the bell pill of the bar shows the unread ones and opening the panel reads them; the history
# lists the kept notifications grouped by program with the time since; the keys move the choice, Enter runs the default
# action, `/` searches, `d` deletes the chosen row, `D` clears all after a question, `n` turns do not disturb, and the menu
# with delete and clear all opens by a click on its button.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/notifications.json"
insp clock.advance by=900 >/dev/null
insp wait >/dev/null

expect_text "the pill counts the unread notifications" bar-DP-1 "• 7"

insp click surface=bar-DP-1 node=#notifications-pill >/dev/null
insp wait >/dev/null
S=$(surface_of notifications-list)
expect_in "opening the panel opens it as a panel" "$S" "panel-"
expect_text "the panel has its title" "$S" "notifications"
expect_text "the pill shows the dot alone, as nothing is unread" bar-DP-1 "•"
expect_no_text "and not the count" bar-DP-1 "• 7"
expect_text "the switch shows do not disturb is off" "$S" "off"
expect_node "the list has its first row" "$S" notifications-list-0
expect_node "and its seventh, as the list shows up to eight rows" "$S" notifications-list-6
expect_no_node "there is no eighth row with seven notifications" "$S" notifications-list-7
# The geometry of the panel: the box of the frame has the padding of the panel; its height follows the rows.
panel_h() {
  insp --json tree surface="$S" | python3 -c '
import json, sys
def walk(n, out):
    if isinstance(n, dict):
        b = n.get("bounds")
        if n.get("type") == "Box" and b and n.get("props", {}).get("padding") == 14.0 and b["h"] < 1000:
            out.append(b["h"])
        for c in n.get("children", []):
            walk(c, out)
    elif isinstance(n, list):
        for c in n:
            walk(c, out)
out = []
walk(json.load(sys.stdin)["surfaces"][sys.argv[1]]["root"], out)
print(int(max(out)) if out else 0)
' "$S"
}
expect_eq "the switch of do not disturb is one row high, as the rows are" \
  "$(insp --json tree surface="$S" | python3 -c '
import json, sys
d = json.load(sys.stdin)
def find(n, want, out):
    if isinstance(n, dict):
        if n.get("id") == want and n.get("bounds"):
            out.append(n)
        for v in n.values():
            find(v, want, out)
    elif isinstance(n, list):
        for v in n:
            find(v, want, out)
root = d["surfaces"][sys.argv[1]]["root"]
dnd, row = [], []
find(root, "notifications-dnd", dnd)
find(root, "notifications-list-0", row)
print("same" if dnd and row and dnd[0]["bounds"]["h"] == row[0]["bounds"]["h"] else "other")
' "$S")" "same"
FULL_H=$(panel_h)
expect_text "the rows show the program and the time since" "$S" "mail · now"
expect_text "a row says who wrote and what" "$S" "Ann Lee: Fourth message"
expect_text "the status line shows search" "$S" "search"
insp key surface="$S" key=question >/dev/null
insp wait >/dev/null
# The help sets each description word by word (a row that wraps), so its words are read in the order the panel has them.
panel_words() { insp find surface="$1" type=Text | sed -n 's/.*text="\(.*\)"$/\1/p' | tr -d '\n'; }
expect_in "the help names the delete key" "$(panel_words "$S")" "delete the chosen notification"
expect_in "and the clear key" "$(panel_words "$S")" "clear all, after a question"
expect_in "and the do not disturb key" "$(panel_words "$S")" "turn do not disturb on or off"
insp key surface="$S" key=question >/dev/null
insp wait >/dev/null

# The choice moves with the arrows; Enter runs the default action of the chosen notification (the fourth message, which has one).
insp key surface="$S" key=Return >/dev/null
insp wait >/dev/null
expect_in "Enter on the first row runs its default action" "$(grep -F ActionInvoked "$FAKE_LOG")" '"default"'
expect_no_text "and the notification closes" "$S" "Ann Lee: Fourth message"
expect_text "the history has one less" bar-DP-1 "•"

# Search: `/` opens the field, which takes the letters; only the matching rows stay.
insp key surface="$S" key=slash text=/ >/dev/null
insp type surface="$S" text=chat >/dev/null
insp wait >/dev/null
expect_in "the search shows what was typed" "$(insp tree surface="$S")" 'text="chat"'
expect_text "the matching row stays" "$S" "Ben: Server is down"
expect_no_text "the others go" "$S" "music · now"
insp key surface="$S" key=Escape >/dev/null
insp wait >/dev/null
expect_no_node "Escape closes the search and shows every row again" "$S" notifications-search
expect_text "and the rows are back" "$S" "Timer: Tea is ready"

# The switch of do not disturb: Home goes to it, Enter turns it on, and `n` turns it off and on again from anywhere in the panel.
insp key surface="$S" key=Home >/dev/null
insp key surface="$S" key=Return >/dev/null
insp wait >/dev/null
expect_text "Enter on the switch turns do not disturb on" "$S" "on"
expect_in "and the file of the user keeps it" "$(cat "$XDG_CONFIG_HOME/notifications/settings.json" 2>/dev/null)" '"dnd": true'
insp key surface="$S" key=n >/dev/null
insp wait >/dev/null
expect_no_text "the key n turns do not disturb off" "$S" "on"
expect_not_in "and the file of the user drops it" "$(cat "$XDG_CONFIG_HOME/notifications/settings.json" 2>/dev/null)" '"dnd": true'
insp key surface="$S" key=n >/dev/null
insp wait >/dev/null

# `d` deletes the chosen row; the row goes and the choice stays on the list.
insp key surface="$S" key=Down >/dev/null
expect_text "the chosen row is the third message" "$S" "Ann Lee: Third message"
insp key surface="$S" key=d >/dev/null
insp wait >/dev/null
expect_no_text "the key d deletes the chosen row" "$S" "Ann Lee: Third message"
expect_text "and the rest stay" "$S" "Ben: Server is down"

# `D` asks before it clears all; Escape keeps them; the question is the panel's own.
insp key surface="$S" key=D text=D >/dev/null
insp wait >/dev/null
expect_node "the key D asks before it clears all" "$S" notifications-ask-0
insp key surface="$S" key=Escape >/dev/null
insp wait >/dev/null
expect_no_node "Escape drops the question" "$S" notifications-ask-0
expect_text "and the rows are still there" "$S" "Ben: Server is down"

# `m` is no key any more; the menu opens by a click on its button, which is the mouse's way to delete.
insp key surface="$S" key=m >/dev/null
insp wait >/dev/null
expect_no_node "the key m does not open a menu" "$S" notifications-delete
insp click surface="$S" node=#notifications-menu >/dev/null
insp wait >/dev/null
expect_node "the menu button opens the menu with delete" "$S" notifications-delete
expect_node "and clear all" "$S" notifications-clear
insp key surface="$S" key=Right >/dev/null
insp key surface="$S" key=Return >/dev/null
insp wait >/dev/null
expect_node "Enter on clear all asks before it clears" "$S" notifications-ask-0
expect_text "the question says how many" "$S" "5 "
insp key surface="$S" key=Return >/dev/null
insp wait >/dev/null
expect_text "the answer clears them, and the list says so" "$S" "no notifications"
expect_text "the pill is the dot alone" bar-DP-1 "•"
EMPTY_H=$(panel_h)
expect_eq "the panel is shorter with no rows than with seven" "$([ "$EMPTY_H" -lt "$FULL_H" ] && echo shorter)" "shorter"

finish "the notifications panel by keys"
