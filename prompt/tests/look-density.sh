#!/usr/bin/env bash
# The panels at each density and with the smallest and the largest font: every text of a panel lies inside its frame, the one of its content and the one of its keys (`?`),
# the title stands in the line, and no text of a tile is cut.
source "$(dirname "$0")/lib.sh"

for look in compact,13 normal,13 roomy,13 normal,10 normal,18 roomy,18; do
  density="${look%,*} with a font of ${look#*,} px"
  mkdir -p "$TMP/config/kachel"
  printf '{"look":{"density":"%s","font_size":%s}}' "${look%,*}" "${look#*,}" >"$TMP/config/kachel/settings.json"
  start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/media-two.json" \
    --fake audio="$FAKES/sound-one.json"
  for panel in calendar control media notifications sound; do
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
