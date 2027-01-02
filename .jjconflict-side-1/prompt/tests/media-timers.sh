#!/usr/bin/env bash
# No timer of the media runs while its panel is closed or its player is paused: when the clock advances, the panel presents no
# frame then. While the panel is open and the player plays, the place moves on with the clock, and the frames follow it.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/media-two.json"
insp wait >/dev/null
s1=$(stage_of DP-1)

# Closed: the clock moves on, and the stage presents no frame.
f0=$(frames_of "$s1")
insp clock.advance by=5000 >/dev/null
expect_eq "closed: the clock moves on and the stage presents no frame" "$(frames_of "$s1")" "$f0"

# Open and playing: the place moves on with the clock, and the stage presents frames.
insp click surface=bar-DP-1 node=#media-pill >/dev/null
insp wait >/dev/null
before=$(insp find surface="$s1" id=media-now | grep -oE 'text="[^"]*"')
f1=$(frames_of "$s1")
insp clock.advance by=2000 >/dev/null
after=$(insp find surface="$s1" id=media-now | grep -oE 'text="[^"]*"')
expect_eq "open and playing: the place moves on with the clock" "$([ "$before" != "$after" ] && echo yes)" "yes"
expect_eq "open and playing: the stage presents frames" "$([ "$(frames_of "$s1")" -gt "$f1" ] && echo yes)" "yes"

# The paused player (mpv): the place stands still, and the stage presents no frame when the clock moves on.
mpv_row=""
for i in 0 1 2; do
  if insp --json find surface="$s1" id="media-players-$i-name" | grep -qF '"text":"mpv"'; then mpv_row=$i; fi
done
insp click surface="$s1" node="#media-players-$mpv_row" >/dev/null
insp wait >/dev/null
f2=$(frames_of "$s1")
insp clock.advance by=5000 >/dev/null
expect_eq "paused player: the clock moves on and the stage presents no frame" "$(frames_of "$s1")" "$f2"

# Closed again: no frame.
insp click surface=bar-DP-1 node=#media-pill >/dev/null
insp wait >/dev/null
f3=$(frames_of "$s1")
insp clock.advance by=5000 >/dev/null
expect_eq "closed again: no frame while the clock moves on" "$(frames_of "$s1")" "$f3"

finish "no timer while the media panel is closed or the player is paused"
