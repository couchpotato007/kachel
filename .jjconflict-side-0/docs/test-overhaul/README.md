# Test overhaul (#150): what covers the old cases

Baseline: `3a890b2` (`main` after M6), 655 cases. One file per category of `tests/golden/` with one row per old case: what it
checked, the new case, and the expectation (or the output) that covers it. "Dropped" is allowed only for an exact duplicate
and names the case that covers it. A row is written from the old case itself; the text of the inventory is a summary.

`check_mapping.py` compares the rows with the cases of the baseline commit; `--done` also asks for the last two columns.

## One case per format

Each format that an agent reads has exactly one `*_format` case, which keeps its whole output (ADR 0080). Every other case
checks targeted values with `expect`, and the guard in `golden.rs` refuses a whole scene outside a `*_format` case.

| Format | Case |
|---|---|
| scene JSON of `render` | `render/scene_format` |
| `inspect tree`, outline and `--json` | `inspect/tree_format` |
| text of `inspect find`, `logs` and `fake.log` | `inspect/text_format` |
| `check --json` | `check/json_format` |
| `annotate --dry-run --json` | `check/annotate_format` |
| panic as JSON (`run --json`) | `run/panic_format` |
| `query symbols --json` | `query/symbols_format` |
| `query type-at --json` | `query/type_at_format` |
| `query defs --json` | `query/defs_format` |
| `query refs --json` | `query/refs_format` |
| `doc --json` | `doc/list_format` |
| `doc --json PACKAGE` | `doc/package_format` |
| `doc --json PACKAGE.ITEM` | `doc/item_format` |
| `doc guides --json` | `doc/guides_format` |
| `doc guide NAME --json` (the shortest guide, `services`) | `doc/guide_format` |
| `dump --json` | `dump/json_format` |
| `test --json` | `test/json_format` |
| `bench --json` | `bench/json_format` |
| MCP session (modern protocol, `tree` answer) | `mcp/session_format` |
| MCP tool list (modern protocol) | `mcp/tools_format` |
