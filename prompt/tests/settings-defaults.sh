#!/usr/bin/env bash
# The defaults file lies below the file of the user: what the user has not set comes from it, `r` takes the user's value
# away so that the defaults show again, and a later change of the defaults reaches the values the user did not set.
source "$(dirname "$0")/lib.sh"

FILE_DIR="$TMP/config/kachel"
mkdir -p "$FILE_DIR"
printf '{"look": {"corners": 12}}' > "$FILE_DIR/defaults.json"

settings_start
settings_call settings open look >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
expect_text "the defaults file gives the corners" "$W" "12 px"
expect_text "the note says the preset is changed from soft" "$W" "changed from soft"
expect_eq "nothing of the user is in the file" "$([ -e "$FILE_DIR/settings.json" ] && echo yes || echo no)" "no"

insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Right >/dev/null; insp wait >/dev/null
expect_text "the user sets the corners to 14" "$W" "14 px"

# The defaults change: the value the user set stays, the one he did not set follows the defaults.
printf '{"look": {"corners": 4, "density": "roomy"}}' > "$FILE_DIR/defaults.json"
sleep 1
insp wait >/dev/null
expect_text "a user's value wins over a later change of the defaults" "$W" "14 px"
expect_text "a later change of the defaults reaches the density the user did not set" "$W" "roomy"

insp key surface="$W" key=r >/dev/null; insp wait >/dev/null
expect_text "r takes the user's value away, and the defaults show again" "$W" "4 px"
stop_shell

# A broken defaults file is shown, and the values are the built-in ones.
printf '{"look": {"corners": "many"}}' > "$FILE_DIR/defaults.json"
settings_start
settings_call settings open look >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
expect_in "a broken defaults file is shown with its reason" "$(insp find surface="$W" id=settings-problem)" "defaults file:"
expect_text "and the built-in corners are in use" "$W" "16 px"
stop_shell

finish "the defaults file lies below the file of the user"
