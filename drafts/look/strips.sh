#!/usr/bin/env bash
# strips.sh DRAFT [OUT]: film strips of a draft (lazy, glow or soft) in OUT, headless with a fake clock and a fake niri.
# KACHEL names the binary. Run it in the devshell, which has the software GPU driver.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
draft=$1; out=${2:-$here/strips/$draft}; kachel=${KACHEL:-$here/../../result/bin/kachel}
export VK_ICD_FILENAMES=${VK_ICD_FILENAMES:-${KACHEL_LAVAPIPE_ICD:?run it in the devshell}}
mkdir -p "$out"; work=$(mktemp -d); sock=$work/s
"$kachel" run --headless --no-reload --inspect-socket "$sock" --fake time="$here/fakes/time.json" --fake niri="$here/fakes/niri.json" \
  "$here/$draft.kl" >"$out/log.txt" 2>&1 & pid=$!
trap 'kill $pid 2>/dev/null; rm -rf "$work"' EXIT
for _ in $(seq 100); do [ -S "$sock" ] && break; sleep 0.1; done
i() { "$kachel" inspect --socket "$sock" "$@"; }
strip() { local name=$1; shift; i record "$@" --out "$out/$name.png" >"$out/$name.txt"; }
i clock.advance settle=true >/dev/null
strip 1-open do=click surface=bar-DP-1 node=#net frames=10 for=640ms
strip 2-cursor do=key surface=panel-1 key=Down frames=6
strip 3-change do=click surface=bar-DP-1 node=#cal frames=10 for=640ms
i screenshot surface=panel-1 --out "$out/panel-cal.png" >/dev/null
strip 4-close do=click surface=bar-DP-1 node=#cal frames=6
strip 5-launcher do=click surface=bar-DP-1 node=#prompt frames=8 for=640ms
strip 6-type do=type surface=panel-2 text=fi frames=6
strip 7-choose do=key surface=panel-2 key=Down frames=6
i key surface=panel-2 key=Escape >/dev/null; i clock.advance settle=true >/dev/null
strip 8-toast do=click surface=bar-DP-1 node=#bell frames=8 for=640ms
