#!/usr/bin/env bash
# The settings of the user are kept over a restart, and only what the user changed is in the file. A broken file is shown
# with its reason, the shell runs on with the last good values, and nothing is written over the file without the answer.
source "$(dirname "$0")/lib.sh"

FILE_DIR="$TMP/config/kachel"
mkdir -p "$FILE_DIR"

settings_start
settings_call settings open look >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Right >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Right >/dev/null; insp wait >/dev/null
expect_text "two steps on the corners raise them to 20" "$W" "20 px"
expect_eq "the file holds the corners and nothing else" "$(grep -c '"floating"' "$FILE_DIR/settings.json")" "0"
stop_shell

settings_start
settings_call settings open look >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
expect_text "after a restart the corners are still 20" "$W" "20 px"
stop_shell

# A broken file: the reason is shown, the question is asked, and the values are the last good ones.
printf '{"look": {"corners": 30}}' > "$FILE_DIR/settings.json"
settings_start
settings_call settings open look >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
expect_node "a broken file asks before it is replaced" "$W" settings-broken-question
expect_in "the reason names the field" "$(insp find surface="$W" id=settings-problem)" "look.corners must be 0 to 24, not 30"
expect_text "the shell runs on with the defaults" "$W" "16 px"
insp click surface="$W" node=#settings-broken-1 >/dev/null
insp wait >/dev/null
expect_no_node "keep closes the question" "$W" settings-broken-question
expect_in "keep leaves the file as it is" "$(cat "$FILE_DIR/settings.json")" '"corners": 30'
stop_shell

settings_start
settings_call settings open look >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
expect_node "the question comes again after a restart" "$W" settings-broken-question
insp click surface="$W" node=#settings-broken-0 >/dev/null
insp wait >/dev/null
expect_no_node "replace closes the question" "$W" settings-broken-question
expect_eq "replace writes the last good values over the file" "$(grep -c '30' "$FILE_DIR/settings.json")" "0"
stop_shell

finish "the settings are kept, and a broken file is shown"
