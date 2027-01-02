#!/usr/bin/env bash
# The Bluetooth page in its states: no adapter, the adapter off, no device, the devices of the fake, twelve devices with one name
# of 60 characters, and a device opened with `o`. At 640 by 400 in each density no node reaches past the window; the search
# finds a device by its words (forget), and Enter on the result goes to its row. The pictures of the page are written to
# PICTURES (when it is set).
source "$(dirname "$0")/lib.sh"

PICTURES="${PICTURES:-}"

# A fake of Bluetooth for a state: none (no adapter), off (the adapter is powered off), nodev (no device), many (twelve devices).
# BlueZ's list of the objects is the answer of the fake's ObjectManager, so each change is made in the answer and in the objects.
fake_for() {
  python3 - "$FAKES/bluetooth.json" "$1" "$TMP/bt-$1.json" <<'PY'
import copy, json, sys
fake = json.load(open(sys.argv[1]))
state, out = sys.argv[2], sys.argv[3]
objects = fake["services"]["org.bluez"]["objects"]
adapter = "/org/bluez/hci0"
pairs = objects["/"]["org.freedesktop.DBus.ObjectManager"]["methods"]["GetManagedObjects"]["answer"][0]["Dict"][2]
def path_of(pair):
    return pair[0]["Path"]
if state == "none":
    pairs[:] = [p for p in pairs if path_of(p) != adapter]
    del objects[adapter]
if state == "off":
    objects[adapter]["org.bluez.Adapter1"]["properties"]["Powered"] = {"Bool": False}
if state == "nodev":
    pairs[:] = [p for p in pairs if "/dev_" not in path_of(p)]
    for path in [p for p in objects if "/dev_" in p]:
        del objects[path]
if state == "many":
    template_pair = [p for p in pairs if path_of(p) == adapter + "/dev_EE"][0]
    for i in range(12):
        name = "Device number %02d with a name of sixty characters to cut abcdefghi" % i if i == 0 else "Device %02d" % i
        path = adapter + "/dev_F%d" % i
        dev = copy.deepcopy(objects[adapter + "/dev_EE"])
        dev["org.bluez.Device1"]["properties"]["Alias"] = {"Str": name}
        dev["org.bluez.Device1"]["properties"]["Address"] = {"Str": "00:11:22:33:44:%02X" % (i + 1)}
        objects[path] = dev
        pair = copy.deepcopy(template_pair)
        pair[0]["Path"] = path
        pairs.append(pair)
json.dump(fake, open(out, "w"))
PY
  echo "$TMP/bt-$1.json"
}

# check_page STATE DENSITY: opens the page at 640 by 400 in that density and checks that nothing reaches past the window.
check_page() {
  local state=$1 d=$2 W
  mkdir -p "$TMP/config/kachel"
  printf '{"look": {"density": "%s"}}' "$d" > "$TMP/config/kachel/settings.json"
  start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$(fake_for "$state")"
  insp wait >/dev/null
  settings_call settings open bluetooth >/dev/null 2>&1; insp wait >/dev/null
  W=$(settings_window)
  insp window surface="$W" action=resize width=640 height=400 >/dev/null; settle
  expect_eq "$state, $d: the page fits the window" "$(overflow_of "$W")" ""
  if [ -n "$PICTURES" ] && [ "$d" = roomy ]; then
    insp key surface="$W" key=Return >/dev/null; settle
    picture_of "$W" "$state"
  fi
  stop_shell
}

# picture_of SURFACE NAME: the page of the surface at 640 by 400 and at 860 by 640, as bluetooth-NAME, where many devices are 12.
picture_of() {
  local name=$2
  [ "$name" = many ] && name=12
  insp screenshot surface="$1" --out "$PICTURES/bluetooth-$name-640.png" >/dev/null
  insp window surface="$1" action=resize width=860 height=640 >/dev/null; settle
  insp screenshot surface="$1" --out "$PICTURES/bluetooth-$name-860.png" >/dev/null
  insp window surface="$1" action=resize width=640 height=400 >/dev/null; settle
}

for s in none off nodev; do
  for d in compact normal roomy; do
    check_page "$s" "$d"
  done
done
for d in compact normal roomy; do
  check_page many "$d"
done

# The states in words: no adapter says so and nothing else; off shows only the switch; no device says so.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$(fake_for none)"
insp wait >/dev/null
settings_call settings open bluetooth >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
expect_text "without an adapter the page says no adapter" "$W" "no adapter"
expect_no_text "without an adapter there is no visibility" "$W" "visible"
stop_shell

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$(fake_for off)"
insp wait >/dev/null
settings_call settings open bluetooth >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
expect_node "with the adapter off its switch is there" "$W" bluetooth.power-switch
expect_no_text "with the adapter off there is no visibility" "$W" "visible"
expect_no_text "with the adapter off no device is listed" "$W" "Keyboard"
stop_shell

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$(fake_for nodev)"
insp wait >/dev/null
settings_call settings open bluetooth >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
expect_text "with no device the page says so" "$W" "no devices"
stop_shell

# The pictures of the page as it is at its rest, and with a device opened.
if [ -n "$PICTURES" ]; then
  start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/bluetooth.json"
  insp wait >/dev/null
  settings_call settings open bluetooth >/dev/null 2>&1; insp wait >/dev/null
  W=$(settings_window)
  insp key surface="$W" key=Return >/dev/null; settle
  picture_of "$W" normal
  for i in 1 2 3 4; do insp key surface="$W" key=Down >/dev/null; settle; done
  insp key surface="$W" key=o >/dev/null; settle
  picture_of "$W" open
  stop_shell
fi

# A device opened with `o` shows trust, rename and forget; the search finds a device by its words, and Enter goes to its row.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/bluetooth.json"
insp wait >/dev/null
settings_call settings open bluetooth >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
insp key surface="$W" key=Return >/dev/null; settle
insp key surface="$W" key=slash >/dev/null; settle
insp type surface="$W" text=forget >/dev/null; settle
expect_text "the search finds the keyboard by its word forget" "$W" "Keyboard"
insp key surface="$W" key=Return >/dev/null; settle
expect_no_text "the rest of the device is closed until it is opened" "$W" "rename"
insp key surface="$W" key=o >/dev/null; settle
expect_text "o opens the rest of the device" "$W" "rename"
insp key surface="$W" key=t >/dev/null; insp wait >/dev/null
expect_in "t trusts the device on its row" "$(cat "$FAKE_LOG" 2>/dev/null)" '"Trusted"'
stop_shell

finish "the Bluetooth page in its states fits the window, and its search finds a device by its words"
