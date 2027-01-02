#!/usr/bin/env bash
# Every colour, every duration, every font name and every text size of the shell is in the theme: no other file has a
# colour literal, a duration, a font name or a size literal.
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT" || exit 1

files=$(find . -name '*.kl' -not -path './theme/*' -not -path './tests/*' -not -path '*/.*' | sort)
colours=$(grep -nE '#[0-9a-fA-F]{6}([0-9a-fA-F]{2})?\b' $files 2>/dev/null)
durations=$(grep -nE '[^a-zA-Z_.][0-9]+(\.[0-9]+)?(ms|s)\b' $files 2>/dev/null | grep -vE '^\S+:[0-9]+:\s*--' )
fonts=$(grep -nE '(^|[^_a-zA-Z.])font\s*=\s*"' $files 2>/dev/null | grep -vE '^\S+:[0-9]+:\s*--')
sizes=$(grep -nE '(^|[^_a-zA-Z.])size\s*=\s*[0-9]' $files 2>/dev/null | grep -vE '^\S+:[0-9]+:\s*--')

if [ -z "$colours" ] && [ -z "$durations" ] && [ -z "$fonts" ] && [ -z "$sizes" ]; then
  echo "PASS the look comes from the theme (no colour, duration, font or text size literal outside theme/)"
  exit 0
fi
echo "FAIL the look comes from the theme (no colour, duration, font or text size literal outside theme/)"
[ -n "$colours" ] && echo "  colour literals:" && printf '%s\n' "$colours" | sed 's/^/    /'
[ -n "$durations" ] && echo "  duration literals:" && printf '%s\n' "$durations" | sed 's/^/    /'
[ -n "$fonts" ] && echo "  font name literals:" && printf '%s\n' "$fonts" | sed 's/^/    /'
[ -n "$sizes" ] && echo "  text size literals:" && printf '%s\n' "$sizes" | sed 's/^/    /'
exit 1
