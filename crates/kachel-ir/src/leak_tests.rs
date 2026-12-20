//! The leak test of M3-08 (ADR 0036 "Interpreter (M3-08)", step G6): a whole program run without a shell through
//! `run_program` (the entry point of `kachel run`) must give back every heap object it allocates. The live-object
//! counter of `kachel_rt` is read before and after the run.

use crate::{lower, run_program, Clock, Fake, Program};
use kachel_sema::{analyze, Arg};

/// The whole program: arrays grown by `append` (below and above the unboxed threshold), records and tuples on both sides
/// of the threshold, closures capturing heap values, enums with payloads, maps and strings, in loops and in recursion.
const WHOLE: &str = r#"import "std/map"

enum Shape[a]
  Pair(a, a)
  Solo(a)
  Nothing
end

fn describe(s)
  match s
    Pair(x, y) => "pair {len(x)} {len(y)}"
    Solo(x) => "solo {len(x)}"
    Nothing => "nothing"
  end
end

fn grow(n)
  var xs = []
  var i = 0
  while i < n do
    xs = append(xs, i)
    i += 1
  end
  xs
end

fn adder(xs)
  fn(k) len(xs) + k end
end

fn build(n)
  if n == 0 then
    []
  else
    append(build(n - 1), {a = n, b = "s{n}", c = [n], d = n, e = [n, n]})
  end
end

fn pairs(n)
  if n == 0 then
    []
  else
    append(pairs(n - 1), ({x = n, y = "p{n}"}, [n]))
  end
end

pub fn main()
  for round in range(0, 3) do
    let xs = grow(40)
    print(len(xs))
    let small = grow(3)
    print(small)
    let big = build(5)
    print(len(big))
    let f = adder(xs)
    print(f(round))
    let shape = Pair([round], [round, round])
    print(describe(shape))
    print(describe(Solo([round, round])))
    print(describe(Nothing))
    let m = map.insert(map.from([("k", [0])]), "x{round}", xs)
    print(map.len(m))
    let p = pairs(4)
    print(len(p))
    var r = {x = 1, y = "wide"}
    r.x += round
    let t = (r, [1, 2, 3, 4, 5])
    print(t)
  end
  print(len(build(30)))
end
"#;

/// A program that builds objects and then panics in a nested call, while the caller frames still hold objects.
const PANICKING: &str = r#"fn boom(xs, rec, n)
  let inner = append(xs, n)
  let made = {a = n, b = [n], c = "m{n}", d = [n], e = [n]}
  let keep = [made, made]
  if n == 0 then
    inner[99] + len(keep)
  else
    boom(inner, rec, n - 1)
  end
end

pub fn main()
  let xs = [1, 2, 3]
  let rec = {p = [1], q = "x", r = 1, s = 2, t = 3}
  let f = fn(k) len(xs) + len(rec.p) + k end
  print(f(1))
  print(boom(xs, rec, 3))
end
"#;

/// Compiles `src` as the program `name` (its own file, so that tests do not share one).
fn compile(name: &str, src: &str) -> Program {
    let dir = std::env::temp_dir().join(format!("kachel-leak-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    std::fs::write(&file, src).expect("the program is written");
    let analysis = analyze(&[Arg {
        display: "main.kl".into(),
        path: file,
    }])
    .expect("the program is read");
    assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
    lower(&analysis)
}

fn clock() -> Clock {
    Clock::Fake(Fake {
        start: 0,
        until: 60_000,
        zone: None,
    })
}

#[test]
fn a_whole_program_gives_back_every_object() {
    let program = compile("whole", WHOLE);
    let main = program.main.expect("the program has a main");
    let start = kachel_rt::live_objects();
    let mut out = Vec::new();
    let panics = run_program(&program, main, &mut out, clock(), None).expect("main does not panic");
    assert!(panics.is_empty());
    assert!(!out.is_empty(), "the program printed");
    assert_eq!(kachel_rt::live_objects(), start, "objects are left after the run");
}

#[test]
fn a_panic_midway_gives_back_the_objects_of_the_unwound_frames() {
    let program = compile("panicking", PANICKING);
    let main = program.main.expect("the program has a main");
    let start = kachel_rt::live_objects();
    let mut out = Vec::new();
    let result = run_program(&program, main, &mut out, clock(), None);
    assert!(result.is_err(), "main panics");
    assert_eq!(kachel_rt::live_objects(), start, "objects of the unwound frames are left");
}

/// A `json.decode` that fails after it has built strings and records of the same text: the values built before the
/// mismatch are released, not left behind (the failure is in the third record's `id`).
const JSON_FAILING: &str = r#"import "std/json"

type Workspace = {id: int, name: string}
type Config = {workspaces: [Workspace], label: Option[string]}

pub fn main()
  let bad: Result[Config, string] = json.decode("\{\"workspaces\": [\{\"id\": 1, \"name\": \"a\"}, \{\"id\": 2, \"name\": \"b\"}, \{\"id\": \"x\", \"name\": \"c\"}]}")
  print(bad)
  let map_bad: Result[Map[string, [string]], string] = json.decode("\{\"k\": [\"v\", \"w\"], \"j\": [\"u\", 3]}")
  print(map_bad)
end
"#;

#[test]
fn a_failed_json_decode_gives_back_the_values_it_built() {
    let program = compile("json_failing", JSON_FAILING);
    let main = program.main.expect("the program has a main");
    let start = kachel_rt::live_objects();
    let mut out = Vec::new();
    let panics = run_program(&program, main, &mut out, clock(), None).expect("main does not panic");
    assert!(panics.is_empty());
    assert!(!out.is_empty(), "the program printed");
    assert_eq!(kachel_rt::live_objects(), start, "objects of the failed decodes are left after the run");
}
