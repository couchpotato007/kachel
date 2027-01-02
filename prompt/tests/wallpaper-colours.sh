#!/usr/bin/env bash
# The colours "from the wallpaper": the family of the theme made from the picture of the wallpaper (16 colours, light and dark).
# The picture and its colours change in the same moment, the last of several quick choices wins, a picture that cannot be read
# keeps the last colours, and the colours of the last choice are kept, so that a start shows them at once.
source "$(dirname "$0")/lib.sh"

export XDG_STATE_HOME="$TMP/state"
mkdir -p "$TMP/pics" "$TMP/config/wallpaper" "$TMP/config/kachel"
cp "$FAKES/wallpapers/sea.png" "$FAKES/wallpapers/dunes.jpg" "$FAKES/wallpapers/broken.png" "$TMP/pics/"
printf '{"folder": "%s", "all": "%s"}' "$TMP/pics" "$TMP/pics/sea.png" >"$TMP/config/wallpaper/settings.json"

# settle_colours: the colours are read on a worker thread, so the frames are waited for a while, not once.
settle_colours() { for i in 1 2 3 4 5 6 7 8 9 10; do insp wait >/dev/null; sleep 0.1; done; }
# accent_now: the accent colour of the shell now, as the colours of `theme` give it.
accent_now() { value_of theme colors | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["accent"])'; }
# palette_count: how many of the 16 colours the palette in use has (the colours of the picture, in both modes).
palette_count() { value_of themes in_theme | python3 -I -c 'import json,sys; print(sum(1 for k in json.load(sys.stdin)["palette"] if k.startswith("color")))'; }
# choice_name: the family that the choice of the theme names.
choice_name() { value_of themes choice | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["name"])'; }

# --- the family "wallpaper" is in the list of themes; its choice makes 16 colours from the picture of all monitors
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
settle
before=$(accent_now)
settings_call theme set wallpaper >/dev/null 2>&1
settle_colours
expect_eq "the family from the wallpaper is the choice" "$(choice_name)" "wallpaper"
expect_eq "the theme has 16 colours of the picture" "$(palette_count)" "16"
sea_accent=$(accent_now)
expect_eq "the accent is the one of the picture, not the soft one" "$([ "$sea_accent" != "$before" ] && echo yes || echo no)" "yes"
stop_shell

# --- the picture and its colours change in the same moment: the colours are in place when the new picture starts to come up
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
settle
settings_call theme set wallpaper >/dev/null 2>&1
settle_colours
expect_eq "the sea colours are in place before the change" "$(accent_now)" "$sea_accent"
insp clock.advance by=700 >/dev/null  # the sea picture is shown as the old one, under the next change
settle
settings_call wallpaper set "$TMP/pics/dunes.jpg" >/dev/null 2>&1
settle_colours
dunes_accent=$(accent_now)
expect_eq "the colours are the dunes' now" "$([ "$dunes_accent" != "$sea_accent" ] && echo yes || echo no)" "yes"
expect_eq "and the picture is the dunes, with them" "$(image_of background-DP-1)" "$TMP/pics/dunes.jpg"
insp clock.advance by=700 >/dev/null
settle
expect_eq "after the change the colours and the picture are still the dunes" "$(accent_now)" "$dunes_accent"
stop_shell

# --- the last of several quick choices wins: dunes, then sea, at once; the colours and the picture are the sea's
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
settle
settings_call theme set wallpaper >/dev/null 2>&1
settings_call wallpaper set "$TMP/pics/dunes.jpg" >/dev/null 2>&1
settings_call wallpaper set "$TMP/pics/sea.png" >/dev/null 2>&1
settle_colours
insp clock.advance by=1000 >/dev/null
settle
expect_eq "the last choice wins: the picture is the sea" "$(image_of background-DP-1)" "$TMP/pics/sea.png"
expect_eq "and the colours are the sea's" "$(accent_now)" "$sea_accent"
stop_shell

# --- a picture that cannot be read keeps the last colours, and shows the plain ground
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
settle
settings_call theme set wallpaper >/dev/null 2>&1
settle
settings_call wallpaper set "$TMP/pics/broken.png" >/dev/null 2>&1
settle_colours
expect_eq "a broken picture keeps the colours of the last picture" "$(accent_now)" "$sea_accent"
expect_eq "and the broken picture is failed" "$(state_of background-DP-1)" "failed"
stop_shell

# --- the colours of the last choice are kept: a start shows them at once, with no other theme first
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
settle
settings_call theme set wallpaper >/dev/null 2>&1
settings_call wallpaper set "$TMP/pics/dunes.jpg" >/dev/null 2>&1
settle_colours
kept_accent=$(accent_now)
stop_shell
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
expect_eq "the restart shows the kept colours in its first frame" "$(accent_now)" "$kept_accent"
expect_eq "and the family is still the wallpaper" "$(choice_name)" "wallpaper"
stop_shell

# --- a huge picture (24 megapixels, as a photo of a camera) is made into colours without a wait of the shell
python3 -I - "$TMP/pics/huge.png" <<'EOF'
import struct, sys, zlib
w, h = 6000, 4000
rows = [b"\x00" + bytes(b for x in range(w) for b in (x * 7 % 256, (x * 3 + y) % 256, 90)) for y in range(h)]
raw = b"".join(rows)
def chunk(tag, data):
    return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xffffffff)
png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw, 1)) + chunk(b"IEND", b"")
open(sys.argv[1], "wb").write(png)
EOF
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
settle
settings_call theme set wallpaper >/dev/null 2>&1
settings_call wallpaper set "$TMP/pics/huge.png" >/dev/null 2>&1
settle_colours
expect_eq "the huge picture is shown" "$(state_of background-DP-1)" "ready"
expect_eq "and its colours are made" "$(palette_count)" "16"
expect_eq "the colours are not the sea's" "$([ "$(accent_now)" != "$sea_accent" ] && echo yes || echo no)" "yes"
stop_shell

finish "the colours from the wallpaper: 16 colours of the picture, kept with the picture, the last choice wins"
