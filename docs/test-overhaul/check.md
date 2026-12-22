# check

| Old case | What it checked | New case | Covered by |
|---|---|---|---|
| alias_arity | Generic alias `Pair[a]` used as bare `Pair` in a parameter gives E0315 "expected 1, found 0" at the type name, with the label "1 argument expected"; text form, exit 1. |  |  |
| alias_name_in_message | Aliases appear by their own names in E0301 messages: `Point` for a record alias argument and `Wrap[int]` for a generic alias annotation against `Option[string]`, each with labels on the annotation and the argument. |  |  |
| alias_not_pub | Alias `geo.Hidden` names a non-pub type of an imported package: E0208 "`Hidden` is not pub" at the use, with a label at the declaration in the imported file and the fix to write pub. |  |  |
| alias_recursive | Two recursive aliases: a self-referring `Chain` and a mutual `Ping`/`Pong` cycle each give E0216 "recursive type alias", with labels showing the reference path and the note to use an enum. |  |  |
| alias_unknown_name | Alias `type Shape2 = Missing` names no type: E0215 "unknown type name `Missing`" at the right-hand side, with the label "no enum of this name". |  |  |
| ambiguous_eq | `print(None == None)` leaves the payload type open, so E0317 "cannot infer the type here: a where eq a" is reported at the first `None`, with the note to add an annotation. |  |  |
| ambiguous_variant | Two enums both declare `Leaf`, and bare `Leaf` in `print` gives E0213 "ambiguous variant" with a label per enum and two fixes, `Tree.Leaf` and `Shape.Leaf`. |  |  |
| annotate_collections | `annotate --dry-run` on functions over a map, a range built from `len`, an array and a `for` over a map: inserted types `Map[a, b]`, `Range`, `[a]` and `where hash a`, ending "would annotate 5 functions in 1 files". |  |  |
| annotate_dry_run_json | `annotate --dry-run --json` on mixed functions, some with record parameters: JSON edits with file and line-column spans and insert texts such as `: a`, `where num a` and a record type with a row variable. |  |  |
| annotate_dry_run_text | `annotate --dry-run` on a higher-order `twice(f, x)` and a lambda argument: text lines for `: fn(a) -> a` and `: a`, then the summary "would annotate 2 functions in 1 files". |  |  |
| annotate_errors | `annotate` without dry-run on a function that adds a string gives E0310 "string does not support +" with the fix to use `..`, plus an E0301 at a call site; the errors are reported and annotation does not run. |  |  |
| annotate_pub_dry_run_json | `annotate --pub --dry-run --json` annotates only the pub function `pick` (its `where ord a` edit) and leaves the non-pub `add` alone; JSON has the edits and "functions": 2. |  |  |
| annotate_qualified_names | `annotate --dry-run` on a function returning a constructor of an imported package: inserted types `float` and the qualified `geo.Shape`, with the summary "would annotate 2 functions in 1 files". |  |  |
| annotation_mismatch | Two annotated functions called with the wrong argument type and returning the wrong value: E0301 at the call with the parameter label, and at the body `n` with the return annotation label. |  |  |
| assign_captured | `count += 1` inside a closure over a `var` gives E0206 "cannot assign to `count`: closures capture by value", with labels at the assignment and the declaration and the copy note. |  |  |
| assign_captured_let | `x = 2` inside a closure over a `let` gives the same E0206 message, labels and note as assign_captured; it differs only by a let binding and a one-line closure. |  |  |
| assign_to_let | `count = 2` on a `let` binding gives E0203 "cannot assign to `count`, which is not a var" with the label at the declaration and the fix to replace let with var. |  |  |
| bad_escape | Two string literals with invalid escapes, `\q` and `\u{110000}`, give E0107 at each escape; the program is otherwise valid, so both errors appear in one run. |  |  |
| break_outside_loop | `break` directly in a function body, outside any loop, gives E0105 "`break` outside a loop" at the keyword. |  |  |
| closed_record_mismatch | Closed record parameter `{x: float}` receives `{y: float}` (missing field) and `{x: float, y: float}` (extra field); both give E0301 with labels for the annotation and the literal. |  |  |
| component_ok | Valid program with a component having defaults, a component with a destructured record parameter and default field, a Row with gap, and a nested element call; exit 0 and no stdout, the baseline for component syntax. |  |  |
| constraint_copy | Unannotated `add` used with ints and then with strings: E0310 "string does not support +" at the second call's body, with the label "num required by this +" from the first use. |  |  |
| control_flow_errors | Component body with `if` on an int, a float `for` key, a non-exhaustive `match` on an int, a child in `Text` and a `Text` child in `Text`; the bool-condition error at 1:21 is printed last, after the body errors. |  |  |
| derived_written | Assignment `n = 2` to a `derived` value inside a closure gives E0203 "cannot assign to `n`, which is not a var" with labels at the assignment and the derived declaration. |  |  |
| duplicate_across_files | Two files in one directory each define `area`; `check .` reports E0202 at `b.kl` with a label at `a.kl`'s first definition, showing that duplicates are found across files. |  |  |
| duplicate_fields | Duplicate field `x` in a record type, in a record literal and in a record pattern `{y, y}`; three E0313 errors, one per syntactic position, each with a "first given here" label. |  |  |
| duplicate_id_literal | Two elements in a component with the same literal `id = "x"` give warning W0015 "duplicate element id" with labels at both uses; a warning only, no error. |  |  |
| duplicate_import | Second import of `geo/shapes` as `shapes`, the same name as the first import: E0212 "`shapes` is already imported in this file" at the second import line, with a label at the first. |  |  |
| duplicate_name | Two functions named `area` in one file, checked with `--json`: one E0202 diagnostic with span, the label "first defined here", no fixes, and files_checked 1; the JSON form of a duplicate definition. |  |  |
| duplicate_variant | Enum `Shape` repeats variant `Dot` (E0202 at the second), and a top-level `fn Circle` clashes with variant `Circle` of enum `Round` (E0202 at the function, label at the variant). |  |  |
| duration_not_whole | Durations `1.5ms` and `0.0005s` are not whole milliseconds (E0110), and `99999999999999999s` is out of range (E0110); three errors, each quoting the literal text. |  |  |
| element_errors | Inside a Row: unknown element `Foo` (E0217), missing required `text` on `Text` (E0305), unknown prop `bogus` (E0306), int for `text` (E0301), children on `Text` and on `Clock`, a duplicate prop `format`, and a component body that is an int. |  |  |
| empty | An empty file checked with `--json`: no diagnostics and files_checked 1, exit 0; the JSON envelope of a clean file. |  |  |
| enum_fn_payload | `Some(inc) == Some(inc)` compares an option holding a function, giving E0316 "functions cannot be compared" with the eq label at the operator and the function type from the payload. |  |  |
| enum_not_pub | `shapes.Circle` uses enum `Shape` declared without pub in an imported package: E0208 "`Shape` is not pub" at the reference, with a label at the declaration and the fix to write pub. |  |  |
| export_value_restriction | Pub `let f = id(id)` in package `p` is not generalized, so `p.f(1)` and `p.f("s")` conflict: E0301 "expected int, found string" at the second call in main; the value restriction across an import. |  |  |
| far_origin | An int flows through two functions into `let d: string`: E0301 at the annotation, with a second label at the argument that gives the int, several calls away. |  |  |
| field_assign_let | `p.x = 2.0` on a `let` record gives E0203 "cannot assign to `p`, which is not a var" with the label at the let declaration and the fix to use var. |  |  |
| for_not_iterable | `for x in 3` gives E0320 "int cannot be iterated; for works on arrays, ranges and maps" at the iterated expression, with the label "not iterable". |  |  |
| for_without_key | `for` inside a Column of Text elements without a `key` clause gives E0112, asking for `key <expr>` before `do`, at the for keyword. |  |  |
| function_field | Record field `f = inc` holds a function; `a == a` gives E0316 with the eq label at the operator and a label at the field where the function type came from. |  |  |
| functions_compare | Direct comparisons of a function value: `inc == inc` gives E0316 with the eq label, `inc < inc` gives E0316 with the ord label; one error per operator, each naming the constraint. |  |  |
| hover_block_ok | Box with a `hover` block (paint, color, padding) and a `pressed` block (scale), plus a Text child: a valid look-only modifier block, no diagnostics, no stdout. |  |  |
| hover_handler | `on_click` inside a `hover` block gives E0334 "`on_click` cannot change in a modifier", with the note listing the properties a modifier may hold. |  |  |
| hover_id | `id` inside a `hover` block gives E0334 "`id` cannot change in a modifier"; same path as hover_handler, text and place, only the forbidden key differs. |  |  |
| hover_nested | `pressed` nested inside `hover` gives E0334 "`pressed` cannot change in a modifier"; a nested modifier block is rejected, not only handlers or ids. |  |  |
| hover_not_block | `hover = look`, a variable instead of a block literal, gives E0333 "`hover` takes a block of properties" with the note to write `hover = { color = ... }`. |  |  |
| hover_place | `place` inside the `hover` block of a Box inside a Box gives E0334 "`place` cannot change in a modifier"; the forbidden key is place, checked on a nested element. |  |  |
| hover_text | `text` inside the `hover` block of a Text gives E0334 "`text` cannot change in a modifier"; the forbidden key is text, the same error as hover_id with another key. |  |  |
| hover_unknown | Misspelled `colr` inside a `hover` block gives E0306 "`Box` has no prop `colr`" with the note "did you mean `color`" and a rename fix. |  |  |
| hover_wrong_type | `padding = #ffffffff` in a hover block, a color where a length is expected: E0301 "expected Length, found Color" at the value. |  |  |
| import_clashes_item | `import "geo/shapes"` binds the name `shapes`, and another file declares a top-level `let shapes`: E0202 at the import with a label at the other file's declaration. |  |  |
| import_cycle | Packages `a` and `b` import each other: E0205 "import cycle: a -> b -> a" at the import in b, with a label where a imports b. |  |  |
| index_let | `xs[0] = 1` on a `let` array gives E0203 "cannot assign to `xs`, which is not a var" with the label at the declaration and the fix to replace let with var. |  |  |
| index_not_array | Indexing an int, `n[0]`, gives E0321 "only an array can be indexed, found int" with the label on the value; a map index is not covered here. |  |  |
| infer_after_type_error | After `fn helper(): int` returns a string (E0301), `print(None == None)` in main still reports E0317; checks that inference goes on after a type error and does not hide the ambiguity. |  |  |
| infer_after_warning | A match with `_` before `1` gives warning W0001 "unreachable match arm", and `None == None` still gives E0317; checks that a warning does not stop the ambiguity error. |  |  |
| infinite_type | `fn self_apply(x) x(x)` gives E0311 "cannot construct the infinite type a = fn(a) -> b" at the self application; the occurs check. |  |  |
| init_cycle | Top-level lets `a = b` and `b = a`: E0204 "cyclic initialization of top-level let" with labels at both declarations, each needing the other. |  |  |
| int_float_mismatch | `1 + 1.0` and `2.5 * 2` mix int and float: E0301 each, with the operand label, the note "int and float are never converted implicitly" and the fixes `1.0` and `2.0`. |  |  |
| invalid_number | Three bad literals: `1.` (E0102, a float needs a digit after the dot), `99999999999999999999` (out of range) and `0x` (invalid number); the valid `1_000` is not reported. |  |  |
| json_decode_unknown | `json.decode(s)` in a function without annotation, so the decoded type is unknown: E0323 at the call, with the label "the type this call expects is not known". |  |  |
| json_decode_value | `let f = json.decode` uses the decoder as a value: E0324 "json.decode must be called" at the name, with the label "used here as a value". |  |  |
| json_encode_function | `json.encode` of a function value gives E0310 "fn(int) -> int does not support serde", with the note that JSON cannot hold a function, a range, a regex or a map with non-string keys. |  |  |
| json_encode_map_key | `json.encode` of a `Map[int, string]` gives E0310 "does not support serde" with the same note; the map key type is the reason, the value type is fine. |  |  |
| let_non_value | `let f = id(id)` is not generalized, so `f(1)` and `f("a")` conflict: E0301 "expected int, found string" at the second call, with the label at the first call's argument. |  |  |
| let_refutable | `let Some(x) = o` has a refutable pattern: E0402 "refutable pattern in `let`: `None` is not matched" at the pattern, with the note to use match. |  |  |
| lifecycle_blocks_ok | Element with `starting` and `exiting` blocks holding opacity, translate_y, motion `~ Snappy` and `~ Ease(100ms)`, and a child with a `starting` block: valid, no diagnostics. |  |  |
| lifecycle_nested | `hover` inside `starting` gives E0334 "`hover` cannot change in a modifier"; `on_click` inside `exiting` gives E0334 too; checks that both lifecycle blocks reject nested and handler keys. |  |  |
| local_and_package_item | Local `fn h` in one file and package `fn h` in another: E0202 "`h` is already defined" at the package function, with the label at the local declaration. |  |  |
| local_other_file | `secret` is declared `local fn` in a.kl and called from b.kl: E0209 "`secret` is local to another file" at the call, with the label at the declaration. |  |  |
| malformed_color | Three malformed color literals `#fff`, `#ggggggg` and `#12345` each give E0111 "malformed color" with the rule of `#` and 6 or 8 hex digits; one error per line. |  |  |
| map_float_key | `map.insert(map.new(), 1.5, "a")` uses a float key: E0310 "float does not support hash" at the key argument. |  |  |
| map_ord | `a < a` on a `Map[int, string]` gives E0310 "Map[int, string] does not support <", with the ord label at the operator. |  |  |
| match_float_pattern | Float literal `1.0` as a match pattern gives E0404 "float literals cannot be patterns" at the pattern line. |  |  |
| match_guard_not_counted | Match on an int with two guarded arms `x if x > 0` and `x if x < 0` and a literal `0`: E0401 "missing `_`", since guarded arms do not count toward exhaustiveness. |  |  |
| match_missing_variant | Match on an enum with only `Circle` misses `Rect(_, _)`: E0401 "match is not exhaustive: missing `Rect(_, _)`" at the match, with the label on the value. |  |  |
| match_negative_not_exhaustive | Match on an int with the arms `-1` and `0`: E0401 "missing `_`"; a negative literal pattern does not make the match complete. |  |  |
| match_nested_missing | Match on `Option[Shape]` with `Some(Circle(r))` and `None` misses `Some(Rect(_, _))`: E0401 names the nested missing pattern. |  |  |
| match_redundant_arm | A catch-all `_` before `1` makes the arm `1` unreachable: warning W0001 "unreachable match arm" at that arm; exit 0 with the warning only. |  |  |
| match_several_missing | Match on a three-variant enum that covers only `Dot`: E0401 names `Circle(_)` in the message, and the note lists the missing examples `Circle(_)` and `Rect(_, _)`. |  |  |
| match_unresolved_variant | Arm `Circl(r)` misspells a variant: E0201 "undefined name `Circl`" at the arm, with the label "not a variant of any enum in scope"; no exhaustiveness error follows. |  |  |
| max2_signature | `let f: int = max2` where max2 is an unannotated `ord` function: E0301 "expected int, found fn(a, a) -> a where ord a", with the annotation label. |  |  |
| missing_constraint | Function annotated with type variable `a` uses `>` without `ord`: E0319 "a needs ord here" at the operator, with a label at the declaration and the fix to add `where ord a`. |  |  |
| missing_constraint_extend | Function with `where eq a` uses `>`: E0319 "a needs ord here"; the eq constraint does not give ord, and the fix adds `ord a` to the existing clause. |  |  |
| missing_field | Unannotated `x_of(p)` reads `p.x`, but the caller passes `{y = 1.0}`: E0312 "{y: float} has no field `x`" at the access, with a label at the record literal. |  |  |
| missing_field_update | Record update `{p with z = 1}` names a field `z` the record does not have: E0312 "{x: float, y: float} has no field `z`" at the update. |  |  |
| missing_file | `check --json nope.kl` on a missing file: one E0001 "file not found" JSON diagnostic at 1:1 and files_checked 0; the JSON form of the missing-file error. |  |  |
| missing_file_text | `check nope.kl` on the same missing file in text form: a single line `nope.kl:1:1: error[E0001]: file not found`; the text form of missing_file, only the output format differs. |  |  |
| no_item | `shapes.nope` names an item the package does not have: E0210 "package `shapes` has no item `nope`" at the access, with the label "not defined in this package". |  |  |
| non_pub_item | `shapes.helper()` calls a non-pub function of an imported package: E0208 "`helper` is not pub" at the call, with a label at the declaration in the package file. |  |  |
| not_a_function | `n(1)` where `n` is an int, checked with `--json`: one E0303 diagnostic "called value is not a function, found int" with its span and no labels. |  |  |
| not_a_package | `print(shapes)` uses a package as a value: E0211 "`shapes` is a package, not a value"; `n.x` on an int in the same program gives E0301 "expected a record with field x, found int". |  |  |
| old_style_prop | `background` on a Box, a removed prop name rather than a misspelling: E0306 "`Box` has no prop `background`" with the label at the name. |  |  |
| on_hover_ok | Column with `on_hover = fn(h) print(h)`, a handler taking a bool and returning unit: valid, no diagnostics and no stdout, the baseline for on_hover. |  |  |
| on_hover_wrong_type | `on_hover = fn(n) n + 1` returns an int where the handler must return unit: E0301 "expected fn(bool) -> ()", with the label at the operand of the body. |  |  |
| on_key_ok | `on_key = fn(k) k.name == "Escape" and not k.ctrl` returns a bool and reads fields of the key record: valid, no diagnostics, no stdout. |  |  |
| on_key_wrong_type | `on_key` handler whose body is a `print` returns unit, not bool: E0301 that spells out the full key record type, with the label at the body. |  |  |
| one_item_tuple_forms | One-item tuple type `(int,)` in a parameter and one-item pattern `let (a,) = (1, 2)`: E0108 "there are no 1-tuples" twice with fixes, then E0301 "expected (a), found (int, int)". |  |  |
| opacity_outside | `opacity = 1.5` lies outside 0.0 to 1.0: E0331 "must be between 0.0 and 1.0" with the label and the note that a computed value is clamped. |  |  |
| option_or_else_value | `option.or_else(Some(1), Some(2))` passes an option where a function is expected: E0301 "expected fn() -> Option[int], found Option[int]". |  |  |
| ord_nested_record | Tuple comparison `(1, {x = 1}) < (1, {x = 2})` gives E0310 "{x: int} does not support <" for the record inside the tuple, with the ord label at the operator. |  |  |
| ord_record | `{x = 1} < {x = 2}` gives E0310 "{x: int} does not support <" with the ord label; the record rule of ord_nested_record without the tuple. |  |  |
| padding_negative | `padding_left = -4px` and `gap = -1px` each give E0329 "cannot be negative", with the label and the note that padding and gap are 0px or more. |  |  |
| panel_no_margin_side | `margin_x` on a `Panel` gives E0306 "`Panel` has no prop `margin_x`" with the note "did you mean `margin`" and a rename fix. |  |  |
| panel_ok | Panel with position, margin, keyboard Exclusive, exclusive_zone, an on_key handler and a Text child: valid, no diagnostics, no stdout. |  |  |
| panel_wrong_keyboard | `keyboard = "on_demand"` as a string instead of the Keyboard enum: E0301 "expected Keyboard, found string" at the value. |  |  |
| pipe_piped_value | A pipe of `5` into `array.insert(1, 2)` passes an int where the function takes an array: E0301 "expected [a], found int" at the piped value. |  |  |
| pipe_stage_argument | Piping `[1]` into `array.insert(0, "x")`: the piped array is fine, the explicit argument `"x"` gives E0301 "expected int, found string" with the label at the parameter. |  |  |
| pipe_wrong_callee | `5` piped into the int literal `3` used as the callee: E0303 "called value is not a function, found int" at the pipe. |  |  |
| place_in_row | `place` on a Box that is a child of a Row gives E0330 "only works on a child of a Box", with the note to put the child in a Box; `x` on a Text inside an `if` in a Row gives the same error. |  |  |
| popup_ok | Popup in a Box with placement Above, align End, offset, an on_dismiss handler and a Text child: valid, no diagnostics, no stdout. |  |  |
| popup_wrong_placement | `placement = "below"` as a string instead of Placement: E0301 "expected Placement, found string" at the value. |  |  |
| prop_closest | Two misspelled props `paddng` and `radus` on a Box give E0306 each, with the notes "did you mean padding" and "did you mean radius" and rename fixes. |  |  |
| prop_closest_json | Same program as prop_closest under `--json`: two E0306 JSON diagnostics, each with the closest-name note and a fix holding a text edit; the JSON form of the suggestion. |  |  |
| prop_twice | `padding` set twice on one Box gives E0306 "prop `padding` is set twice" with the label "set again here". |  |  |
| property_in_control_flow | A property `text = "a"` inside an `if` in an element gives E0113 "a property is not allowed inside if, for or match in an element". |  |  |
| range_ord | `range(0, 1) < range(0, 2)` gives E0310 "Range does not support <" with the ord label at the operator. |  |  |
| re_eq | `a == re.compile("a")` on a `Result[Regex, string]` gives E0310 "Regex does not support ==" with the eq label at the operator. |  |  |
| re_json_encode | `json.encode(re.compile("a"))` gives E0310 "Regex does not support serde" with the note about JSON values; the regex case of json_encode_function. |  |  |
| reactive_ok | Component with `state count`, `derived twice = count * 2` and a closure that writes count with `+=`: valid, no diagnostics, no stdout; the reactive baseline. |  |  |
| reactive_outside_component | `derived` inside an `if` in a component body and `state` in `main`: two E0325 errors "only the body of a component declares state and derived values". |  |  |
| reactive_written_in_body | `count += 1` written directly in a component body gives E0326 "cannot write `count` in the body of its component", with labels at the write and at the state declaration. |  |  |
| recursive_fn | Recursive enum `Chain` with a function field `step`: `Stop == Stop` gives E0316 "functions cannot be compared" with the eq label, because the enum contains a function. |  |  |
| removed_button | `Button { ... }` is removed: E0217 "`Button` is not an element" with the note that a button is a Box with on_click and the hover and pressed blocks. |  |  |
| removed_motion_import | `import "kachel/motion"` names a removed package: E0207 "unknown package `kachel/motion`" with the note that a value glides with `~`. |  |  |
| removed_style_import | `import "kachel/style"` names a removed package: E0207 "unknown package `kachel/style`" with the note that the look is written as properties. |  |  |
| removed_style_prop | `style = []` on a Box gives E0306 "`Box` has no prop `style`" with the note that the look is written as properties; the removed-prop case of old_style_prop. |  |  |
| rigid_row_too_general | Annotation with a record row variable `r`, `{x: float, r}`, is too general: `p.y` needs a field y (E0318), and returning `p` as `{x: float}` drops the row (E0318); two errors. |  |  |
| rigid_too_general | `fn first(x: a): a` returns `1` where `a` must be any type: E0318 "the annotation says `a` can be any type, but this requires int", with the label at the declaration. |  |  |
| row_eq | `r == r and r.x == 1` infers a row function with `eq r`; `let f: int = same_x` gives E0301 that names the function type and its eq constraint. |  |  |
| row_type_in_message | Unannotated `norm` using `p.x` and `p.y` in `math.sqrt`; `let f: int = norm` gives E0301 naming a function type whose record parameter has a row variable `r` after the fields. |  |  |
| row_vars_two | Two row-typed parameters `a.x` and `b.y` sharing the result type: E0301 names two row variables, `r` and `r2`, and `where num a` in the message. |  |  |
| sample_bar | `check ../../../../examples/bar` checks the repo's sample bar, outside this case directory; it is accepted without a diagnostic: empty stdout, exit 0. |  |  |
| scheme_fn_compare | Generic `same(a, b) a == b` called with `inc`: E0316 at the call with the eq label inside the generic body and a label at the argument. |  |  |
| shadow_options_not_literal | `Shadow(o)` where `o` is the record `{y = 4px}`, missing the other option fields: E0301 "expected {blur, color, spread, x, y}, found {y: Length}" at the argument. |  |  |
| shadow_unknown_option | `Shadow({blurr = 8px})` misspells an option: E0332 "`Shadow` has no option `blurr`" with the list of options and the note "did you mean `blur`". |  |  |
| std_arity_map_option | `Map[int]`, `Option[int, int]` and `Range[int]` have the wrong number of type arguments: three E0315 errors, each with the expected and found counts. |  |  |
| string_plus | `"a" + "b"` gives E0310 "string does not support +" with the note to use `..` and a fix that replaces + with `..`. |  |  |
| syntax_recovery | Two syntax errors: `$` in an expression gives E0103 "unexpected character `$`"; `let y 2` gives E0101 "expected `=`, found integer `2`"; the parser recovers and reports both. |  |  |
| syntax_recovery_fn_type | Two functions with `let x 1` and `let y 2` (E0101 each), with a function-type annotation between them: checks that recovery goes on past the annotation into the next function. |  |  |
| syntax_recovery_items | Checked with `--json`: an `end` after `a +` gives E0101 "expected expression, found `end`", and `let = b` gives E0101 "expected identifier"; checks recovery between items in JSON. |  |  |
| syntax_recovery_loop | `let x 1` in a function with a `while` loop and `let y 2` in another: E0101 twice; checks that recovery continues past a while loop. |  |  |
| syntax_recovery_loop_depth | `let = 1` inside a while, `break` in a function outside any loop, and `break` in a top-level `let` do: one E0101 and two E0105; checks loop depth after recovery. |  |  |
| syntax_recovery_loop_depth_let | Like syntax_recovery_loop_depth without the `break` in the second function: E0101 for `let = 1` and one E0105 for `break` in the top-level `let g = do`; checks loop depth at top level. |  |  |
| test_duplicate_name | Two `test "same"` blocks: E0202 "test \"same\" is already defined" at the second, with the label at the first. |  |  |
| text_box_props_ok | Text with on_click, padding_x, margin, min_width, grow, radius, paint with `~ Smooth` and a hover block: a valid mix of Text props, no diagnostics, no stdout. |  |  |
| text_no_gap | `gap = 4px` on a Text gives E0306 "`Text` has no prop `gap`"; gap is a Box or Row prop, not a text prop. |  |  |
| tilde_chained | `10px ~ Smooth ~ Bouncy` chains two motions: E0327 "`~` does not chain" at the second tilde, with the note to write one motion. |  |  |
| tilde_in_block | Motions `~` inside `hover` and `pressed` blocks on width, opacity and scale: valid, no diagnostics. |  |  |
| tilde_in_block_no_glide | `weight = 700 ~ Smooth` inside a `hover` block: E0335 "`weight` does not glide", because an int property changes at once; tilde_no_glide with the same error inside a block. |  |  |
| tilde_in_component_prop | `Label { w = 10px ~ Smooth }` puts a motion on a component argument: E0327 "animates a property of an element or an argument of a paint", with the note to write it at the property. |  |  |
| tilde_in_derived | `derived w = 200px ~ Bouncy`: a motion on a derived value gives E0327 with the same note as the other not-a-property case. |  |  |
| tilde_in_function | `200px ~ Bouncy` as the return value of a function gives E0327 "not the value of an element's property" at the motion. |  |  |
| tilde_no_glide | `weight = 700 ~ Smooth` directly on a Text gives E0335 "`weight` does not glide"; the element-level form of tilde_in_block_no_glide. |  |  |
| tilde_not_motion | `width = 10px ~ 3` uses an int as the motion: E0301 "expected Motion, found int" at the right side. |  |  |
| tilde_ok | Motions `~ Bouncy`, `~ Ease(150ms)`, `~ Delay(50ms, Linear(100ms))` and `~ Smooth` on width, opacity, color and paint, one with an if-expression: valid, no diagnostics. |  |  |
| tilde_on_gradient_arg | `Gradient(Down ~ Smooth, ...)` puts a motion on a gradient argument: E0327 "not the value of an element's property", with the note to write it at the property. |  |  |
| tilde_paint_args_ok | Motions on paint arguments `Fill(... ~ Smooth)` and `BorderLeft(2px ~ Bouncy, ...)`, and on the paint list `~ Ease(200ms)`: valid, no diagnostics, the allowed paint motions. |  |  |
| tilde_parse_recovers | `width = 10px ~ )` and `width = 1px )` in two components: E0101 "expected expression, found `)`" and "expected `}`, found `)`"; the parser recovers in each. |  |  |
| top_level_destructure | `let (a, b) = (1, 2)` at top level gives E0101 "a top-level `let` binds one name: destructuring is not supported yet". |  |  |
| try_in_test | `try half(2)` inside a `test` block gives E0322 "try needs a function that returns Option or Result"; a test block is not a function. |  |  |
| try_result_error | `try parse(n)` returns an `Err` of type string in a function whose result is `Result[int, int]`: E0301 at the value, with labels at the annotation and at the string. |  |  |
| try_top_level | `let quarter = try half(4)` at top level gives E0322; a top-level let is not a function, so it is the top-level form of try_in_test. |  |  |
| try_wrong_return | `try half(n)` inside `plain`, which returns `int`, gives E0322 with the label at the annotation and the note that the function must return Option. |  |  |
| tuple_one_element | `(1,)` as a value gives E0108 "there are no 1-tuples" with the note to write (x) for grouping and a fix that removes the comma. |  |  |
| type_arguments | `Option[int, int]` as a parameter type gives E0315 "expected 1, found 2" at the type; the arity rule of std_arity_map_option for a user annotation. |  |  |
| type_mismatch | `let x: int = true` and `if 1 then` give E0301 each: the annotation label for the first, the `if` label for the second, bool and int both ways. |  |  |
| unannotated_no_warnings | Functions with no annotations, `add(a, b)` and `pick(xs, first)`, called with mixed types: no diagnostics, no warnings and no stdout, exit 0; the SPEC 6.2 rule. |  |  |
| undefined_name | `print(totl)` with a misspelled name, checked with `--json`: one E0201 "undefined name `totl`" with span and the label "not defined in this scope". |  |  |
| unit_mismatch | `8px + 200ms`, `8px + 1` and `let d: Duration = 3px` each give E0301 with a unit label: Length expected, Duration expected, int found. |  |  |
| unit_ord | `() < ()` gives E0310 "() does not support <" with the ord label at the operator; the unit type has no order. |  |  |
| unknown_package | `import "nowhere"` gives E0207 "unknown package `nowhere`" with the note that the lookup path is `./nowhere`. |  |  |
| unknown_type_name | `fn size(s: Shape)` with no enum `Shape` gives E0215 "unknown type name `Shape`" at the annotation, with the label "no enum of this name". |  |  |
| unknown_unit | `8pt` and `3em` use units that are not px, ms or s: E0109 "unknown unit" for each, the message naming the known units. |  |  |
| unknown_variant | `Option.Foo` names a variant the enum does not have: E0214 "enum `Option` has no variant `Foo`" at the variant, with the label "not a variant of this enum". |  |  |
| unqualified_import | `area(3)` calls an imported function without its package name: E0201 "undefined name `area`" with the fix to write `shapes.area`. |  |  |
| unreadable_file | A file whose bytes are not valid UTF-8, given on the command line: E0005 "cannot read source file: not valid UTF-8" at 1:1; text form. |  |  |
| unreadable_source | The same invalid UTF-8 file found by directory discovery, checked with `--json`: one E0005 diagnostic with file `./main.kl` and files_checked 1; the JSON form. |  |  |
| unterminated_string | A string literal that does not end on its line gives E0104 "unterminated string" at the opening quote, with the note that a string ends on the line where it starts. |  |  |
| update_changes_type | Record update `{p with x = "s"}` changes field `x` from float to string: E0314 "update changes the type of `x` from float to string", with the label at the original field. |  |  |
| var_outside_fn | `var x = 1` at top level gives E0106 "`var` outside a function body" at the start of the file. |  |  |
| variant_field_count | Pattern `Circle(r, extra)` for a one-field variant: E0403 "variant `Circle` has 1 field, the pattern has 2" at the pattern, with the label "1 field expected". |  |  |
| where_clause | `let f: int = add` where `add` has `where num a`: E0301 "expected int, found fn(a, a) -> a where num a", with the annotation label. |  |  |
| where_order | Function with constraints `num a, ord a, eq b`: E0301 prints them in that order in the function type; checks the printed order of constraints. |  |  |
| where_unknown_constraint | `where printable a` names a constraint that does not exist: E0101 "expected a constraint (num, eq, ord, hash, serde or show), found `printable`" at the name. |  |  |
| wrong_arg_count | `add(1)` calls a two-parameter function with one argument: E0302 "expected 2 arguments, found 1" at the call. |  |  |
