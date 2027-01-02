//! Leak tests of the collections on the JIT (ADR 0047), from Kachel source: arrays grown in loops, nested arrays, records
//! and closures in arrays, maps, ranges and `for` with `break` and an early `return`, updates of shared and unshared
//! arrays, and a panic in a loop body. Each run must leave no object alive that it did not find (plain reference
//! counting, ADR 0043). The expected output is what the interpreter prints for the same program.

use crate::{on_program_stack, Compiled, JitError};
use kachel_ir::{lower, monomorphize, Panic, Ty};
use kachel_rt::live_objects;
use kachel_sema::{analyze, Arg};

/// Compiles `source` (a `main.kl` of the program) and runs it on the JIT. Returns the output, or the panic. The objects
/// alive before the run are counted, and the run must leave the same number alive.
fn run_source(name: &str, source: &str) -> Result<String, Panic> {
    let dir = std::env::temp_dir().join(format!("kachel-jit-source-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let path = dir.join("main.kl");
    std::fs::write(&path, source).expect("the program can be written");
    let analysis = analyze(&[Arg { display: "main.kl".into(), path }]).expect("the program can be read");
    assert!(
        analysis.diagnostics.is_empty(),
        "the program has diagnostics: {:?}",
        analysis.diagnostics.first().map(|d| d.message.clone())
    );
    let program = lower(&analysis);
    let main = program.main.expect("the program has a main");
    let mono = monomorphize(&program, &[main]);
    let _ = std::fs::remove_dir_all(&dir);

    // The counter of live objects is per thread (kachel-rt), and the run happens on its own program thread, so the
    // objects of the run are counted there; the compiled program's literals are counted on this thread once it is dropped.
    let caller_start = live_objects();
    let compiled = match Compiled::compile(&mono) {
        Ok(compiled) => compiled,
        Err(other) => panic!("the JIT refuses `{name}`: {other:?}"),
    };
    let mut out: Vec<u8> = Vec::new();
    let (result, live_in_run) = on_program_stack(|| {
        let result = compiled.run_here(main, &mut out);
        (result, live_objects())
    });
    drop(compiled);
    assert_eq!(live_in_run, 0, "the run of `{name}` leaves objects alive");
    assert_eq!(live_objects(), caller_start, "the compiled program of `{name}` leaves objects alive");
    result.map(|()| String::from_utf8(out).expect("the output is text"))
}

#[test]
fn grown_nested_and_shared_arrays_release_every_object() {
    let source = "\
pub fn main()
  var rows = []
  for i in range(0, 20) do
    rows = append(rows, [{n = i, s = \"row {i}\"}, {n = i * 2, s = \"x\"}])
  end
  var copy = rows
  rows[3][0] = {n = 99, s = \"changed\"}
  rows[4][1].s = \"edited\"
  print(len(rows))
  print(rows[3][0].s)
  print(copy[3][0].s)
  print(rows[4][1])
end
";
    assert_eq!(run_source("arrays", source).expect("no panic"), "20\nchanged\nrow 3\n{n = 8, s = \"edited\"}\n");
}

#[test]
fn closures_in_arrays_and_maps_release_their_environments() {
    let source = "\
import \"std/map\"

pub fn main()
  var fs = []
  for i in range(0, 3) do
    fs = append(fs, fn() \"f{i}\" end)
  end
  print(fs[2]())
  var m = map.new()
  for i in range(0, 20) do
    m = map.insert(m, \"k{i}\", [i, i + 1])
  end
  m = map.insert(m, \"k3\", [0])
  print(map.len(m))
  for (k, v) in m do
    if k == \"k4\" then
      print(v)
    end
  end
end
";
    assert_eq!(run_source("closures", source).expect("no panic"), "f2\n20\n[4, 5]\n");
}

#[test]
fn ranges_break_and_early_return_release_the_iterated_objects() {
    let source = "\
import \"std/str\"

fn first_long(words: [string]): string
  for w in words do
    if str.len(w) > 3 then
      return w
    end
  end
  \"none\"
end

pub fn main()
  var seen = 0
  for i in range(0, 100) do
    if i == 5 then
      break
    end
    seen = seen + 1
  end
  print(seen)
  print(first_long([\"ab\", \"abcd\", \"abcdef\"]))
  print(first_long([\"x\"]))
  for w in [\"one\", \"three\"] do
    if w == \"one\" then continue end
    print(w)
  end
end
";
    assert_eq!(run_source("loops", source).expect("no panic"), "5\nabcd\nnone\nthree\n");
}

#[test]
fn updates_of_shared_and_unshared_arrays_keep_the_values_apart() {
    let source = "\
pub fn main()
  var a = [\"a\", \"b\"]
  let kept = a
  a[0] = \"z\"
  a[1] = a[0] .. \"!\"
  print(a)
  print(kept)
  var grid = [[\"p\"], [\"q\"]]
  let row = grid[1]
  grid[1][0] = \"r\"
  print(grid)
  print(row)
  var fresh = [\"x\"]
  fresh[0] = \"y\"
  print(fresh)
end
";
    assert_eq!(
        run_source("updates", source).expect("no panic"),
        "[\"z\", \"z!\"]\n[\"a\", \"b\"]\n[[\"p\"], [\"r\"]]\n[\"q\"]\n[\"y\"]\n"
    );
}

#[test]
fn a_panic_in_a_loop_body_releases_the_objects_of_the_frames() {
    let source = "\
import \"std/str\"

pub fn main()
  var names = []
  for i in range(0, 10) do
    names = append(names, \"n{i}\")
  end
  var total = 0
  for i in range(0, 11) do
    let picked = names[i]
    print(picked)
    total = total + str.len(picked)
  end
  print(total)
end
";
    let panic = run_source("panic", source).expect_err("the index 10 is out of bounds");
    assert_eq!(panic.code, "E0503");
    assert_eq!(panic.message, "index 10 out of bounds for length 10");
}

#[test]
fn built_ins_as_values_and_unit_values_print_as_the_interpreter_does() {
    let source = "\
pub fn main()
  let f = assert
  f(true)
  print(\"ok\")
  print(show(print))
  print(show(()))
  print(())
  print(() == ())
  print(() != ())
end
";
    assert_eq!(run_source("builtin_values", source).expect("no panic"), "ok\n<fn>\n()\n()\ntrue\nfalse\n");
}

#[test]
fn a_panic_of_a_built_in_value_is_reported_at_the_call_in_its_caller() {
    // The call is the last expression (a tail call on the JIT), then a call that is not in tail position: the interpreter
    // reports both at `main`, where the call is (`Machine::invoke`).
    let tail = "\
pub fn main()
  let f = assert
  print(\"a\")
  f(1 == 2)
end
";
    let panic = run_source("assert_value_tail", tail).expect_err("the assertion fails");
    assert_eq!((panic.code, panic.message.as_str()), ("E0504", "assertion failed"));
    let functions: Vec<&str> = panic.stack.iter().map(|f| f.function.as_str()).collect();
    assert_eq!(functions, ["main"]);

    let not_tail = "\
pub fn main()
  let f = assert
  f(false)
  print(\"after\")
end
";
    let panic = run_source("assert_value_call", not_tail).expect_err("the assertion fails");
    let functions: Vec<&str> = panic.stack.iter().map(|f| f.function.as_str()).collect();
    assert_eq!(functions, ["main"]);
}

#[test]
fn regex_values_in_loops_release_every_object() {
    // Each iteration compiles a pattern, so the regex objects are made and released inside the loop; the error path
    // makes an `Err` whose message is a string.
    let source = r#"
import "std/re"
import "std/result"

pub fn main()
  var hits = 0
  var errors = 0
  for i in range(0, 20) do
    let single = result.unwrap(re.compile("^n\\d$"))
    if re.is_match(single, "n{i}") then
      hits = hits + 1
    end
    if result.is_err(re.compile("(")) then
      errors = errors + 1
    end
  end
  print(hits)
  print(errors)
  let pair = result.unwrap(re.compile("(\\w)=(\\d+)"))
  print(re.captures(pair, "k=7"))
  print(re.replace(pair, "a=1 b=2", "$2=$\{1}"))
end
"#;
    assert_eq!(
        run_source("regex_loop", source).expect("no panic"),
        "10\n20\nSome([Some(\"k=7\"), Some(\"k\"), Some(\"7\")])\n1=a 2=b\n"
    );
}

#[test]
fn decoded_json_in_loops_releases_every_object_and_every_decode_error() {
    // Every fifth text is invalid for the record: its decode is an `Err` (a message string), the others an `Ok` record
    // with an array and an option. The texts and the results are released each iteration.
    let source = r#"
import "std/json"
import "std/result"

type Item = {id: int, tags: [string], note: Option[string]}

pub fn main()
  var ok = 0
  var failed = 0
  for i in range(0, 20) do
    var text = "\{\"id\": {i}, \"tags\": [\"a\", \"b\"]}"
    if i % 5 == 0 then
      text = "\{\"id\": \"x\", \"tags\": []}"
    end
    let decoded: Result[Item, string] = json.decode(text)
    if result.is_ok(decoded) then
      ok = ok + 1
    else
      failed = failed + 1
    end
  end
  print(ok)
  print(failed)
  let last: Result[Item, string] = json.decode("\{\"id\": 7, \"tags\": [\"z\"]}")
  print(last)
  let bad: Result[Item, string] = json.decode("\{\"id\": \"x\", \"tags\": []}")
  print(bad)
end
"#;
    assert_eq!(
        run_source("json_loop", source).expect("no panic"),
        "16\n4\nOk({id = 7, note = None, tags = [\"z\"]})\nErr(\"$.id: expected int, got string\")\n"
    );
}

#[test]
fn an_instance_with_an_open_type_variable_is_refused_and_never_compiled_as_unit() {
    // Monomorphization closes the variables of an instance to `unit` (the interpreter's rule), so an open variable can
    // only reach the JIT from a broken mono program: the JIT refuses it (E0017) and does not compile it as `unit` (70-D).
    let source = "pub fn main()\n  print(1)\nend\n";
    let dir = std::env::temp_dir().join(format!("kachel-jit-open-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let path = dir.join("main.kl");
    std::fs::write(&path, source).expect("the program can be written");
    let analysis = analyze(&[Arg { display: "main.kl".into(), path }]).expect("the program can be read");
    assert!(analysis.diagnostics.is_empty(), "the program has diagnostics");
    let program = lower(&analysis);
    let main = program.main.expect("the program has a main");
    let mut mono = monomorphize(&program, &[main]);
    let _ = std::fs::remove_dir_all(&dir);
    let instance = mono.entry(main).expect("main has an instance");
    mono.instances[instance].func.body.ty = Ty::Var(9).into();
    match Compiled::compile(&mono) {
        Err(JitError::Unsupported { what, .. }) => {
            assert_eq!(what, "an unresolved type in main", "the refusal names the function")
        }
        Ok(_) => panic!("the JIT compiled an open type variable"),
        Err(other) => panic!("the JIT must refuse an open type variable, got {other:?}"),
    }
}

#[test]
fn moves_of_last_uses_give_the_same_values_and_release_every_object() {
    // `join(s, s)`: the first read of `s` duplicates, the second moves. `t` is read and reassigned in the loop, and read
    // after it. `u` is read in one branch of an `if` and again after it.
    let source = "\
fn join(a: string, b: string): string
  \"{a}{b}\"
end

pub fn main()
  let s = \"ab\"
  print(join(s, s))
  var t = \"x\"
  var i = 0
  while i < 3 do
    print(t)
    t = \"{t}y\"
    i = i + 1
  end
  print(t)
  let u = \"u\"
  if i > 2 then print(u) else print(\"{u}!\") end
  print(u)
end
";
    let out = run_source("moves", source).expect("the program does not panic");
    assert_eq!(out, "abab\nx\nxy\nxyy\nxyyy\nu\nu\n");
}

#[test]
fn record_updates_in_place_replace_the_old_fields_and_copy_a_shared_record() {
    // Each update of the unshared record replaces the string field `a`, which reads the record first: the old string is
    // released, and the record is kept. After `q = p` the record is shared, so the update copies it and `q` keeps `b`.
    let source = "\
pub fn main()
  var p = {a = \"one\", b = \"two\"}
  var i = 0
  while i < 3 do
    p = {p with a = \"{p.a}{i}\"}
    i = i + 1
  end
  let q = p
  p = {p with b = \"shared\"}
  print(p.a)
  print(p.b)
  print(q.b)
end
";
    let out = run_source("record_in_place", source).expect("the program does not panic");
    assert_eq!(out, "one012\nshared\ntwo\n");
}

#[test]
fn writes_of_string_elements_release_each_old_string() {
    // Each write replaces a string of an unshared array (73-A, the inline element write): the old string is released,
    // which the leak check of `run_source` verifies, and the array holds the last write to each slot.
    let source = r#"
pub fn main()
  var names = ["a", "b", "c"]
  for i in range(0, 1000) do
    names[i % 3] = "n{i}"
  end
  print(names)
end
"#;
    assert_eq!(run_source("string_writes", source).expect("no panic"), "[\"n999\", \"n997\", \"n998\"]\n");
}

#[test]
fn writes_to_a_shared_array_of_strings_copy_it_and_keep_the_alias() {
    let source = r#"
pub fn main()
  var names = ["a", "b"]
  let kept = names
  names[1] = "changed"
  names[0] = names[1] .. "!"
  print(names)
  print(kept)
end
"#;
    assert_eq!(
        run_source("shared_string_writes", source).expect("no panic"),
        "[\"changed!\", \"changed\"]\n[\"a\", \"b\"]\n"
    );
}

#[test]
fn several_writes_after_a_shared_array_is_copied_update_the_copy_and_keep_the_alias() {
    // The first write copies the shared array (the variable's copy is unique afterwards), and the later writes go to
    // that copy, each releasing the string it replaces; the alias keeps the original strings. The leak check of
    // `run_source` verifies that every string is released.
    let source = r#"
pub fn main()
  var names = ["a", "b", "c"]
  let alias = names
  names[0] = "x"
  names[1] = "y{names[0]}"
  names[2] = names[1]
  names[0] = "z"
  print(names)
  print(alias)
end
"#;
    assert_eq!(
        run_source("shared_array_then_writes", source).expect("no panic"),
        "[\"z\", \"yx\", \"yx\"]\n[\"a\", \"b\", \"c\"]\n"
    );
}

#[test]
fn several_updates_after_a_shared_record_is_copied_update_the_copy_and_keep_the_alias() {
    // The first update copies the shared record; the variable's record is unique afterwards, so the later updates replace
    // its fields in place. The alias keeps the original fields. The leak check of `run_source` verifies the releases.
    let source = r#"
pub fn main()
  var p = {a = "one", b = "two"}
  let alias = p
  p = {p with a = "x"}
  p = {p with b = "y{p.a}"}
  p = {p with a = "z"}
  print(p.a)
  print(p.b)
  print(alias.a)
  print(alias.b)
end
"#;
    assert_eq!(run_source("shared_record_then_updates", source).expect("no panic"), "z\nyx\none\ntwo\n");
}

#[test]
fn writes_of_records_into_an_array_replace_every_word() {
    // A record element has a string word and an integer word; the old record is released as a whole, and the alias
    // taken before the write keeps the old one.
    let source = r#"
pub fn main()
  var rows = [{n = 1, s = "one"}, {n = 2, s = "two"}]
  let before = rows[0]
  rows[0] = {n = 10, s = "ten"}
  rows[1] = {n = rows[0].n + 1, s = rows[0].s}
  print(rows[0].n)
  print(rows[0].s)
  print(rows[1].n)
  print(rows[1].s)
  print(before.n)
  print(before.s)
end
"#;
    assert_eq!(run_source("record_writes", source).expect("no panic"), "10\nten\n11\nten\n1\none\n");
}

#[test]
fn an_out_of_bounds_write_panics_with_the_index_message_and_releases_the_value() {
    // The value is evaluated first (an interpolated string, a fresh object); the panic must release it, which the leak
    // check of `run_source` verifies. The same message as the interpreter's, for a large and for a negative index.
    let above = r#"
pub fn main()
  var names = ["a", "b", "c"]
  names[3] = "v{len(names)}"
  print(names)
end
"#;
    let panic = run_source("write_above", above).expect_err("the index 3 is out of bounds");
    assert_eq!(panic.code, "E0503");
    assert_eq!(panic.message, "index 3 out of bounds for length 3");

    let below = r#"
pub fn main()
  var names = ["a", "b", "c"]
  names[-1] = "w{len(names)}"
  print(names)
end
"#;
    let panic = run_source("write_below", below).expect_err("the index -1 is out of bounds");
    assert_eq!(panic.code, "E0503");
    assert_eq!(panic.message, "index -1 out of bounds for length 3");
}
