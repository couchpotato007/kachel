#!/usr/bin/env bash
# The picture and its colours change together: while the old picture is the only one, the colours are the old ones; the frame
# in which the new picture comes up is the frame in which the colours change. A choice that is made before an earlier one is
# read is the one that stays: the last choice wins, whatever order its colours come back in.
source "$(dirname "$0")/lib.sh"

export XDG_STATE_HOME="$TMP/state"
mkdir -p "$TMP/pics" "$TMP/config/wallpaper" "$TMP/config/kachel"
cp "$FAKES/wallpapers/sea.png" "$FAKES/wallpapers/dunes.jpg" "$TMP/pics/"
python3 -I - "$TMP/pics/huge.png" <<'PY'
import struct, sys, zlib
w, h = 6000, 4000
rows = [b"\x00" + bytes(b for x in range(w) for b in (x * 7 % 256, (x * 3 + y) % 256, 90)) for y in range(h)]
def chunk(tag, data):
    return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xffffffff)
png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(b"".join(rows), 1)) + chunk(b"IEND", b"")
open(sys.argv[1], "wb").write(png)
PY
printf '{"folder": "%s", "all": "%s"}' "$TMP/pics" "$TMP/pics/sea.png" >"$TMP/config/wallpaper/settings.json"
accent_now() { value_of theme colors | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["accent"])'; }
# pictures_of SURFACE: how many pictures the background has in its tree (the old one under the new one, or one alone).
pictures_of() { for i in wallpaper-under wallpaper-picture; do insp --json find surface="$1" id=$i; done | grep -o '"surface"' | wc -l; }
settle_colours() { local i; for i in 1 2 3 4 5 6 7 8 9 10; do insp wait >/dev/null; sleep 0.1; done; }

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
settle_colours
settings_call theme set wallpaper >/dev/null 2>&1
settle_colours
insp clock.advance by=700 >/dev/null  # the sea is the only picture, settled
settle_colours
old=$(accent_now)
expect_eq "the old picture is the only one before the change" "$(pictures_of background-DP-1)" "1"
settings_call wallpaper set "$TMP/pics/dunes.jpg" >/dev/null 2>&1
# Per step: the choice that the store holds, the accent in use and the pictures in the tree. The first step with a new choice, the
# first with a new accent and the first with two pictures are compared.
first_choice=""; first_change=""; first_two=""; seen=""
for step in $(seq 1 40); do
  insp clock.advance by=20 >/dev/null
  choice=$(value_of wallpaper now | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["all"])'); acc=$(accent_now); n=$(pictures_of background-DP-1)
  seen="$seen $step:$(basename "$choice" .jpg)/$acc/$n"
  if [ "$choice" != "$TMP/pics/sea.png" ] && [ -z "$first_choice" ]; then first_choice="$step"; fi
  if [ "$acc" != "$old" ] && [ -z "$first_change" ]; then first_change="$step"; fi
  if [ "$n" = 2 ] && [ -z "$first_two" ]; then first_two="$step"; fi
  [ -n "$first_choice" ] && [ -n "$first_change" ] && [ -n "$first_two" ] && [ "$step" -ge "$first_two" ] && break
  insp wait >/dev/null
done
expect_eq "the colours change in the step the choice is stored (the picture and its colours are made in one go): $seen" "$first_change" "$first_choice"
expect_eq "the new picture comes up in that same step: $seen" "$first_two" "$first_change"
expect_eq "and at the end the colours are the new ones" "$([ "$(accent_now)" != "$old" ] && echo yes || echo no)" "yes"
settle_colours
new=$(accent_now)

# The last choice wins: a huge picture (slow to read) and then the sea, at once. The colours and the picture are the sea's.
settings_call wallpaper set "$TMP/pics/huge.png" >/dev/null 2>&1
settings_call wallpaper set "$TMP/pics/sea.png" >/dev/null 2>&1
settle_colours
insp clock.advance by=1000 >/dev/null
settle_colours
expect_eq "the sea is the picture after the huge one was chosen first" "$(image_of background-DP-1)" "$TMP/pics/sea.png"
expect_eq "and the colours are the sea's" "$(accent_now)" "$old"
stop_shell

finish "the picture and its colours change in the same frame, and the last choice wins"
