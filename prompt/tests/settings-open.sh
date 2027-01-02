#!/usr/bin/env bash
# The settings window, opened by a call: `kachel call settings open PAGE` opens it on a page (or moves it there), an unknown page
# is an error that names the pages, `toggle` closes and opens it, and `close` closes it. The window is a window of the compositor.
source "$(dirname "$0")/lib.sh"

settings_start

expect_eq "the settings window is shut at the start" "$(insp find id=settings-title | wc -l)" "0"
expect_eq "opening the look page answers nothing" "$(settings_call settings open look 2>&1)" ""
insp wait >/dev/null
expect_text "the window opens on the look page" window-1 "look"
expect_node "the page shows the corners" window-1 settings-rows

settings_call settings open about >/dev/null 2>&1
insp wait >/dev/null
expect_text "a call moves an open window to the about page" window-1 "keys"
expect_no_text "the look page is gone" window-1 "corners"

err=$(settings_call settings open nothing 2>&1); status=$?
expect_eq "an unknown page is an error status" "$status" "1"
expect_in "the error names the pages" "$err" "look, themes, wallpaper, bar, dock, network, bluetooth, sound, power, day, notifications, time, language, about"

# A window that opens again is a new surface (window-N, counted per run), so the checks look for its title in the whole tree.
settings_call settings toggle >/dev/null 2>&1
insp wait >/dev/null
expect_eq "toggle closes the open window" "$(insp find id=settings-title | wc -l)" "0"
settings_call settings toggle >/dev/null 2>&1
insp wait >/dev/null
expect_in "toggle opens it again" "$(insp find id=settings-title)" "settings-title"

settings_call settings close >/dev/null 2>&1
insp wait >/dev/null
expect_eq "close shuts it" "$(insp find id=settings-title | wc -l)" "0"

finish "the settings window opens and closes by calls"
