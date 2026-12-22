# test

| Old case | What it checked | New case | Covered by |
|---|---|---|---|
| backend_both_mismatch | Env `KACHEL_JIT_FAULT=print_plus_one` under `test --backend=both`: the test `prints five` makes the JIT print 6 where the interpreter prints 5; stderr is E0018 at main.kl:5:1 with notes for exit, stdout and stderr of both backends. Exit 1. Same fault as run/backend_both_mismatch, in test mode. |  |  |
| filter_none | `test --filter zzz` matches no test name, so stdout is `0 passed, 0 failed` and the doubles test is not run. Exit 0. Neighbour filter_one shows a filter that matches. |  |  |
| filter_one | `test --filter prints` runs only the test whose name contains `prints`: stdout `PASS prints and passes` and `1 passed, 0 failed`; the failing `fails with an assert` test is skipped. Exit 0. Differs from filter_none by the match. |  |  |
| jit_fallback | A test that captures a polymorphic local `pair_id` in a lambda: stderr W0011 at main.kl:2:17 says this run uses the interpreter; stdout is `PASS captures a polymorphic local` and `1 passed, 0 failed`. Exit 0. Same program as run/jit_fallback_let_captured, in test form. |  |  |
| json_mixed | `test --json` with four tests: pass, a failing assert E0504, a pass with printed `hi\n` output, and a panic E0505 `boom` after printing `before`. Stdout is one JSON object with each span, status, panic and output, plus `passed` 2 and `failed` 2. Exit 1. |  |  |
| project_json | `test --json .` in a directory with `geo/shapes` and `main.kl`: `shapes.area(2)` fails with E0504 in `./geo/shapes/shapes.kl`, while tests in `main.kl` pass; JSON shows `passed` 3 and `failed` 1 with files of tests in package and root. Exit 1. Checks test discovery across packages. |  |  |
| sample_shell | `test --json ../../run/sample_shell` runs the test blocks of the sample shell program's `model` and `format` files from another directory: JSON lists each test with file and span, all passing. Exit 0. The stdout is 3321 bytes; check each test name in the file. |  |  |
| text_all | Text form of a mixed run: `PASS doubles`, `FAIL fails with an assert` with `panic[E0504]` and `at test "fails with an assert" (main.kl:10:3)`, `PASS prints and passes`, `FAIL panics after printing` with E0505 `boom`; summary `2 passed, 2 failed`. Exit 1. |  |  |
