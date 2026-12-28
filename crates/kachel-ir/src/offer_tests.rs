//! The offers of `kachel/calls` (ADR 0111, #283): the adapter of each offer answers the text of the function's answer,
//! for every allowed type, for no parameter and for several, and a `Result` keeps its error in the text.

use crate::event::{Clock, Fake, Runtime};
use crate::Program;

/// Every kind of offer that the step covers: no parameter, one, three; each type; `()`; a `Result`; a panic.
const OFFER_SRC: &str = r#"import "kachel/calls"

pub fn main()
  calls.offer("kachel", "zero", fn() 42 end)
  calls.offer("kachel", "one", fn(s: string) "hi " .. s end)
  calls.offer("kachel", "three", fn(a: int, b: float, c: bool) a end)
  calls.offer("kachel", "nothing", fn(n: int) print(n) end)
  calls.offer("kachel", "float", fn(x: float) x end)
  calls.offer("kachel", "bool", fn(b: bool) not b end)
  calls.offer("kachel", "res", fn(n: int) if n > 0 then Ok(n) else Err("negative") end end)
  calls.offer("kachel", "divide", fn(n: int) 10 / n end)
end
"#;

fn compile(tag: &str, src: &str) -> Program {
    let dir = std::env::temp_dir().join(format!("kachel-offer-{}-{tag}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    std::fs::write(&file, src).expect("the program is written");
    let analysis = kachel_sema::analyze(&[kachel_sema::Arg { display: "main.kl".into(), path: file }])
        .expect("the program is read");
    assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
    crate::lower(&analysis)
}

#[test]
fn an_offer_answers_the_text_of_its_function() {
    let program = compile("answers", OFFER_SRC);
    let mut out = Vec::new();
    let mut runtime =
        Runtime::new(&program, &mut out, Clock::Fake(Fake { start: 0, until: 60_000, zone: None })).expect("a runtime");
    runtime.start_main(program.main.expect("main")).expect("main returns");
    let offers = runtime.offers();
    let index = |name: &str| offers.iter().position(|o| o.name == name).expect("the function is offered");
    assert_eq!(runtime.run_offer(index("zero"), "[]").unwrap().unwrap(), "42", "no parameter");
    assert_eq!(runtime.run_offer(index("one"), "\"Ana\"").unwrap().unwrap(), "\"hi Ana\"", "one string parameter");
    assert_eq!(
        runtime.run_offer(index("three"), "[7,2.5,true]").unwrap().unwrap(),
        "7",
        "three parameters, an int answer"
    );
    assert_eq!(runtime.run_offer(index("nothing"), "3").unwrap().unwrap(), "null", "a result of ()");
    assert_eq!(runtime.run_offer(index("float"), "2.5").unwrap().unwrap(), "2.5", "a float");
    assert_eq!(runtime.run_offer(index("bool"), "false").unwrap().unwrap(), "true", "a bool");
    assert_eq!(runtime.run_offer(index("res"), "5").unwrap().unwrap(), r#"{"Ok":5}"#, "a Result that is Ok");
    assert_eq!(
        runtime.run_offer(index("res"), "-1").unwrap().unwrap(),
        r#"{"Err":"negative"}"#,
        "a Result that is Err"
    );
    assert!(
        runtime.run_offer(index("divide"), "0").unwrap().is_err(),
        "a panic of the function is an error of the answer"
    );
    assert_eq!(runtime.run_offer(index("divide"), "5").unwrap().unwrap(), "2", "the shell goes on after a panic");
}

/// The parameter names of an offer come from its function: a named function of the program and a lambda written in the
/// call keep theirs; a function value of any other kind has none.
#[test]
fn an_offer_keeps_the_parameter_names_of_its_function() {
    let program = compile(
        "names",
        r#"import "kachel/calls"

fn greet(who: string, times: int) print(who) end

fn pick()
  fn(count: int) count end
end

pub fn main()
  calls.offer("kachel", "named", greet)
  calls.offer("kachel", "lambda", fn(a: int, b: bool) a end)
  calls.offer("kachel", "value", pick())
  calls.offer("kachel", "none", fn() 1 end)
end
"#,
    );
    let mut out = Vec::new();
    let mut runtime =
        Runtime::new(&program, &mut out, Clock::Fake(Fake { start: 0, until: 60_000, zone: None })).expect("a runtime");
    runtime.start_main(program.main.expect("main")).expect("main returns");
    let names = |name: &str| {
        let offers = runtime.offers();
        offers.iter().find(|o| o.name == name).expect("the function is offered").names.clone()
    };
    assert_eq!(names("named"), ["who", "times"], "a named function gives its parameter names");
    assert_eq!(names("lambda"), ["a", "b"], "a lambda gives its own parameter names");
    assert!(names("value").is_empty(), "a function value that is not a named function has none");
    assert!(names("none").is_empty(), "no parameter, no names");
}

/// `calls.offer` evaluates its arguments in order: the target, the name, then the function, once.
#[test]
fn an_offer_evaluates_its_arguments_in_order() {
    let program = compile(
        "order",
        r#"import "kachel/calls"

fn say(s: string)
  print(s)
  s
end

fn make(s: string)
  print(s)
  fn() 1 end
end

pub fn main()
  calls.offer(say("target"), say("name"), make("function"))
end
"#,
    );
    let mut out = Vec::new();
    {
        let mut runtime = Runtime::new(&program, &mut out, Clock::Fake(Fake { start: 0, until: 60_000, zone: None }))
            .expect("a runtime");
        runtime.start_main(program.main.expect("main")).expect("main returns");
        assert_eq!(runtime.offers().len(), 1, "the function is offered once");
    }
    assert_eq!(String::from_utf8(out).unwrap(), "target\nname\nfunction\n", "target, name, then the function");
}

/// An int text is a `float` argument (`5` for `float`), and a function whose number type is only inferred gets the
/// default of the checker.
#[test]
fn an_offer_takes_an_int_text_for_a_float_and_an_inferred_number() {
    let program = compile(
        "numbers",
        r#"import "kachel/calls"

pub fn main()
  calls.offer("kachel", "half", fn(x: float) x / 2.0 end)
  calls.offer("kachel", "inferred", fn(n) n + 1 end)
end
"#,
    );
    let mut out = Vec::new();
    let mut runtime =
        Runtime::new(&program, &mut out, Clock::Fake(Fake { start: 0, until: 60_000, zone: None })).expect("a runtime");
    runtime.start_main(program.main.expect("main")).expect("main returns");
    let offers = runtime.offers();
    let index = |name: &str| offers.iter().position(|o| o.name == name).expect("the function is offered");
    assert_eq!(runtime.run_offer(index("half"), "5").unwrap().unwrap(), "2.5", "an int text is a float");
    assert_eq!(offers[index("inferred")].params, ["int"], "an inferred number is an int");
    assert_eq!(offers[index("inferred")].result, "int");
    assert_eq!(runtime.run_offer(index("inferred"), "4").unwrap().unwrap(), "5", "one parameter is the value itself");
}

/// A named function of another package keeps its parameter names too: the offer takes them from the package's declaration.
#[test]
fn an_offer_keeps_the_parameter_names_of_a_function_of_another_package() {
    let dir = std::env::temp_dir().join(format!("kachel-offer-{}-package", std::process::id()));
    std::fs::create_dir_all(dir.join("tools")).expect("a directory");
    let package = "pub fn twice(number: int, times: int): int\n  number * times\nend\n";
    std::fs::write(dir.join("tools").join("tools.kl"), package).expect("the package is written");
    let file = dir.join("main.kl");
    let main = "import \"tools\"\nimport \"kachel/calls\"\n\npub fn main()\n  calls.offer(\"kachel\", \"twice\", tools.twice)\nend\n";
    std::fs::write(&file, main).expect("the program is written");
    let analysis = kachel_sema::analyze(&[kachel_sema::Arg { display: "main.kl".into(), path: file }])
        .expect("the program is read");
    assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
    let program = crate::lower(&analysis);
    let mut out = Vec::new();
    let mut runtime =
        Runtime::new(&program, &mut out, Clock::Fake(Fake { start: 0, until: 60_000, zone: None })).expect("a runtime");
    runtime.start_main(program.main.expect("main")).expect("main returns");
    let offers = runtime.offers();
    assert_eq!(offers[0].names, ["number", "times"], "the names of the other package's function");
    assert_eq!(runtime.run_offer(0, "[3,4]").unwrap().unwrap(), "12", "the function answers");
}
