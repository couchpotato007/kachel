#!/usr/bin/env bash
# The panels at each density and with the smallest and the largest font: every text of a panel lies inside its frame, the one of its content and the one of its keys (`?`),
# the title stands in the line, and no text of a tile is cut.
source "$(dirname "$0")/lib.sh"

# menu_texts_outside SURFACE PAD: how many texts of the surface do not lie PAD px inside the box of its node `screenshot-menu`.
menu_texts_outside() {
  insp --json tree surface="$1" | python3 -c '
import json, sys
pad = float(sys.argv[1]); frame = None; texts = []
def walk(n):
    global frame
    if isinstance(n, list):
        for c in n: walk(c)
        return
    if not isinstance(n, dict): return
    if n.get("id") == "screenshot-menu" and frame is None: frame = n.get("bounds")
    if n.get("type") == "Text" and n.get("bounds"): texts.append(n["bounds"])
    for v in n.values():
        if isinstance(v, (dict, list)): walk(v)
walk(json.load(sys.stdin))
if not frame or not texts: print("no frame or no text"); sys.exit()
print(sum(1 for t in texts if t["x"] < frame["x"] + pad - .01 or t["y"] < frame["y"] + pad - .01
          or t["x"] + t["w"] > frame["x"] + frame["w"] - pad + .01 or t["y"] + t["h"] > frame["y"] + frame["h"] - pad + .01))' "$2"
}

for look in compact,13 normal,13 roomy,13 normal,10 normal,18 roomy,18; do
  density="${look%,*} with a font of ${look#*,} px"
  mkdir -p "$TMP/config/kachel"
  printf '{"look":{"density":"%s","font_size":%s}}' "${look%,*}" "${look#*,}" >"$TMP/config/kachel/settings.json"
  start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/media-two.json" \
    --fake audio="$FAKES/sound-one.json"
  for panel in calendar control load media notifications sound; do
    kachel call --socket "$SOCK" panels toggle "$panel" >/dev/null
    settle
    expect_eq "the texts of the $panel panel are inside when the look is $density" "$(texts_outside panel-1 8)" "0"
    if [ "$panel" = control ]; then
      expect_eq "no text of a tile is cut when the look is $density" "$(texts_cut panel-1 tile-)" "0"
    fi
    expect_num "the title of the $panel panel is in the line when the look is $density" "$(title_off panel-1 "$panel")" "0"
    insp key surface=panel-1 key=question >/dev/null; settle
    expect_eq "the keys of the $panel panel are inside when the look is $density" "$(texts_outside panel-1 8)" "0"
    insp key surface=panel-1 key=Escape >/dev/null; settle
  done
  # The screenshot menu is a floating surface, without a frame of the panels: its texts lie inside its own box, 8 px in.
  kachel call --socket "$SOCK" screenshot open >/dev/null
  settle
  expect_eq "the texts of the screenshot menu are inside when the look is $density" "$(menu_texts_outside "$(surface_of screenshot-menu)" 8)" "0"
  insp key surface="$(surface_of screenshot-menu)" key=Escape >/dev/null; settle
  # The overview has no panel frame: its content stays inside its width at each density and font size.
  kachel call --socket "$SOCK" overview toggle >/dev/null
  settle
  ov=$(insp --json find id=overview-body | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+')
  expect_eq "no node of the overview reaches past its width when the look is $density" "$(overflow_of "$ov")" ""
  kachel call --socket "$SOCK" overview close >/dev/null
  settle
  stop_shell
  # The list of the tray has its own shell: its items come from the fake of the bus.
  start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/tray-list-many.json"
  insp clock.advance by=500 >/dev/null
  kachel call --socket "$SOCK" tray focus >/dev/null
  settle
  expect_in "the view of the tray list ends inside the frame when the look is $density" \
    "$(awk -v v="$(bounds_of panel-1 tray-list-scroll)" -v f="$(bounds_of panel-1 panel-frame)" 'BEGIN { split(v, a, " "); split(f, b, " "); print (a[4] > 0 && a[2] + a[4] <= b[2] + b[4] - 8 ? "yes" : "no") }')" "yes"
  stop_shell
done

finish "the panels at each density and font size"
