#!/usr/bin/env bash
# On an output of scale 2 an icon is looked up for that scale: the launcher takes the file of twice the pixels, so it is sharp.
source "$(dirname "$0")/lib.sh"

export KACHEL_APP_DIRS="$FAKES/apps"
export XDG_STATE_HOME="$TMP/state"
export KACHEL_ICON_DIRS="$TMP/icons"
mkdir -p "$TMP/icons/hicolor/18x18/apps" "$TMP/icons/hicolor/18x18@2/apps"
cp "$FAKES/icons/hicolor/18x18/apps/firefox.png" "$TMP/icons/hicolor/18x18/apps/firefox.png"
cp "$FAKES/icons/hicolor/18x18/apps/firefox.png" "$TMP/icons/hicolor/18x18@2/apps/firefox.png"
cat > "$TMP/icons/hicolor/index.theme" <<'THEME'
[Icon Theme]
Name=Hicolor
Directories=18x18/apps,18x18@2/apps

[18x18/apps]
Size=18
Type=Fixed

[18x18@2/apps]
Size=18
Scale=2
Type=Fixed
THEME
sed 's/"scale": 1.0/"scale": 2.0/' "$FAKES/niri-one.json" > "$TMP/niri.json"
start_shell "$ROOT" --fake niri="$TMP/niri.json" --fake time="$FAKES/clock.json"
insp click surface=bar-DP-1 node=#prompt >/dev/null; settle
l=$(surface_of launcher-field)
insp type surface="$l" text=fire >/dev/null; settle
expect_in "the icon is the file for scale 2" "$(insp --json tree surface="$l")" '18x18@2/apps/firefox.png'

finish "the icons on a scaled output"
