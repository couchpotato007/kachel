#!/usr/bin/env bash
# Memory of the pictures of notifications (#268, ADR 0106): 100 notifications with 256 x 256 RGBA pictures that all differ,
# sent through a fake D-Bus, measured by VmRSS (kB) for both backends. Two programs: `keep` (every notification is kept in
# the history and not shown) and `show` (every notification is shown and drawn with its picture). Per run, the timeline
# from the start of the process: a baseline at 0.8 s (before the first call), the arrivals from 1.0 s to 2.0 s, the value
# at 2.5 s, `dismiss_all` at 3.0 s, and the value at 4.0 s.
# usage: scripts/notification-memory.sh KACHEL_BINARY
set -euo pipefail
bin=$1
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

python3 - "$work" <<'PY'
import base64, json, os, sys

work = sys.argv[1]
path = "/org/freedesktop/Notifications"
iface = "org.freedesktop.Notifications"

def hint_struct(data):
    # (iiibiiay): 256 x 256, rowstride 1024, alpha, 8 bits a sample, 4 channels, the bytes.
    return {"Struct": [{"Int32": 256}, {"Int32": 256}, {"Int32": 1024}, {"Bool": True},
                       {"Int32": 8}, {"Int32": 4}, {"Bytes": base64.b64encode(data).decode()}]}

events = []
for i in range(100):
    # os.urandom: every picture differs, so none shares a key with another.
    picture = hint_struct(os.urandom(256 * 256 * 4))
    call = {"service": "org.freedesktop.Notifications", "path": path, "interface": iface, "method": "Notify",
            "args": [{"Str": "mem"}, {"UInt32": 0}, {"Str": ""}, {"Str": f"picture {i}"}, {"Str": "body"},
                     {"Array": ["s", []]},
                     {"Dict": ["s", "v", [[{"Str": "image-data"}, {"Variant": picture}]]]},
                     {"Int32": -1}]}
    events.append({"after_ms": 1000 + 10 * i, "call": call})
with open(os.path.join(work, "dbus.json"), "w") as f:
    json.dump({"events": events}, f, separators=(",", ":"))

template = """import "kachel/notifications"
import "kachel/shell"
import "std/time"

component Pictures()
  Column { gap = 2px,
    for n in notifications.shown() key n.id do
      match n.picture
        Some(p) => Box { width = 256px, height = 40px, paint = [Image(p, {fit = Contain})] }
        None => Box { width = 256px, height = 40px, paint = [Fill(#334155ff)], Text { text = n.icon } }
      end,
    end,
  }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 4200px}, Pictures {})
  notifications.start({time = 60s, critical_time = 0ms, history = 100, rule = RULE})
  time.after(3000ms, fn() notifications.dismiss_all() end)
end
"""
keep = "fn(n, t) notifications.Keep end"
show = "fn(n, t) notifications.Show(t) end"
for mode, rule in (("keep", keep), ("show", show)):
    os.makedirs(os.path.join(work, mode), exist_ok=True)
    with open(os.path.join(work, mode, "main.kl"), "w") as f:
        f.write(template.replace("RULE", rule))
PY

rss() {
  awk '/VmRSS/ {print $2}' "/proc/$1/status"
}

for backend in interp jit; do
  for mode in keep show; do
    "$bin" run --headless --no-reload --backend="$backend" --fake dbus="$work/dbus.json" "$work/$mode/main.kl" \
      >/dev/null 2>&1 &
    pid=$!
    sleep 0.8
    before=$(rss "$pid")
    sleep 1.7
    held=$(rss "$pid")
    sleep 1.5
    after=$(rss "$pid")
    kill "$pid"
    wait "$pid" 2>/dev/null || true
    echo "$backend $mode before_kB=$before held_kB=$held after_dismiss_kB=$after"
  done
done
