//! Unit tests of the schemas of `json.decode` (ADR 0020, ADR 0124): `schema_of` gives the schema the checker gives a call
//! of the same type, and a decode in a generic function has the schema of each instance of the function.

use crate::json::schema_of;
use crate::mono::monomorphize;
use crate::{lower, Expr, ExprKind, JsonSchema, JsonShape, Program, Ty};
use kachel_sema::{analyze, Arg};

/// Checks `src` and lowers it. `tag` names the temporary directory, so tests that run in parallel do not share a file.
fn program(tag: &str, src: &str) -> Program {
    let dir = std::env::temp_dir().join(format!("kachel-json-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    std::fs::write(&file, src).expect("the program is written");
    let analysis = analyze(&[Arg { display: "main.kl".into(), path: file }]).expect("the program is read");
    assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
    lower(&analysis)
}

/// Every `json.decode` expression in `e`, in order, with its schema and the decoded type (the first argument of its
/// `Result`).
fn decodes<'a>(e: &'a Expr, out: &mut Vec<(Option<&'a JsonSchema>, Ty)>) {
    if let ExprKind::JsonDecode { schema, .. } = &e.kind {
        let ty: &Ty = &e.ty;
        let Ty::Enum { args, .. } = ty else {
            panic!("json.decode has a Result type, found {ty}")
        };
        out.push((schema.as_ref(), args[0].clone()));
    }
    for child in crate::mono::children(e) {
        decodes(child, out);
    }
}

const TYPES: &str = r#"import "std/json"

type Name = string
type Pair = (int, Name)

enum Tree[a]
  Leaf(a)
  Node(Tree[a], Tree[a])
end

type Config = {name: Name, tags: Map[string, [int]], pick: Option[Tree[float]], color: Color, len: Length, wait: Duration, pair: Pair, unit: ()}

pub fn main()
  let config: Result[Config, string] = json.decode("\{}")
  let tree: Result[Tree[Config], string] = json.decode("\{}")
  let nested: Result[Option[Option[int]], string] = json.decode("null")
  let list: Result[[Tree[string]], string] = json.decode("[]")
  let wrapped: Result[Result[Pair, string], string] = json.decode("\{}")
  print(config)
  print(tree)
  print(nested)
  print(list)
  print(wrapped)
end
"#;

#[test]
fn the_schema_of_a_type_is_the_one_the_checker_gives_a_call_of_it() {
    let program = program("same-schema", TYPES);
    let main = &program.functions[program.main.expect("the program has main")];
    let mut found = Vec::new();
    decodes(&main.body, &mut found);
    assert_eq!(found.len(), 5, "one json.decode per annotated call");
    for (schema, ty) in &found {
        let schema = schema.expect("a closed type has its schema in the call");
        assert_eq!(&schema_of(&program, ty), schema, "the schema of {ty}");
    }
}

#[test]
fn a_recursive_generic_enum_refers_to_its_own_entry_by_index() {
    let program = program("recursive", TYPES);
    let main = &program.functions[program.main.expect("the program has main")];
    let mut found = Vec::new();
    decodes(&main.body, &mut found);
    // `Tree[Config]` is the first Tree of `main`; its `Node` holds two trees of the same entry (the root).
    let (_, tree) = found.iter().find(|(_, ty)| matches!(ty, Ty::Enum { name, .. } if name == "Tree")).expect("a Tree");
    let schema = schema_of(&program, tree);
    assert_eq!(schema.root, JsonShape::Enum(0));
    let enums: Vec<&str> = schema.enums.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(enums, ["Tree", "Tree"], "one entry per instance: Tree[Config], and Tree[float] through `pick`");
    assert_eq!(schema.enums[0].variants[1].1, vec![JsonShape::Enum(0), JsonShape::Enum(0)]);
}

#[test]
fn a_decode_in_a_generic_function_has_the_schema_of_each_instance() {
    let src = r#"import "std/json"

fn load(text: string, default: a): a where serde a
  match json.decode(text)
    Ok(value) => value
    Err(_) => default
  end
end

pub fn main()
  print(load("1", 0))
  print(load("[1]", [0]))
end
"#;
    let program = program("instances", src);
    let main = program.main.expect("the program has main");
    let mono = monomorphize(&program, &[main]);
    let loads: Vec<&crate::mono::Instance> = mono.instances.iter().filter(|i| i.func.name == "load").collect();
    assert_eq!(loads.len(), 2, "one instance per type");
    for instance in loads {
        let mut found = Vec::new();
        decodes(&instance.func.body, &mut found);
        assert_eq!(found.len(), 1, "{}", instance.name);
        let schema = found[0].0.expect("an instance has the schema of its type");
        let expected = schema_of(&program, &found[0].1);
        assert_eq!(schema, &expected, "{}", instance.name);
        assert!(
            matches!(schema.root, JsonShape::Int | JsonShape::Array(_)),
            "the schema follows the instance's type: {:?}",
            schema.root
        );
    }
}
