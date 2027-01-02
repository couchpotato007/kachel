#!/usr/bin/env bash
# The modules of the bar: the battery and the load are modules beside the clock; a module without its hardware is left out
# and the page says why; the page arranges the modules by keys and by mouse; the arrangement survives a restart, and `r` puts
# it back to the first start.
source "$(dirname "$0")/lib.sh"

BAR_FILE() { echo "$XDG_CONFIG_HOME/bar/settings.json"; }

# A bar with the battery and the system readings of the fakes: the battery is in the right group, the load is not used.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$FAKES/battery.json" --fake system="$FAKES/system.json"
expect_node "the battery is a module of the bar" bar-DP-1 battery
expect_text "the battery shows its percent" bar-DP-1 "12%"
expect_in "a battery under 15 per cent is in the warning colour" "$(insp --json tree surface=bar-DP-1)" '"color":"#e38b6bff"'
expect_no_node "the load is not used by default" bar-DP-1 load
expect_eq "the clock pill keeps its width at the right edge" "$(bounds_of bar-DP-1 clock-pill | awk '{ print $1 + $3 }')" "1906"
expect_text "the title is still in the bar" bar-DP-1 "browser"
stop_shell

# Without a battery the module is left out, and the page says why.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json"
expect_no_node "no battery, no module" bar-DP-1 battery
insp click surface=bar-DP-1 node=#clock-pill >/dev/null; insp wait >/dev/null
settings_call settings open bar >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null
expect_text "the page says why the battery is left out" "$W" "no battery"
expect_text "the page lists the modules" "$W" "window title"

# The keys: Shift with Down moves the prompt past the workspaces; the bar follows it.
expect_num "the prompt starts at the left edge" "$(bounds_of bar-DP-1 prompt | awk '{ print $1 }')" "14"
insp key surface="$W" key=Down mods=shift >/dev/null; insp wait >/dev/null
expect_num "after Shift+Down the workspaces come first" "$(bounds_of bar-DP-1 workspaces | awk '{ print $1 }')" "14"
expect_num "the prompt follows, after the workspaces" "$(bounds_of bar-DP-1 prompt | awk '{ print $1 }')" "86"

# Space takes the prompt out, and in again: in, it is at the end of the right group.
insp key surface="$W" key=space >/dev/null; insp wait >/dev/null
expect_no_node "Space takes the prompt out of the bar" bar-DP-1 prompt
insp key surface="$W" key=space >/dev/null; insp wait >/dev/null
expect_node "Space puts it back in" bar-DP-1 prompt
expect_eq "in, the prompt stands in the right group" "$(bounds_of bar-DP-1 prompt | awk '{ print ($1 > 1000) }')" "1"

# Shift with Left sends it to the centre group, where it stands in the middle of the bar.
insp key surface="$W" key=Left mods=shift >/dev/null; insp wait >/dev/null
expect_eq "in the centre group the prompt is between the two ends" "$(bounds_of bar-DP-1 prompt | awk '{ print ($1 > 200 && $1 < 1500) }')" "1"

# The arrangement is kept in its own file and comes back after a restart.
expect_in "the file holds the arrangement" "$(cat "$(BAR_FILE)")" '"name":"prompt"'
stop_shell
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$FAKES/battery.json" --fake system="$FAKES/system.json"
expect_node "after a restart the prompt is still in the bar" bar-DP-1 prompt
expect_eq "and it is not in the left group" "$(bounds_of bar-DP-1 prompt | awk '{ print ($1 < 200) }')" "0"

# `r` puts the arrangement back to the first start.
insp click surface=bar-DP-1 node=#clock-pill >/dev/null; insp wait >/dev/null
settings_call settings open bar >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
insp key surface="$W" key=r >/dev/null; insp wait >/dev/null
expect_num "after r the prompt is back at the left edge" "$(bounds_of bar-DP-1 prompt | awk '{ print $1 }')" "14"

# Space on the load row puts the load in the bar; its bars read the system and its numbers show on hover.
# The rows are the edge, the hiding and the modules: the bluetooth, the notifications, the network, the sound and the keyboard layout
# modules are rows before the load.
for i in $(seq 1 15); do insp key surface="$W" key=Down >/dev/null; insp wait >/dev/null; done
insp key surface="$W" key=space >/dev/null; insp wait >/dev/null
expect_node "the load is in the bar once it is used" bar-DP-1 load
insp pointer surface=bar-DP-1 node=#load action=move >/dev/null; insp wait >/dev/null
expect_text "the load shows its numbers on hover" bar-DP-1 "cpu 35 %  mem 25 %"
stop_shell

# A drag of the prompt's row, which is in the visible part of the page, down two rows moves the prompt past the title: it
# stands at the end of the left group, after the title's room.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$FAKES/battery.json" --fake system="$FAKES/system.json"
insp click surface=bar-DP-1 node=#clock-pill >/dev/null; insp wait >/dev/null
settings_call settings open bar >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
read -r cx cy <<< "$(centre_of "$W" bar-prompt)"
insp pointer surface="$W" x="$cx" y="$cy" action=move >/dev/null; insp wait >/dev/null
insp pointer surface="$W" x="$cx" y="$cy" action=down >/dev/null; insp wait >/dev/null
insp pointer surface="$W" x="$cx" y="$((cy + 20))" action=move >/dev/null; insp wait >/dev/null
insp pointer surface="$W" x="$cx" y="$((cy + 50))" action=move >/dev/null; insp wait >/dev/null
insp pointer surface="$W" x="$cx" y="$((cy + 50))" action=up >/dev/null; insp wait >/dev/null
expect_eq "the drag moves the prompt down past two modules" "$(bounds_of bar-DP-1 prompt | awk '{ print ($1 > 400) }')" "1"
stop_shell

finish "the modules of the bar: the battery, the load, the arrangement by keys and mouse, and its restart"
