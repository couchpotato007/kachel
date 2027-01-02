#!/usr/bin/env bash
# The pointer on a toast: it holds the time of the toast, and when the pointer leaves, the toast stays at least two seconds
# more before its time goes on with what was left. A pointer that comes back within those two seconds holds it again.
source "$(dirname "$0")/lib.sh"

HOVER="$TMP/hover.json"
{
  printf '{"services": {}, "events": [\n'
  printf '{"after_ms": 100, "call": {"service": "org.freedesktop.Notifications", "path": "/org/freedesktop/Notifications", "interface": "org.freedesktop.Notifications", "method": "Notify", "sender": ":1.100", "args": [{"Str": "mail"}, {"UInt32": 0}, {"Str": ""}, {"Str": "Ann Lee"}, {"Str": "first"}, {"Array": ["s", []]}, {"Dict": ["s", "v", []]}, {"Int32": -1}]}},\n'
  printf '{"after_ms": 8000, "call": {"service": "org.freedesktop.Notifications", "path": "/org/freedesktop/Notifications", "interface": "org.freedesktop.Notifications", "method": "Notify", "sender": ":1.100", "args": [{"Str": "mail"}, {"UInt32": 0}, {"Str": ""}, {"Str": "Ben"}, {"Str": "second"}, {"Array": ["s", []]}, {"Dict": ["s", "v", []]}, {"Int32": -1}]}}\n'
  printf ']}\n'
} >"$HOVER"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$HOVER"
insp clock.advance by=600 >/dev/null
insp wait >/dev/null

# The default time of a mail is five seconds; it arrived 500 ms ago, so it has 4.5 s left. The pointer holds it at once and
# leaves at the same moment: it stays two seconds, then the 4.5 s go on.
T=$(surface_of toasts)
c=$(centre_of "$T" toast-1)
insp pointer surface="$T" x=$(echo "$c" | cut -d' ' -f1) y=$(echo "$c" | cut -d' ' -f2) action=move >/dev/null
insp pointer surface="$T" x=$(echo "$c" | cut -d' ' -f1) y=$(echo "$c" | cut -d' ' -f2) action=leave >/dev/null
insp clock.advance by=5000 >/dev/null
insp wait >/dev/null
expect_node "after the pointer leaves the toast stays past the time it had left" "$T" toast-1
insp clock.advance by=2000 >/dev/null
insp wait >/dev/null
expect_no_node "and goes when its two seconds and its time are over" "$T" toast-1

# A pointer that comes back within the two seconds holds the toast again: the release that was due does not take it away.
insp clock.advance by=500 >/dev/null
insp wait >/dev/null
T=$(surface_of toasts)
c=$(centre_of "$T" toast-2)
insp pointer surface="$T" x=$(echo "$c" | cut -d' ' -f1) y=$(echo "$c" | cut -d' ' -f2) action=move >/dev/null
insp pointer surface="$T" x=$(echo "$c" | cut -d' ' -f1) y=$(echo "$c" | cut -d' ' -f2) action=leave >/dev/null
insp clock.advance by=1000 >/dev/null
insp pointer surface="$T" x=$(echo "$c" | cut -d' ' -f1) y=$(echo "$c" | cut -d' ' -f2) action=move >/dev/null
insp clock.advance by=7000 >/dev/null
insp wait >/dev/null
expect_node "a pointer that came back holds the toast past its time" "$T" toast-2

finish "the pointer on a toast"
