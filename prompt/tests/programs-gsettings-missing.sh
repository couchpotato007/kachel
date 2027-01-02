#!/usr/bin/env bash
# A gsettings that is not installed: the run has no program of that name on its PATH, and its row says why, dim, with the reason.
source "$(dirname "$0")/lib.sh"
export XDG_STATE_HOME="$TMP/state"
# The PATH of the run: a link to each program of the PATH of the test, except gsettings. The real gsettings is not reached.
NOGS="$TMP/without-gsettings"
mkdir -p "$NOGS"
for dir in $(echo "$PATH" | tr ':' ' '); do
  for f in "$dir"/*; do
    name=$(basename "$f")
    if [ "$name" != gsettings ] && [ -x "$f" ] && [ ! -e "$NOGS/$name" ]; then ln -s "$f" "$NOGS/$name"; fi
  done
done
expect_eq "gsettings is not on the PATH of the run" "$(PATH="$NOGS" command -v gsettings)" ""
export PATH="$NOGS"
settings_start
settings_call settings open themes >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
insp click surface="$W" node=#settings-rows-9 >/dev/null; insp wait >/dev/null
insp click surface="$W" node=#settings-rows-16 >/dev/null; insp wait >/dev/null
settings_call theme mode light >/dev/null 2>&1; settle
# The answer of the run comes in real time: the page shows it after a moment.
reason_shown() { insp wait >/dev/null; insp find surface="$W" type=Text | grep -qF "not found"; }
wait_until reason_shown
expect_eq "the page says that gsettings is not found" "$(joined_texts "$W" theme-problem-gsettings)" "gsettings: not found"
expect_eq "no text of the page is cut" "$(insp --json tree surface="$W" | grep -o '"ellipsis":true' | wc -l | tr -d ' ')" "0"
finish "gsettings that is missing"
