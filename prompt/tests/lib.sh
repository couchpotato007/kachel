#!/usr/bin/env bash
# Helpers for the headless tests. A test sources this file, starts the shell or the gallery with fakes,
# asks its inspector what a user would see, asks the fake niri what was requested, and then ends with `finish`.
#
#   source "$(dirname "$0")/lib.sh"
#   start_shell "$ROOT" --fake niri="$FAKES/niri-two.json"
#   expect_in "the clock shows the start time" "$(insp find surface=bar-DP-1 id=clock)" 'text="14:32"'
#   finish "name of the test"
#
# A test prints one line, `PASS name` or `FAIL name`; details of a failed check follow it, indented.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
FAKES="$ROOT/fakes"
# A test never sees the session it is started from: without a fake of niri the shell would talk to the real one, and a run
# with a fake clock would wait for it for ever.
unset NIRI_SOCKET WAYLAND_DISPLAY
export KACHEL_FONT_DIRS="${KACHEL_FONT_DIRS:-$ROOT/fonts}"
TMP="$(mktemp -d "${TMPDIR:-/tmp}/prompt-test.XXXXXX")"
CHECKS=0
FAILED=()
PID=""
SOCK="$TMP/shell.sock"
LOG="$TMP/run.log"
FAKE_LOG="$TMP/fake.jsonl"

# insp ARGS...: one inspector request to the shell of this test.
insp() { kachel inspect --socket "$SOCK" "$@"; }

# start_shell PROGRAM [--fake NAME=FILE ...]: runs the program headless, with its inspector and the fake log,
# and waits until the inspector answers. The run goes on until stop_shell or the end of the test.
start_shell() {
  local program="$1"; shift
  # The settings of the shell live in the configuration directory: a test keeps its own, never the one of the user.
  export XDG_CONFIG_HOME="$TMP/config"
  mkdir -p "$XDG_CONFIG_HOME/kachel"
  # --fake-log needs a fake of niri, of the files, or of D-Bus; a run with the clock alone has none.
  local log_arg=""
  case "$*" in *niri=*|*fs=*|*dbus=*|*brightness=*|*http=*) log_arg="--fake-log=$FAKE_LOG" ;; esac
  kachel run --headless --inspect-socket "$SOCK" $log_arg "$@" "$program" >"$LOG" 2>&1 &
  PID=$!
  local i
  for i in $(seq 1 200); do
    if [ -S "$SOCK" ] && insp tree >/dev/null 2>&1; then return 0; fi
    if ! kill -0 "$PID" 2>/dev/null; then break; fi
    sleep 0.05
  done
  FAILED+=("the shell did not start: $(head -c 400 "$LOG")")
  finish_now
}

# stop_shell: ends the run. The fake log is written as the requests come, so it can be read while the run goes on.
stop_shell() {
  if [ -n "$PID" ]; then
    kill -TERM "$PID" 2>/dev/null
    wait "$PID" 2>/dev/null
    PID=""
  fi
}

# expect_in DESCRIPTION TEXT PATTERN: TEXT has PATTERN (a fixed string).
expect_in() {
  CHECKS=$((CHECKS + 1))
  if ! printf '%s' "$2" | grep -qF -- "$3"; then
    FAILED+=("$1: expected \"$3\" in: $(printf '%s' "$2" | head -c 600)")
  fi
}

# expect_not_in DESCRIPTION TEXT PATTERN: TEXT does not have PATTERN.
expect_not_in() {
  CHECKS=$((CHECKS + 1))
  if printf '%s' "$2" | grep -qF -- "$3"; then
    FAILED+=("$1: did not expect \"$3\" in: $(printf '%s' "$2" | head -c 600)")
  fi
}

# expect_eq DESCRIPTION GOT WANT
expect_eq() {
  CHECKS=$((CHECKS + 1))
  if [ "$2" != "$3" ]; then
    FAILED+=("$1: got \"$2\", wanted \"$3\"")
  fi
}

# expect_status DESCRIPTION STATUS WANT
expect_status() {
  expect_eq "$1 (exit status)" "$2" "$3"
}

# expect_node DESCRIPTION SURFACE ID: the surface has a node with this id.
expect_node() {
  CHECKS=$((CHECKS + 1))
  if ! insp --json find surface="$2" id="$3" | grep -qF '"matches":[{'; then
    FAILED+=("$1: no node #$3 on $2")
  fi
}

# expect_no_node DESCRIPTION SURFACE ID: the surface has no node with this id.
expect_no_node() {
  CHECKS=$((CHECKS + 1))
  if insp --json find surface="$2" id="$3" | grep -qF '"matches":[{'; then
    FAILED+=("$1: node #$3 is on $2, and should not be")
  fi
}

# expect_text DESCRIPTION SURFACE TEXT: a text node of the surface shows exactly TEXT.
expect_text() {
  CHECKS=$((CHECKS + 1))
  if ! insp find surface="$2" type=Text | grep -qF "text=\"$3\""; then
    FAILED+=("$1: no text \"$3\" on $2; the texts are: $(insp find surface="$2" type=Text | sed 's/.*text=/text=/' | tr '\n' ' ')")
  fi
}

# expect_no_text DESCRIPTION SURFACE TEXT: no text node of the surface shows exactly TEXT.
expect_no_text() {
  CHECKS=$((CHECKS + 1))
  if insp find surface="$2" type=Text | grep -qF "text=\"$3\""; then
    FAILED+=("$1: the text \"$3\" is on $2, and should not be")
  fi
}

# centre_of SURFACE ID: the centre of the node with this id, as "X Y" in the logical pixels of the surface.
centre_of() {
  local box
  box=$(insp --json tree surface="$1" | sed 's/{"type":/\n/g' | grep -F "\"id\":\"$2\"" | head -1 \
    | grep -o '"bounds":{[^}]*}' | head -1)
  echo "$box" | sed -E 's/.*"x":([0-9.]+),"y":([0-9.]+),"w":([0-9.]+),"h":([0-9.]+).*/\1 \2 \3 \4/' \
    | awk '{ printf "%d %d\n", $1 + $3 / 2, $2 + $4 / 2 }'
}

# fake_log SERVICE [MATCH]: the lines the fake of SERVICE recorded, as the inspector gives them.
fake_log() {
  if [ -n "${2:-}" ]; then insp fake.log service="$1" match="$2"; else insp fake.log service="$1"; fi
}


# node_chunk SURFACE ID: the part of the tree JSON that belongs to the node with this id. A node's id comes after its
# children in the JSON, so a node with children is found by its own props only when it is a leaf.
node_chunk() { insp --json tree surface="$1" | sed 's/{"type":/\n/g' | grep -F "\"id\":\"$2\"" | head -1; }


# painted_of SURFACE ID: "x y w h" of the box that a node paints, after a glide of `translate_x` or `translate_y`. The tree
# gives `painted` only where it differs from the layout; elsewhere the painted box is the bounds.
painted_of() {
  local p
  p=$(node_chunk "$1" "$2" | grep -o '"painted":{[^}]*}' | head -1 \
    | sed -E 's/.*"x":([-0-9.]+),"y":([-0-9.]+),"w":([-0-9.]+),"h":([-0-9.]+).*/\1 \2 \3 \4/')
  if [ -n "$p" ]; then echo "$p"; else bounds_of "$1" "$2"; fi
}

# node_path SURFACE ID: the path of the node with this id on the surface, as `find` gives it (empty when there is none).
node_path() {
  insp --json find surface="$1" id="$2" | grep -o '"path":"[^"]*"' | head -1 | sed 's/"path":"//; s/"$//'
}

# joined_texts SURFACE ID: the texts of the text nodes under the node with this id, in order and without a space between them.
# A text that is broken into words (the keys of `?`, the lines of a path) is one text again.
joined_texts() {
  local row
  row=$(node_path "$1" "$2")
  insp --json find surface="$1" type=Text | sed 's/{"surface":/\n/g' | grep -F "\"path\":\"$row/" \
    | grep -oE '"text":"([^"\\]|\\.)*"' | sed 's/^"text":"//; s/"$//; s/\\"/"/g' | tr -d '\n'
}

# bounds_of SURFACE ID: "x y w h" of the node with this id, in logical pixels, from the text tree and the node's path.
bounds_of() {
  local path
  path=$(node_path "$1" "$2")
  [ -n "$path" ] || return 0
  insp tree surface="$1" | awk -v want="$path" '
    { match($0, /^ */); d = RLENGTH / 2
      cnt[d]++; idx[d] = cnt[d] - 1
      for (k = d + 1; k <= 64; k++) cnt[k] = 0
      p = ""
      for (k = 1; k <= d; k++) p = (k == 1) ? idx[1] : p "/" idx[k]
      if (p == want) {
        i = index($0, "[")
        if (i > 0) { s = substr($0, i + 1); s = substr(s, 1, index(s, "]") - 1); gsub(/[,x]/, " ", s); print s }
        exit
      }
    }'
}

# expect_num DESCRIPTION GOT WANT: two numbers are equal to 0.01.
expect_num() {
  CHECKS=$((CHECKS + 1))
  if [ -z "$2" ] || ! awk -v a="$2" -v b="$3" 'BEGIN { d = a - b; exit !(d < 0.01 && d > -0.01) }'; then
    FAILED+=("$1: got "$2", wanted "$3"")
  fi
}

# finish NAME: prints the result of the test and ends it.
finish() {
  finish_now "$1"
}

finish_now() {
  stop_shell
  local name="${1:-$(basename "$0" .sh)}"
  # Two elements with one id on a surface are a fault of the shell: `find` and `click` would pick either.
  if grep -qF 'W0015' "$LOG" 2>/dev/null; then
    FAILED+=("duplicate element id: $(grep -F 'W0015' "$LOG" | head -3)")
  fi
  if [ "${#FAILED[@]}" -eq 0 ]; then
    echo "PASS $name ($CHECKS checks)"
    rm -rf "$TMP"
    exit 0
  fi
  echo "FAIL $name ($CHECKS checks, ${#FAILED[@]} failed)"
  local f
  for f in "${FAILED[@]}"; do echo "  $f"; done
  echo "  files: $TMP"
  exit 1
}

# stage_of OUTPUT: the name of the panel surface (the stage) of OUTPUT, as `panel-N`.
stage_of() {
  insp --json find id="stage-$1" | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'
}

# card_of OUTPUT: the surface of the short display (the card) of OUTPUT, as `panel-N`; empty when no card is shown there.
# The card is found by its id, `osd-OUTPUT`, and not by the first panel of the tree, which is the stage of a bar.
card_of() {
  insp --json find id="osd-$1" | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'
}

# cards_shown OUTPUT...: how many of the outputs show a card.
cards_shown() {
  local o n=0
  for o in "$@"; do
    if [ -n "$(card_of "$o")" ]; then n=$((n + 1)); fi
  done
  echo "$n"
}

# course_of JSON ID: the entry of the course of a `record` (`--json`) for the node with this id, on one line; empty when the
# node is not in the course.
course_of() { printf '%s' "$1" | sed 's/{"surface":/\n/g' | grep -F "\"id\":\"$2\"" | head -1; }

# values_of ENTRY PROP: the values of a prop of a course entry, in the order of the frames.
values_of() { printf '%s' "$1" | grep -oE "\"$2\":\[[^]]*\]" | head -1 | sed -E 's/^"[^"]*":\[//; s/\]$//'; }

# value_at VALUES INDEX: the value at the INDEX-th frame (from 0) of a list of values from values_of.
value_at() { printf '%s' "$1" | tr ',' '\n' | sed -n "$(( $2 + 1 ))p"; }

# frames_of SURFACE: the number of frames the surface has presented, as the tree reports them.
frames_of() {
  insp --json tree surface="$1" | grep -oE '"frames":[0-9]+' | head -1 | grep -oE '[0-9]+'
}

# settings_start: starts the shell with the fakes of the settings tests (its configuration directory is the test's own).
settings_start() {
  start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json"
}

# value_of PACKAGE NAME: the JSON value of one `state` or `derived` of a package; `state.get` itself answers all of them.
value_of() {
  insp --json state.get path="$1" | python3 -c '
import json, sys
answer = json.load(sys.stdin)
both = {**answer["derived"], **answer["state"]}
print(json.dumps(both[sys.argv[1]]))' "$2"
}

# settings_call ARGS...: `kachel call` with the socket of the test's shell.
settings_call() { kachel call --socket "$SOCK" "$@"; }

# settings_window: the surface of the open settings window, as `window-N` (a window that opens again is a new surface); empty
# when it is shut.
settings_window() {
  insp --json find id=settings-title | grep -oE '"surface":"window-[0-9]+"' | head -1 | grep -oE 'window-[0-9]+'
}

# surface_of ID: the surface (`panel-N`) of the first node with this id, as `find` gives it; empty when there is none.
surface_of() {
  insp --json find id="$1" | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'
}

# settle: lets the answers of the fakes and the handlers that wait for them come in, then waits for the shell to be idle.
settle() {
  insp wait >/dev/null
  sleep 0.1
  insp wait >/dev/null
}

# start_lock PROGRAM [--fake NAME=FILE ...]: runs the lock program headless with its inspector and the fake log, as
# start_shell does for a shell, and ends with stop_shell or the end of the test. The password of a fake lock is in its
# file and is searched for by the tests; no output holds it.
start_lock() {
  local program="$1"; shift
  # The settings of the shell live in the configuration directory: a test keeps its own, never the one of the user.
  export XDG_CONFIG_HOME="$TMP/config"
  mkdir -p "$XDG_CONFIG_HOME/kachel"
  local log_arg=""
  case "$*" in *niri=*|*fs=*|*dbus=*) log_arg="--fake-log=$FAKE_LOG" ;; esac
  kachel lock "$program" --headless --inspect-socket "$SOCK" $log_arg "$@" >"$LOG" 2>&1 &
  PID=$!
  local i
  for i in $(seq 1 200); do
    if [ -S "$SOCK" ] && insp tree >/dev/null 2>&1; then return 0; fi
    if ! kill -0 "$PID" 2>/dev/null; then break; fi
    sleep 0.05
  done
  FAILED+=("the lock did not start: $(head -c 400 "$LOG")")
  finish_now
}

# wait_exit: waits up to 5 s for the run of PID to end, and answers its exit status; 124 when it does not end in time.
wait_exit() {
  local i
  for i in $(seq 1 100); do
    if ! kill -0 "$PID" 2>/dev/null; then wait "$PID"; return $?; fi
    sleep 0.05
  done
  return 124
}

# wait_until CMD...: runs CMD until it succeeds, for up to 10 s of real time (an answer of a helper comes in real time).
wait_until() {
  local i
  for i in $(seq 1 200); do
    if "$@" >/dev/null 2>&1; then return 0; fi
    sleep 0.05
  done
  return 1
}

# node_box SURFACE ID: "x y w h" of the node with this id as it is painted, in the surface's pixels: where a scroll or a glide
# has moved it, else its layout box. Read from the JSON tree, the first node in its order that has the id.
node_box() {
  insp --json tree surface="$1" | python3 -c '
import json, sys
want = sys.argv[1]
def walk(n):
    if isinstance(n, dict):
        if n.get("id") == want or n.get("props", {}).get("id") == want:
            b = n.get("painted") or n.get("bounds")
            return "%g %g %g %g" % (b["x"], b["y"], b["w"], b["h"])
        for c in n.get("children", []):
            r = walk(c)
            if r: return r
    return None
out = None
for s in json.load(sys.stdin)["surfaces"].values():
    out = out or walk(s["root"])
print(out or "")
' "$2"
}

# image_of SURFACE: the file of the picture that a surface draws first, "" when it draws none.
image_of() {
  insp --json tree surface="$1" | grep -oE '"Image":\{"fit":"[A-Za-z]+","slice":[0-9.]+,"state":"[a-z]+","file":"[^"]*"' \
    | head -1 | sed -E 's/.*"file":"([^"]*)"/\1/'
}

# state_of SURFACE: the state of the first picture that a surface draws (ready, loading or failed); "" when none.
state_of() {
  insp --json tree surface="$1" | grep -oE '"Image":\{[^}]*"state":"[a-z]+"' | head -1 | grep -oE '"state":"[a-z]+"' | cut -d'"' -f4
}

# text_count SURFACE: how many texts of the surface are not empty.
text_count() { insp --json tree surface="$1" | grep -oE '"text":"[^"]+"' | wc -l; }

# texts_outside SURFACE PAD: how many texts of the open panel do not lie PAD px inside its frame. The title is not counted: it
# stands in the line of the frame. A text that a list has scrolled out of its view is not counted.
texts_outside() {
  insp --json tree surface="$1" | python3 -c '
import json, sys
pad = float(sys.argv[1]); frame = None; texts = []
def walk(n, skip, view):
    global frame
    if isinstance(n, list):
        for c in n: walk(c, skip, view)
        return
    if not isinstance(n, dict): return
    i = str(n.get("id") or ""); b = n.get("bounds")
    if i == "panel-frame": frame = b
    skip = skip or i.startswith("panel-title-")
    if n.get("type") == "Scroll" and i != "panel-body": view = b
    gone = view and b and (b["y"] >= view["y"] + view["h"] or b["y"] + b["h"] <= view["y"])
    if b and n.get("type") == "Text" and not skip and not gone: texts.append(b)
    for v in n.values():
        if isinstance(v, (dict, list)): walk(v, skip, view)
walk(json.load(sys.stdin), False, None)
if not frame or not texts: print("no frame or no text"); sys.exit()
print(sum(1 for t in texts if t["x"] < frame["x"] + pad - .01 or t["y"] < frame["y"] + pad - .01
          or t["x"] + t["w"] > frame["x"] + frame["w"] - pad + .01 or t["y"] + t["h"] > frame["y"] + frame["h"] - pad + .01))' "$2"
}

# texts_cut SURFACE ID: how many texts below the nodes whose id starts with ID are cut: one that ends below its node, or one on a
# line with less room than its letters need, by a letter of the text "settings" on the same surface (the small font of the state
# has a quarter less).
texts_cut() {
  insp --json tree surface="$1" | python3 -c '
import json, sys
found = []; letter = []
def walk(n, box):
    if isinstance(n, list):
        for c in n: walk(c, box)
        return
    if not isinstance(n, dict): return
    b = n.get("bounds"); p = n.get("props") or {}; t = str(p.get("text") or "")
    if b and not box and str(p.get("id") or "").startswith(sys.argv[1]): box = b
    if b and n.get("type") == "Text":
        if t == "settings": letter.append((b["w"] / 8, b["h"]))
        if box: found.append((t, b, box))
    for v in n.values():
        if isinstance(v, (dict, list)): walk(v, box)
walk(json.load(sys.stdin), None)
if not found or not letter: print("no node or no text"); sys.exit()
print(sum(1 for t, b, o in found if b["y"] + b["h"] > o["y"] + o["h"] + .01 or b["h"] < letter[0][1] * .6 or b["w"] < len(t) * letter[0][0] * .75 or (len(t) > 5 and abs(b["h"] - letter[0][1]) < 1.5 and b["w"] < len(t) * letter[0][0] - 1)))' "$2"
}

# title_off SURFACE NAME: how far the middle of the title is from the middle of the line at the foot of the frame, in whole
# pixels (a title of an even height in a line of 1 px is half a pixel off).
title_off() {
  awk -v t="$(bounds_of "$1" "panel-title-$2")" -v f="$(bounds_of "$1" panel-frame)" 'BEGIN {
    split(t, a, " "); split(f, b, " "); d = (a[2] + a[4] / 2) - (b[2] + b[4] - 0.5); printf "%d", (d < 0 ? -d : d) + 0.49 }'
}

# overflow_of WINDOW: the nodes of the window that reach past its width, as "type id right=X"; empty when none.
overflow_of() {
  insp --json tree surface="$1" | python3 -c '
import json, sys
s = json.load(sys.stdin)["surfaces"][sys.argv[1]]
width = s["size"]["w"]
worst = []
def walk(n):
    b = n.get("bounds")
    if b and b["x"] + b["w"] > width + 0.5:
        worst.append("%s %s right=%g" % (n.get("type"), n.get("id") or "", b["x"] + b["w"]))
    for c in n.get("children", []):
        walk(c)
walk(s["root"])
print("; ".join(worst[:3]))
' "$1"
}

# ink_gap PNG: the columns between the ink of the picture and its right edge (see ink.py).
ink_gap() { python3 -I "$ROOT/tests/ink.py" "$1"; }

# Drags and switches of the surfaces (used by drag-follow.sh and settings-sound-drag.sh): text_of, slider_of, knob_x,
# slider_knob_x, at and drag_steps, see drag-follow.sh for what they read.
# text_of SURFACE ID: the text of the node with this id, in the tree of the surface.
text_of() { insp --json tree surface="$1" | python3 -c '
import json, sys
def walk(n, i):
    if n.get("id") == i:
        return n.get("props", {}).get("text", "")
    for c in n.get("children", []):
        r = walk(c, i)
        if r is not None:
            return r
print(walk(json.load(sys.stdin)["surfaces"][sys.argv[1]]["root"], sys.argv[2]) or "")' "$1" "$2"; }
# slider_of SURFACE ID: the box of the Slider with this id, as "x y w h".
slider_of() { insp --json tree surface="$1" | python3 -c '
import json, sys
def walk(n, i):
    if n.get("type") == "Slider" and n.get("props", {}).get("id") == i:
        return n["bounds"]
    for c in n.get("children", []):
        r = walk(c, i)
        if r:
            return r
b = walk(json.load(sys.stdin)["surfaces"][sys.argv[1]]["root"], sys.argv[2])
print(b["x"], b["y"], b["w"], b["h"])' "$1" "$2"; }
# knob_x SURFACE ID: the painted x of the knob, the first child of the switch with this id.
knob_x() { insp --json tree surface="$1" | python3 -c '
import json, sys
def walk(n, i):
    if n.get("id") == i:
        return n
    for c in n.get("children", []):
        r = walk(c, i)
        if r:
            return r
k = walk(json.load(sys.stdin)["surfaces"][sys.argv[1]]["root"], sys.argv[2])["children"][0]
print(k.get("painted", k["bounds"])["x"])' "$1" "$2"; }
# slider_knob_x SURFACE ID: the painted x of the knob of a slider, whose id is ID.
slider_knob_x() { insp --json tree surface="$1" | python3 -c '
import json, sys
def walk(n, i):
    if n.get("id") == i:
        return n
    for c in n.get("children", []):
        r = walk(c, i)
        if r:
            return r
k = walk(json.load(sys.stdin)["surfaces"][sys.argv[1]]["root"], sys.argv[2])
print(k.get("painted", k["bounds"])["x"])' "$1" "$2"; }
at() { awk -v x="$1" -v w="$2" -v f="$3" 'BEGIN { printf "%d", x + w * f }'; }
# drag_steps SURFACE ID READOUT FRACTIONS...: presses the track at the first fraction, moves through the others, then back to
# the first, and prints the readout after each move of the drag (a move to the place it is at changes nothing).
drag_steps() {
  local s="$1" id="$2" ro="$3"; shift 3
  local x y w h px py f first
  read -r x y w h <<< "$(slider_of "$s" "$id")"
  first="$1"
  px=$(at "$x" "$w" "$first"); py=$(awk -v y="$y" -v h="$h" 'BEGIN { printf "%d", y + h / 2 }')
  insp pointer surface="$s" x="$px" y="$py" action=move >/dev/null; insp wait >/dev/null
  insp pointer surface="$s" x="$px" y="$py" action=down >/dev/null; insp wait >/dev/null
  # A press only picks the slider: the level changes with the first move of the drag.
  insp pointer surface="$s" x="$px" y="$py" action=move >/dev/null; insp wait >/dev/null
  for f in "${@:2}"; do
    px=$(at "$x" "$w" "$f")
    insp pointer surface="$s" x="$px" y="$py" action=move >/dev/null; insp wait >/dev/null
    echo "$(text_of "$s" "$ro")"
  done
  px=$(at "$x" "$w" "$first")
  insp pointer surface="$s" x="$px" y="$py" action=move >/dev/null; insp wait >/dev/null
  echo "$(text_of "$s" "$ro")"
  insp pointer surface="$s" x="$px" y="$py" action=up >/dev/null; insp wait >/dev/null
}

# settle_colours: a change that reads a picture first (the colours of the wallpaper) is done by a worker thread, so the frames
# are waited for a while, not once.
settle_colours() { local i; for i in 1 2 3 4 5 6 7 8 9 10; do insp wait >/dev/null; sleep 0.1; done; }

# popup_type TEXT: types TEXT into the open list of a choice, one character at a time. Each key makes the list a new popup
# surface (`popup-N`), so the surface is found again for each character; the popup in the end is the one to read.
popup_type() {
  local i ch P
  for ((i = 0; i < ${#1}; i++)); do
    ch="${1:i:1}"
    P=$(insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"')
    insp type surface="$P" text="$ch" >/dev/null 2>&1; insp wait >/dev/null
  done
}

# popup_now: the surface of the open popup, as `popup-N`; empty when none is open.
popup_now() { insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"'; }

# popup_click NODE: clicks the open popup where the node with this id is (a row of a list has no id of its own, its text has one).
popup_click() {
  local P x y
  P=$(popup_now)
  read -r x y _ _ <<< "$(bounds_of "$P" "$1")"
  insp click surface="$P" x=$(( ${x%.*} + 5 )) y=$(( ${y%.*} + 5 )) >/dev/null; insp wait >/dev/null
}

# reason_of SURFACE ID: the words of a `parts.Reason`, joined by spaces (each word is a text of its own, so that the line can break).
reason_of() { insp find surface="$1" type=Text | grep "id=\"$2-[0-9]" | sed 's/.* text="\(.*\)"$/\1/' | tr '\n' ' '; }
