# query

| Old case | What it checked | New case | Covered by |
|---|---|---|---|
| defs_across_files | `query defs --json --root ../project` at main.kl 5:16 (the call to `helper`) resolves to the function `helper` defined at util.kl 2:8; one definition, kind `fn`. Exit 0. Checks go-to-definition across files of a project. |  |  |
| defs_across_packages | `query defs` at main.kl 5:27 on `scale` in `geo.scale` resolves to the function `scale` in geo/shapes.kl 8:8, across a package boundary. Exit 0. Differs from defs_across_files by crossing a package, not a file. |  |  |
| defs_import | `query defs` at main.kl 14:18, the `geo` in `geo.Circle`, resolves to the import on line 1 at column 8 with kind `import`. Exit 0. Checks that a qualifier resolves to its import. |  |  |
| defs_local | `query defs` at main.kl 10:9, the use of `scaled`, resolves to its `let` at 5:7 with kind `local`. Exit 0. Checks definition lookup for a local variable. |  |  |
| errors_still_answer | `query type-at --json main.kl:2:11` in a file with a type error on line 3: the expression `1` still answers `int` with span 2:11 to 2:12, and no diagnostic is printed. Exit 0. Checks queries on a file with errors. |  |  |
| invalid_position_json | `type-at --json` at line 99 of a 27-line file gives a JSON diagnostic E0003 `line 99 is outside the file, which has 27 lines`, with `files_checked` 0; exit 1. Checks the out-of-file error in JSON form. |  |  |
| invalid_position_text | `query defs` at 8:99 gives text E0003 `column 99 is outside line 8, which has 7 characters`; exit 1. Same error class as invalid_position_json, in text form and for a column rather than a line. |  |  |
| malformed_position_json | A position `main.kl` with no line and column gives a JSON diagnostic E0004 `malformed position`, which asks for FILE:LINE:COL with positive numbers; exit 1. Differs from malformed_position_text by its input form and output. |  |  |
| malformed_position_text | A position `main.kl:x:1` with a non-number gives text E0004 `malformed position`, printed with a file:1:1 prefix; exit 1. Differs from malformed_position_json by the flag and the bad part of the position. |  |  |
| refs_across_files | `query refs --json` at util.kl 2:8 (the definition of `helper`) returns the symbol and its references: main.kl 5:16 and util.kl 2:8, so references cross files. Exit 0. Pair of defs_across_files in the reverse direction. |  |  |
| refs_param | `query refs --json` at main.kl 18:13 on parameter `s` returns kind `param`, with the declaration first and later uses in the `match` on line 19. Exit 0. Checks reference search for a parameter. |  |  |
| refs_variant | `query refs --json` at geo/shapes.kl 3:3 on the variant `Circle` returns kind `variant`, with its declaration and its use in main.kl, which lives in another package. Exit 0. Checks reference search for an enum variant across files. |  |  |
| symbols_directory | `query symbols --json` on the project directory lists symbols across main.kl, util.kl, geo and std/prelude with visibility `pub`, `package` or `local`, types, docs, the test `main runs` and the local `let answer` of type int. Exit 0. Stdout is 19748 bytes. |  |  |
| symbols_std_option | `query symbols --json std/option` lists the public functions of the std option package with type signatures such as `fn(Option[a]) -> bool` and doc texts such as `Whether the option holds a value.`. Exit 0. Checks symbols of a standard package. |  |  |
| type_at_field_in_lambda | `type-at --json` at main.kl 8:7, the `x` of `p.x` inside a lambda, gives type `float` with kind expression and span 8:5 to 8:8, the whole `p.x`. Exit 0. Checks types of an expression inside a lambda. |  |  |
| type_at_no_expression | `type-at --json` at 1:1 on the `import` keyword returns `{"type": null}`, since no expression is there; exit 0. Checks that a position with no expression answers null, not an error. |  |  |
| type_at_pattern | `type-at --json` at main.kl 6:8, the `a` in `let (a, b)`, returns type `int` with kind `pattern`, so patterns as well as expressions are answered. Exit 0. Checks type lookup for a pattern binding. |  |  |
| type_at_text | Text form of `type-at` at main.kl 8:7 prints `float (expression at 8:5-8:8)`. Exit 0. Same position as type_at_field_in_lambda, text output instead of JSON. |  |  |
