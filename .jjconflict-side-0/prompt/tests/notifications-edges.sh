#!/usr/bin/env bash
# The cases at the edges: a notification that replaces one on the screen keeps its toast and shows the new text; a sender
# that withdraws its notification takes the toast away; a long word without spaces is cut with an ellipsis; a notification
# with no icon shows its title alone; the toasts show on the focused monitor only, and without niri on the first bar.
source "$(dirname "$0")/lib.sh"

notify() { # NOTIFY APP REPLACES TITLE TEXT AFTER_MS
  printf '{"after_ms": %d, "call": {"service": "org.freedesktop.Notifications", "path": "/org/freedesktop/Notifications", "interface": "org.freedesktop.Notifications", "method": "Notify", "sender": ":1.100", "args": [{"Str": "%s"}, {"UInt32": %d}, {"Str": ""}, {"Str": "%s"}, {"Str": "%s"}, {"Array": ["s", []]}, {"Dict": ["s", "v", []]}, {"Int32": -1}]}},\n' "$5" "$1" "$2" "$3" "$4"
}
EDGES="$TMP/edges.json"
{
  printf '{"services": {}, "events": [\n'
  notify mail 0 "Ann Lee" "first" 100
  notify mail 1 "Ann Lee" "second version" 200
  notify Long 0 "Supercalifragilisticexpialidocious_and_a_very_long_word_without_any_spaces_at_all_in_this_title" "" 300
  notify tool 0 "Gone soon" "" 400
  printf '{"after_ms": 500, "call": {"service": "org.freedesktop.Notifications", "path": "/org/freedesktop/Notifications", "interface": "org.freedesktop.Notifications", "method": "CloseNotification", "sender": ":1.100", "args": [{"UInt32": 3}]}},\n'
  # A picture sent in the hints: a 2 by 2 RGB image, 12 bytes, rows of 6.
  printf '{"after_ms": 700, "call": {"service": "org.freedesktop.Notifications", "path": "/org/freedesktop/Notifications", "interface": "org.freedesktop.Notifications", "method": "Notify", "sender": ":1.100", "args": [{"Str": "photos"}, {"UInt32": 0}, {"Str": ""}, {"Str": "Picture"}, {"Str": "with a picture"}, {"Array": ["s", []]}, {"Dict": ["s", "v", [[{"Str": "image-data"}, {"Variant": {"Struct": [{"Int32": 2}, {"Int32": 2}, {"Int32": 6}, {"Bool": false}, {"Int32": 8}, {"Int32": 3}, {"Bytes": "/wAAAP8AAAD///8A"}]}}]]]}, {"Int32": -1}]}},\n'
  # An icon sent as the path of a file, which is the icon of the toast.
  printf '{"after_ms": 800, "call": {"service": "org.freedesktop.Notifications", "path": "/org/freedesktop/Notifications", "interface": "org.freedesktop.Notifications", "method": "Notify", "sender": ":1.100", "args": [{"Str": "files"}, {"UInt32": 0}, {"Str": "%s"}, {"Str": "Icon"}, {"Str": "with an icon file"}, {"Array": ["s", []]}, {"Dict": ["s", "v", []]}, {"Int32": -1}]}},\n' "$FAKES/clip.png"
  # A mail with a long text comes last, after the toasts are checked (5 s): in the panel its name takes the row, the note keeps its width.
  printf '{"after_ms": 5000, "call": {"service": "org.freedesktop.Notifications", "path": "/org/freedesktop/Notifications", "interface": "org.freedesktop.Notifications", "method": "Notify", "sender": ":1.100", "args": [{"Str": "mail"}, {"UInt32": 0}, {"Str": ""}, {"Str": "Ann Lee with a very long title that goes on and on and on forever and ever"}, {"Str": "Lunch at noon"}, {"Array": ["s", []]}, {"Dict": ["s", "v", []]}, {"Int32": -1}]}}\n'
  printf ']}\n'
} >"$EDGES"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$EDGES"
insp clock.advance by=900 >/dev/null
insp wait >/dev/null

T=$(surface_of toasts)
expect_text "a replacement shows its new text" "$T" "second version"
expect_no_text "and not the old one" "$T" "first"
expect_node "the replaced notification keeps its toast" "$T" toast-1
expect_node "the long word has a toast" "$T" toast-2
expect_in "the long word is cut with an ellipsis" "$(insp --json tree surface="$T")" '"ellipsis":true'
expect_no_node "a withdrawn notification has no toast" "$T" toast-3
expect_in "the sender that withdrew is told that it closed, for reason 3" "$(grep -F NotificationClosed "$FAKE_LOG")" '[{"UInt32":3},{"UInt32":3}]'
expect_no_node "the toasts are on the focused monitor only" bar-DP-2 toasts
expect_node "and on the focused monitor they are" bar-DP-1 toasts
# The pictures of the toasts: a picture that the program sent, or the file of an icon, is a square of 40 px with the image;
# a toast with neither has no square, and its text starts at the left of the frame.
PICS=$(insp --json tree | python3 -c '
import json, sys
d = json.load(sys.stdin)
root = d["surfaces"][sys.argv[1]]["root"]
def find(n, want, out):
    if isinstance(n, dict):
        if n.get("id") == want:
            out.append(n)
        for v in n.values():
            find(v, want, out)
    elif isinstance(n, list):
        for v in n:
            find(v, want, out)
def squares(n, out):
    if isinstance(n, dict):
        if n.get("type") == "Box" and n.get("bounds", {}).get("w") == 40.0 and n.get("bounds", {}).get("h") == 40.0:
            out.append(n)
        for v in n.values():
            squares(v, out)
    elif isinstance(n, list):
        for v in n:
            squares(v, out)
for name in sys.argv[2:]:
    nodes = []
    find(root, name, nodes)
    boxes = []
    for node in nodes:
        squares(node, boxes)
    images = [b for b in boxes if "Image" in json.dumps(b.get("props", {}))]
    print(name, len(boxes), len(images))
' "$T" toast-2 toast-4 toast-5)
expect_eq "the toast without a picture has no empty square" "$(echo "$PICS" | awk '$1=="toast-2"{print $2}')" "0"
expect_eq "a toast with a picture from the program shows it in a square" "$(echo "$PICS" | awk '$1=="toast-4"{print $3}')" "1"
expect_eq "a toast with an icon file shows it in a square" "$(echo "$PICS" | awk '$1=="toast-5"{print $3}')" "1"
expect_eq "a picture that the program sent is not failed" "$(insp logs | grep -c 'W0017')" "0"
expect_eq "the run logged no error" "$(insp logs | grep -c '^err:')" "0"

# A row of the panel with a long title: its name is cut, and its note keeps its width, so that "mail · now" is whole (the
# note is about 70 px wide; cut to a third of its width, it shows "mai…").
insp clock.advance by=5000 >/dev/null
insp wait >/dev/null
insp click surface=bar-DP-1 node=#notifications-pill >/dev/null
insp wait >/dev/null
PANEL=$(surface_of notifications-list)
NOTE_W=$(insp --json tree surface="$PANEL" | python3 -c '
import json, sys
def walk(n, out):
    if isinstance(n, dict):
        if n.get("props", {}).get("text") == "mail · now" and str(n.get("id", "")).endswith("-note"):
            out.append(n["bounds"]["w"])
        for v in n.values():
            walk(v, out)
    elif isinstance(n, list):
        for v in n:
            walk(v, out)
out = []
walk(json.load(sys.stdin)["surfaces"][sys.argv[1]]["root"], out)
print(int(min(out)) if out else 0)
' "$PANEL")
expect_eq "the note of a long row keeps its width" "$([ "$NOTE_W" -ge 60 ] && echo ok)" "ok"

# Without niri there is no focus: the toasts go to the first bar, and nothing shows an error.
stop_shell
start_shell "$ROOT" --fake time="$FAKES/clock.json" --fake dbus="$EDGES"
insp clock.advance by=600 >/dev/null
insp wait >/dev/null
expect_node "without niri the toasts show on the first bar" bar-HEADLESS-1 toasts
expect_text "and the first one is there" bar-HEADLESS-1 "second version"

finish "the edges of the notifications"
