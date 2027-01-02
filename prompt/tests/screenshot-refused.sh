#!/usr/bin/env bash
# A screenshot that niri refuses is told in a notice with its reason, and a region that is left with Escape writes nothing:
# the shell stops waiting for its file after a minute, and says so in its log. The run goes on after both.
source "$(dirname "$0")/lib.sh"

export HOME="$TMP/home" XDG_PICTURES_DIR="$TMP/pics"
mkdir -p "$HOME"
export PATH="$FAKES/bin:$PATH" STAND_NIRI_LOG="$TMP/niri.log" STAND_XDG_LOG="$TMP/xdg.log" STAND_WL_LOG="$TMP/wl.log"
export STAND_NIRI_MODE_FILE="$TMP/niri-mode"
echo refuse > "$STAND_NIRI_MODE_FILE"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/screenshot-niri.json"

# niri refuses the action: the reason of niri goes into the notice.
insp call target=screenshot name=monitor >/dev/null
insp clock.advance by=300 >/dev/null
settle
expect_in "the refusal is told with the reason of niri" "$(cat "$FAKE_LOG")" '"Str":"screenshot failed"},{"Str":"niri: no such action"}'

# A region left with Escape: niri answers and writes nothing. The shell waits for the file for a minute, then gives up.
echo escape > "$STAND_NIRI_MODE_FILE"
insp call target=screenshot name=region >/dev/null
insp clock.advance by=300 >/dev/null
settle
insp clock.advance by=59000 >/dev/null
settle
expect_eq "the shell has not given up before a minute" "$(insp logs | grep -c 'no file')" "0"
insp clock.advance by=2000 >/dev/null
settle
expect_in "after a minute the shell says that the file did not come" "$(insp logs)" "screenshot: no file screenshot-2027-01-02-14-32-00.png after a minute"
expect_eq "the run is still answering after the wait" "$(insp tree >/dev/null 2>&1 && echo yes)" "yes"

# A new shot ends the wait for the old one: the region is asked again, and the old wait does not tell a file.
echo escape > "$STAND_NIRI_MODE_FILE"
insp call target=screenshot name=region >/dev/null
insp clock.advance by=300 >/dev/null
settle
insp call target=screenshot name=monitor >/dev/null
insp clock.advance by=300 >/dev/null
settle
expect_in "the monitor shot is asked after the region" "$(cat "$STAND_NIRI_LOG")" "msg action screenshot-screen"

finish "the refusals and the region left with Escape"
