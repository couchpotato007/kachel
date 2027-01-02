#!/usr/bin/env bash
# A picture that is written in place (the same path, new content) gives the new picture and the new colours: the shell follows the
# file while it runs (its stamp, the time it was written, changes), a new choice of the same path makes the colours again, and a
# start after the change shows the colours of the new content at once.
source "$(dirname "$0")/lib.sh"

export XDG_STATE_HOME="$TMP/state"
mkdir -p "$TMP/pics" "$TMP/config/wallpaper" "$TMP/config/kachel"
cp "$FAKES/wallpapers/sea.png" "$FAKES/wallpapers/dunes.jpg" "$TMP/pics/"
accent_now() { value_of theme colors | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["accent"])'; }
settle_colours() { local i; for i in 1 2 3 4 5 6 7 8 9 10; do insp wait >/dev/null; sleep 0.1; done; }

# --- the colours of the dunes, for reference: a file of the dunes under the name of the sea
printf '{"folder": "%s", "all": "%s"}' "$TMP/pics" "$TMP/pics/dunes.jpg" >"$TMP/config/wallpaper/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
settings_call theme set wallpaper >/dev/null 2>&1
settle_colours
dunes_accent=$(accent_now)
stop_shell

# --- the sea is the picture; its file is written in place with the dunes (the same path, new content)
printf '{"folder": "%s", "all": "%s"}' "$TMP/pics" "$TMP/pics/sea.png" >"$TMP/config/wallpaper/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
settings_call theme set wallpaper >/dev/null 2>&1
settle_colours
sea_accent=$(accent_now)
expect_eq "the colours are those of the sea before the write" "$([ "$sea_accent" != "$dunes_accent" ] && echo yes || echo no)" "yes"
cp "$TMP/pics/dunes.jpg" "$TMP/pics/sea.png"
sleep 1
settle_colours
expect_eq "the shell follows the file: its colours are the new content's" "$(accent_now)" "$dunes_accent"
expect_eq "and the picture is read again" "$(state_of background-DP-1)" "ready"
insp clock.advance by=700 >/dev/null
settle_colours

# --- a new choice of the same path: the colours are made again from the file, and they are the same
settings_call wallpaper set "$TMP/pics/sea.png" >/dev/null 2>&1
settle_colours
expect_eq "a new choice of the same path shows the colours of its new content" "$(accent_now)" "$dunes_accent"
stop_shell

# --- a start after the write shows the colours of the new content at once
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
expect_eq "the start shows the colours of the new content in its first frame" "$(accent_now)" "$dunes_accent"
stop_shell

finish "a picture written in place gives the new picture and the new colours"
