#!/usr/bin/env bash
# The colours made from real picture files (grey, black, white, one colour, neon) read in both modes: the text, the dim text,
# the accent and the line have the contrast of the themes. The pictures are written as PNG files of the test and chosen by the
# calls, so the colours come by the same path as the shell's.
source "$(dirname "$0")/lib.sh"

export XDG_STATE_HOME="$TMP/state"
mkdir -p "$TMP/pics" "$TMP/config/wallpaper" "$TMP/config/kachel"
printf '{"folder": "%s", "all": ""}' "$TMP/pics" >"$TMP/config/wallpaper/settings.json"

# A PNG of two colours in stripes (the same colour twice is a plain picture): grey, black, white, one colour, neon.
python3 -I - "$TMP/pics" <<'PY'
import struct, sys, zlib
folder = sys.argv[1]
def chunk(tag, data):
    return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xffffffff)
def write(name, a, b, w=64, h=64):
    rows = []
    for y in range(h):
        row = bytearray(b"\x00")
        for x in range(w):
            row += bytes(a if (x // 8) % 2 == 0 else b)
        rows.append(bytes(row))
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) \
        + chunk(b"IDAT", zlib.compress(b"".join(rows), 9)) + chunk(b"IEND", b"")
    open(folder + "/" + name, "wb").write(png)
write("grey.png", (128, 128, 128), (128, 128, 128))
write("black.png", (0, 0, 0), (0, 0, 0))
write("white.png", (255, 255, 255), (255, 255, 255))
write("colour.png", (48, 96, 192), (48, 96, 192))
write("neon.png", (57, 255, 20), (255, 0, 255))
PY

# contrast HEX_A HEX_B: the contrast of two colours of the shell (WCAG 2), 1 to 21.
contrast() {
  python3 -I -c '
import sys
def lin(c):
    c = int(c, 16) / 255.0
    return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4
def lum(h):
    h = h.lstrip("#")[:6]
    return 0.2126 * lin(h[0:2]) + 0.7152 * lin(h[2:4]) + 0.0722 * lin(h[4:6])
a, b = lum(sys.argv[1]), lum(sys.argv[2])
print("%.2f" % ((max(a, b) + 0.05) / (min(a, b) + 0.05)))' "$1" "$2"
}
# colour_of KEY: a colour of the colours in use (`theme` colors), by its key.
colour_of() { value_of theme colors | python3 -I -c 'import json,sys; print(json.load(sys.stdin)[sys.argv[1]])' "$1"; }
settle_colours() { local i; for i in 1 2 3 4 5 6 7 8 9 10; do insp wait >/dev/null; sleep 0.1; done; }
# reads_well NAME: the contrast of the colours in use, in both modes, for the picture `NAME`.
reads_well() {
  local mode="$1" ground text dim accent line
  ground=$(colour_of ground); text=$(colour_of text); dim=$(colour_of dim); accent=$(colour_of accent); line=$(colour_of line)
  ground=${ground//\"/}; text=${text//\"/}; dim=${dim//\"/}; accent=${accent//\"/}; line=${line//\"/}
  [ "$(contrast "$text" "$ground" | awk '{print ($1 >= 4.5)}')" = 1 ] || FAILED+=("$2 ($mode): the text does not read on the ground ($(contrast "$text" "$ground"))")
  [ "$(contrast "$dim" "$ground" | awk '{print ($1 >= 4.5)}')" = 1 ] || FAILED+=("$2 ($mode): the dim text does not read on the ground ($(contrast "$dim" "$ground"))")
  [ "$(contrast "$accent" "$ground" | awk '{print ($1 >= 4.5)}')" = 1 ] || FAILED+=("$2 ($mode): the accent does not read on the ground ($(contrast "$accent" "$ground"))")
  [ "$(contrast "$line" "$ground" | awk '{print ($1 >= 1.5)}')" = 1 ] || FAILED+=("$2 ($mode): the line does not show on the ground ($(contrast "$line" "$ground"))")
  CHECKS=$((CHECKS + 4))
}

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
settle_colours
settings_call theme set wallpaper >/dev/null 2>&1
for name in grey black white colour neon; do
  settings_call wallpaper set "$TMP/pics/$name.png" >/dev/null 2>&1
  settle_colours
  expect_eq "$name: the colours are made from this picture" "$(value_of themes colour_path | tr -d '"')" "$TMP/pics/$name.png"
  settings_call theme mode dark >/dev/null 2>&1; settle_colours
  reads_well dark "$name"
  settings_call theme mode light >/dev/null 2>&1; settle_colours
  reads_well light "$name"
done
stop_shell

finish "the colours of grey, black, white, one colour and neon pictures read in both modes"
