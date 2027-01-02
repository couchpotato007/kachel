#!/usr/bin/env bash
# The grid of the wallpaper page: with nothing wrong there is no status line; of 300 pictures only the previews near the
# cursor are read (at most 18 pictures are in the tree), and the cursor moves the window of previews; and nothing on the page
# is wider than the window at any density: the right edge of every row, of the folder field and of the grid is inside the
# right edge of the window minus its padding (the frame padding of the density).
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/many" "$TMP/config/wallpaper"
for i in $(seq -w 1 300); do cp "$FAKES/wallpapers/sea.png" "$TMP/many/p$i.png"; done
printf '{"folder": "%s", "all": ""}' "$TMP/many" >"$TMP/config/wallpaper/settings.json"

images_in() { insp --json tree surface="$1" | grep -o '"Image"' | wc -l; }

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
settings_call settings open wallpaper >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window); insp key surface="$W" key=Tab >/dev/null; insp wait >/dev/null

expect_no_node "with nothing wrong there is no status line" "$W" wallpaper-status
n=$(images_in "$W")
expect_eq "at most 18 of the 300 previews are read at the start" "$([ "$n" -le 18 ] && [ "$n" -ge 1 ] && echo yes)" "yes"

insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
for i in $(seq 1 40); do insp key surface="$W" key=Down >/dev/null; done; insp wait >/dev/null
n=$(images_in "$W")
expect_eq "at most 18 previews are read with the cursor far down" "$([ "$n" -le 18 ] && [ "$n" -ge 1 ] && echo yes)" "yes"
stop_shell

# The right edges, at each density.
for density in compact normal roomy; do
  printf '{"look":{"density":"%s"}}' "$density" >"$TMP/config/kachel/settings.json" 2>/dev/null || { mkdir -p "$TMP/config/kachel"; printf '{"look":{"density":"%s"}}' "$density" >"$TMP/config/kachel/settings.json"; }
  start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
  settings_call settings open wallpaper >/dev/null 2>&1; insp wait >/dev/null
  W=$(settings_window); insp key surface="$W" key=Tab >/dev/null; insp wait >/dev/null
  # The window is the root of the surface; its padding is the frame padding of the density (14 px at normal).
  k=$(awk -v d="$density" 'BEGIN { print (d == "compact") ? 0.8 : (d == "roomy") ? 1.25 : 1.0 }')
  win=$(insp tree surface="$W" | sed -n 2p | grep -oE '[0-9.]+x[0-9.]+' | head -1 | cut -dx -f1)
  limit=$(awk -v w="$win" -v k="$k" 'BEGIN { printf "%.1f", w - 14.0 * k }')
  for id in settings-rows-0 settings-rows-1 settings-rows-2 wallpaper-folder-pill wallpaper-grid; do
    right=$(bounds_of "$W" "$id" | awk '{ printf "%.1f", $1 + $3 }')
    expect_eq "at $density the right edge of $id is inside the page" \
      "$(awk -v r="$right" -v l="$limit" 'BEGIN { print (r <= l + 0.5 && r > 0) ? "yes" : "no" }')" "yes"
  done
  stop_shell
done
rm -f "$TMP/config/kachel/settings.json"

finish "the grid reads the previews near the cursor and fits the page"
