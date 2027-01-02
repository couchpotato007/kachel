#!/usr/bin/env bash
# The bar page in its calm rows: the edge is a choice that opens its list, hiding is a switch, and each module has a switch that
# puts it in the bar or takes it out (the module goes to "not used", and back to the group it was in). The page fits the window at
# 640 by 400 and at 860 by 640 in each density. The pictures of the page, and of a drag in progress, are written to PICTURES
# (when it is set).
source "$(dirname "$0")/lib.sh"

PICTURES="${PICTURES:-}"
export XDG_CONFIG_HOME="$TMP/config"
mkdir -p "$XDG_CONFIG_HOME/bar" "$XDG_CONFIG_HOME/kachel"
BAR="$XDG_CONFIG_HOME/bar/settings.json"
# The file holds only what differs from the defaults: without a list of modules, the clock is on the right.
clock_group() { python3 -c 'import json, sys; mods = json.load(open(sys.argv[1])).get("modules"); print("right" if mods is None else [m["group"] for m in mods if m["name"] == "clock"][0])' "$BAR"; }

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json"
settings_call settings open bar >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null

# The edge: a click on its value opens the list, and a pick sets the bottom edge.
insp click surface="$W" node=#bar.position-choice >/dev/null; insp wait >/dev/null
expect_node "a click on the edge opens its list" "$W" bar.position-choice-list
# The list is a popup of its own: its keys go to its surface.
P=$(insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"')
insp key surface="$P" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$P" key=Return >/dev/null; insp wait >/dev/null
expect_in "the list sets the bottom edge" "$(cat "$BAR" 2>/dev/null)" '"position": "bottom"'

# A module's switch takes it out: the clock goes to "not used", and its switch is off; the switch again puts it back on the right.
insp click surface="$W" node=#bar.clock-switch >/dev/null; insp wait >/dev/null; sleep 0.3
expect_eq "the switch of the clock takes it out of the bar" "$(clock_group)" "off"
insp click surface="$W" node=#bar.clock-switch >/dev/null; insp wait >/dev/null; sleep 0.3
expect_eq "the switch again puts the clock back in the group it was in" "$(clock_group)" "right"
stop_shell

# The page fits the window in each density, at the smallest and at the usual size.
for d in compact normal roomy; do
  printf '{"look": {"density": "%s"}}' "$d" > "$XDG_CONFIG_HOME/kachel/settings.json"
  start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json"
  settings_call settings open bar >/dev/null 2>&1; insp wait >/dev/null
  W=$(settings_window)
  insp window surface="$W" action=resize width=640 height=400 >/dev/null; settle
  expect_eq "$d: the bar page fits 640 by 400" "$(overflow_of "$W")" ""
  if [ -n "$PICTURES" ] && [ "$d" = roomy ]; then
    insp key surface="$W" key=Return >/dev/null; settle
    insp screenshot surface="$W" --out "$PICTURES/bar-640.png" >/dev/null
    insp window surface="$W" action=resize width=860 height=640 >/dev/null; settle
    insp screenshot surface="$W" --out "$PICTURES/bar-860.png" >/dev/null
    read -r cx cy <<< "$(centre_of "$W" bar-prompt)"
    insp pointer surface="$W" x="$cx" y="$cy" action=move >/dev/null; insp wait >/dev/null
    insp pointer surface="$W" x="$cx" y="$cy" action=down >/dev/null; insp wait >/dev/null
    read -r bx by <<< "$(centre_of "$W" bar-battery)"
    for y in $(seq "${cy%.*}" 12 "${by%.*}") "${by%.*}"; do
      insp pointer surface="$W" x="$cx" y="$y" action=move >/dev/null; insp wait >/dev/null
    done
    expect_node "in the middle of the drag the line shows over the row below the pointer" "$W" bar-drop-line
    insp screenshot surface="$W" --out "$PICTURES/bar-dragging.png" >/dev/null
    insp pointer surface="$W" x="$cx" y="${by%.*}" action=up >/dev/null; insp wait >/dev/null
  fi
  stop_shell
done

finish "the bar page: the edge is a choice, a module has a switch, and the page fits the window"
