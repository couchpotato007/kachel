#!/bin/bash
# Every colour and every duration of the shell is in the theme: no other file has a colour literal or a duration.
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT" || exit 1

files=$(find . -name '*.kl' -not -path './theme/*' -not -path './tests/*' -not -path '*/.*' | sort)
colours=$(grep -nE '#[0-9a-fA-F]{6}([0-9a-fA-F]{2})?\b' $files 2>/dev/null)
durations=$(grep -nE '[^a-zA-Z_.][0-9]+(\.[0-9]+)?(ms|s)\b' $files 2>/dev/null | grep -vE '^\S+:[0-9]+:\s*--' )

if [ -z "$colours" ] && [ -z "$durations" ]; then
  echo "PASS the look comes from the theme (no colour or duration literal outside theme/)"
  exit 0
fi
echo "FAIL the look comes from the theme (no colour or duration literal outside theme/)"
[ -n "$colours" ] && echo "  colour literals:" && printf '%s\n' "$colours" | sed 's/^/    /'
[ -n "$durations" ] && echo "  duration literals:" && printf '%s\n' "$durations" | sed 's/^/    /'
exit 1
