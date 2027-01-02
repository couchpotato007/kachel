#!/usr/bin/env bash
# The launcher Wi-Fi command uses NetworkManager when present and reports a useful result when it is absent.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/fs"
cat >"$TMP/dbus.json" <<'JSON'
{"services":{"org.freedesktop.NetworkManager":{"bus":"system","objects":{
  "/org/freedesktop/NetworkManager":{
    "org.freedesktop.NetworkManager":{"properties":{
      "WirelessEnabled":{"Bool":true},
      "Devices":{"Array":["o",[{"Path":"/org/freedesktop/NetworkManager/Devices/1"}]]},
      "ActiveConnections":{"Array":["o",[]]},
      "PrimaryConnection":{"Path":"/"},
      "PrimaryConnectionType":{"Str":""}}},
    "org.freedesktop.DBus.Properties":{"methods":{"Set":{"answer":[]}}}},
  "/org/freedesktop/NetworkManager/Devices/1":{
    "org.freedesktop.NetworkManager.Device":{"properties":{"DeviceType":{"UInt32":2},"State":{"UInt32":30},"ActiveConnection":{"Path":"/"}}},
    "org.freedesktop.NetworkManager.Device.Wireless":{"properties":{"AccessPoints":{"Array":["o",[]]},"ActiveAccessPoint":{"Path":"/"}}}}
}}}}
JSON

field_surface() { insp --json find id=launcher-field | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }
open_wifi_command() {
  kachel call --socket "$SOCK" launcher toggle >/dev/null 2>&1
  insp wait >/dev/null
  local l
  l=$(field_surface)
  insp type surface="$l" text='wifi off' >/dev/null
  insp wait >/dev/null
  expect_node "the Wi-Fi command is searchable" "$l" "launcher-list-0"
  expect_in "the Wi-Fi result is labelled as a command" "$(insp --json find surface="$l" id=launcher-list-0-sign)" '"text":">"'
  insp key surface="$l" key=Return >/dev/null
  insp wait >/dev/null
}

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake fs="$TMP/fs" --fake dbus="$TMP/dbus.json"
open_wifi_command
expect_in "Enter switches the NetworkManager Wi-Fi radio off" "$(fake_log dbus)" '"Bool":false'
stop_shell

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake fs="$TMP/fs" --fake dbus="$FAKES/no-services.json"
open_wifi_command
l=$(field_surface)
expect_node "a refused Wi-Fi action leaves the launcher open" "$l" "launcher-field"
expect_node "a missing network service is explained in the launcher" "$l" "launcher-notice"

finish "the launcher Wi-Fi command"