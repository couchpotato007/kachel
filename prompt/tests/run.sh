#!/usr/bin/env bash
# Runs every test of the shell and prints one line per test: `PASS name` or `FAIL name`, with the details of a
# failure under it. The headless tests run side by side, as they do not depend on each other, at most
# `JOBS` (8) at a time. The exit status is
# 1 when one fails, else 0. It needs `kachel` on the PATH.
set -u

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

if ! command -v kachel >/dev/null 2>&1; then
  echo "FAIL tests: kachel is not on the PATH"
  exit 1
fi

OUT="$(mktemp -d "${TMPDIR:-/tmp}/prompt-tests.XXXXXX")"
names=()
JOBS="${JOBS:-8}"
for script in "$ROOT"/tests/*.sh; do
  name="$(basename "$script" .sh)"
  [ "$name" = "lib" ] && continue
  [ "$name" = "run" ] && continue
  names+=("$name")
  while [ "$(jobs -rp | wc -l)" -ge "$JOBS" ]; do wait -n; done
  bash "$script" >"$OUT/$name.out" 2>&1 &
done
wait

failed=0
for name in "${names[@]}"; do
  # A script prints its result lines; a failing one prints the details too.
  if grep -qE '^(PASS|FAIL) ' "$OUT/$name.out"; then
    grep -E '^(PASS|FAIL) ' "$OUT/$name.out"
    if grep -qE '^FAIL ' "$OUT/$name.out"; then
      failed=1
      grep -vE '^(PASS|FAIL) ' "$OUT/$name.out" | sed 's/^/    /'
    fi
  else
    echo "FAIL $name (no result)"
    sed 's/^/    /' "$OUT/$name.out"
    failed=1
  fi
done

rm -rf "$OUT"
exit "$failed"
