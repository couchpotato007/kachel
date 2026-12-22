# Test overhaul (#150): what covers the old cases

Baseline: `3a890b2` (`main` after M6), 655 cases. One file per category of `tests/golden/` with one row per old case: what it
checked, the new case, and the expectation (or the output) that covers it. "Dropped" is allowed only for an exact duplicate
and names the case that covers it. A row is written from the old case itself; the text of the inventory is a summary.

`check_mapping.py` compares the rows with the cases of the baseline commit; `--done` also asks for the last two columns.
