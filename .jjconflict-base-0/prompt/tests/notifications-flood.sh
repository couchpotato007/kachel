#!/usr/bin/env bash
# A flood of notifications: 200 from one program in a second, then one from another program. The shell stays quick and
# answers, the stack shows at most four, and the other program's notification is among them: one program cannot push the
# others out of the stack.
source "$(dirname "$0")/lib.sh"

# The fake's events: 200 notifications of `spam`, 5 ms apart, and one of `mail` at one second.
FLOOD="$TMP/flood.json"
{
  printf '{"services": {}, "events": [\n'
  for i in $(seq 1 200); do
    printf '{"after_ms": %d, "call": {"service": "org.freedesktop.Notifications", "path": "/org/freedesktop/Notifications", "interface": "org.freedesktop.Notifications", "method": "Notify", "sender": ":1.100", "args": [{"Str": "spam"}, {"UInt32": 0}, {"Str": ""}, {"Str": "spam %d"}, {"Str": "flood"}, {"Array": ["s", []]}, {"Dict": ["s", "v", []]}, {"Int32": -1}]}},\n' $((i * 5)) "$i"
  done
  printf '{"after_ms": 1000, "call": {"service": "org.freedesktop.Notifications", "path": "/org/freedesktop/Notifications", "interface": "org.freedesktop.Notifications", "method": "Notify", "sender": ":1.100", "args": [{"Str": "mail"}, {"UInt32": 0}, {"Str": ""}, {"Str": "Ann Lee"}, {"Str": "Mail came"}, {"Array": ["s", []]}, {"Dict": ["s", "v", []]}, {"Int32": -1}]}}\n'
  printf ']}\n'
} >"$FLOOD"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FLOOD"
insp clock.advance by=1100 >/dev/null
insp wait >/dev/null

T=$(surface_of toasts)
expect_text "the notification of the other program is on the stack" "$T" "Mail came"
expect_text "the newest of the flood is on the stack" "$T" "flood"
expect_node "the stack has the newest of the flood" "$T" toast-201
expect_no_node "an old one of the flood is not on the stack" "$T" toast-100
expect_text "the rest are counted" "$T" "+96 more"
expect_eq "the stack shows four toasts" "$(insp tree surface="$T" | grep -c ' Toast \[')" "4"
insp pointer surface=bar-DP-1 x=5 y=5 action=move >/dev/null
expect_text "the bar answers while the stack is there, and counts the history's hundred" bar-DP-1 "• 100"

insp click surface=bar-DP-1 node=#notifications-pill >/dev/null
insp wait >/dev/null
P=$(surface_of notifications-list)
expect_node "the panel lists eight rows of the flood" "$P" notifications-list-7
expect_no_node "and no more: the rest scroll" "$P" notifications-list-8
finish "a flood of notifications"
