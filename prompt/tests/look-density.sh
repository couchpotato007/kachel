#!/usr/bin/env bash
# The panels at each density: the line of keys at the foot stays whole inside its
# panel, which it does only when the height of the panel follows what is in it.
source "$(dirname "$0")/lib.sh"

# foot_whole SURFACE LAST: whether the text LAST of the line of keys lies inside the view of the surface's scroll.
foot_whole() {
  insp tree surface="$1" | awk -v last="$2" '
    match($0, /\[[^]]*\]/) { b = substr($0, RSTART + 1, RLENGTH - 2); gsub(/[,x]/, " ", b) }
    / Scroll \[/ && !seen { split(b, view, " "); seen = 1 }
    index($0, "text=\"" last "\"") && / Text / { split(b, t, " "); found = 1 }
    END {
      if (!found) print "no line of keys"
      else if (t[1] + t[3] > view[1] + view[3] + 0.5) print "cut at the right by " t[1] + t[3] - view[1] - view[3]
      else if (t[2] + t[4] > view[2] + view[4] + 0.5) print "cut at the foot by " t[2] + t[4] - view[2] - view[4]
      else print "whole"
    }'
}

# foot_inside SURFACE LAST: whether the text LAST lies inside the root of the surface, the window: its line of keys is
# outside the scroll of the page, and it must still be whole in the window.
foot_inside() {
  insp tree surface="$1" | awk -v last="$2" '
    match($0, /\[[^]]*\]/) { b = substr($0, RSTART + 1, RLENGTH - 2); gsub(/[,x]/, " ", b) }
    / \[/ && !set { split(b, root, " "); set = 1 }
    index($0, "text=\"" last "\"") && / Text / { split(b, t, " "); found = 1 }
    END {
      if (!found) print "no line of keys"
      else if (t[1] + t[3] > root[1] + root[3] + 0.5) print "cut at the right by " t[1] + t[3] - root[1] - root[3]
      else if (t[2] + t[4] > root[2] + root[4] + 0.5) print "cut at the foot by " t[2] + t[4] - root[2] - root[4]
      else print "whole"
    }'
}

for density in compact normal roomy; do
  mkdir -p "$TMP/config/kachel"
  printf '{"look":{"density":"%s"}}' "$density" >"$TMP/config/kachel/settings.json"
  start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/media-two.json" \
    --fake audio="$FAKES/sound-one.json"
  for panel in calendar control media notifications sound; do
    kachel call --socket "$SOCK" panels toggle "$panel" >/dev/null
    settle
    expect_eq "the keys of the $panel panel are whole when the look is $density" "$(foot_whole panel-1 keys)" "whole"
  done
  # The settings window on the bar page: its line of keys ends with "back", and it must be whole too.
  settings_call settings open bar >/dev/null 2>&1; settle
  W=$(settings_window)
  insp key surface="$W" key=Return >/dev/null; settle
  expect_eq "the keys of the bar page are whole when the look is $density" "$(foot_inside "$W" back)" "whole"
  stop_shell
  # The list of the tray has its own shell: its items come from the fake of the bus. Its scroll is inside the frame's, so the
  # frame's view is the first scroll of the tree.
  start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/tray-list-many.json"
  insp clock.advance by=500 >/dev/null
  kachel call --socket "$SOCK" tray focus >/dev/null
  settle
  expect_eq "the keys of the tray list are whole when the look is $density" "$(foot_whole panel-1 keys)" "whole"
  stop_shell
done

finish "the panels at each density"
