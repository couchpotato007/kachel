#!/usr/bin/env bash
# The visualizer in the media panel: a playing player draws its spectrum under the track, the band of the tone rises and
# the others stay a thin line; a paused player, silence, less motion, the battery and no player draw nothing or a thin line.
source "$(dirname "$0")/lib.sh"

AUDIO="$FAKES/audio-spectrum.json"

# The height of band $1 of the spectrum in the panel $P (0 when it is not there).
bar_h() { bounds_of "$P" "media-spectrum-bar-$1" | awk '{ print $4 + 0 }'; }

# The tallest bar of the spectrum in the panel $P, one of the 32 bands.
tallest() {
  local i best=0 h
  for i in $(seq 0 31); do
    h=$(bar_h "$i")
    if [ "$h" -gt "$best" ]; then best=$h; fi
  done
  echo "$best"
}

open_panel() {
  kachel call --socket "$SOCK" panels toggle media >/dev/null 2>&1
  insp clock.advance settle=true >/dev/null
  P=$(stage_of DP-1)
}

# A playing player and a tone: the panel shows the spectrum under the track.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$FAKES/media-one.json" --fake audio="$AUDIO"
insp wait >/dev/null
open_panel
expect_node "the media panel shows the spectrum" "$P" media-spectrum
expect_eq "the spectrum has 32 bars" "$(insp --json tree surface="$P" | grep -o 'media-spectrum-bar-[0-9]*' | sort -u | wc -l)" "32"
expect_eq "the tone's band rises to a bar taller than the line" "$([ "$(bar_h 16)" -gt 2 ] && echo yes)" "yes"
expect_eq "a band without the tone stays a thin line" "$(bar_h 0)" "2"
expect_eq "the tallest bar is not taller than the spectrum" "$([ "$(tallest)" -le 36 ] && echo yes)" "yes"
stop_shell

# A paused player: nothing is read, and the bars are the thin line.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$FAKES/media-paused.json" --fake audio="$AUDIO"
insp wait >/dev/null
open_panel
expect_node "a paused player still has the spectrum in the panel" "$P" media-spectrum
expect_eq "paused, the tone's band is a thin line" "$(bar_h 16)" "2"
expect_eq "paused, every bar is a thin line" "$(tallest)" "2"
stop_shell

# Silence: a playing player whose output has no sound, so the levels stay at 0 and the bars are the thin line.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$FAKES/media-one.json" --fake audio="$FAKES/audio-silent.json"
insp wait >/dev/null
open_panel
expect_eq "in silence every bar is a thin line" "$(tallest)" "2"
stop_shell

# Without PipeWire the levels are 0 too (`audio.spectrum`: while PipeWire is away every value is 0.0).
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$FAKES/media-one.json" --fake audio="$FAKES/audio-spectrum-away.json"
insp wait >/dev/null
open_panel
expect_eq "without PipeWire every bar is a thin line" "$(tallest)" "2"
stop_shell

# Less motion: the panel is as it was without the spectrum, and nothing is drawn.
mkdir -p "$TMP/config/kachel"
echo '{"look": {"motion": "less"}}' > "$TMP/config/kachel/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$FAKES/media-one.json" --fake audio="$AUDIO"
insp wait >/dev/null
open_panel
expect_no_node "less motion draws no spectrum" "$P" media-spectrum
expect_node "the panel still shows the track" "$P" media-title
stop_shell
rm -rf "$TMP/config"

# The battery: the decoration stops on battery, so no spectrum.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$FAKES/media-on-battery.json" --fake audio="$AUDIO"
insp wait >/dev/null
open_panel
expect_no_node "on battery no spectrum is drawn" "$P" media-spectrum
stop_shell

# No player: the panel says so, and there is no spectrum.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$FAKES/no-services.json" --fake audio="$AUDIO"
insp wait >/dev/null
open_panel
expect_text "the panel says no players" "$P" "no players"
expect_no_node "without a player no spectrum is drawn" "$P" media-spectrum
stop_shell

finish "the visualizer in the media panel"
