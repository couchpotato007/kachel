#!/usr/bin/env bash
# A picture that is chosen on the page is decoded already, because the grid shows it: its change is a transition all the same,
# a fade and a sweep. The pixels of the background show it, not only the tree: a sweep has the new picture in the middle of the
# monitor while its corner still shows the old one.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/pics" "$TMP/config/wallpaper"
cp "$FAKES/wallpapers/sea.png" "$FAKES/wallpapers/dunes.jpg" "$TMP/pics/"

# A small monitor: a test reads the pixels of its pictures, and the time for that goes with their number.
sed -E 's/("width": *)[0-9]+/\1320/g; s/("height": *)[0-9]+/\1180/g' "$FAKES/niri-two.json" >"$TMP/niri.json"

# pixel FILE X Y: the colour of one pixel of a PNG of 8 bits, as RRGGBB.
pixel() {
  python3 -I - "$@" <<'P'
import struct, sys, zlib
data, x, y = open(sys.argv[1], "rb").read(), int(sys.argv[2]), int(sys.argv[3])
at, body = 8, b""
while at < len(data):
    n, kind = struct.unpack(">I4s", data[at:at + 8])
    part = data[at + 8:at + 8 + n]
    if kind == b"IHDR": w, h, depth, colour = struct.unpack(">IIBB", part[:10])
    if kind == b"IDAT": body += part
    at += 12 + n
assert depth == 8
size = {2: 3, 6: 4}[colour]
raw, step, last = zlib.decompress(body), w * size, bytearray(w * size)
for row in range(y + 1):
    start = row * (step + 1)
    how, line = raw[start], bytearray(raw[start + 1:start + 1 + step])
    for i in range(step):
        a = line[i - size] if i >= size else 0
        b = last[i]
        c = last[i - size] if i >= size else 0
        if how == 1: line[i] = (line[i] + a) & 255
        elif how == 2: line[i] = (line[i] + b) & 255
        elif how == 3: line[i] = (line[i] + (a + b) // 2) & 255
        elif how == 4:
            p = a + b - c
            pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
            line[i] = (line[i] + (a if pa <= pb and pa <= pc else b if pb <= pc else c)) & 255
    last = line
print(line[x * size:x * size + 3].hex())
P
}
shot() { insp screenshot surface=background-DP-1 --out "$TMP/$1.png" >/dev/null; }

for kind in fade sweep; do
  printf '{"folder": "%s", "transition": "%s", "all": "%s"}' "$TMP/pics" "$kind" "$TMP/pics/sea.png" >"$TMP/config/wallpaper/settings.json"
  start_shell "$ROOT" --fake niri="$TMP/niri.json" --fake time="$FAKES/clock.json"
  settle
  settings_call settings open wallpaper >/dev/null 2>&1
  insp wait >/dev/null
  W=$(settings_window)
  for k in Tab Down Down Return Left; do insp key surface="$W" key=$k >/dev/null; insp wait >/dev/null; done
  shot old
  insp key surface="$W" key=Return >/dev/null
  for _ in $(seq 100); do
    [ -n "$(insp --json find surface=background-DP-1 id=wallpaper-picture | grep -o '"surface"')" ] && break
    sleep 0.05
  done
  insp clock.advance by=100 >/dev/null
  shot mid
  insp clock.advance by=700 >/dev/null
  settle
  shot new
  old=$(pixel "$TMP/old.png" 3 176) mid=$(pixel "$TMP/mid.png" 3 176) new=$(pixel "$TMP/new.png" 3 176)
  centre=$(pixel "$TMP/mid.png" 160 90) centre_new=$(pixel "$TMP/new.png" 160 90) centre_old=$(pixel "$TMP/old.png" 160 90)
  expect_eq "$kind: the two pictures differ in the corner" "$([ "$old" != "$new" ] && echo yes)" "yes"
  if [ $kind = fade ]; then
    expect_eq "fade: the corner is between the pictures on the way ($old, $mid, $new)" "$([ "$mid" != "$old" ] && [ "$mid" != "$new" ] && echo yes)" "yes"
  else
    expect_eq "sweep: the corner still shows the old picture" "$mid" "$old"
    expect_eq "sweep: the middle does not any more ($centre_old, $centre, $centre_new)" "$([ "$centre" != "$centre_old" ] && echo yes)" "yes"
  fi
  stop_shell
done
finish "a picture chosen on the page comes up with its transition, seen in the pixels"
