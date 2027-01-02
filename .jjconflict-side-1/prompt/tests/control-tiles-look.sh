#!/usr/bin/env bash
# The tiles of the control center: a busy tile keeps the ground of its old state, its left half has the ground of the
# new one and lies behind the name; the `›` of every tile stands at the same place in the right padding, with a target of
# at least 20 px; and "do not disturb" is whole at 340 px in each density.
source "$(dirname "$0")/lib.sh"

ACCENT="#f2b394"
RAISED="#332e39"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/control-dbus-hang.json" \
  --fake audio="$FAKES/audio.json" --fake brightness="$FAKES/control-brightness.json" --fake nightlight="$FAKES/control-nightlight.json"
insp click surface=bar-DP-1 node=#control-pill >/dev/null
insp wait >/dev/null
s1=$(stage_of DP-1)

insp click surface="$s1" node=#tile-flight >/dev/null; settle
half=$(node_chunk "$s1" tile-flight-busy | grep -o '"Fill":"#[0-9a-f]*' | head -1)
expect_in "the busy half has the ground of the new state" "$half" "$ACCENT"
tile=$(insp --json tree surface="$s1" | sed 's/{"type":/\n/g' | grep -F '"id":"tile-flight"' | grep -F '"component":false' | head -1 \
  | grep -o '"Fill":"#[0-9a-f]*' | head -1)
expect_in "the busy tile keeps the ground of its old state" "$tile" "$RAISED"
tile_path=$(node_path "$s1" tile-flight)
half_path=$(node_path "$s1" tile-flight-busy)
expect_eq "the busy half lies behind the name, drawn first in its tile" "$half_path" "$tile_path/0"

w_right=""
for id in flight night-light keep-awake do-not-disturb; do
  read -r mx my mw mh <<< "$(bounds_of "$s1" "tile-$id-more")"
  read -r tx ty tw th <<< "$(bounds_of "$s1" "tile-$id")"
  expect_eq "the target of $id is 20 px wide" "$mw" "20.0"
  expect_eq "the target of $id is 20 px high" "$mh" "20.0"
  expect_num "the target of $id stands at the right edge of its tile" "$(awk -v tx="$tx" -v tw="$tw" -v mx="$mx" -v mw="$mw" 'BEGIN { printf "%.2f", tx + tw - mx - mw }')" "0"
done

insp click surface="$s1" node=#tile-flight >/dev/null; settle
expect_eq "the name of do not disturb is whole" \
  "$(insp --json tree surface="$s1" | sed 's/{"type":/\n/g' | grep -F '"text":"do not disturb"' | grep -c ellipsis)" "0"

finish "the tiles of the control center look right"
