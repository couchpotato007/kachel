#!/usr/bin/env bash
# The pure rules of the packages: the `test` blocks of the shell and of the gallery, run by `kachel test`.
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
out=$(kachel test "$ROOT" 2>&1)
status=$?
results=$(printf '%s\n' "$out" | grep -E '^(PASS|FAIL) ')
if [ -z "$results" ]; then
  echo "FAIL pure rules (kachel test printed no result)"
  printf '%s\n' "$out" | sed 's/^/  /'
  exit 1
fi
printf '%s\n' "$results"
if [ "$status" -ne 0 ]; then
  echo "FAIL pure rules (kachel test exited with $status)"
  printf '%s\n' "$out" | grep -vE '^(PASS|FAIL) ' | sed 's/^/  /'
  exit 1
fi
