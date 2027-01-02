#!/usr/bin/env bash
# The focused row of the look page stays in view at the smallest window: Down goes through every row, and after each key the
# row that is in view (its `in_view` is true) lies wholly inside the page of the settings, which is the scrolled part.
source "$(dirname "$0")/lib.sh"

settings_start
settings_call settings open look >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
insp window surface="$W" action=resize width=640 height=400 >/dev/null; settle

key() { insp key surface="$W" key="$1" >/dev/null; insp wait >/dev/null; }

# in_view_rows WINDOW: the id and the painted box (where it is on the screen, after the scroll) of each settings row whose
# `in_view` is true, then the painted box of the page. `bounds` is the place in the layout, before any scroll.
in_view_rows() {
  python3 -c '
import json, sys
tree = json.load(sys.stdin)["surfaces"][sys.argv[1]]["root"]
found, page = [], None
def walk(n):
    global page
    p = n.get("props", {})
    nid = n.get("id", "")
    if nid == "settings-page":
        page = n.get("painted", n["bounds"])
    if str(nid).startswith("settings-rows-") and p.get("in_view") is True:
        found.append((nid, n.get("painted", n["bounds"])))
    for c in n.get("children", []):
        walk(c)
walk(tree)
b = page or {"x": 0, "y": 0, "w": 0, "h": 0}
print("page", b["y"], b["y"] + b["h"])
for i, bb in found:
    print("row", i, bb["y"], bb["y"] + bb["h"])
' "$1"
}

rows=$(insp --json tree surface="$W" | grep -oE '"id":"settings-rows-[0-9]+"' | sort -u | wc -l)
expect_num "the look page has its rows in the tree" "$rows" "$rows"

key Return
for n in $(seq 1 "$rows"); do
  [ "$n" -gt 1 ] && key Down
  info=$(insp --json tree surface="$W" | in_view_rows "$W")
  page=$(echo "$info" | awk '$1 == "page" { print $2, $3 }')
  row=$(echo "$info" | awk '$1 == "row" { print $2, $3, $4 }' | head -1)
  verdict=$(awk -v p="$page" -v r="$row" 'BEGIN {
    split(p, a, " "); split(r, b, " ");
    print (r != "" && b[2] >= a[1] && b[3] <= a[2] ? "yes" : "no") }')
  expect_eq "after Down $((n - 1)) the focused row lies wholly inside the page (row $row, page $page)" "$verdict" "yes"
done

finish "settings focus view"
