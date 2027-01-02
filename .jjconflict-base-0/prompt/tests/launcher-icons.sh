#!/usr/bin/env bash
# A program with an icon shows the icon in place of the dot: an 18 pixel picture in the place of the dot. A program without
# one keeps its dot in the same place. The icons are found in the icon directories of the run (KACHEL_ICON_DIRS).
source "$(dirname "$0")/lib.sh"

export KACHEL_APP_DIRS="$FAKES/apps"
export KACHEL_ICON_DIRS="$FAKES/icons"
# No fake of the files: a fake `fs` would also hide the pictures, so the state goes to a folder of the test instead.
export XDG_STATE_HOME="$TMP/state"
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"

field_surface() { insp --json find id=launcher-field | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }

insp click surface=bar-DP-1 node=#prompt >/dev/null
insp wait >/dev/null
l=$(field_surface)
insp type surface="$l" text=fire >/dev/null
insp wait >/dev/null
expect_in "Firefox shows the picture of its icon" "$(insp --json tree surface="$l")" 'firefox.png'
expect_in "and the picture is read" "$(insp --json tree surface="$l")" '"state":"ready"'
expect_in "the icon is drawn at 18 pixels, in the place of the dot" "$(insp tree surface="$l")" 'Box [52.0,85.0 18.0x18.0]'

# Escape clears the text and a second one closes; the next opening types Files, which has no icon of its own.
insp key surface="$l" key=Escape >/dev/null
insp key surface="$l" key=Escape >/dev/null
insp wait >/dev/null
insp click surface=bar-DP-1 node=#prompt >/dev/null
insp wait >/dev/null
l=$(field_surface)
insp type surface="$l" text=files >/dev/null
insp wait >/dev/null
expect_not_in "Files has no icon file" "$(insp --json tree surface="$l")" 'firefox.png'
expect_in "Files keeps its dot, in the same place" "$(insp tree surface="$l")" 'Box [52.0,85.0 18.0x18.0]'

finish "the icons of the launcher"
