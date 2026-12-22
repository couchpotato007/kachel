#!/usr/bin/env python3
"""Every golden case of the baseline has exactly one row in docs/test-overhaul/CATEGORY.md. `--done [CATEGORY...]`: the rows
also name an existing new case and what covers the old one there."""
import collections
import os
import subprocess
import sys

BASE = "3a890b2"
here = os.path.dirname(os.path.abspath(__file__))
golden = os.path.join(here, "../../tests/golden")
files = subprocess.run(
    ["git", "ls-tree", "-r", "--name-only", "--full-tree", BASE, "tests/golden"], cwd=here, capture_output=True, text=True, check=True
).stdout.split()
old = collections.defaultdict(set)
for path in files:
    if path.endswith("/cmd"):
        category, name = path.removeprefix("tests/golden/").removesuffix("/cmd").split("/", 1)
        old[category].add(name)
done = sys.argv[1:2] == ["--done"]
only = sys.argv[2:] or sorted(old)
problems, count = [], 0
for category in sorted(old):
    rows = []
    for line in open(os.path.join(here, category + ".md")):
        if line.startswith("| ") and not line.startswith("| Old case"):
            rows.append([cell.strip() for cell in line.strip()[1:-1].split("|")])
    names = [row[0] for row in rows]
    count += len(names)
    if sorted(names) != sorted(old[category]):
        problems.append(f"{category}: missing {sorted(old[category] - set(names))}, extra or twice {sorted((collections.Counter(names) - collections.Counter(old[category])).elements())}")
    for row in rows if done and category in only else []:
        if len(row) != 4 or not row[2] or not row[3]:
            problems.append(f"{category}/{row[0]}: no new case or nothing that covers it")
            continue
        for new in row[2].replace("`", "").split(","):
            if not os.path.isfile(os.path.join(golden, new.strip(), "cmd")):
                problems.append(f"{category}/{row[0]}: no case `{new.strip()}`")
print("\n".join(problems + [f"{count} rows, {sum(map(len, old.values()))} old cases, {len(problems)} problem(s)"]))
sys.exit(bool(problems))
