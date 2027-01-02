#!/usr/bin/env bash
# A long tooltip of a tray item stays in its card: each line of the text is cut with an ellipsis, or broken into lines, and
# no line runs over the edge of the card, which is at most 320 px wide. The bounds of the texts are checked, not only that
# they are in the tree.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake dbus="$FAKES/tray-tip-long.json" --fake time="$FAKES/clock.json"
insp clock.advance by=200 >/dev/null

bar=bar-HEADLESS-1
insp pointer surface="$bar" node=#tray-network action=move >/dev/null
insp clock.advance by=500 >/dev/null
insp clock.advance settle=true >/dev/null
insp wait >/dev/null

# The card is a popup of the bar: its surface is the one of the popup, which the bar's own tree shows as a node of no size.
tip=$(insp --json find id=tray-tip | grep -oE '"surface":"popup-[0-9]+"' | head -1 | grep -oE 'popup-[0-9]+')
expect_in "the tooltip card is shown on a popup" "$tip" "popup-"

card=$(bounds_of "$tip" tray-tip)
read -r cx cy cw ch <<<"$card"
expect_eq "the card is at most 320 px wide" "$(awk -v w="$cw" 'BEGIN { print (w > 0 && w <= 320.5) ? "yes" : "no" }')" "yes"

# The texts of the card: the title and the two lines of the text; each must end inside the card.
for id in tray-tip-text tray-tip-line-0 tray-tip-line-1; do
  box=$(bounds_of "$tip" "$id")
  read -r tx ty tw th <<<"$box"
  expect_eq "$id has bounds" "$(awk -v w="$tw" 'BEGIN { print (w > 0) ? "yes" : "no" }')" "yes"
  expect_eq "$id ends inside the card" "$(awk -v a="$tx" -v w="$tw" -v c="$cx" -v cw="$cw" 'BEGIN { print (a + w <= c + cw + 0.5 && a >= c - 0.5) ? "yes" : "no" }')" "yes"
done

finish
