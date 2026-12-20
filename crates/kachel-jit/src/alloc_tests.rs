//! Allocation counts of the JIT (ADR 0054, point 6): the heap objects a run allocates, counted on its program thread with
//! `kachel_rt::allocations`. The counts of a loop are the difference of two runs of the same program, one with the loop's
//! body and one without, so that the cost of the setup cancels out. Each program also checks its output and leaves no
//! object alive (the leak check of `source_tests`).

use crate::{on_program_stack, Compiled};
use kachel_ir::{lower, monomorphize, Panic};
use kachel_rt::{allocations, live_objects, retains};
use kachel_sema::{analyze, Arg};

/// Compiles `source` (a `main.kl`), runs it on the JIT, and returns its output, the number of heap objects the run
/// allocated, and the number of references it added (`retains`). The run must leave no object alive that it did not find.
fn run_counting(name: &str, source: &str) -> (Result<String, Panic>, u64, u64) {
    let dir = std::env::temp_dir().join(format!("kachel-jit-alloc-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let path = dir.join("main.kl");
    std::fs::write(&path, source).expect("the program can be written");
    let analysis = analyze(&[Arg { display: "main.kl".into(), path }]).expect("the program can be read");
    assert!(analysis.diagnostics.is_empty(), "the program has diagnostics: {:?}", analysis.diagnostics.first().map(|d| d.message.clone()));
    let program = lower(&analysis);
    let main = program.main.expect("the program has a main");
    let mono = monomorphize(&program, &[main]);
    let _ = std::fs::remove_dir_all(&dir);

    let caller_start = live_objects();
    let compiled = Compiled::compile(&mono).unwrap_or_else(|other| panic!("the JIT refuses `{name}`: {other:?}"));
    let mut out: Vec<u8> = Vec::new();
    let (result, allocated, retained, live_in_run) = on_program_stack(|| {
        let before = allocations();
        let before_retains = retains();
        let result = compiled.run_here(main, &mut out);
        (result, allocations() - before, retains() - before_retains, live_objects())
    });
    drop(compiled);
    assert_eq!(live_in_run, 0, "the run of `{name}` leaves objects alive");
    assert_eq!(live_objects(), caller_start, "the compiled program of `{name}` leaves objects alive");
    (result.map(|()| String::from_utf8(out).expect("the output is text")), allocated, retained)
}

/// The output of a run that must succeed, and the objects it allocated.
fn output_and_allocations(name: &str, source: &str) -> (String, u64) {
    let (result, allocated, _) = run_counting(name, source);
    (result.expect("the program does not panic"), allocated)
}

/// The output of a run that must succeed, and the references it added.
fn output_and_retains(name: &str, source: &str) -> (String, u64) {
    let (result, _, retained) = run_counting(name, source);
    (result.expect("the program does not panic"), retained)
}

/// A loop of `n` comparisons of two string locals (`a == b`): the operands are only looked at, so the loop adds no
/// reference to the strings (ADR 0054, 67-C point 1).
fn string_comparison_program(n: usize) -> String {
    format!(
        "pub fn main()\n\
         \x20 let a = \"x\"\n\
         \x20 let b = \"x\"\n\
         \x20 var same = 0\n\
         \x20 var i = 0\n\
         \x20 while i < {n} do\n\
         \x20   if a == b then same = same + 1 end\n\
         \x20   i = i + 1\n\
         \x20 end\n\
         \x20 print(same)\n\
         end\n"
    )
}

/// A loop of `n` calls of a function that only compares its two string parameters, with two string locals as the
/// arguments (ADR 0054, 67-C point 4): the function borrows its parameters, so the calls add no reference.
fn borrowing_call_program(n: usize) -> String {
    format!(
        "fn same(a: string, b: string): bool\n\
         \x20 a == b\n\
         end\n\
         \n\
         pub fn main()\n\
         \x20 let x = \"x\"\n\
         \x20 let y = \"x\"\n\
         \x20 var n = 0\n\
         \x20 var i = 0\n\
         \x20 while i < {n} do\n\
         \x20   if same(x, y) then n = n + 1 end\n\
         \x20   i = i + 1\n\
         \x20 end\n\
         \x20 print(n)\n\
         end\n"
    )
}

/// (67-C, step 3) A loop of calls of a function that borrows its string parameters adds no reference per call.
#[test]
fn a_loop_of_calls_to_a_borrowing_function_adds_no_reference() {
    const N: usize = 1000;
    let (out_without, retained_without) = output_and_retains("borrow_none", &borrowing_call_program(0));
    assert_eq!(out_without, "0\n");
    let (out_with, retained_with) = output_and_retains("borrow_all", &borrowing_call_program(N));
    assert_eq!(out_with, format!("{N}\n"), "the strings are equal, so each call counts");
    assert_eq!(retained_with - retained_without, 0, "the calls add references");
}

/// A loop that reads `xs[1]` (an int) and calls a borrowing helper with two string locals on each iteration.
fn index_and_borrowing_call_program(n: usize) -> String {
    format!(
        "fn same(a: string, b: string): bool\n\
         \x20 a == b\n\
         end\n\
         \n\
         pub fn main()\n\
         \x20 let s = \"x\"\n\
         \x20 let t = \"x\"\n\
         \x20 let xs = [1, 2, 3]\n\
         \x20 var n = 0\n\
         \x20 var i = 0\n\
         \x20 while i < {n} do\n\
         \x20   if xs[1] == 2 then\n\
         \x20     if same(s, t) then n = n + 1 end\n\
         \x20   end\n\
         \x20   i = i + 1\n\
         \x20 end\n\
         \x20 print(n)\n\
         end\n"
    )
}

/// (67-C, step 4) A loop that reads `xs[1]` and calls a borrowing helper with two string locals adds no reference: the
/// array is borrowed by its read, and the strings by the call.
#[test]
fn a_loop_reading_an_element_and_calling_a_borrowing_helper_adds_no_reference() {
    const N: usize = 1000;
    let (out_without, retained_without) = output_and_retains("index_call_none", &index_and_borrowing_call_program(0));
    assert_eq!(out_without, "0\n");
    let (out_with, retained_with) = output_and_retains("index_call_all", &index_and_borrowing_call_program(N));
    assert_eq!(out_with, format!("{N}\n"));
    assert_eq!(retained_with - retained_without, 0, "the loop adds references");
}

/// (67-C, step 3) A borrowing function used as a function value (its item wrapper releases the arguments the item
/// borrows) and called through the value, with an owned argument and a literal: the results are right and nothing leaks.
#[test]
fn a_borrowing_function_used_as_a_value_gives_right_results_and_leaks_nothing() {
    let source = "fn same(a: string, b: string): bool\n  a == b\nend\n\npub fn main()\n  let f = same\n  let x = \"x\"\n  let y = \"x\"\n  print(f(x, y))\n  print(f(\"a\", \"b\"))\n  print(f(x, \"x\"))\nend\n";
    let (out, _) = output_and_allocations("borrow_as_value", source);
    assert_eq!(out, "true\nfalse\ntrue\n");
}

/// (67-C, step 1) A loop that compares two string locals adds no reference per iteration: a comparison borrows its
/// operands. The count is the difference between the run with the loop and the run without it.
#[test]
fn a_loop_of_string_comparisons_of_locals_adds_no_reference() {
    const N: usize = 1000;
    let (out_without, retained_without) = output_and_retains("compare_none", &string_comparison_program(0));
    assert_eq!(out_without, "0\n");
    let (out_with, retained_with) = output_and_retains("compare_all", &string_comparison_program(N));
    assert_eq!(out_with, format!("{N}\n"), "the strings are equal");
    assert_eq!(retained_with - retained_without, 0, "the comparisons add references");
}

/// `n` appends to an unshared array, then `writes` element writes `xs[i] = i + 1` (from index 0), then the output.
fn array_program(n: usize, writes: usize) -> String {
    format!(
        "pub fn main()\n\
         \x20 var xs = []\n\
         \x20 var i = 0\n\
         \x20 while i < {n} do\n\
         \x20   xs = append(xs, 0)\n\
         \x20   i = i + 1\n\
         \x20 end\n\
         \x20 i = 0\n\
         \x20 while i < {writes} do\n\
         \x20   xs[i] = i + 1\n\
         \x20   i = i + 1\n\
         \x20 end\n\
         \x20 print(len(xs))\n\
         \x20 print(xs[0])\n\
         \x20 print(xs[{last}])\n\
         end\n",
        last = n - 1
    )
}

/// `n` updates of a boxed record (five fields, two of them strings, so it is not unboxed): `p = {p with x = p.x + 1}`.
fn record_update_program(n: usize) -> String {
    format!(
        "pub fn main()\n\
         \x20 var p = {{x = 0, a = \"a\", b = \"b\", c = \"c\", d = \"d\"}}\n\
         \x20 var i = 0\n\
         \x20 while i < {n} do\n\
         \x20   p = {{p with x = p.x + 1}}\n\
         \x20   i = i + 1\n\
         \x20 end\n\
         \x20 print(p.x)\n\
         end\n"
    )
}

/// (a) A loop of element writes to an unshared array of 1 000 000 elements allocates no object: the writes update the
/// array in place. The count is the difference between the run with the writes and the run without them.
#[test]
fn element_writes_to_an_unshared_array_allocate_nothing() {
    const N: usize = 1_000_000;
    let (out_without, allocated_without) = output_and_allocations("writes_none", &array_program(N, 0));
    assert_eq!(out_without, format!("{N}\n0\n0\n"), "the array holds zeros before the writes");
    let (out_with, allocated_with) = output_and_allocations("writes_all", &array_program(N, N));
    assert_eq!(out_with, format!("{N}\n1\n{N}\n"), "the writes change the elements");
    // Measured when this test was written: the array (its creation) is the only object of the run.
    assert_eq!(allocated_without, 1, "the array is the only object of the run without the writes");
    assert_eq!(allocated_with - allocated_without, 0, "the element writes allocate");
}

/// (b) Aliasing: after `let ys = xs`, a write to `xs` leaves `ys` with the old element.
#[test]
fn an_element_write_leaves_an_alias_with_the_old_value() {
    let source = "pub fn main()\n  var xs = [1, 2, 3]\n  let ys = xs\n  xs[0] = 9\n  print(xs[0])\n  print(ys[0])\nend\n";
    let (out, _) = output_and_allocations("array_alias", source);
    assert_eq!(out, "9\n1\n");
}

/// (b) Aliasing: after `let alias = p`, `{p with x = 9}` leaves `alias` (and `p`) with the old `x`.
#[test]
fn a_record_update_leaves_an_alias_with_the_old_value() {
    let source = "pub fn main()\n  let p = {x = 1, a = \"a\", b = \"b\", c = \"c\", d = \"d\"}\n  let alias = p\n  let q = {p with x = 9}\n  print(q.x)\n  print(alias.x)\n  print(p.x)\nend\n";
    let (out, _) = output_and_allocations("record_alias", source);
    assert_eq!(out, "9\n1\n1\n");
}

/// (c) The value of a loop of record updates: each iteration builds the new record.
#[test]
fn a_loop_of_record_updates_computes_the_last_value() {
    let (out, _) = output_and_allocations("record_loop_value", &record_update_program(1000));
    assert_eq!(out, "1000\n");
}

/// (c) A loop of 1000 `{p with x = ...}` on a boxed record. The unshared record is updated in place (ADR 0054, point 5),
/// so no iteration allocates.
#[test]
fn a_loop_of_record_updates_on_an_unshared_record_allocates_nothing() {
    const N: usize = 1000;
    let (_, allocated_without) = output_and_allocations("record_loop_none", &record_update_program(0));
    let (_, allocated_with) = output_and_allocations("record_loop_all", &record_update_program(N));
    assert_eq!(allocated_with - allocated_without, 0, "the record updates allocate");
}
