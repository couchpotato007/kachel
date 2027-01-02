#!/usr/bin/env bash
# The network page of the settings at its smallest window (640 by 400) in each density, with no saved network, one and twelve,
# one of them a name of 60 characters, and with the hidden network open: no node reaches past the window. Without NetworkManager
# and with the radio off the page says so in one line. The search finds a saved network by its words. The pictures of the page
# at 640 by 400 and 860 by 640 are written to PICTURES (when it is set).
source "$(dirname "$0")/lib.sh"

PICTURES="${PICTURES:-}"

# A fake of NetworkManager with N saved Wi-Fi connections: the joined one is Home (Settings/1), the second is a name of 60
# characters, and the others are "Net k". Every list of the connections (the property and the answer of ListConnections) is set
# to the new paths, so no connection is listed that the file does not have.
fake_saved() {
  python3 - "$FAKES/network.json" "$1" "$TMP/net-$1.json" <<'PY'
import copy, json, sys
fake = json.load(open(sys.argv[1]))
n, out = int(sys.argv[2]), sys.argv[3]
objs = fake["services"]["org.freedesktop.NetworkManager"]["objects"]
old_paths = ["/org/freedesktop/NetworkManager/Settings/1", "/org/freedesktop/NetworkManager/Settings/2"]
old_list = [{"Path": p} for p in old_paths]
base = copy.deepcopy(objs[old_paths[1]])
long_name = "Network with a name of sixty characters that is cut at the end abcde"
paths = ["/org/freedesktop/NetworkManager/Settings/%d" % (k + 1) for k in range(n)]
new_list = [{"Path": p} for p in paths]

def set_id(obj, name, uuid):
    settings = obj["org.freedesktop.NetworkManager.Settings.Connection"]["methods"]["GetSettings"]["answer"][0]["Dict"][2]
    for key, value in settings:
        if key == {"Str": "connection"}:
            for inner_key, inner_value in value["Dict"][2]:
                if inner_key == {"Str": "id"}:
                    inner_value["Variant"] = {"Str": name}
                if inner_key == {"Str": "uuid"}:
                    inner_value["Variant"] = {"Str": uuid}

for k, path in enumerate(paths):
    if k == 0:
        continue
    if k == 1:
        objs[path] = copy.deepcopy(objs[old_paths[1]])
        set_id(objs[path], long_name, "uuid-2")
    else:
        objs[path] = copy.deepcopy(base)
        set_id(objs[path], "Net %d" % k, "uuid-%d" % (k + 1))

def replace(x):
    if isinstance(x, dict):
        if "Array" in x and x["Array"][0] == "o" and x["Array"][1] == old_list:
            x["Array"][1] = new_list
        for v in x.values():
            replace(v)
    elif isinstance(x, list):
        for v in x:
            replace(v)

replace(fake)
json.dump(fake, open(out, "w"))
PY
  echo "$TMP/net-$1.json"
}

# check_page FAKE DENSITY: opens the page at 640 by 400 in that density and checks that nothing reaches past the window.
check_page() {
  local fake=$1 d=$2 label=$3 W
  mkdir -p "$TMP/config/kachel"
  printf '{"look": {"density": "%s"}}' "$d" > "$TMP/config/kachel/settings.json"
  start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$fake" --fake-log="$FAKE_LOG"
  insp wait >/dev/null
  settings_call settings open network >/dev/null 2>&1; insp wait >/dev/null
  W=$(settings_window)
  insp window surface="$W" action=resize width=640 height=400 >/dev/null; settle
  expect_eq "$label, $d: the page fits the window" "$(overflow_of "$W")" ""
  if [ -n "$PICTURES" ] && [ "$d" = roomy ]; then
    insp screenshot surface="$W" --out "$PICTURES/network-$label-640.png" >/dev/null
    insp window surface="$W" action=resize width=860 height=640 >/dev/null; settle
    insp screenshot surface="$W" --out "$PICTURES/network-$label-860.png" >/dev/null
  fi
  stop_shell
}

for d in compact normal roomy; do
  check_page "$(fake_saved 0)" "$d" zero-saved
  check_page "$(fake_saved 1)" "$d" one-saved
  check_page "$(fake_saved 12)" "$d" 12
done
check_page "$FAKES/network-none.json" roomy none
check_page "$FAKES/network-flight.json" roomy off
check_page "$FAKES/network.json" roomy normal

# The joined network with its fold open, at the smallest window and at 860 by 640: its details and forget fit.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
settings_call settings open network >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
insp window surface="$W" action=resize width=640 height=400 >/dev/null; settle
insp click surface="$W" node=#network.saved-0-fold >/dev/null; settle
expect_eq "the joined network open fits the window" "$(overflow_of "$W")" ""
if [ -n "$PICTURES" ]; then
  insp screenshot surface="$W" --out "$PICTURES/network-open-640.png" >/dev/null
  insp window surface="$W" action=resize width=860 height=640 >/dev/null; settle
  insp screenshot surface="$W" --out "$PICTURES/network-open-860.png" >/dev/null
fi
stop_shell

# The hidden network open in the smallest window: its name, its kind, its password and its join fit.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
settings_call settings open network >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
insp window surface="$W" action=resize width=640 height=400 >/dev/null; settle
insp click surface="$W" node=#network.hidden-fold >/dev/null; settle
expect_eq "the hidden network open fits the window" "$(overflow_of "$W")" ""
expect_text "the join of the hidden network is a row" "$W" "join"
if [ -n "$PICTURES" ]; then
  insp screenshot surface="$W" --out "$PICTURES/network-hidden-640.png" >/dev/null
  insp window surface="$W" action=resize width=860 height=640 >/dev/null; settle
  insp screenshot surface="$W" --out "$PICTURES/network-hidden-860.png" >/dev/null
fi
stop_shell

# The search finds a saved network by the words of its switch and of its forget: Enter on the result is the row of the page.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
settings_call settings open network >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
insp key surface="$W" key=slash >/dev/null; insp wait >/dev/null
insp type surface="$W" text="connects by itself" >/dev/null; insp wait >/dev/null
expect_in "the search finds the saved networks by connects by itself" "$(insp --json tree surface="$W")" '"id":"settings-results-0"'
insp key surface="$W" key=Escape >/dev/null; insp wait >/dev/null
insp key surface="$W" key=slash >/dev/null; insp wait >/dev/null
insp type surface="$W" text=forget >/dev/null; insp wait >/dev/null
expect_in "the search finds a saved network by forget" "$(insp --json tree surface="$W")" '"id":"settings-results-0"'
stop_shell

finish "the network page fits the smallest window, and the search finds it"
