#!/usr/bin/env bash
# The media panel is as high as its content: below the last line of the content (the buttons, or the list of the players when
# there are several) the frame has the padding of the frame and the foot of the panel, and nothing more. With one player, with
# several, with the spectrum and without it (less motion).
source "$(dirname "$0")/lib.sh"

AUDIO="$FAKES/audio-spectrum.json"
# The room between the bottom of node $1 and the bottom of the frame of the panel $P.
room_below() {
  local frame last
  frame=$(bounds_of "$P" panel-frame | awk '{ print $2 + $4 }')
  last=$(bounds_of "$P" "$1" | awk '{ print $2 + $4 }')
  awk -v a="$frame" -v b="$last" 'BEGIN { printf "%d", a - b }'
}
# The room that the frame has below its content: the padding of the frame (14 px) and the foot of the panel (10 px).
want=24

open_panel() {
  kachel call --socket "$SOCK" panels toggle media >/dev/null 2>&1
  insp clock.advance settle=true >/dev/null
  P=$(stage_of DP-1)
}

# One player, with the spectrum.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$FAKES/media-one.json" --fake audio="$AUDIO"
insp wait >/dev/null
open_panel
expect_eq "one player: the frame ends the foot below the buttons" "$(room_below media-buttons)" "$want"
stop_shell

# One player, less motion: no spectrum, and the frame is as high as its content without it.
mkdir -p "$TMP/config/kachel"
echo '{"look": {"motion": "less"}}' > "$TMP/config/kachel/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$FAKES/media-one.json" --fake audio="$AUDIO"
insp wait >/dev/null
open_panel
expect_eq "one player, less motion: the frame ends the foot below the buttons" "$(room_below media-buttons)" "$want"
stop_shell
rm -rf "$TMP/config"

# Several players, with the spectrum: the list is the last line of the content.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$FAKES/media-two.json" --fake audio="$AUDIO"
insp wait >/dev/null
open_panel
expect_eq "several players: the frame ends the foot below the list" "$(room_below media-players)" "$want"
stop_shell

finish "the media panel is as high as its content"
