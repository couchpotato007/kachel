#!/usr/bin/env bash
# The drag of an icon by the pointer: a pinned program dragged along the dock takes the place where it is dropped, and the line
# shows that place while the drag runs; a running program dropped among the pinned ones is pinned there. A drag that is not
# dropped, or that is moved back to its place, writes nothing.
source "$(dirname "$0")/lib.sh"

dock_surface() { insp --json find id=dock-pill | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }
# centre_of SURFACE ID: "x y" of the middle of the node with this id.
centre_of() {
  read -r x y w h <<<"$(bounds_of "$1" "$2")"
  python3 -c "print(int($x + $w / 2), int($y + $h / 2))"
}
# drag SURFACE FROM_X FROM_Y TO_X TO_Y: presses at the first point, moves in steps, releases at the last.
drag() {
  local s=$1 x0=$2 y0=$3 x1=$4 y1=$5 i
  insp pointer surface="$s" x="$x0" y="$y0" action=move >/dev/null; insp wait >/dev/null
  insp pointer surface="$s" x="$x0" y="$y0" action=down >/dev/null; insp wait >/dev/null
  for i in 1 2 3 4 5 6; do
    insp pointer surface="$s" x=$((x0 + (x1 - x0) * i / 6)) y=$((y0 + (y1 - y0) * i / 6)) action=move >/dev/null; insp wait >/dev/null
  done
}

export KACHEL_APP_DIRS="$FAKES/apps"
mkdir -p "$TMP/config/dock"
echo '{"enabled": true, "monitors": "focused", "pins": ["firefox", "alacritty"]}' > "$TMP/config/dock/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-dock.json" --fake time="$FAKES/clock.json"
insp wait >/dev/null
p=$(dock_surface)
read -r fx fy <<<"$(centre_of "$p" dock-firefox)"
read -r ax ay <<<"$(centre_of "$p" dock-alacritty)"
read -r hx hy <<<"$(centre_of "$p" dock-htop)"

drag "$p" "$ax" "$ay" "$((fx - 30))" "$fy"
expect_node "while the drag runs the line shows the place" "$p" "dock-drop-place"
drag_at_end=$(insp --json state.get path=dock | grep -o '"drag_app":"[a-z]*"')
expect_in "the drag is running" "$drag_at_end" '"drag_app":"alacritty"'
insp pointer surface="$p" x=$((fx - 30)) y="$fy" action=up >/dev/null; insp wait >/dev/null; settle
expect_in "dropped before firefox, alacritty is the first pinned program" "$(cat "$TMP/config/dock/settings.json")" '"pins": ["alacritty","firefox"]'
expect_eq "no drag runs after the drop" "$(value_of dock drag_app)" '""'

p=$(dock_surface)
read -r hx hy <<<"$(centre_of "$p" dock-htop)"
read -r ax ay <<<"$(centre_of "$p" dock-alacritty)"
drag "$p" "$hx" "$hy" "$((ax - 30))" "$ay"
insp pointer surface="$p" x=$((ax - 30)) y="$ay" action=up >/dev/null; insp wait >/dev/null; settle
expect_in "a running program dropped among the pinned ones is pinned there" "$(cat "$TMP/config/dock/settings.json")" '"htop"'

before=$(cat "$TMP/config/dock/settings.json")
p=$(dock_surface)
read -r fx fy <<<"$(centre_of "$p" dock-firefox)"
drag "$p" "$fx" "$fy" "$((fx + 200))" "$fy"
insp pointer surface="$p" x=$((fx + 200)) y="$fy" action=leave >/dev/null; insp wait >/dev/null; settle
expect_eq "a drag that leaves the dock writes nothing" "$(cat "$TMP/config/dock/settings.json")" "$before"

finish "the drag of an icon: its place, its drop, and the drag that writes nothing"
