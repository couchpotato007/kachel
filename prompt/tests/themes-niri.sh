#!/usr/bin/env bash
# The color file for niri: it is written in the state directory of the shell when the colors change, with the border and
# the focus ring, and it is not written again when the colors stay the same. The page shows the line for the configuration.
source "$(dirname "$0")/lib.sh"
# A long state path, as a user with a long home directory has: the line of the configuration is longer than its column.
export XDG_STATE_HOME="$TMP/state/a-state-directory-with-a-long-name/of-the-user-account/with-the-shell-of-the-test"
FILE="$XDG_STATE_HOME/prompt/niri-colors.kdl"
mtime() { stat -c '%.9Y' "$FILE" 2>/dev/null; }

settings_start
expect_in "the color file is written at the start" "$(cat "$FILE" 2>/dev/null)" 'active-color "#f2b394"'
expect_in "the inactive color is the line" "$(cat "$FILE" 2>/dev/null)" 'inactive-color "#7d6f7c"'
expect_in "the focus ring is in it" "$(cat "$FILE" 2>/dev/null)" "focus-ring"

settings_call settings open themes >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
# The line is broken into several texts on the page, so they are joined to read it.
expect_eq "the page shows the whole line for the configuration" "$(joined_texts "$W" theme-niri-line)" "include \"$FILE\""
expect_eq "no part of the line is cut" "$(insp --json tree surface="$W" | grep -o '"ellipsis":true' | wc -l | tr -d ' ')" "0"

settings_call theme set gruvbox >/dev/null 2>&1; insp wait >/dev/null; sleep 0.2
expect_in "a change of the colors writes the file" "$(cat "$FILE")" 'active-color "#fabd2f"'

before=$(mtime)
settings_call theme set gruvbox >/dev/null 2>&1; insp wait >/dev/null; sleep 0.2
expect_eq "the same colors do not write the file again" "$(mtime)" "$before"

finish "the color file for niri"
