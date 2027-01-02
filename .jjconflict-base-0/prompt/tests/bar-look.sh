#!/usr/bin/env bash
# The look of the bar, read from the tree: 14 px at the sides, 12 px between the prompt and the marks, marks 6 px apart,
# a title at most 420 px wide, and the prompt and the clock as pills that show a ground only when the pointer is on them.
source "$(dirname "$0")/lib.sh"

# hovered_by_pointer SURFACE ID X Y: the pointer moves to (X, Y), and the node with this id is then hovered.
hovered_by_pointer() {
  local reply
  reply=$(insp pointer surface="$1" x="$3" y="$4" action=move)
  expect_in "the pointer hovers $2" "$reply" "\"$(node_path "$1" "$2")\""
}

long=$(printf 'a very long window title %.0s' 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20)
sed "s/\"title\": \"browser\"/\"title\": \"$long\"/" "$FAKES/niri-one.json" > "$TMP/niri-long.json"
start_shell "$ROOT" --fake niri="$TMP/niri-long.json" --fake time="$FAKES/clock.json"

read -r px py pw ph <<< "$(bounds_of bar-DP-1 prompt)"
expect_num "the prompt is 30 px wide" "$pw" "30"
expect_num "the prompt is 26 px high" "$ph" "26"
expect_num "the prompt is 14 px from the left edge" "$px" "14"

read -r mx my mw mh <<< "$(bounds_of bar-DP-1 ws-1)"
read -r m2x m2y m2w m2h <<< "$(bounds_of bar-DP-1 ws-2)"
expect_num "the marks are 6 px apart" "$(awk -v a="$m2x" -v b="$mx" -v c="$mw" 'BEGIN { print a - (b + c) }')" "6"
expect_num "the prompt and the marks are 12 px apart" "$(awk -v a="$mx" -v b="$px" -v c="$pw" 'BEGIN { print a - (b + c) }')" "12"

read -r tx ty tw th <<< "$(bounds_of bar-DP-1 title)"
expect_in "a long title is cut at 420 px" "$(awk -v a="$tw" 'BEGIN { printf "%s", (a <= 420.01 && a > 419.99) ? "420" : a }')" "420"

read -r kx ky kw kh <<< "$(bounds_of bar-DP-1 clock-pill)"
bar_w=$(insp tree surface=bar-DP-1 | sed -n '2p' | sed -E 's/.* ([0-9.]+)x[0-9.]+\].*/\1/')
expect_num "the clock is 14 px from the right edge" "$(awk -v a="$kx" -v b="$kw" -v c="$bar_w" 'BEGIN { print c - (a + b) }')" "14"

hovered_by_pointer bar-DP-1 prompt "$(awk -v a="$px" -v b="$pw" 'BEGIN { print a + b / 2 }')" "$(awk -v a="$py" -v b="$ph" 'BEGIN { print a + b / 2 }')"
hovered_by_pointer bar-DP-1 clock-pill "$(awk -v a="$kx" -v b="$kw" 'BEGIN { print a + b / 2 }')" "$(awk -v a="$ky" -v b="$kh" 'BEGIN { print a + b / 2 }')"

finish
