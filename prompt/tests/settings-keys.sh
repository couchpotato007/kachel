#!/usr/bin/env bash
# The settings window by the keyboard alone: Enter goes into the settings of a page, Up and Down move the focus, Left and Right
# change a switch or a level (a choice opens its list, see settings-dropdown), Tab moves between the pages and the settings, Escape goes back and then closes. A change is written to the
# file of the user at once.
source "$(dirname "$0")/lib.sh"

settings_start
settings_call settings open look >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)

key() { insp key surface="$W" key="$1" >/dev/null; insp wait >/dev/null; }

key Return
key Down
key Down
key Right
expect_text "Right raises the corners by two" "$W" "18 px"
expect_eq "the change is written to the file of the user" "$(grep -cE '"corners": ?18' "$XDG_CONFIG_HOME/kachel/settings.json")" "1"
expect_text "the changed setting is counted on the page" "$W" "1 set"
key Left
key Left
expect_text "Left lowers the corners" "$W" "14 px"

key Tab
for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13; do key Down; done
expect_text "Tab goes to the pages, and Down moves to the about page" "$W" "keys"
key Tab
key Down
key Return
expect_text "the keys of the window are behind the row of the about page" "$W" "move between the settings, also k and j"
key Escape
expect_text "Escape goes back from the settings to the pages" "$W" "about"
key Escape
expect_eq "Escape from the pages closes the window" "$(insp find id=settings-title | wc -l)" "0"

settings_call settings open look >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
key Return
key Down
key Down
key r
expect_text "r takes the value of the user away" "$W" "16 px"
expect_no_text "and the page is no longer counted as set" "$W" "1 set"

# `?` shows the keys of the settings in place of the page, and a second `?` or Escape goes back to the page.
key question
expect_node "? shows the keys" "$W" settings-help-title
key question
expect_no_node "a second ? goes back to the page" "$W" settings-help-title
expect_node "and the page is there again" "$W" settings-title
key question
key Escape
expect_no_node "Escape leaves the keys first" "$W" settings-help-title
expect_node "and the page is still open" "$W" settings-title

finish "the settings window by the keyboard"
