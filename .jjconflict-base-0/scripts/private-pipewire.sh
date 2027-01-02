#!/usr/bin/env bash
# Starts a private session bus, PipeWire and WirePlumber in the directory DIR, with three virtual devices (ADR 0113, #287).
# No compositor is needed: the Rust tests of kachel/audio run against it.
#   scripts/private-pipewire.sh DIR            stays in the foreground until SIGTERM or SIGINT, or until one of the three servers ends
#   scripts/private-pipewire.sh DIR -- CMD...  runs CMD in the setup and ends the setup with it (CMD's exit code)
# DIR must be new or empty. It gets run/ (XDG_RUNTIME_DIR), home/ (HOME and the XDG_ directories), the logs (dbus.log,
# pipewire.log, wireplumber.log) and `env`: the `export` lines of the setup, written last, so that the file's existence
# means "ready". The setup unsets PIPEWIRE_REMOTE and PIPEWIRE_RUNTIME_DIR of its caller, and nothing reaches the session bus
# of the caller. Every child runs under PR_SET_PDEATHSIG KILL. Needs the devshell (dbus-daemon, pipewire, wireplumber, wpctl, setpriv).
set -uo pipefail

usage() { echo "usage: private-pipewire.sh DIR [-- COMMAND...]" >&2; exit 2; }
[ $# -ge 1 ] || usage
dir=$1; shift
command=()
if [ $# -gt 0 ]; then
  [ "$1" = "--" ] || usage
  shift
  [ $# -ge 1 ] || usage
  command=("$@")
fi

unset WAYLAND_DISPLAY DISPLAY NIRI_SOCKET DBUS_SESSION_BUS_ADDRESS PIPEWIRE_REMOTE PIPEWIRE_RUNTIME_DIR

mkdir -p "$dir" || exit 1
if [ -n "$(ls -A "$dir")" ]; then echo "private-pipewire: $dir is not empty" >&2; exit 2; fi
dir=$(cd "$dir" && pwd)
# A unix socket path has at most 107 bytes; the PipeWire socket is run/pipewire-0 and the bus is run/bus.
if [ ${#dir} -gt 80 ]; then echo "private-pipewire: $dir is too long for the sockets (at most 80 bytes, got ${#dir})" >&2; exit 2; fi

run="$dir/run"; home="$dir/home"
mkdir -p "$run" "$home/config" "$home/cache" "$home/data" "$home/state"
chmod 700 "$run"
export HOME="$home" XDG_CONFIG_HOME="$home/config" XDG_CACHE_HOME="$home/cache" XDG_DATA_HOME="$home/data" XDG_STATE_HOME="$home/state"
export XDG_RUNTIME_DIR="$run"
# shellcheck source=audio-servers.sh
. "$(dirname "${BASH_SOURCE[0]}")/audio-servers.sh"

BUS_PID=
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

# WirePlumber and PipeWire first, then the bus.
cleanup() {
  stop "$CMD_PID"; CMD_PID=
  stop "${AUDIO_WP_PID:-}"; AUDIO_WP_PID=
  stop "${AUDIO_PW_PID:-}"; AUDIO_PW_PID=
  stop "$BUS_PID"; BUS_PID=
}
trap 'cleanup; exit 0' TERM INT

fail() {
  echo "private-pipewire: $*" >&2
  cleanup
  exit 1
}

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

env -u DBUS_SESSION_BUS_ADDRESS DBUS_SYSTEM_BUS_ADDRESS="unix:path=$run/system-bus-nothing-listens" \
  setpriv --pdeathsig KILL dbus-daemon --nofork --config-file="$dir/bus.conf" >"$dir/dbus.log" 2>&1 &
BUS_PID=$!
for ((i = 0; i < 100; i++)); do [ -S "$run/bus" ] && break; kill -0 "$BUS_PID" 2>/dev/null || fail "the bus ended before it was ready (log: $dir/dbus.log)"; sleep 0.2; done
[ -S "$run/bus" ] || fail "the bus is not ready within 20 s (log: $dir/dbus.log)"
export DBUS_SESSION_BUS_ADDRESS="unix:path=$run/bus"

audio_start "$dir" "$run" || fail "audio is not ready"

cat > "$dir/env.tmp" <<ENV
export HOME='$home'
export XDG_CONFIG_HOME='$home/config'
export XDG_CACHE_HOME='$home/cache'
export XDG_DATA_HOME='$home/data'
export XDG_STATE_HOME='$home/state'
export XDG_RUNTIME_DIR='$run'
export DBUS_SESSION_BUS_ADDRESS='unix:path=$run/bus'
ENV
mv "$dir/env.tmp" "$dir/env"

if [ ${#command[@]} -gt 0 ]; then
  (
    set -a
    . "$dir/env"
    set +a
    exec setpriv --pdeathsig KILL "${command[@]}"
  ) &
  CMD_PID=$!
  wait "$CMD_PID"
  rc=$?
  CMD_PID=
  cleanup
  exit $rc
fi

# In the foreground: the three servers are watched; one that ends ends the setup.
while :; do
  for pair in "pipewire:${AUDIO_PW_PID}" "wireplumber:${AUDIO_WP_PID}" "bus:$BUS_PID"; do
    if ! kill -0 "${pair#*:}" 2>/dev/null; then
      fail "${pair%%:*} ended"
    fi
  done
  sleep 0.5 &
  wait $!
done
