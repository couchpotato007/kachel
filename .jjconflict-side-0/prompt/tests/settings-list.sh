#!/usr/bin/env bash
# The list of the pages of the settings window has one width for every page and every density: it is not widened by a note,
# such as the notifications page's "3 set" when three of its settings are changed.
source "$(dirname "$0")/lib.sh"

# width_of ID: the width of the first node with this id in the settings window, in logical pixels.
width_of() {
  insp --json tree surface="$W" | python3 -c '
import json, sys
def find(n, want, out):
    if isinstance(n, dict):
        if n.get("id") == want and n.get("bounds"):
            out.append(n["bounds"]["w"])
        for v in n.values():
            find(v, want, out)
    elif isinstance(n, list):
        for v in n:
            find(v, want, out)
out = []
find(json.load(sys.stdin)["surfaces"][sys.argv[1]]["root"], sys.argv[2], out)
print(int(out[0]) if out else 0)
' "$W" "$1"
}

# list_width DENSITY CHANGED: the width of the list of pages, with the notifications rules changed (three) or not.
list_width() {
  mkdir -p "$TMP/config/kachel" "$TMP/config/notifications"
  printf '{"look":{"density":"%s"}}' "$1" >"$TMP/config/kachel/settings.json"
  if [ "$2" = changed ]; then
    printf '{"dnd": false, "rules": [{"app": "mail", "mode": "silent"}, {"app": "chat", "mode": "no toast"}, {"app": "clock", "mode": "silent"}]}' \
      >"$TMP/config/notifications/settings.json"
  else
    rm -f "$TMP/config/notifications/settings.json"
  fi
  start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json"
  settings_call settings open look >/dev/null 2>&1
  insp wait >/dev/null
  W=$(settings_window)
  if [ "$2" = changed ]; then
    expect_text "the notifications page says its changed settings, at $1" "$W" "notifications"
    expect_text "the list has the note, at $1" "$W" "3 set"
  fi
  width_of settings-pages
  stop_shell
}

for density in compact normal roomy; do
  plain=$(list_width "$density" plain)
  with=$(list_width "$density" changed)
  expect_eq "the list of pages is as wide with the notes as without them, at $density" "$with" "$plain"
done

finish "the list of the settings pages"
