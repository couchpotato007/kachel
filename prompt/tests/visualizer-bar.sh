#!/usr/bin/env bash
# The visualizer module of the bar: it is not used until the user puts it in; once it is in, it shows twelve bars of the
# playing player, a click opens the media panel, and it is left out without a player, on battery and with less motion.
source "$(dirname "$0")/lib.sh"

AUDIO="$FAKES/audio-spectrum.json"

# The module's bar $1 height on the bar of DP-1 (0 when it is not there).
bar_h() { bounds_of bar-DP-1 "visualizer-bar-$1" | awk '{ print $4 + 0 }'; }

# The bar with the visualizer in its right group, as the user would put it in.
layout_with_visualizer() {
  mkdir -p "$XDG_CONFIG_HOME/bar"
  cat > "$XDG_CONFIG_HOME/bar/settings.json" <<'JSON'
{"modules": [
  {"name": "prompt", "group": "left"}, {"name": "workspaces", "group": "left"}, {"name": "title", "group": "left"},
  {"name": "media", "group": "right"}, {"name": "visualizer", "group": "right"}, {"name": "clock", "group": "right"}
], "position": "top", "hide": false}
JSON
}

# Not used by default: the module is not in the bar until the user puts it in.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$FAKES/media-one.json" --fake audio="$AUDIO"
insp wait >/dev/null
expect_no_node "the visualizer is not used by default" bar-DP-1 visualizer-pill
stop_shell

# Put in by the user: twelve bars, and the tone's band is taller than the thin line.
rm -rf "$XDG_CONFIG_HOME/bar"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$FAKES/media-one.json" --fake audio="$AUDIO"
layout_with_visualizer
stop_shell
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$FAKES/media-one.json" --fake audio="$AUDIO"
insp wait >/dev/null
expect_node "the visualizer is in the bar once the user puts it in" bar-DP-1 visualizer-pill
expect_eq "the bar shows twelve bars" "$(insp --json tree surface=bar-DP-1 | grep -o 'visualizer-bar-[0-9]*' | sort -u | wc -l)" "12"
expect_num "the module takes 66 px: 46 px of bars and the padding of the pill" "$(bounds_of bar-DP-1 visualizer-pill | awk '{ print $3 }')" "66"
insp clock.advance settle=true >/dev/null
expect_eq "a band with the tone rises" "$([ "$(bar_h 6)" -gt 2 ] && echo yes)" "yes"

# A click opens the media panel of this monitor.
insp click surface=bar-DP-1 node=#visualizer-pill >/dev/null; insp wait >/dev/null
expect_text "a click opens the media panel" "$(stage_of DP-1)" "Song"
stop_shell

# No two bars overlap at any density: a gap of at least 1 px between neighbours, and every bar lies inside the module.
for density in compact normal roomy; do
  mkdir -p "$TMP/config/kachel"
  echo "{\"look\": {\"density\": \"$density\"}}" > "$TMP/config/kachel/settings.json"
  layout_with_visualizer
  start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
    --fake dbus="$FAKES/media-one.json" --fake audio="$AUDIO"
  insp wait >/dev/null
  apart=yes
  for i in $(seq 0 10); do
    ok=$(awk -v a="$(bounds_of bar-DP-1 visualizer-bar-$i)" -v b="$(bounds_of bar-DP-1 visualizer-bar-$((i + 1)))" \
      'BEGIN { split(a, p, " "); split(b, q, " "); print (q[1] - (p[1] + p[3]) >= 1 ? "yes" : "no") }')
    [ "$ok" = yes ] || apart=no
  done
  expect_eq "at $density no two bars overlap, a gap of at least 1 px" "$apart" "yes"
  inside=$(awk -v m="$(bounds_of bar-DP-1 visualizer-pill)" -v a="$(bounds_of bar-DP-1 visualizer-bar-0)" -v z="$(bounds_of bar-DP-1 visualizer-bar-11)" \
    'BEGIN { split(m, m2, " "); split(a, a2, " "); split(z, z2, " "); print (a2[1] >= m2[1] && z2[1] + z2[3] <= m2[1] + m2[3] ? "yes" : "no") }')
  expect_eq "at $density the bars lie inside the module" "$inside" "yes"
  stop_shell
done
rm -rf "$TMP/config/kachel"

# A paused player: the bars are the thin line.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$FAKES/media-paused.json" --fake audio="$AUDIO"
layout_with_visualizer
stop_shell
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$FAKES/media-paused.json" --fake audio="$AUDIO"
insp wait >/dev/null
insp clock.advance settle=true >/dev/null
expect_eq "paused, the bars are the thin line" "$(bar_h 6)" "2"
stop_shell

# No player: the module is left out.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$FAKES/no-services.json" --fake audio="$AUDIO"
layout_with_visualizer
stop_shell
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$FAKES/no-services.json" --fake audio="$AUDIO"
insp wait >/dev/null
expect_no_node "without a player the module is left out" bar-DP-1 visualizer-pill
stop_shell

# On battery the module is left out too: it takes no room.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$FAKES/media-on-battery.json" --fake audio="$AUDIO"
layout_with_visualizer
stop_shell
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$FAKES/media-on-battery.json" --fake audio="$AUDIO"
insp wait >/dev/null
expect_no_node "on battery the module is left out" bar-DP-1 visualizer-pill
stop_shell

finish "the visualizer module of the bar"
