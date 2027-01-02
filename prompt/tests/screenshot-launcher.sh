#!/usr/bin/env bash
# The screenshot commands in the launcher: typed after the prompt, and run by Enter or by a press on the row.
source "$(dirname "$0")/lib.sh"

export HOME="$TMP/home" XDG_PICTURES_DIR="$TMP/pics"
mkdir -p "$HOME"
export PATH="$FAKES/bin:$PATH" STAND_NIRI_LOG="$TMP/niri.log" STAND_XDG_LOG="$TMP/xdg.log" STAND_WL_LOG="$TMP/wl.log"

start_shell "$ROOT" --fake niri="$FAKES/niri-focus.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/screenshot-niri.json"

field_surface() { insp --json find id=launcher-field | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }
insp click surface=bar-DP-1 node=#prompt >/dev/null
insp wait >/dev/null
L=$(field_surface)
insp type surface="$L" text="screenshot w" >/dev/null
insp wait >/dev/null
expect_eq "the screenshot commands are found by their words" "$(joined_texts "$L" launcher-list-0-name)" "screenshot window"

insp key surface="$L" key=Return >/dev/null
insp clock.advance by=300 >/dev/null
settle
expect_in "the command takes the window that had the focus" "$(cat "$STAND_NIRI_LOG")" "msg action screenshot-window --id 2"
expect_eq "the launcher closes when the command has run" "$(field_surface)" ""

finish "the screenshot commands of the launcher"
