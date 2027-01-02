#!/usr/bin/env bash
# The visualizer reads and draws only while it is seen. A pause during the run sinks the bars to the thin line within 300 ms,
# and then no frame is drawn. With the module not in the bar and the panel closed, a playing player draws no frame; with the
# module in the bar it does (the control of the check). A hidden bar reads nothing and draws no frame.
source "$(dirname "$0")/lib.sh"

AUDIO="$FAKES/audio-moving.json"
MEDIA="$FAKES/media-one.json"

# The height of band 6 of the bar's spectrum (0 when it is not there).
bar_h() { bounds_of bar-DP-1 "visualizer-bar-$1" | awk '{ print $4 + 0 }'; }

# A bar layout file with the visualizer in the right group; $1 says whether the bar hides itself. It is written before the
# run, into the configuration directory of the test.
layout_with_visualizer() {
  mkdir -p "$TMP/config/bar"
  printf '%s' "{\"modules\": [{\"name\": \"prompt\", \"group\": \"left\"}, {\"name\": \"workspaces\", \"group\": \"left\"}, {\"name\": \"title\", \"group\": \"left\"}, {\"name\": \"media\", \"group\": \"right\"}, {\"name\": \"visualizer\", \"group\": \"right\"}, {\"name\": \"clock\", \"group\": \"right\"}], \"position\": \"top\", \"hide\": $1}" > "$TMP/config/bar/settings.json"
}

# A playing player that pauses at 1000 ms of the fake clock, with the module in the bar.
layout_with_visualizer false
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$FAKES/media-pause-run.json" --fake audio="$AUDIO"
insp wait >/dev/null
insp clock.advance by=900 >/dev/null
expect_eq "playing, the tone's band rises" "$([ "$(bar_h 6)" -gt 2 ] && echo yes)" "yes"
insp clock.advance by=200 >/dev/null
insp clock.advance by=200 >/dev/null
expect_eq "paused during the run, the bars are the thin line within 300 ms" "$(bar_h 6)" "2"
insp clock.advance settle=true >/dev/null
f1=$(frames_of bar-DP-1)
insp clock.advance by=2000 >/dev/null
f2=$(frames_of bar-DP-1)
expect_eq "paused, no frame is drawn over 2 s" "$f2" "$f1"
stop_shell

# The module is not in the bar and the panel is closed: a playing player draws no frame and reads nothing.
rm -f "$TMP/config/bar/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$MEDIA" --fake audio="$AUDIO"
insp wait >/dev/null
insp clock.advance settle=true >/dev/null
f1=$(frames_of bar-DP-1)
insp clock.advance by=2000 >/dev/null
f2=$(frames_of bar-DP-1)
expect_eq "without the module a playing player draws no frame over 2 s" "$f2" "$f1"
stop_shell

# The control of the check: with the module in the bar the same run draws frames, so the frame count does show reading.
layout_with_visualizer false
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$MEDIA" --fake audio="$AUDIO"
insp wait >/dev/null
insp clock.advance settle=true >/dev/null
f1=$(frames_of bar-DP-1)
insp clock.advance by=2000 >/dev/null
f2=$(frames_of bar-DP-1)
expect_eq "with the module in the bar the frames do change over 2 s" "$([ "$f2" -ne "$f1" ] && echo yes)" "yes"
stop_shell

# A hidden bar: it slides out after 800 ms without the pointer; the module reads nothing and draws no frame.
layout_with_visualizer true
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$MEDIA" --fake audio="$AUDIO"
insp wait >/dev/null
# The pointer comes to the bar and leaves it: the bar hides itself 800 ms later (as in bar-hide.sh).
insp pointer surface=bar-DP-1 x=960 y=18 action=move >/dev/null; insp wait >/dev/null
insp pointer surface=bar-DP-1 x=960 y=-4 action=move >/dev/null; insp wait >/dev/null
insp clock.advance by=1500 >/dev/null
expect_eq "the bar is hidden" "$(painted_of bar-DP-1 bar-ground | awk '{ print ($2 < 0) ? "yes" : "no" }')" "yes"
insp clock.advance settle=true >/dev/null
f1=$(frames_of bar-DP-1)
insp clock.advance by=2000 >/dev/null
f2=$(frames_of bar-DP-1)
expect_eq "a hidden bar draws no frame over 2 s" "$f2" "$f1"
stop_shell

# Less motion, with the module in the bar and a moving tone: the module is not there, nothing is read, and no frame is drawn.
mkdir -p "$TMP/config/kachel"
echo '{"look": {"motion": "less"}}' > "$TMP/config/kachel/settings.json"
layout_with_visualizer false
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$MEDIA" --fake audio="$AUDIO"
insp wait >/dev/null
insp clock.advance settle=true >/dev/null
expect_no_node "less motion leaves the module out of the bar" bar-DP-1 visualizer-pill
f1=$(frames_of bar-DP-1)
insp clock.advance by=2000 >/dev/null
f2=$(frames_of bar-DP-1)
expect_eq "less motion: no frame is drawn over 2 s" "$f2" "$f1"
stop_shell
rm -rf "$TMP/config/kachel"

# The battery, with the module in the bar and a moving tone: the module is left out and no frame is drawn.
layout_with_visualizer false
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$FAKES/media-on-battery.json" --fake audio="$AUDIO"
insp wait >/dev/null
insp clock.advance settle=true >/dev/null
expect_no_node "on battery the module is left out of the bar" bar-DP-1 visualizer-pill
f1=$(frames_of bar-DP-1)
insp clock.advance by=2000 >/dev/null
f2=$(frames_of bar-DP-1)
expect_eq "on battery: no frame is drawn over 2 s" "$f2" "$f1"
stop_shell

finish "the visualizer reads and draws only while it is seen"
