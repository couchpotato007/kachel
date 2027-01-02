#!/usr/bin/env bash
# The settings window by the mouse: a click on a page opens it, a click on a setting changes it, and a click on the search
# hint opens the search field.
source "$(dirname "$0")/lib.sh"

settings_start
settings_call settings open look >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)

insp click surface="$W" node=#settings-rows-1 >/dev/null
insp wait >/dev/null
expect_text "a click on a setting raises its corners" "$W" "18 px"

insp click surface="$W" node=#settings-rows-0 >/dev/null
insp wait >/dev/null
expect_text "a click on the floating setting turns it to floating" "$W" "floating"
expect_in "and the file of the user has it" "$(cat "$XDG_CONFIG_HOME/kachel/settings.json")" '"floating": true'

insp click surface="$W" node=#settings-pages-8 >/dev/null
insp wait >/dev/null
expect_text "a click on the about page opens it" "$W" "move, also k and j"

insp click surface="$W" node=#settings-pages-0 >/dev/null
insp wait >/dev/null
expect_text "and a click on the look page opens that" "$W" "corners"

insp click surface="$W" node=#settings-hint >/dev/null
insp wait >/dev/null
expect_node "a click on the search hint opens the search" "$W" settings-search

finish "the settings window by the mouse"
