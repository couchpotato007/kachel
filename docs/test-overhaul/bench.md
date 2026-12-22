# bench

| Old case | What it checked | New case | Covered by |
|---|---|---|---|
| compile_only_json | `bench --json --compile-only --backend both tiny.kl`: JSON with one entry per backend, `jit` then `interp`, `runs` 0 and `run_ms` null; no run is timed. Exit 0. Checks the compile-only shape of the bench JSON. |  |  |
| compile_only_shell | `bench --json --compile-only` on the directory `examples/bar`, which lies outside the golden folder: two entries named `bar` for `jit` and `interp`, `runs` 0, `run_ms` null. Exit 0. Shell-based program measured by compile only; neighbour shell_refused runs it without the flag. |  |  |
| e0021_empty | `bench empty` on an empty directory: stdout is E0021 `no benchmark program in empty` at empty:1:1; exit 1. Checks the no-program error for an empty directory. |  |  |
| e0021_no_main | `bench no_main` on a directory holding only a helper file: stdout is E0021 `no benchmark program in no_main` at no_main:1:1; exit 1. Differs from e0021_empty in the directory's content, not in the error. |  |  |
| json_dir | `bench --json --runs 1 --backend interp programs` on a directory with subdirectories `a` and `b`: only `a`, which has a main, appears, with `runs` 1 and `min` and `median` times; `b` holds only a helper and is skipped without an error. Exit 0. |  |  |
| json_tiny | `bench --json --runs 2 --backend both tiny.kl`: two entries, `jit` and `interp`, each with `runs` 2 and `run_ms` with `min` and `median`; exit 0. Same program as compile_only_json, with timed runs. |  |  |
| panic_json | `bench --json --runs 2 --backend interp panic.kl` with a failing assert: the entry has `runs` 0, `run_ms` null and a `panic` object with code E0504, the assertion message and line 3; exit 101. Checks that a failing program reports its panic in bench JSON. |  |  |
| shell_refused | `bench ../../../../examples/bar` without `--compile-only` on a shell program: stdout is E0010 saying `kachel bench` does not run a program with a shell and suggests `--compile-only`; exit 1. Neighbour compile_only_shell is the accepted form. |  |  |
