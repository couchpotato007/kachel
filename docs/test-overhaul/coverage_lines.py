#!/usr/bin/env python3
"""Covered lines of the crates, from lcov (`coverage.sh`), and the comparison of two measurements.

coverage_lines.py SUITE.lcov ROOT        print one line per source file: PATH COVERED/ALL RANGES, then the total
coverage_lines.py --compare BEFORE AFTER print the lines covered before and not after; exit 1 if there are any
"""
import re
import sys


def ranges(lines):
    out = []
    for n in sorted(lines):
        if out and out[-1][1] == n - 1:
            out[-1][1] = n
        else:
            out.append([n, n])
    return ",".join(str(a) if a == b else f"{a}-{b}" for a, b in out)


def read(path):
    files = {}
    for line in open(path):
        parts = line.split()
        if len(parts) == 3 and parts[0] != "total":
            files[parts[0]] = {
                n for r in parts[2].split(",") if r != "-" for a, _, b in [r.partition("-")] for n in range(int(a), int(b or a) + 1)
            }
    return files


def from_lcov(path, root):
    hits, name = {}, None
    for line in open(path):
        if line.startswith("SF:"):
            name = line[3:].strip().removeprefix(root + "/")
            if not re.match(r"crates/[^/]+/src/", name):
                name = None
        elif line.startswith("DA:") and name:
            n, count = line[3:].split(",")[:2]
            seen = hits.setdefault(name, {})
            seen[int(n)] = seen.get(int(n), 0) + int(count)
    covered = total = 0
    for name in sorted(hits):
        yes = {n for n, count in hits[name].items() if count}
        covered, total = covered + len(yes), total + len(hits[name])
        print(name, f"{len(yes)}/{len(hits[name])}", ranges(yes) or "-")
    print(f"total {covered}/{total} {100 * covered / total:.2f}%")


if sys.argv[1] == "--compare":
    before, after = read(sys.argv[2]), read(sys.argv[3])
    lost = {name: before[name] - after.get(name, set()) for name in sorted(before)}
    for name, lines in lost.items():
        if lines:
            print(name, len(lines), ranges(lines))
    print(f"{sum(map(len, lost.values()))} lines covered before and not after")
    sys.exit(any(lost.values()))
from_lcov(sys.argv[1], sys.argv[2])
