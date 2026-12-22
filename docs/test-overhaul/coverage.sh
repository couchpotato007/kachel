#!/usr/bin/env bash
# Line coverage of the whole test suite, measured before and after the test overhaul (#150). A one-time measurement: nothing
# in the build or the suite uses this script. Run it in the devshell, from the root of the repository:
#   nix develop -c docs/test-overhaul/coverage.sh OUT_DIR [ARGUMENTS OF cargo test]
# It writes OUT_DIR/lines.txt (one line per source file: PATH COVERED/ALL RANGES) and OUT_DIR/suite.log.
#
# The raw profiles are written in the continuous mode (`%c`): the counters live in the mapped file, so a process that is
# killed (the shells of the stepped cases) or crashes leaves its counts too. Only the workspace crates are instrumented.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
out="$(mkdir -p "$1" && cd "$1" && pwd)"; shift
tools="$(dirname "$(find "$(nix build --impure --no-link --print-out-paths -f "$here/llvm-tools.nix")" -name llvm-cov)")"
rm -rf "$out/raw"; mkdir -p "$out/raw"

cat > "$out/rustc-cov" <<'WRAPPER'
#!/usr/bin/env bash
exec "$@" -C instrument-coverage -C llvm-args=-runtime-counter-relocation
WRAPPER
chmod +x "$out/rustc-cov"
export RUSTC_WORKSPACE_WRAPPER="$out/rustc-cov"
export LLVM_PROFILE_FILE="$out/raw/%p%c.profraw"

args=("$@"); [ ${#args[@]} -gt 0 ] || args=(--workspace)
cargo test "${args[@]}" --no-run --message-format=json > "$out/build.json"
mapfile -t objects < <(python3 -c '
import json, sys
seen = {}
for line in open(sys.argv[1]):
    m = json.loads(line)
    if m.get("reason") == "compiler-artifact" and m.get("executable"):
        seen[m["executable"]] = 1
print("\n".join(seen))' "$out/build.json")
rm -rf "$out/raw"; mkdir -p "$out/raw"   # what the build scripts wrote
cargo test "${args[@]}" --no-fail-fast > "$out/suite.log" 2>&1 || echo "some tests failed, see $out/suite.log"
echo "$(find "$out/raw" -name '*.profraw' | wc -l) profiles, $(du -sh "$out/raw" | cut -f1)"

find "$out/raw" -name '*.profraw' -size +0 > "$out/raw.list"
"$tools/llvm-profdata" merge -sparse --failure-mode=all -j 2 -f "$out/raw.list" -o "$out/suite.profdata"
flags=(); for o in "${objects[@]:1}"; do flags+=(-object "$o"); done
"$tools/llvm-cov" export -format=lcov -instr-profile="$out/suite.profdata" "${objects[0]}" "${flags[@]}" > "$out/suite.lcov"
python3 "$here/coverage_lines.py" "$out/suite.lcov" "$PWD" > "$out/lines.txt"
rm -rf "$out/raw"
tail -1 "$out/lines.txt"
