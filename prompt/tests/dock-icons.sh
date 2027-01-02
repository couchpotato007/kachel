#!/usr/bin/env bash
# The icons of the dock are the pictures of the icon theme: a program with its icon in the theme is drawn with that file (a
# png here, and a fake svg that the test writes), and a program without one shows its first letter.
source "$(dirname "$0")/lib.sh"

dock_surface() { insp --json find id=dock-pill | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }

export KACHEL_APP_DIRS="$FAKES/apps"
export KACHEL_ICON_DIRS="$TMP/icons"
mkdir -p "$TMP/icons/hicolor/18x18/apps" "$TMP/icons/hicolor/scalable/apps" "$TMP/config/dock"
cp "$FAKES/icons/hicolor/18x18/apps/firefox.png" "$TMP/icons/hicolor/18x18/apps/firefox.png"
cat > "$TMP/icons/hicolor/scalable/apps/htop.svg" <<'SVG'
<svg xmlns="http://www.w3.org/2000/svg" width="48" height="48" viewBox="0 0 48 48"><rect width="48" height="48" fill="#3a7"/></svg>
SVG
cat > "$TMP/icons/hicolor/index.theme" <<'THEME'
[Icon Theme]
Name=Hicolor
Directories=18x18/apps,scalable/apps

[18x18/apps]
Size=18
Type=Fixed

[scalable/apps]
Size=48
Type=Scalable
MinSize=16
MaxSize=256
THEME
echo '{"enabled": true, "monitors": "focused", "pins": ["firefox", "htop", "alacritty"]}' > "$TMP/config/dock/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-dock.json" --fake time="$FAKES/clock.json"
insp wait >/dev/null
p=$(dock_surface)
tree=$(insp --json tree surface="$p")
expect_in "firefox is drawn with its picture from the theme" "$tree" 'hicolor/18x18/apps/firefox.png'
expect_in "htop is drawn with the svg of the theme, a picture of its own" "$tree" 'hicolor/scalable/apps/htop.svg'
expect_in "alacritty has no picture in the theme, so its first letter shows" "$(insp find surface="$p" type=Text)" 'text="A"'

finish "the icons of the dock come from the icon theme"
