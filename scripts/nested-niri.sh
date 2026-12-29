#!/usr/bin/env bash
# Starts niri nested in a headless sway, with its own session bus, in the directory DIR (ADR 0032 amendment, #260).
#   scripts/nested-niri.sh DIR            stays in the foreground until SIGTERM or SIGINT, or until one of the three servers ends
#   scripts/nested-niri.sh --audio DIR    as above, plus PipeWire and WirePlumber with three virtual devices (ADR 0113, #287)
#   scripts/nested-niri.sh DIR -- CMD...  runs CMD in the setup and ends the setup with it (CMD's exit code)
# DIR must be new or empty. It gets run/ (XDG_RUNTIME_DIR), home/ (HOME and the XDG_ directories), the configs, the logs
# (sway.log, niri.log, dbus.log) and `env`: the `export` lines of the setup, written last, so that the file's existence
# means "ready". The setup never reads or passes on the display, socket and bus variables of its caller, and nothing reaches
# the session bus of the caller: the bus of the setup has no service directories, and DBUS_SYSTEM_BUS_ADDRESS points at a
# socket that nothing listens on. Every child runs under PR_SET_PDEATHSIG KILL, so that none outlives this script.
# NESTED_NIRI_CONFIG=FILE (optional) is appended to the niri configuration. Needs the devshell (sway, niri, dbus-daemon,
# setpriv, and KACHEL_LAVAPIPE_ICD and KACHEL_MESA_EGL).
set -uo pipefail

usage() { echo "usage: nested-niri.sh [--audio] DIR [-- COMMAND...]" >&2; exit 2; }
# --audio: PipeWire and WirePlumber with three virtual devices start after the bus, in run/ (ADR 0113, #287).
audio=
if [ "${1:-}" = "--audio" ]; then audio=1; shift; fi
[ $# -ge 1 ] || usage
dir=$1; shift
command=()
if [ $# -gt 0 ]; then
  [ "$1" = "--" ] || usage
  shift
  [ $# -ge 1 ] || usage
  command=("$@")
fi

# The variables of the caller that name a display or a bus are never passed on.
unset WAYLAND_DISPLAY DISPLAY NIRI_SOCKET SWAYSOCK DBUS_SESSION_BUS_ADDRESS PIPEWIRE_REMOTE PIPEWIRE_RUNTIME_DIR

mkdir -p "$dir" || exit 1
if [ -n "$(ls -A "$dir")" ]; then echo "nested-niri: $dir is not empty" >&2; exit 2; fi
dir=$(cd "$dir" && pwd)
# A unix socket path has at most 107 bytes. The longest one is DIR/run/niri.wayland-10.4194304.sock (33 bytes after DIR:
# "/run/" and a name of 28 bytes, with a two-digit display and a seven-digit pid), so DIR may be 70 bytes: 103 bytes at most.
if [ ${#dir} -gt 70 ]; then echo "nested-niri: $dir is too long for the sockets (at most 70 bytes, got ${#dir})" >&2; exit 2; fi
: "${KACHEL_LAVAPIPE_ICD:?nested-niri: KACHEL_LAVAPIPE_ICD is not set: run it in the devshell}"
: "${KACHEL_MESA_EGL:?nested-niri: KACHEL_MESA_EGL is not set: run it in the devshell}"

run="$dir/run"; home="$dir/home"
mkdir -p "$run" "$home/config" "$home/cache" "$home/data" "$home/state"
chmod 700 "$run"
export HOME="$home" XDG_CONFIG_HOME="$home/config" XDG_CACHE_HOME="$home/cache" XDG_DATA_HOME="$home/data" XDG_STATE_HOME="$home/state"
export XDG_RUNTIME_DIR="$run"
system_bus="$run/system-bus-nothing-listens"
# shellcheck source=audio-servers.sh
. "$(dirname "${BASH_SOURCE[0]}")/audio-servers.sh"

BUS_PID=; SWAY_PID=; NIRI_PID=
CURRENT_LOG=
CMD_PID=

# Ends a child: SIGTERM, up to five seconds for it to end, then SIGKILL.
stop() {
  local pid=$1 i
  [ -n "$pid" ] || return 0
  kill -TERM "$pid" 2>/dev/null || return 0
  for ((i = 0; i < 50; i++)); do kill -0 "$pid" 2>/dev/null || break; sleep 0.1; done
  kill -KILL "$pid" 2>/dev/null
  wait "$pid" 2>/dev/null
}

# Niri, sway, then the bus.
cleanup() {
  stop "$CMD_PID"; CMD_PID=
  stop "$NIRI_PID"; NIRI_PID=
  stop "$SWAY_PID"; SWAY_PID=
  stop "${AUDIO_WP_PID:-}"; AUDIO_WP_PID=
  stop "${AUDIO_PW_PID:-}"; AUDIO_PW_PID=
  stop "$BUS_PID"; BUS_PID=
}
trap 'cleanup; exit 0' TERM INT

# Gives up: names the log, prints its tail to stderr, ends the setup and exits 1.
fail() {
  echo "nested-niri: $* (log: $CURRENT_LOG)" >&2
  tail -n 20 "$CURRENT_LOG" >&2 2>/dev/null
  cleanup
  exit 1
}

# wait_until WHAT PID COMMAND...: polls COMMAND every 0.2 s for 20 s; fails when the server PID has ended.
wait_until() {
  local what=$1 pid=$2 i
  shift 2
  for ((i = 0; i < 100; i++)); do
    "$@" 2>/dev/null && return 0
    kill -0 "$pid" 2>/dev/null || fail "$what ended before it was ready"
    sleep 0.2
  done
  fail "$what is not ready within 20 s"
}

# The names in run/ that start with PREFIX (a socket or a display), without the lock files.
names() { local f; for f in "$run"/$1; do [ -e "$f" ] && basename "$f"; done | grep -v '\.lock$' || true; }

# The bus: its own configuration, the default policy of a session bus, and no service directories.
cat > "$dir/bus.conf" <<XML
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-BUS Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:path=$run/bus</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
XML

# Sway: one headless output of 1280 by 800 with a flat colour; the niri window fills it, without borders.
cat > "$dir/sway.conf" <<CONF
output HEADLESS-1 mode 1280x800 pos 0 0
output HEADLESS-1 bg #336699 solid_color
default_border none
default_floating_border none
for_window [title=".*"] fullscreen enable
CONF

# Niri: one output (the sway output), no animations, no hotkey overlay, no Xwayland.
cat > "$dir/niri.kdl" <<KDL
animations {
    off
}
hotkey-overlay {
    skip-at-startup
}
xwayland-satellite {
    off
}
KDL
if [ -n "${NESTED_NIRI_CONFIG:-}" ]; then cat "$NESTED_NIRI_CONFIG" >> "$dir/niri.kdl"; fi
# niri falls back to its defaults on a configuration it cannot read, so the file is checked first.
CURRENT_LOG="$dir/niri.log"
niri validate --config "$dir/niri.kdl" >"$dir/niri.log" 2>&1 || fail "the niri configuration is not valid"

CURRENT_LOG="$dir/dbus.log"
env -u DBUS_SESSION_BUS_ADDRESS DBUS_SYSTEM_BUS_ADDRESS="unix:path=$system_bus" \
  setpriv --pdeathsig KILL dbus-daemon --nofork --config-file="$dir/bus.conf" >"$dir/dbus.log" 2>&1 &
BUS_PID=$!
wait_until "the bus" "$BUS_PID" test -S "$run/bus"
export DBUS_SESSION_BUS_ADDRESS="unix:path=$run/bus"

if [ -n "$audio" ]; then
  CURRENT_LOG="$dir/pipewire.log"
  audio_start "$dir" "$run" || fail "audio is not ready"
fi

CURRENT_LOG="$dir/sway.log"
WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1 LIBSEAT_BACKEND=noop \
  setpriv --pdeathsig KILL sway -c "$dir/sway.conf" >"$dir/sway.log" 2>&1 &
SWAY_PID=$!
wait_until "sway" "$SWAY_PID" bash -c "[ -n \"\$(ls '$run' | grep '^sway-ipc\.' | grep '\.sock\$')\" ]"
sway_display=$(names 'wayland-*' | head -n 1)
[ -n "$sway_display" ] || fail "sway has no display"
export SWAYSOCK="$run/$(names 'sway-ipc.*.sock' | head -n 1)"
wait_until "sway's output" "$SWAY_PID" bash -c "swaymsg -s '$SWAYSOCK' -t get_outputs 2>/dev/null | grep -q HEADLESS-1"
unset SWAYSOCK

# Niri runs in the sway display as a client, with software EGL (for niri alone; not set for the other programs).
CURRENT_LOG="$dir/niri.log"
WAYLAND_DISPLAY="$sway_display" __EGL_VENDOR_LIBRARY_DIRS="$KACHEL_MESA_EGL" LIBGL_ALWAYS_SOFTWARE=1 \
  setpriv --pdeathsig KILL niri --config "$dir/niri.kdl" >"$dir/niri.log" 2>&1 &
NIRI_PID=$!
wait_until "niri" "$NIRI_PID" bash -c "[ -n \"\$(ls '$run' | grep '^niri\..*\.sock\$')\" ]"
niri_socket="$run/$(names 'niri.*.sock' | head -n 1)"
niri_display=$(names 'wayland-*' | grep -vx "$sway_display" | head -n 1)
[ -n "$niri_display" ] || fail "niri has no display"
wait_until "niri's outputs" "$NIRI_PID" bash -c "NIRI_SOCKET='$niri_socket' niri msg outputs 2>/dev/null | grep -q ':'"

# Ready: the environment of the setup, written last and atomically.
cat > "$dir/env.tmp" <<ENV
export HOME='$home'
export XDG_CONFIG_HOME='$home/config'
export XDG_CACHE_HOME='$home/cache'
export XDG_DATA_HOME='$home/data'
export XDG_STATE_HOME='$home/state'
export XDG_RUNTIME_DIR='$run'
export WAYLAND_DISPLAY='$niri_display'
export NIRI_SOCKET='$niri_socket'
export DBUS_SESSION_BUS_ADDRESS='unix:path=$run/bus'
export DBUS_SYSTEM_BUS_ADDRESS='unix:path=$system_bus'
export VK_ICD_FILENAMES='$KACHEL_LAVAPIPE_ICD'
ENV
mv "$dir/env.tmp" "$dir/env"

if [ ${#command[@]} -gt 0 ]; then
  # The command runs in the background, so that the trap runs when a signal comes while it runs (bash runs a trap only after a
  # foreground child ends). Under setpriv it ends with this script even when the script is killed with SIGKILL.
  (
    set -a
    . "$dir/env"
    set +a
    unset DISPLAY SWAYSOCK
    exec setpriv --pdeathsig KILL "${command[@]}"
  ) &
  CMD_PID=$!
  wait "$CMD_PID"
  rc=$?
  CMD_PID=
  cleanup
  exit $rc
fi

# In the foreground: the servers are watched; one that ends ends the setup.
while :; do
  for pair in "niri:$NIRI_PID" "sway:$SWAY_PID" "bus:$BUS_PID" ${audio:+"pipewire:$AUDIO_PW_PID" "wireplumber:$AUDIO_WP_PID"}; do
    if ! kill -0 "${pair#*:}" 2>/dev/null; then
      CURRENT_LOG="$dir/${pair%%:*}.log"
      fail "${pair%%:*} ended"
    fi
  done
  sleep 0.5 &
  wait $!
done
