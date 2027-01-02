# Sourced by scripts/private-pipewire.sh and by scripts/nested-niri.sh --audio (ADR 0113, #287). Not run on its own.
# audio_start DIR RUN: starts PipeWire and WirePlumber under the caller's session bus, with the caller's XDG_CONFIG_HOME,
# with three virtual devices: `speakers` ("Speakers"), `headphones` ("Headphones") and `mic` ("Mic", a source). Logs go to
# DIR/pipewire.log and DIR/wireplumber.log. Sets AUDIO_PW_PID and AUDIO_WP_PID; returns 0 when `wpctl status` shows all three,
# otherwise it names the failure on stderr and returns 1. The caller ends the two processes (PipeWire first, then WirePlumber
# is ended by the caller's cleanup as well). PIPEWIRE_REMOTE and PIPEWIRE_RUNTIME_DIR of the caller are not passed on.
AUDIO_PW_PID=
AUDIO_WP_PID=

audio_start() {
  local dir=$1 run=$2 i conf
  unset PIPEWIRE_REMOTE PIPEWIRE_RUNTIME_DIR
  export XDG_RUNTIME_DIR="$run"
  conf="$XDG_CONFIG_HOME/pipewire/pipewire.conf.d"
  mkdir -p "$conf"
  cat > "$conf/kachel-virtual-devices.conf" <<CONF
context.objects = [
 { factory = adapter args = { factory.name = support.null-audio-sink node.name = speakers node.description = "Speakers" media.class = Audio/Sink audio.position = [ FL FR ] monitor.channel-volumes = true } }
 { factory = adapter args = { factory.name = support.null-audio-sink node.name = headphones node.description = "Headphones" media.class = Audio/Sink audio.position = [ FL FR ] monitor.channel-volumes = true } }
 { factory = adapter args = { factory.name = support.null-audio-sink node.name = mic node.description = "Mic" media.class = Audio/Source/Virtual audio.position = [ MONO ] } }
]
CONF
  # Without this WirePlumber takes the machine's own sound cards, Bluetooth and cameras: the tests would touch real devices,
  # and a listing would have more than the three.
  conf="$XDG_CONFIG_HOME/wireplumber/wireplumber.conf.d"
  mkdir -p "$conf"
  cat > "$conf/kachel-no-hardware.conf" <<CONF
wireplumber.profiles = {
  main = { hardware.audio = disabled, hardware.bluetooth = disabled, hardware.video-capture = disabled }
}
CONF
  setpriv --pdeathsig KILL pipewire >"$dir/pipewire.log" 2>&1 &
  AUDIO_PW_PID=$!
  echo "$AUDIO_PW_PID" > "$dir/pipewire.pid"
  # WirePlumber ends at once when the socket is not there yet.
  for ((i = 0; i < 100; i++)); do
    [ -S "$run/pipewire-0" ] && break
    kill -0 "$AUDIO_PW_PID" 2>/dev/null || { echo "audio: pipewire ended before it was ready (log: $dir/pipewire.log)" >&2; return 1; }
    sleep 0.1
  done
  setpriv --pdeathsig KILL wireplumber >"$dir/wireplumber.log" 2>&1 &
  AUDIO_WP_PID=$!
  for ((i = 0; i < 100; i++)); do
    if wpctl status 2>/dev/null | grep -q Speakers && wpctl status 2>/dev/null | grep -q Headphones \
      && wpctl status 2>/dev/null | grep -q Mic; then
      audio_settle
      return $?
    fi
    kill -0 "$AUDIO_PW_PID" 2>/dev/null || { echo "audio: pipewire ended before it was ready (log: $dir/pipewire.log)" >&2; return 1; }
    kill -0 "$AUDIO_WP_PID" 2>/dev/null || { echo "audio: wireplumber ended before it was ready (log: $dir/wireplumber.log)" >&2; return 1; }
    sleep 0.2
  done
  echo "audio: the three virtual devices are not ready within 20 s (log: $dir/wireplumber.log)" >&2
  return 1
}

# audio_settle: waits until WirePlumber has set up the new devices. It gives a device its volume (1.0) a moment after `wpctl
# status` lists it, which would overwrite a volume that a test sets in between (#294). Settled is: a default sink and a default
# source are chosen, and the ports, formats and volumes of the devices stay the same for five readings in a row, 0.2 s apart.
audio_settle() {
  local i last= now same=0
  for ((i = 0; i < 100; i++)); do
    now=$(pw-dump 2>/dev/null | grep -A2 -E '"(node.name|n-input-ports|n-output-ports|volume|mute|channelVolumes|PortConfig|Format)"' | cksum)
    if [ "$now" = "$last" ] && wpctl inspect @DEFAULT_AUDIO_SINK@ >/dev/null 2>&1 \
      && wpctl inspect @DEFAULT_AUDIO_SOURCE@ >/dev/null 2>&1; then
      same=$((same + 1))
      [ "$same" -ge 5 ] && return 0
    else
      same=0
    fi
    last=$now
    sleep 0.2
  done
  echo "audio: the virtual devices did not settle within 100 readings (log: $dir/wireplumber.log)" >&2
  return 1
}
