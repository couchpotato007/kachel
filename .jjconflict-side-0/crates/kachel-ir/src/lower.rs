//! Lowering from the checked AST and model to the IR. Every top-level item gets one function: a
//! function item, or the initializer of a top-level `let`. Each lambda gets a function of its own;
//! a local of an enclosing frame that a lambda uses becomes a capture (a slot of the lambda's frame
//! that is filled from the creating frame when the lambda is created).

use crate::{
    Arm, Child, Component, ElementKind, EnumDef, Expr, ExprKind, FnId, Function, Literal, MatchPat, Native, PathStep,
    Program, Prop, Stmt,
};
use kachel_diag::{span_of, Lines, Span};
use kachel_sema::elements;
use kachel_sema::{Analysis, Builtin, CheckedFile, CheckedIntrinsic, CheckedPackage, ElementRef, Model, Res, Ty};
use kachel_syntax::ast::{
    Arm as AArm, AssignOp, Block, ElementEntry, Expr as AExpr, ExprKind as AKind, FnItem, Item, LetItem, LitValue,
    NodeId, Pattern, ReactiveKind, Stmt as AStmt, StrPart, UnOp, Visibility,
};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

/// The props of each component by global item id, in declaration order: the label, and the function and type of the
/// default if the prop has one (SPEC 10.1).
type PropTable = HashMap<usize, Vec<(Arc<str>, Option<(FnId, Ty)>)>>;

/// The global of a top-level `let`, `state` or `derived`.
#[derive(Clone, Copy)]
struct Global {
    index: usize,
    /// Whether it is package state (ADR 0090): the global holds the handle of a signal, not a value.
    signal: bool,
}

/// Lowers the checked packages into one program, with every item and every test. Functions are numbered by global item id:
/// the items of the packages in order, then one function per intrinsic. Lambdas follow.
pub fn lower(analysis: &Analysis) -> Program {
    lower_items(analysis, false)
}

/// The program of a run: only the functions that `main`, an initializer, a component or a shader reaches are lowered, and no
/// test. The others keep their numbers and have an empty body, so a package that the program uses in part costs that part
/// (#337).
pub fn lower_for_run(analysis: &Analysis) -> Program {
    lower_items(analysis, true)
}

fn lower_items(analysis: &Analysis, reached_only: bool) -> Program {
    let _sharing = crate::shared_ty::Sharing::start();
    let json_encode = analysis
        .packages
        .iter()
        .filter(|pkg| pkg.name == "std/json")
        .flat_map(|pkg| pkg.intrinsics.iter())
        .find(|intrinsic| intrinsic.name == "encode")
        .map_or(0, |intrinsic| intrinsic.global);
    let mut program = Program {
        functions: Vec::new(),
        global_count: 0,
        inits: Vec::new(),
        main: None,
        enums: Vec::new(),
        tests: Vec::new(),
        components: Vec::new(),
        sources: Vec::new(),
        compiled_files: analysis
            .packages
            .iter()
            .flat_map(|pkg| pkg.files.iter())
            .filter(|file| !file.disk_path.as_os_str().is_empty())
            .map(|file| (file.disk_path.clone(), file.text.clone()))
            .collect(),
        shaders: analysis.shaders.clone(),
        shader_functions: Vec::new(),
        images: analysis.images.clone(),
        root_dir: analysis.root_dir.clone(),
        fonts: analysis.fonts.clone(),
        unknown_fonts: analysis.unknown_fonts.clone(),
        system_fonts: analysis.system_fonts.clone(),
    };
    for _ in 0..analysis.item_count {
        program.functions.push(placeholder(""));
    }
    // The parameter names of each named function, by global item id (ADR 0111): an offer takes them for its function.
    let mut item_names: Vec<Vec<String>> = vec![Vec::new(); analysis.item_count];
    for pkg in analysis.packages.iter() {
        let mut g = pkg.item_base;
        for file in &pkg.files {
            for item in &file.file.items {
                if let Item::Fn(f) = item {
                    item_names[g] = f.params.iter().map(|p| p.name.name.clone()).collect();
                }
                g += 1;
            }
        }
    }
    let enums = build_enums(analysis, &mut program);

    // Globals: one per top-level let, numbered in package order.
    let mut global_of: Vec<Option<Global>> = vec![None; analysis.item_count];
    for pkg in analysis.packages.iter() {
        let mut g = pkg.item_base;
        for file in &pkg.files {
            for item in &file.file.items {
                if let Item::Let(l) = item {
                    global_of[g] = Some(Global { index: program.global_count, signal: l.reactive.is_some() });
                    program.global_count += 1;
                }
                g += 1;
            }
        }
    }

    // Components (SPEC 10.1): each default is a function of its own. The functions are reserved here, so that an
    // element can call the default whatever the order in which the packages are lowered.
    let mut props: PropTable = HashMap::new();
    for pkg in analysis.packages.iter() {
        let mut g = pkg.item_base;
        for file in &pkg.files {
            for item in &file.file.items {
                if let Item::Fn(f) = item {
                    if let Some(spec) = &f.component {
                        let mut table = Vec::new();
                        for prop in &spec.props {
                            let default = prop.default.as_ref().map(|d| {
                                let function = program.functions.len();
                                program.functions.push(placeholder(&file.path));
                                (function, pkg.model.types[d.id.0 as usize].clone())
                            });
                            table.push((label(&prop.name.name), default));
                        }
                        let prop_tys = prop_types(f.body.stmts.first(), &pkg.model.types);
                        program.components.push(Component {
                            name: f.name.name.clone(),
                            function: g,
                            props: table
                                .iter()
                                .map(|(name, default)| Prop {
                                    name: name.clone(),
                                    default: default.as_ref().map(|(function, _)| *function),
                                    ty: prop_tys
                                        .iter()
                                        .find(|(label, _)| label == name)
                                        .map(|(_, ty)| ty.clone())
                                        .expect("a prop of a component is bound by its body's first let"),
                                })
                                .collect(),
                            schema: pkg.model.components.get(&g).cloned(),
                        });
                        props.insert(g, table);
                    }
                }
                g += 1;
            }
        }
    }

    for (index, pkg) in analysis.packages.iter().enumerate() {
        for intrinsic in &pkg.intrinsics {
            program.functions[intrinsic.global] = intrinsic_function(pkg, intrinsic);
        }
        if Some(index) == analysis.root {
            program.main = find_main(pkg);
        }
        // Initialisers run in the order sema computed, so that every global is set before it is read.
        for &g in &pkg.model.init_order {
            program.inits.push((global_of[g].expect("the init order holds lets only").index, g));
        }
    }
    // The shader functions of the program, each named by its call (ADR 0083, M8-07).
    let mut shader_functions = Vec::new();
    for pkg in analysis.packages.iter() {
        for call in pkg.model.shader_calls.values() {
            if let Some(function) = call.function {
                shader_functions.push(crate::wgsl::ShaderFunction {
                    name: call.path.clone(),
                    function,
                    use_: call.use_,
                    params: call.params.clone(),
                    callee: call.callee.clone().unwrap_or(Ty::Unit),
                    site: call.site.clone(),
                });
            }
        }
    }
    program.shader_functions = crate::wgsl::shader_functions(shader_functions);

    let lines: Vec<Lines> =
        analysis.packages.iter().flat_map(|pkg| pkg.files.iter()).map(|file| Lines::new(&file.text)).collect();
    let items = Items {
        places: places(analysis, &lines),
        global_of: &global_of,
        enums: &enums,
        props: &props,
        json_encode,
        item_names: &item_names,
    };
    if reached_only {
        items.lower_reached(&mut program);
    } else {
        for g in 0..analysis.item_count {
            items.lower(g, &mut program);
        }
        for pkg in analysis.packages.iter() {
            items.lower_tests(pkg, &mut program);
        }
    }
    // A top-level let whose initializer reads a zero-argument source is a source itself (ADR 0027).
    for &(global, init) in &program.inits {
        if let Some(native) = source_initializer(&program.functions, init) {
            program.sources.push((global, native));
        }
    }
    program
}

/// The source that an initializer reads, if its body is a call of a zero-argument intrinsic that is a source.
fn source_initializer(functions: &[Function], init: FnId) -> Option<Native> {
    let ExprKind::Call { callee, args, .. } = &functions[init].body.kind else {
        return None;
    };
    let ExprKind::Function(intrinsic) = &callee.kind else {
        return None;
    };
    if !args.is_empty() {
        return None;
    }
    match &functions[*intrinsic].body.kind {
        ExprKind::Native { native, args, .. } if args.is_empty() && native.is_source() => Some(*native),
        _ => None,
    }
}

/// The global id of the `pub fn main()` of a package, if it has one.
fn find_main(pkg: &CheckedPackage) -> Option<FnId> {
    let mut g = pkg.item_base;
    for file in &pkg.files {
        for item in &file.file.items {
            if let Item::Fn(f) = item {
                if f.vis == Visibility::Pub && f.name.name == "main" && f.params.is_empty() {
                    return Some(g);
                }
            }
            g += 1;
        }
    }
    None
}

/// The type of the field `label` of a record type with the fields `all` (sema checks that it exists).
fn field_type(all: &[(String, Ty)], label: &str) -> Ty {
    all.iter().find(|(l, _)| l.as_str() == label).map(|(_, t)| t.clone()).expect("sema checks that the field exists")
}

/// A record label in the IR.
fn label(name: &str) -> Arc<str> {
    name.into()
}

/// The name of the package state `name` in its signal (ADR 0090): `PACKAGE.NAME`, with `main` for the root package. The dot
/// tells it from the state of a component.
fn state_label(package: &str, name: &str) -> Arc<str> {
    format!("{}.{name}", if package.is_empty() { "main" } else { package }).into()
}

/// The name a function of a package is reported under: the plain name for the root package, the import
/// path and the name otherwise (`geo/shapes.area`, `std/math.sqrt`).
fn qualified(package: &str, name: &str) -> String {
    if package.is_empty() {
        name.to_string()
    } else {
        format!("{package}.{name}")
    }
}

/// The enums of the program and the constructor functions of their variants with a payload.
struct EnumTable {
    /// The index in `Program::enums` of each enum, by global item id.
    index: HashMap<usize, usize>,
    /// The variant names of each enum, by index and tag.
    names: Vec<Vec<String>>,
    /// The function of each variant with a payload, by (index of its enum, tag). A variant without a payload is
    /// a value; it has no function.
    constructors: HashMap<(usize, usize), FnId>,
    /// The enums that the built-ins name, by name: the prelude's (SPEC 8). The index in `Program::enums` and the global
    /// item id.
    prelude: HashMap<String, (usize, usize)>,
}

impl EnumTable {
    /// The index and the global item id of a prelude enum (`Align` for the built-in elements).
    fn prelude_enum(&self, name: &str) -> (usize, usize) {
        self.prelude[name]
    }
}

/// How a prop of a built-in element is filled in when it is not given (SPEC 10.1).
enum Fill {
    /// Sema reports a missing one (E0305).
    Required,
    /// The value of a literal default.
    Default(ExprKind),
    /// Left out of the element.
    Optional,
}

/// Numbers the enums of all packages (in package order) and makes one constructor function per variant with a
/// payload. The item functions must be in place already.
fn build_enums(analysis: &Analysis, program: &mut Program) -> EnumTable {
    let mut table =
        EnumTable { index: HashMap::new(), names: Vec::new(), constructors: HashMap::new(), prelude: HashMap::new() };
    for pkg in analysis.packages.iter() {
        for e in &pkg.enums {
            if pkg.name == kachel_std::PRELUDE_PATH {
                table.prelude.insert(e.name.clone(), (program.enums.len(), e.global));
            }
            table.index.insert(e.global, program.enums.len());
            table.names.push(e.variants.iter().map(|(n, _)| n.clone()).collect());
            program.enums.push(EnumDef {
                name: e.name.clone(),
                id: e.global,
                prelude: pkg.name == kachel_std::PRELUDE_PATH,
                package: pkg.name.clone(),
                params: e.params.clone(),
                variants: e.variants.clone(),
            });
        }
    }
    for idx in 0..program.enums.len() {
        let def = program.enums[idx].clone();
        // The enum's type, with its own parameters as arguments: the result type of every constructor.
        let enum_ty =
            Ty::Enum { id: def.id, name: def.name.clone(), args: def.params.iter().map(|v| Ty::Var(*v)).collect() };
        for (tag, (name, payload)) in def.variants.iter().enumerate() {
            if payload.is_empty() {
                continue;
            }
            let arity = payload.len();
            let span = placeholder("").body.span;
            let args = (0..arity)
                .map(|slot| Expr { ty: payload[slot].clone().into(), span, kind: ExprKind::Local(slot) })
                .collect();
            let id = program.functions.len();
            program.functions.push(Function {
                name: format!("{}.{name}", def.name),
                file: String::new(),
                ty: Ty::Fn(payload.clone(), Box::new(enum_ty.clone())),
                params: arity,
                slots: arity,
                captures: Vec::new(),
                capture_tys: Vec::new(),
                body: Expr {
                    // The enum's type: the variant is built at it (ADR 0036, "Interpreter (M3-08)", G3).
                    ty: enum_ty.clone().into(),
                    span,
                    kind: ExprKind::Variant { enum_id: idx, tag, args },
                },
            });
            table.constructors.insert((idx, tag), id);
        }
    }
    table
}

/// Where an item is, by its global id.
#[derive(Clone, Copy)]
struct Place<'a> {
    pkg: &'a CheckedPackage,
    file: &'a CheckedFile,
    lines: &'a Lines<'a>,
    item: &'a Item,
}

/// The place of each item. An intrinsic has none.
fn places<'a>(analysis: &'a Analysis, lines: &'a [Lines<'a>]) -> Vec<Option<Place<'a>>> {
    let mut places = vec![None; analysis.item_count];
    let mut lines = lines.iter();
    for pkg in analysis.packages.iter() {
        let mut g = pkg.item_base;
        for file in &pkg.files {
            let lines = lines.next().expect("every file has its lines");
            for item in &file.file.items {
                places[g] = Some(Place { pkg, file, lines, item });
                g += 1;
            }
        }
    }
    places
}

/// Lowers the items of a program one by one.
struct Items<'a> {
    places: Vec<Option<Place<'a>>>,
    global_of: &'a [Option<Global>],
    enums: &'a EnumTable,
    props: &'a PropTable,
    json_encode: usize,
    item_names: &'a [Vec<String>],
}

impl Items<'_> {
    fn lowerer<'b>(
        &'b self,
        pkg: &'b CheckedPackage,
        file: &'b CheckedFile,
        lines: &'b Lines<'b>,
        functions: &'b mut Vec<Function>,
    ) -> Lowerer<'b> {
        Lowerer {
            path: &file.path,
            text: &file.text,
            lines,
            model: &pkg.model,
            json_encode: self.json_encode,
            item_names: self.item_names,
            global_of: self.global_of,
            enums: self.enums,
            props: self.props,
            ctxs: vec![FrameCtx::default()],
            functions,
            signal_ids: HashSet::new(),
            props_param: None,
        }
    }

    /// Lowers the item `g`, and the defaults of its props when it is a component. An enum has no function of its own: its
    /// constructors are made by `build_enums`. An alias has no code, and an intrinsic has its function already.
    fn lower(&self, g: usize, program: &mut Program) {
        let Some(Place { pkg, file, lines, item }) = self.places[g] else { return };
        let lowerer = self.lowerer(pkg, file, lines, &mut program.functions);
        let mut function = match item {
            Item::Fn(f) => lowerer.function_item(f),
            Item::Let(l) => lowerer.initializer(&pkg.name, l),
            Item::Enum(_) | Item::Alias(_) => return,
        };
        function.name = qualified(&pkg.name, &function.name);
        program.functions[g] = function;
        let Item::Fn(f) = item else { return };
        let Some(spec) = &f.component else { return };
        for (prop, (_, default)) in spec.props.iter().zip(&self.props[&g]) {
            let (Some(value), Some((function, _))) = (&prop.default, default) else {
                continue;
            };
            let mut default_fn = self.lowerer(pkg, file, lines, &mut program.functions).default_item(value);
            default_fn.name = qualified(&pkg.name, &format!("{}.{}", f.name.name, prop.name.name));
            program.functions[*function] = default_fn;
        }
    }

    /// Lowers the items that a run of the program reaches, by the functions that their bodies name.
    fn lower_reached(&self, program: &mut Program) {
        let mut reached = vec![false; self.places.len()];
        let mut todo: Vec<FnId> = program.main.into_iter().collect();
        todo.extend(program.inits.iter().map(|(_, init)| *init));
        todo.extend(program.components.iter().map(|component| component.function));
        todo.extend(program.shader_functions.iter().map(|shader| shader.function));
        while let Some(g) = todo.pop() {
            // The functions after the items are constructors, defaults and lambdas, which are lowered with what needs them.
            if g >= reached.len() || std::mem::replace(&mut reached[g], true) {
                continue;
            }
            let lambdas = program.functions.len();
            self.lower(g, program);
            let defaults =
                self.props.get(&g).into_iter().flatten().filter_map(|(_, default)| Some(default.as_ref()?.0));
            for function in std::iter::once(g).chain(defaults).chain(lambdas..program.functions.len()) {
                let mut stack = vec![&program.functions[function].body];
                while let Some(e) = stack.pop() {
                    match &e.kind {
                        ExprKind::Function(callee) => todo.push(*callee),
                        ExprKind::Element { kind: ElementKind::Component(component), .. } => todo.push(*component),
                        _ => {}
                    }
                    stack.extend(crate::mono::children(e));
                }
            }
        }
    }

    /// Lowers the tests of a package.
    fn lower_tests(&self, pkg: &CheckedPackage, program: &mut Program) {
        for file in &pkg.files {
            let lines = Lines::new(&file.text);
            for test in &file.file.tests {
                let function = program.functions.len();
                program.functions.push(placeholder(&file.path));
                let mut body = self.lowerer(pkg, file, &lines, &mut program.functions).test_body(test);
                body.name = qualified(&pkg.name, &body.name);
                program.functions[function] = body;
                program.tests.push(crate::Test {
                    name: test.name.clone(),
                    file: file.path.clone(),
                    span: span_of(&file.text, test.span.clone()),
                    function,
                });
            }
        }
    }
}

/// The function of an intrinsic: one parameter per parameter of its signature, each passed on to the
/// native function. The native shape takes floats and returns a float, so the signature must say
/// `fn(float, ...) -> float`; another signature is a bug in the standard library table.
fn intrinsic_function(pkg: &CheckedPackage, intrinsic: &CheckedIntrinsic) -> Function {
    let name = qualified(&pkg.name, &intrinsic.name);
    let Ty::Fn(params, ret) = &intrinsic.ty else {
        panic!("internal error: intrinsic {name} has a signature that is not a function type");
    };
    let span = placeholder("").body.span;
    let args = params
        .iter()
        .enumerate()
        .map(|(slot, ty)| Expr { ty: ty.clone().into(), span, kind: ExprKind::Local(slot) })
        .collect();
    Function {
        name,
        file: String::new(),
        ty: intrinsic.ty.clone(),
        params: params.len(),
        slots: params.len(),
        captures: Vec::new(),
        capture_tys: Vec::new(),
        body: Expr {
            ty: (**ret).clone().into(),
            span,
            kind: ExprKind::Native { native: intrinsic.native, args, tys: Vec::new() },
        },
    }
}

/// The type of the items of an iterable of type `t` (sema's `iter_elem`): the element of an array, an integer of a
/// range,
/// the pair of a map.
fn item_ty(t: &Ty) -> Ty {
    match t {
        Ty::Array(item) => (**item).clone(),
        Ty::Range => Ty::Int,
        Ty::Map(k, v) => Ty::Tuple(vec![(**k).clone(), (**v).clone()]),
        Ty::Alias { ty, .. } => item_ty(ty),
        other => unreachable!("sema checks that `{other}` is iterable"),
    }
}

/// The type of the value that a region's selector gives with its index: the second item of its pair (`branch_pair`).
fn selector_value_ty(select: &Ty) -> Ty {
    let Ty::Fn(_, ret) = select else { unreachable!("a selector is a closure") };
    let Ty::Tuple(items) = &**ret else { unreachable!("a selector gives the pair of its index and its value") };
    items[1].clone()
}

fn placeholder(file: &str) -> Function {
    Function {
        name: String::new(),
        file: file.to_string(),
        ty: Ty::Unit,
        params: 0,
        slots: 0,
        captures: Vec::new(),
        capture_tys: Vec::new(),
        body: Expr {
            ty: Ty::Unit.into(),
            span: Span { start: kachel_diag::Pos { line: 1, col: 1 }, end: kachel_diag::Pos { line: 1, col: 1 } },
            kind: ExprKind::Unit,
        },
    }
}

/// The slots of one frame while it is lowered.
#[derive(Default)]
struct FrameCtx {
    /// Slot of each binding of this frame, by the binding's node id.
    slots: HashMap<NodeId, usize>,
    next_slot: usize,
    /// The bindings of enclosing frames this frame captures: (binding, slot in this frame).
    captures: Vec<(NodeId, usize)>,
    /// How a `return` of this frame lowers its value (ADR 0108): as the last expression of the frame's body, or as the
    /// children of the branch that is this frame.
    last: Last,
}

struct Lowerer<'a> {
    /// The props of every component (SPEC 10.1).
    props: &'a PropTable,
    /// The path of the file the item is in (reported in panics).
    path: &'a str,
    /// The text of that file, for spans.
    text: &'a str,
    /// The lines of `text`, for the spans.
    lines: &'a Lines<'a>,
    /// The checked model of the item's package: types and resolutions by package-wide node id.
    model: &'a Model,
    /// The function of the intrinsic `json.encode` (ADR 0111): an offer's adapter calls it, so that it is instantiated
    /// for the type of the answer, as a call of `json.encode` is.
    json_encode: usize,
    /// The parameter names of each named function, by global item id (ADR 0111).
    item_names: &'a [Vec<String>],
    /// The global of each top-level let, by global item id.
    global_of: &'a [Option<Global>],
    /// The enums of the program and their constructors.
    enums: &'a EnumTable,
    /// The frames being lowered, the innermost last. The first one is the item's own frame.
    ctxs: Vec<FrameCtx>,
    /// All functions of the program; lambdas are appended here while their items are lowered.
    functions: &'a mut Vec<Function>,
    /// The bindings that are signals (SPEC 10.2): `state` and `derived` names and the props of a component. A read of
    /// one is a read of its signal, and a write of a `state` is a write of its cell.
    signal_ids: HashSet<NodeId>,
    /// The binding of the props record of the component being lowered (ADR 0036, "Interpreter (M3-08)", G6): its fields
    /// hold the signal of each prop, so reads of it have those types (see `expr_ty`).
    props_param: Option<NodeId>,
}

impl<'a> Lowerer<'a> {
    /// The type of an expression. A read of a component's props record has the signal of each prop in its fields.
    fn expr_ty(&self, e: &AExpr) -> Ty {
        let ty = self.ty(e.id);
        match &self.model.res[e.id.0 as usize] {
            Some(Res::Local(id)) if Some(*id) == self.props_param => props_signal_ty(&ty),
            _ => ty,
        }
    }

    fn function_item(mut self, f: &FnItem) -> Function {
        let mut params: Vec<Ty> = f.params.iter().map(|p| self.ty(p.id)).collect();
        if f.component.is_some() {
            self.props_param = f.params.first().map(|p| p.id);
            if let Some(first) = params.first_mut() {
                let signals = props_signal_ty(first);
                *first = signals;
            }
        }
        let ty = Ty::Fn(params, Box::new(self.ty(f.body.id)));
        for p in &f.params {
            self.bind(p.id);
        }
        // The props of a component are signals (SPEC 10.2): the names its first `let` binds are cells.
        if f.component.is_some() {
            if let Some(AStmt::Let { pattern, .. }) = f.body.stmts.first() {
                self.signal_ids.extend(record_binds(pattern));
            }
        }
        // The body of a component is a region when it is an `if`, a `match` or a call that returns an element
        // (ADR 0108).
        let body = if f.component.is_some() {
            self.with_last(Last::Element, |lw| lw.block_with(&f.body, Last::Element))
        } else {
            self.block(&f.body, true)
        };
        let ctx = self.ctxs.pop().expect("one frame per item");
        Function {
            name: f.name.name.clone(),
            file: self.path.to_string(),
            ty,
            params: f.params.len(),
            slots: ctx.next_slot,
            captures: Vec::new(),
            capture_tys: Vec::new(),
            body,
        }
    }

    /// The function of a `test` block: no parameters, and the body is its value (checked to be `()`).
    fn test_body(mut self, test: &kachel_syntax::ast::TestItem) -> Function {
        let body = self.block(&test.body, true);
        let ctx = self.ctxs.pop().expect("one frame per test");
        Function {
            name: format!("test \"{}\"", test.name),
            file: self.path.to_string(),
            ty: Ty::Fn(Vec::new(), Box::new(Ty::Unit)),
            params: 0,
            slots: ctx.next_slot,
            captures: Vec::new(),
            capture_tys: Vec::new(),
            body,
        }
    }

    /// The function of the default of a component prop: no parameters, and the value of the expression.
    fn default_item(mut self, value: &AExpr) -> Function {
        let body = self.expr_in(value, true);
        let ctx = self.ctxs.pop().expect("one frame per default");
        Function {
            name: String::new(),
            file: self.path.to_string(),
            ty: Ty::Fn(Vec::new(), Box::new(body.ty.to_ty())),
            params: 0,
            slots: ctx.next_slot,
            captures: Vec::new(),
            capture_tys: Vec::new(),
            body,
        }
    }

    fn initializer(mut self, package: &str, l: &LetItem) -> Function {
        let name = match &l.pattern {
            Pattern::Bind { name, .. } => name.name.clone(),
            _ => "_".to_string(),
        };
        let body = match (l.reactive, &l.pattern) {
            (Some(kind), Pattern::Bind { name, id }) => {
                let at = self.span(&l.span);
                Expr {
                    ty: Ty::Signal.into(),
                    span: at,
                    kind: self.new_signal(kind, state_label(package, &name.name), *id, &l.value, at),
                }
            }
            _ => self.expr_in(&l.value, true),
        };
        let ctx = self.ctxs.pop().expect("one frame per item");
        Function {
            name,
            file: self.path.to_string(),
            ty: Ty::Fn(Vec::new(), Box::new(body.ty.to_ty())),
            params: 0,
            slots: ctx.next_slot,
            captures: Vec::new(),
            capture_tys: Vec::new(),
            body,
        }
    }

    /// The signal of a `state` (a cell) or a `derived` value (a memo) with the value `value`.
    fn new_signal(&mut self, kind: ReactiveKind, name: Arc<str>, id: NodeId, value: &AExpr, at: Span) -> ExprKind {
        match kind {
            ReactiveKind::State => ExprKind::NewState {
                value: Box::new(self.expr(value)),
                name,
                schema: self.model.states.get(&id).cloned(),
                ty: self.model.state_types.get(&id).cloned(),
            },
            ReactiveKind::Derived => {
                let thunk = self.closure(0, at, |lw| lw.expr(value));
                ExprKind::NewDerived { thunk: Box::new(thunk), name }
            }
        }
    }

    /// Reads package state (ADR 0090): the handle that the global holds goes into a slot of the frame, and the signal is
    /// read there, as that of a component.
    fn package_signal(&mut self, global: usize, ty: Ty, span: Span) -> ExprKind {
        let (slot, handle) = self.package_handle(global, span);
        let read = Expr { ty: ty.into(), span, kind: ExprKind::Signal(slot) };
        ExprKind::Block { stmts: vec![handle], tail: Some(Box::new(read)) }
    }

    /// The statement that puts the handle of package state into a fresh slot, and the slot.
    fn package_handle(&mut self, global: usize, span: Span) -> (usize, Stmt) {
        let slot = self.temp();
        (slot, Stmt::Let { slot, value: Expr { ty: Ty::Signal.into(), span, kind: ExprKind::Global(global) } })
    }

    /// The slot with the handle of the signal that the name `e` refers to, if it is a `state` or `derived` value of the
    /// component or of the package.
    fn signal_slot(&mut self, e: &AExpr, stmts: &mut Vec<Stmt>) -> Option<usize> {
        match self.model.res[e.id.0 as usize].clone()? {
            Res::Local(binding) if self.signal_ids.contains(&binding) => {
                let top = self.top();
                Some(self.local_slot(binding, top))
            }
            Res::Item(g) => {
                let global = self.global_of[g].filter(|global| global.signal)?;
                let (slot, handle) = self.package_handle(global.index, self.span(&e.span));
                stmts.push(handle);
                Some(slot)
            }
            _ => None,
        }
    }

    /// Allocates a slot in the innermost frame for a binding.
    fn bind(&mut self, id: NodeId) -> usize {
        let ctx = self.ctxs.last_mut().expect("a frame is open");
        let slot = ctx.next_slot;
        ctx.slots.insert(id, slot);
        ctx.next_slot += 1;
        slot
    }

    /// Allocates an unnamed slot in the innermost frame.
    fn temp(&mut self) -> usize {
        let ctx = self.ctxs.last_mut().expect("a frame is open");
        let slot = ctx.next_slot;
        ctx.next_slot += 1;
        slot
    }

    /// Binds the names of a `let` pattern to the parts of `value`. A tuple or record pattern first stores
    /// the value in a temporary slot; each name then takes its part from that slot.
    fn destructure(&mut self, pattern: &Pattern, value: Expr, out: &mut Vec<Stmt>) {
        match pattern {
            Pattern::Error { .. } => unreachable!("a program with a syntax error is not lowered"),
            Pattern::Wild { .. } => out.push(Stmt::Expr(value)),
            // A variant pattern in a `let` is irrefutable (sema checks it): a one-variant enum. It is matched once
            // and its names are bound by that match.
            Pattern::Lit { .. } | Pattern::Variant { .. } => {
                let span = self.span(&pattern.span());
                let pat = self.match_pat(pattern);
                let unit = Expr { ty: Ty::Unit.into(), span, kind: ExprKind::Unit };
                out.push(Stmt::Expr(Expr {
                    ty: Ty::Unit.into(),
                    span,
                    kind: ExprKind::Match {
                        scrutinee: Box::new(value),
                        arms: vec![Arm { pat, guard: None, body: unit }],
                    },
                }));
            }
            Pattern::Bind { id, .. } => {
                let slot = self.bind(*id);
                out.push(Stmt::Let { slot, value });
            }
            Pattern::Tuple { items, span } => {
                let Ty::Tuple(tys) = value.ty.to_ty() else {
                    unreachable!("sema checks that a tuple pattern matches a tuple");
                };
                let tuple_ty = value.ty.clone();
                let slot = self.temp();
                out.push(Stmt::Let { slot, value });
                for (index, item) in items.iter().enumerate() {
                    let base = Expr { ty: tuple_ty.clone(), span: self.span(span), kind: ExprKind::Local(slot) };
                    let part = Expr {
                        ty: tys[index].clone().into(),
                        span: self.span(&item.span()),
                        kind: ExprKind::TupleItem { base: Box::new(base), index },
                    };
                    self.destructure(item, part, out);
                }
            }
            Pattern::Record { fields, span } => {
                let record_ty = value.ty.clone();
                let slot = self.temp();
                out.push(Stmt::Let { slot, value });
                for f in fields {
                    let Ty::Record(all, _) = &*record_ty else {
                        unreachable!("sema checks that a record pattern matches a record");
                    };
                    let field_ty = field_type(all, &f.name.name);
                    let base = Expr { ty: record_ty.clone(), span: self.span(span), kind: ExprKind::Local(slot) };
                    let part = Expr {
                        ty: field_ty.into(),
                        span: self.span(&f.pattern.span()),
                        kind: ExprKind::Field { base: Box::new(base), label: f.name.name.as_str().into() },
                    };
                    self.destructure(&f.pattern, part, out);
                }
            }
        }
    }

    /// The slot of a local binding in frame `depth`. A binding of an enclosing frame is captured: the
    /// frame gets a slot for it, and the capture is recorded so that the lambda's creation copies it.
    fn local_slot(&mut self, id: NodeId, depth: usize) -> usize {
        if let Some(&slot) = self.ctxs[depth].slots.get(&id) {
            return slot;
        }
        assert!(depth > 0, "sema resolves a local to a binding in scope");
        self.local_slot(id, depth - 1);
        let ctx = &mut self.ctxs[depth];
        let slot = ctx.next_slot;
        ctx.next_slot += 1;
        ctx.slots.insert(id, slot);
        ctx.captures.push((id, slot));
        slot
    }

    fn top(&self) -> usize {
        self.ctxs.len() - 1
    }

    /// The value of an option that a record literal leaves out (M6, ADR 0076; #175): a length, a color, or a variant of a
    /// prelude enum such as `Fit`'s `Stretch`.
    fn option_default(&self, default: &elements::OptionDefault, span: Span) -> Expr {
        let (ty, kind) = match default {
            elements::OptionDefault::Length(v) => (Ty::Length, ExprKind::Length(*v)),
            elements::OptionDefault::Color(c) => (Ty::Color, ExprKind::Color(*c)),
            elements::OptionDefault::Variant { enum_name, variant } => {
                let (index, global) = self.enums.prelude_enum(enum_name);
                let tag = self.enums.names[index].iter().position(|n| n == variant).expect("the default is a variant");
                let ty = Ty::Enum { id: global, name: enum_name.to_string(), args: Vec::new() };
                (ty, ExprKind::Variant { enum_id: index, tag, args: Vec::new() })
            }
        };
        Expr { ty: ty.into(), span, kind }
    }

    /// `Image(PATH)` or `Image(PATH, OPTIONS)` (M7, ADR 0079, #175): the `Paint` variant `Image` with the path and the
    /// options record. Without the record its options are the defaults of `elements::OPTIONS`, as a literal that leaves
    /// everything out would have them.
    fn image_paint(
        &mut self,
        e: &kachel_syntax::ast::Expr,
        args: &[kachel_syntax::ast::Expr],
        paint_enum: usize,
        paint_tag: usize,
    ) -> ExprKind {
        let path = self.expr(&args[0]);
        let span = self.span(&e.span);
        let record = match args.get(1) {
            Some(record) => self.expr(record),
            None => {
                let defaults = elements::options_of("Paint", "Image").expect("Image has options");
                let mut fields: Vec<(String, Ty)> = Vec::new();
                let mut values: Vec<(Arc<str>, Expr)> = Vec::new();
                for (name, default) in defaults {
                    let value = self.option_default(default, span.clone());
                    fields.push((name.to_string(), value.ty.to_ty()));
                    values.push((label(name), value));
                }
                fields.sort_by(|a, b| a.0.cmp(&b.0));
                let ty = Ty::Record(fields, None);
                Expr { ty: ty.into(), span: span.clone(), kind: ExprKind::Record(values) }
            }
        };
        ExprKind::Variant { enum_id: self.enums.index[&paint_enum], tag: paint_tag, args: vec![path, record] }
    }

    /// The value of `Shader(PATH, PARAMS)` (M7, ADR 0079): the `Paint` variant with the path and an array of
    /// `ShaderArg` variants, each the parameter's name and its value, in the order of the file's `Params`. Sema has
    /// checked the record, so every parameter of the call is in it. An effect (#174) is the `Effect` variant instead,
    /// with the margin as its third field.
    fn shader_paint(
        &mut self,
        e: &kachel_syntax::ast::Expr,
        args: &[kachel_syntax::ast::Expr],
        paint_enum: usize,
        paint_tag: usize,
    ) -> ExprKind {
        let call = self.model.shader_calls[&e.id].clone();
        let (paint_enum, paint_tag) = if call.use_ == kachel_shader::Use::Effect {
            (self.enums.prelude_enum("Effect").1, 0)
        } else {
            (paint_enum, paint_tag)
        };
        let fields: &[kachel_syntax::ast::FieldInit] = match args.get(1).map(|r| &r.kind) {
            Some(kachel_syntax::ast::ExprKind::Record(fields)) => fields,
            _ => &[],
        };
        let arg_enum = self.enums.index[&call.arg_enum];
        let arg_ty = Ty::Enum { id: call.arg_enum, name: "ShaderArg".into(), args: Vec::new() };
        let mut items = Vec::new();
        for (name, variant) in &call.args {
            let field = fields.iter().find(|f| f.name.name == *name).expect("sema checks every parameter");
            let span = self.span(&field.name.span);
            let label = Expr {
                ty: Ty::Str.into(),
                span: span.clone(),
                kind: ExprKind::Str(vec![crate::StrPart::Text(name.as_str().into())]),
            };
            let value = self.expr(&field.value);
            let kind = ExprKind::Variant { enum_id: arg_enum, tag: *variant, args: vec![label, value] };
            items.push(Expr { ty: arg_ty.clone().into(), span, kind });
        }
        let span = self.span(&e.span);
        // A function is named by its string `fn NAME` (ADR 0083): its name is not a value of the program.
        let path = match &call.function {
            Some(_) => Expr {
                ty: Ty::Str.into(),
                span: span.clone(),
                kind: ExprKind::Str(vec![crate::StrPart::Text(call.path.as_str().into())]),
            },
            None => self.expr(&args[0]),
        };
        let list = Expr { ty: Ty::Array(Box::new(arg_ty)).into(), span: span.clone(), kind: ExprKind::Array(items) };
        let mut fields = vec![path, list];
        if call.use_ == kachel_shader::Use::Effect {
            // The margin is any length expression (#174); a value below 0 counts as 0px (the UI clamps it).
            let margin = match args.get(2).map(|r| &r.kind) {
                Some(kachel_syntax::ast::ExprKind::Record(fields)) => {
                    fields.iter().find(|f| f.name.name == "margin").map(|f| self.expr(&f.value))
                }
                _ => None,
            };
            fields.push(margin.unwrap_or(Expr { ty: Ty::Length.into(), span, kind: ExprKind::Length(0.0) }));
        }
        ExprKind::Variant { enum_id: self.enums.index[&paint_enum], tag: paint_tag, args: fields }
    }

    fn span(&self, range: &Range<usize>) -> Span {
        self.lines.span_of(range.clone())
    }

    fn ty(&self, id: NodeId) -> Ty {
        self.model.types[id.0 as usize].clone()
    }

    /// `target = value` or `target op= value` (SPEC 4). A name is stored directly. A place below a name (a field or
    /// an element) becomes an update of the variable: the indexes are evaluated first, into slots, then the value.
    fn assign(&mut self, target: &AExpr, op: AssignOp, value: &AExpr, span: &Range<usize>, stmts: &mut Vec<Stmt>) {
        // A write of a whole state is a write of its cell (SPEC 10.2); a part of one is written below.
        if let AKind::Name(name) = &target.kind {
            if let Some(slot) = self.signal_slot(target, stmts) {
                let rhs = self.expr(value);
                let new_value = match op {
                    AssignOp::Set => rhs,
                    AssignOp::Compound(bin) => {
                        let current = Expr {
                            ty: self.ty(target.id).into(),
                            span: self.span(&target.span),
                            kind: ExprKind::Signal(slot),
                        };
                        Expr {
                            ty: current.ty.clone(),
                            span: self.span(&value.span),
                            kind: ExprKind::Binary { op: bin, lhs: Box::new(current), rhs: Box::new(rhs) },
                        }
                    }
                };
                stmts.push(Stmt::WriteState { slot, value: new_value, name: label(name), span: self.span(span) });
                return;
            }
        }
        let state = self.state_of_place(target, stmts);
        let (mut slot, root_ty, steps) = self.place(target, stmts);
        let rhs = self.expr(value);
        let mut new_value = match op {
            AssignOp::Set => rhs,
            AssignOp::Compound(bin) => {
                // The current value of the place, read through the same path.
                let root = match &state {
                    Some((cell, ..)) => ExprKind::Signal(*cell),
                    None => ExprKind::Local(slot),
                };
                let mut current = Expr { ty: root_ty.clone().into(), span: self.span(&target.span), kind: root };
                for step in &steps {
                    let kind = match &step.path {
                        PathStep::Field(label) => ExprKind::Field { base: Box::new(current), label: label.clone() },
                        PathStep::Index(temp) => ExprKind::Index {
                            base: Box::new(current),
                            index: Box::new(Expr {
                                ty: Ty::Int.into(),
                                span: self.span(&target.span),
                                kind: ExprKind::Local(*temp),
                            }),
                        },
                    };
                    current = Expr { ty: step.ty.clone().into(), span: self.span(&target.span), kind };
                }
                Expr {
                    ty: current.ty.clone(),
                    span: self.span(&value.span),
                    kind: ExprKind::Binary { op: bin, lhs: Box::new(current), rhs: Box::new(rhs) },
                }
            }
        };
        // A field or an element of a state (`pos.x += 1.0` in a handler): the new part is evaluated first, as it may write
        // the state itself; then the cell is read into a temporary, the part is replaced there, and the whole value is
        // written back (SPEC 10.2).
        if let Some((cell, ty, _)) = &state {
            let part = self.temp();
            let (part_ty, part_span) = (new_value.ty.clone(), new_value.span.clone());
            stmts.push(Stmt::Let { slot: part, value: new_value });
            new_value = Expr { ty: part_ty, span: part_span, kind: ExprKind::Local(part) };
            slot = self.temp();
            let whole = Expr { ty: ty.clone().into(), span: self.span(span), kind: ExprKind::Signal(*cell) };
            stmts.push(Stmt::Let { slot, value: whole });
        }
        if steps.is_empty() {
            stmts.push(Stmt::Assign { slot, value: new_value });
        } else {
            let path = steps.into_iter().map(|s| s.path).collect();
            stmts.push(Stmt::Update { slot, root: root_ty.clone(), path, value: new_value, span: self.span(span) });
            if let Some((state_slot, _, name)) = state {
                let value = Expr { ty: root_ty.into(), span: self.span(span), kind: ExprKind::Local(slot) };
                stmts.push(Stmt::WriteState { slot: state_slot, value, name, span: self.span(span) });
            }
        }
    }

    /// The state that a place below a name is in (`pos.x` of a `state pos`): its cell's slot, its type and its name.
    /// `None` for a place that is not below a state.
    fn state_of_place(&mut self, target: &AExpr, stmts: &mut Vec<Stmt>) -> Option<(usize, Ty, Arc<str>)> {
        let mut e = target;
        loop {
            match &e.kind {
                AKind::Member { base, .. } | AKind::Index { base, .. } => e = base,
                AKind::Name(name) => {
                    let slot = self.signal_slot(e, stmts)?;
                    return Some((slot, self.ty(e.id), label(name)));
                }
                _ => return None,
            }
        }
    }

    /// The root variable of a place and the steps below it, from the outside in order of evaluation (the indexes
    /// of the outer places are evaluated after the inner ones). Each index is stored in a fresh slot.
    fn place(&mut self, target: &AExpr, stmts: &mut Vec<Stmt>) -> (usize, Ty, Vec<PlaceStep>) {
        match &target.kind {
            AKind::Name(_) => {
                let binding = match self.model.res[target.id.0 as usize].clone() {
                    Some(Res::Local(binding)) => binding,
                    // Package state: `assign` reads its cell into a slot of its own, and replaces the part there.
                    Some(Res::Item(_)) => return (usize::MAX, self.ty(target.id), Vec::new()),
                    _ => unreachable!("sema resolves an assignment target to a local or to package state"),
                };
                let top = self.top();
                let slot = self.local_slot(binding, top);
                (slot, self.ty(target.id), Vec::new())
            }
            AKind::Member { base, name } => {
                let (root, root_ty, mut steps) = self.place(base, stmts);
                steps.push(PlaceStep { path: PathStep::Field(label(&name.name)), ty: self.ty(target.id) });
                (root, root_ty, steps)
            }
            AKind::Index { base, index } => {
                let (root, root_ty, mut steps) = self.place(base, stmts);
                let value = self.expr(index);
                let temp = self.temp();
                stmts.push(Stmt::Let { slot: temp, value });
                steps.push(PlaceStep { path: PathStep::Index(temp), ty: self.ty(target.id) });
                (root, root_ty, steps)
            }
            _ => unreachable!("sema accepts only places as assignment targets"),
        }
    }

    /// The block `b`; `in_tail` says whether the block is in tail position (SPEC 7), which makes its last expression a
    /// tail
    /// position too. The statements are never in tail position, except the operand of `return`.
    fn block(&mut self, b: &Block, in_tail: bool) -> Expr {
        self.block_with(b, Last::Value { tail: in_tail })
    }

    /// Runs `f` in the frame, with `last` as the way its `return`s lower their values; the frame's way is restored
    /// after.
    fn with_last<T>(&mut self, last: Last, f: impl FnOnce(&mut Self) -> T) -> T {
        let old = std::mem::replace(&mut self.ctxs.last_mut().expect("a frame is open").last, last);
        let out = f(self);
        self.ctxs.last_mut().expect("a frame is open").last = old;
        out
    }

    /// The block `b`, with its last expression lowered as `last` says (ADR 0108). A branch sets its frame to `Kids`, so
    /// a `return` in it gives the children of the branch.
    fn block_with(&mut self, b: &Block, last: Last) -> Expr {
        if matches!(last, Last::Kids) {
            return self.with_last(Last::Kids, |lw| lw.lower_block(b, last));
        }
        self.lower_block(b, last)
    }

    fn lower_block(&mut self, b: &Block, last: Last) -> Expr {
        let ty = match last {
            Last::Kids => Ty::Array(Box::new(Ty::Element)),
            Last::Value { .. } | Last::Element => self.ty(b.id),
        };
        let span = self.span(&b.span);
        let mut stmts = Vec::new();
        let mut tail = None;
        let n = b.stmts.len();
        for (i, s) in b.stmts.iter().enumerate() {
            match s {
                AStmt::Let { pattern, value, .. } => {
                    let v = self.expr(value);
                    self.destructure(pattern, v, &mut stmts);
                }
                AStmt::Var { id, value, .. } => {
                    let v = self.expr(value);
                    let slot = self.bind(*id);
                    stmts.push(Stmt::Let { slot, value: v });
                }
                AStmt::Assign { target, op, value, span, .. } => self.assign(target, *op, value, span, &mut stmts),
                AStmt::Reactive { kind, name, id, value, span, .. } => {
                    let at = self.span(span);
                    let made = self.new_signal(*kind, label(&name.name), *id, value, at);
                    let slot = self.bind(*id);
                    self.signal_ids.insert(*id);
                    // The slot of a signal holds its handle, a word of `Ty::Signal` (ADR 0036, "Signals and UI").
                    stmts.push(Stmt::Let { slot, value: Expr { ty: Ty::Signal.into(), span: at, kind: made } });
                }
                AStmt::Break { .. } => stmts.push(Stmt::Break),
                AStmt::Continue { .. } => stmts.push(Stmt::Continue),
                AStmt::Return { value, span } => {
                    // The value is lowered as the last expression of the frame's body or branch (ADR 0108).
                    let last = self.ctxs.last().expect("a frame is open").last;
                    let v = match (value, last) {
                        (Some(x), Last::Value { .. }) => self.expr_in(x, true),
                        (Some(x), Last::Element) => self.element_tail(x),
                        (Some(x), Last::Kids) => self.kids_of(x),
                        (None, Last::Kids) => {
                            let span = self.span(span);
                            self.empty_kids(span)
                        }
                        (None, _) => Expr { ty: Ty::Unit.into(), span: self.span(span), kind: ExprKind::Unit },
                    };
                    stmts.push(Stmt::Return(v));
                }
                AStmt::Expr(x) => {
                    if i + 1 != n {
                        stmts.push(Stmt::Expr(self.expr_in(x, false)));
                        continue;
                    }
                    let v = match last {
                        Last::Value { tail: in_tail } => self.expr_in(x, in_tail),
                        Last::Element => self.element_tail(x),
                        Last::Kids => self.kids_of(x),
                    };
                    tail = Some(Box::new(v));
                }
            }
        }
        // A branch of a region that ends without an expression gives no children.
        if matches!(last, Last::Kids) && tail.is_none() {
            tail = Some(Box::new(self.empty_kids(span)));
        }
        Expr { ty: ty.into(), span, kind: ExprKind::Block { stmts, tail } }
    }

    /// The last expression of a component's body (ADR 0108, point 3): an `if`, a `match` or a call that returns an
    /// element is a region, and its element is the first child of the region; any other expression is lowered as
    /// before.
    fn element_tail(&mut self, x: &AExpr) -> Expr {
        if !self.is_region(x) {
            return self.expr_in(x, true);
        }
        let span = self.span(&x.span);
        let child = self.region_child(x);
        let kids = Expr { ty: Ty::Array(Box::new(Ty::Element)).into(), span, kind: ExprKind::Children(vec![child]) };
        let index = Expr { ty: Ty::Int.into(), span, kind: ExprKind::Int(0) };
        Expr { ty: Ty::Element.into(), span, kind: ExprKind::Index { base: Box::new(kids), index: Box::new(index) } }
    }

    /// The children of a branch that is an expression: a block, or one child (ADR 0108).
    fn kids_of(&mut self, x: &AExpr) -> Expr {
        self.with_last(Last::Kids, |lw| {
            if let AKind::Block(b) = &x.kind {
                return lw.block_with(b, Last::Kids);
            }
            let span = lw.span(&x.span);
            let child = lw.region_child(x);
            Expr { ty: Ty::Array(Box::new(Ty::Element)).into(), span, kind: ExprKind::Children(vec![child]) }
        })
    }

    /// The children of nothing, as the last branch of a region that has no `else`.
    fn empty_kids(&self, span: Span) -> Expr {
        Expr { ty: Ty::Array(Box::new(Ty::Element)).into(), span, kind: ExprKind::Children(Vec::new()) }
    }

    /// Whether an expression is a region when it is a component's body or a branch of one (ADR 0108): an `if`, a
    /// `match`, or a call that returns an element.
    fn is_region(&self, x: &AExpr) -> bool {
        matches!(self.ty(x.id), Ty::Element) && matches!(x.kind, AKind::If { .. } | AKind::Match { .. })
            || self.is_element_call(x)
    }

    /// A call of a function or a value that returns an element. A builtin and a variant are not one.
    fn is_element_call(&self, x: &AExpr) -> bool {
        let AKind::Call { callee, .. } = &x.kind else { return false };
        matches!(self.ty(x.id), Ty::Element)
            && !matches!(self.model.res[callee.id.0 as usize], Some(Res::Builtin(_) | Res::Variant { .. }))
    }

    /// The child of an expression that is a region (ADR 0108): an `if`, a `match` or a call that returns an element
    /// is one region, any other expression is one child.
    fn region_child(&mut self, x: &AExpr) -> Child {
        match &x.kind {
            AKind::If { .. } => self.if_region(x),
            AKind::Match { scrutinee, arms } => {
                let span = self.span(&scrutinee.span);
                let pats: Vec<(&Pattern, Option<&AExpr>)> =
                    arms.iter().map(|a| (&a.pattern, a.guard.as_ref())).collect();
                let select = self.match_select(scrutinee, &pats, span);
                let value_ty = selector_value_ty(&select.ty);
                let mut bodies = Vec::with_capacity(arms.len() + 1);
                for arm in arms {
                    bodies.push(self.closure_of(vec![value_ty.clone()], span, |lw| {
                        let pat = lw.match_pat(&arm.pattern);
                        let kids = lw.kids_of(&arm.body);
                        lw.match_one(pat, kids, value_ty.clone(), span)
                    }));
                }
                bodies.push(self.closure_of(vec![value_ty.clone()], span, |lw| lw.empty_kids(span)));
                Child::Select { select: Box::new(select), branches: bodies }
            }
            AKind::Call { .. } if self.is_element_call(x) => self.call_region(x),
            _ => Child::One(Box::new(self.expr(x))),
        }
    }

    /// The region of an `if` expression: the branch whose condition holds, its children from `kids_of`.
    fn if_region(&mut self, x: &AExpr) -> Child {
        let span = self.span(&x.span);
        let mut branches: Vec<(&AExpr, &Block)> = Vec::new();
        let mut rest: Option<&AExpr> = Some(x);
        let mut otherwise: Option<&AExpr> = None;
        while let Some(e) = rest {
            match &e.kind {
                AKind::If { cond, then, els, .. } => {
                    branches.push((cond, then));
                    rest = els.as_deref();
                }
                _ => {
                    otherwise = Some(e);
                    rest = None;
                }
            }
        }
        let conds: Vec<&AExpr> = branches.iter().map(|(c, _)| *c).collect();
        let select = self.if_select(&conds, span);
        let mut bodies: Vec<Expr> =
            branches.iter().map(|(_, b)| self.closure(1, span, |lw| lw.block_with(b, Last::Kids))).collect();
        bodies.push(self.closure(1, span, |lw| match otherwise {
            Some(e) => lw.kids_of(e),
            None => lw.empty_kids(span),
        }));
        Child::Select { select: Box::new(select), branches: bodies }
    }

    /// Whether the callee of an element call is a value that can change (a `state`, a `derived`, a prop, a field of a
    /// record), and not a function of the program or a function literal.
    fn is_function_value(&self, callee: &AExpr) -> bool {
        match self.model.res[callee.id.0 as usize] {
            Some(Res::Item(g)) => self.global_of[g].is_some(),
            _ => !matches!(callee.kind, AKind::Lambda { .. }),
        }
    }

    /// The region of a call that returns an element (ADR 0108, point 2). The selector gives the function, when it is a
    /// value, and the values of the compared arguments (those that are not elements and not function literals); the branch
    /// makes the call with them, and evaluates the other arguments in place. With nothing compared, or only literals, the
    /// call is one child.
    fn call_region(&mut self, x: &AExpr) -> Child {
        let AKind::Call { callee, args } = &x.kind else { unreachable!("a call region is a call") };
        let span = self.span(&x.span);
        let compared: Vec<usize> = (0..args.len())
            .filter(|&i| !matches!(args[i].kind, AKind::Lambda { .. }) && !has_element(&self.ty(args[i].id)))
            .collect();
        let by_value = self.is_function_value(callee);
        if !by_value && compared.iter().all(|&i| is_literal(&args[i])) {
            return Child::One(Box::new(self.expr(x)));
        }
        // The compared values in order: the function first, when it is one of them.
        let first_arg = usize::from(by_value);
        let count = first_arg + compared.len();
        let select = self.closure(0, span, |lw| {
            let mut values: Vec<Expr> = Vec::with_capacity(count);
            if by_value {
                values.push(lw.expr(callee));
            }
            values.extend(compared.iter().map(|&i| lw.expr(&args[i])));
            let value = if values.len() == 1 {
                values.remove(0)
            } else {
                let ty = Ty::Tuple(values.iter().map(|v| v.ty.to_ty()).collect());
                Expr { ty: ty.into(), span, kind: ExprKind::Tuple(values) }
            };
            let pair = Ty::Tuple(vec![Ty::Int, value.ty.to_ty()]);
            let index = Expr { ty: Ty::Int.into(), span, kind: ExprKind::Int(0) };
            Expr { ty: pair.into(), span, kind: ExprKind::Tuple(vec![index, value]) }
        });
        let value_ty = selector_value_ty(&select.ty);
        let parts: Vec<Ty> = match &value_ty {
            Ty::Tuple(ts) if count > 1 => ts.clone(),
            _ => vec![value_ty.clone()],
        };
        let ret = self.ty(x.id);
        let branch = self.closure_of(vec![value_ty.clone()], span, |lw| {
            let read = |k: usize| {
                let local = Expr { ty: value_ty.clone().into(), span, kind: ExprKind::Local(0) };
                if count == 1 {
                    return local;
                }
                Expr {
                    ty: parts[k].clone().into(),
                    span,
                    kind: ExprKind::TupleItem { base: Box::new(local), index: k },
                }
            };
            let call_args: Vec<Expr> = (0..args.len())
                .map(|i| match compared.iter().position(|&c| c == i) {
                    Some(k) => read(first_arg + k),
                    None => lw.expr(&args[i]),
                })
                .collect();
            let callee = if by_value { read(0) } else { lw.expr(callee) };
            let call = Expr {
                ty: ret.clone().into(),
                span,
                kind: ExprKind::Call { callee: Box::new(callee), args: call_args, tail: false },
            };
            Expr {
                ty: Ty::Array(Box::new(Ty::Element)).into(),
                span,
                kind: ExprKind::Children(vec![Child::One(Box::new(call))]),
            }
        });
        Child::Select { select: Box::new(select), branches: vec![branch] }
    }

    /// Lowers a lambda to a function of its own, and returns the expression that creates the closure.
    fn lambda(&mut self, params: &[kachel_syntax::ast::Param], body: &Block, ty: Ty) -> ExprKind {
        let func = self.functions.len();
        self.functions.push(placeholder(self.path));
        self.ctxs.push(FrameCtx::default());
        for p in params {
            self.bind(p.id);
        }
        let body = self.block(body, true);
        let ctx = self.ctxs.pop().expect("the lambda's frame");
        // The captured bindings are slots of the creating frame, which is now the innermost one.
        let outer = self.top();
        let mut captures = Vec::new();
        let mut inner = Vec::new();
        let mut capture_tys = Vec::new();
        for (id, slot) in &ctx.captures {
            captures.push(self.local_slot(*id, outer));
            inner.push(*slot);
            // A signal is captured as its handle, a word of `Ty::Signal` (ADR 0036, "Signals and UI").
            capture_tys.push(if self.signal_ids.contains(id) { Ty::Signal } else { self.ty(*id) });
        }
        self.functions[func] = Function {
            name: "<lambda>".to_string(),
            file: self.path.to_string(),
            ty,
            params: params.len(),
            slots: ctx.next_slot,
            captures: inner,
            capture_tys,
            body,
        };
        ExprKind::Lambda { func, captures }
    }

    /// A pattern at run time. The names it binds get slots of the current frame; a variant pattern takes its
    /// enum and tag from the resolution sema recorded at the pattern.
    fn match_pat(&mut self, p: &Pattern) -> MatchPat {
        match p {
            Pattern::Error { .. } => unreachable!("a program with a syntax error is not lowered"),
            Pattern::Wild { .. } => MatchPat::Wild,
            Pattern::Bind { id, .. } => MatchPat::Bind(self.bind(*id)),
            Pattern::Lit { value, .. } => MatchPat::Lit(match value {
                LitValue::Int(n) => Literal::Int(*n),
                LitValue::Str(s) => Literal::Str(s.as_str().into()),
                LitValue::Bool(b) => Literal::Bool(*b),
            }),
            Pattern::Tuple { items, .. } => MatchPat::Tuple(items.iter().map(|i| self.match_pat(i)).collect()),
            Pattern::Record { fields, .. } => {
                MatchPat::Record(fields.iter().map(|f| (label(&f.name.name), self.match_pat(&f.pattern))).collect())
            }
            Pattern::Variant { args, id, .. } => {
                let Some(Res::Variant { enum_id, tag }) = self.model.res[id.0 as usize].clone() else {
                    unreachable!("sema resolves every variant pattern")
                };
                MatchPat::Variant {
                    enum_id: self.enums.index[&enum_id],
                    tag,
                    args: args.iter().map(|a| self.match_pat(a)).collect(),
                }
            }
        }
    }

    /// One arm of a `match`: its pattern (which binds first), its guard and its body.
    fn arm(&mut self, a: &AArm, tail: bool) -> Arm {
        let pat = self.match_pat(&a.pattern);
        let guard = a.guard.as_ref().map(|g| self.expr(g));
        let body = self.expr_in(&a.body, tail);
        Arm { pat, guard, body }
    }

    /// `calls.offer(target, name, f)` (ADR 0111): an offer of `f` with an adapter that gets the text of the arguments
    /// and answers the text of the result (`json.encode` of the value, or of the `Result`). `f` is evaluated once, here,
    /// and the adapter captures it; the target and the name follow.
    fn offer(&mut self, e: &AExpr, args: &[AExpr]) -> ExprKind {
        let span = self.span(&e.span);
        let schema = self.model.offers[&e.id].clone();
        let f = &args[2];
        let Ty::Fn(params, result) = self.ty(f.id) else {
            unreachable!("sema checks that calls.offer takes a function")
        };
        // The parameter names: a lambda's own, or those of a named function of the program; none otherwise.
        let names: Vec<String> = match &f.kind {
            AKind::Lambda { params, .. } => params.iter().map(|p| p.name.name.clone()).collect(),
            AKind::Name(_) | AKind::Member { .. } => match self.model.res[f.id.0 as usize].clone() {
                Some(Res::Item(g)) if self.global_of[g].is_none() => self.item_names[g].clone(),
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
        // The arguments are evaluated in their order, target, name, then f, which is evaluated once, here.
        let target_slot = self.new_slot();
        let name_slot = self.new_slot();
        let target_value = self.expr(&args[0]);
        let name_value = self.expr(&args[1]);
        let f_slot = self.bind(f.id);
        let f_value = self.expr(f);
        let adapter =
            self.closure_of(vec![Ty::Str], span, |lw| lw.offer_adapter(f.id, &params, &result, &schema.args, &span));
        let local = |slot: usize| Expr { ty: Ty::Str.into(), span, kind: ExprKind::Local(slot) };
        let texts = |xs: &[String]| Expr {
            ty: Ty::Array(Box::new(Ty::Str)).into(),
            span,
            kind: ExprKind::Array(xs.iter().map(|x| str_text(x, &span)).collect()),
        };
        let native_args = vec![
            local(target_slot),
            local(name_slot),
            texts(&schema.param_texts),
            texts(&names),
            str_text(&schema.result_text, &span),
            adapter,
        ];
        let call = Expr {
            ty: Ty::Unit.into(),
            span,
            kind: ExprKind::Native {
                native: Native::Calls(kachel_std::CallsOp::Offer),
                args: native_args,
                tys: Vec::new(),
            },
        };
        let stmts = vec![
            Stmt::Let { slot: target_slot, value: target_value },
            Stmt::Let { slot: name_slot, value: name_value },
            Stmt::Let { slot: f_slot, value: f_value },
        ];
        ExprKind::Block { stmts, tail: Some(Box::new(call)) }
    }

    /// The adapter of an offer (ADR 0111): its text (parameter 0) is the arguments as JSON, decoded to the parameters'
    /// types; the function `f` is called with them, and the answer is `json.encode` of its result. Text that does not
    /// decode gives "" (the host checks the arguments before a call, so this does not happen).
    fn offer_adapter(
        &mut self,
        f: NodeId,
        params: &[Ty],
        result: &Ty,
        args: &kachel_sema::JsonSchema,
        span: &Span,
    ) -> Expr {
        let f_slot = self.local_slot(f, self.top());
        let callee = Expr {
            ty: Ty::Fn(params.to_vec(), Box::new(result.clone())).into(),
            span: *span,
            kind: ExprKind::Local(f_slot),
        };
        let json_encode = self.json_encode;
        let encode = |value: Expr| Expr {
            ty: Ty::Str.into(),
            span: *span,
            kind: ExprKind::Call {
                callee: Box::new(Expr {
                    ty: Ty::Fn(vec![value.ty.to_ty()], Box::new(Ty::Str)).into(),
                    span: *span,
                    kind: ExprKind::Function(json_encode),
                }),
                args: vec![value],
                tail: false,
            },
        };
        if params.is_empty() {
            let answer = Expr {
                ty: result.clone().into(),
                span: *span,
                kind: ExprKind::Call { callee: Box::new(callee), args: Vec::new(), tail: false },
            };
            return encode(answer);
        }
        let arg_ty = if params.len() == 1 { params[0].clone() } else { Ty::Tuple(params.to_vec()) };
        let (result_index, result_global) = self.enums.prelude_enum("Result");
        let decoded_ty = Ty::Enum { id: result_global, name: "Result".into(), args: vec![arg_ty.clone(), Ty::Str] };
        let ok_tag =
            self.enums.names[result_index].iter().position(|n| n == "Ok").expect("the prelude's Result has Ok");
        let slots: Vec<usize> = params.iter().map(|_| self.new_slot()).collect();
        let call_args: Vec<Expr> = slots
            .iter()
            .zip(params)
            .map(|(slot, ty)| Expr { ty: ty.clone().into(), span: *span, kind: ExprKind::Local(*slot) })
            .collect();
        let mut pats: Vec<MatchPat> = slots.iter().map(|slot| MatchPat::Bind(*slot)).collect();
        let pat = if pats.len() == 1 { pats.remove(0) } else { MatchPat::Tuple(pats) };
        let answer = Expr {
            ty: result.clone().into(),
            span: *span,
            kind: ExprKind::Call { callee: Box::new(callee), args: call_args, tail: false },
        };
        let text = Expr { ty: Ty::Str.into(), span: *span, kind: ExprKind::Local(0) };
        let decode = Expr {
            ty: decoded_ty.into(),
            span: *span,
            kind: ExprKind::JsonDecode { schema: Some(args.clone()), arg: Box::new(text) },
        };
        let arms = vec![
            Arm {
                pat: MatchPat::Variant { enum_id: result_index, tag: ok_tag, args: vec![pat] },
                guard: None,
                body: encode(answer),
            },
            Arm { pat: MatchPat::Wild, guard: None, body: str_text("", span) },
        ];
        Expr { ty: Ty::Str.into(), span: *span, kind: ExprKind::Match { scrutinee: Box::new(decode), arms } }
    }

    /// A closure of `params` parameters whose body is lowered in a frame of its own (SPEC 10.2): a binding or a region
    /// reads the bindings it needs through the captures of a lambda, so it is built from the scope it is written in.
    fn closure(&mut self, params: usize, span: Span, body: impl FnOnce(&mut Self) -> Expr) -> Expr {
        self.closure_of(vec![Ty::Unit; params], span, body)
    }

    /// A closure whose parameters have the types `param_tys` (the value of a branch, the item of a `for`), as
    /// `closure`.
    fn closure_of(&mut self, param_tys: Vec<Ty>, span: Span, body: impl FnOnce(&mut Self) -> Expr) -> Expr {
        let func = self.functions.len();
        self.functions.push(placeholder(self.path));
        self.ctxs.push(FrameCtx::default());
        for _ in 0..param_tys.len() {
            self.new_slot();
        }
        let body = body(self);
        let ctx = self.ctxs.pop().expect("the closure's frame");
        let outer = self.top();
        let mut captures = Vec::new();
        let mut inner = Vec::new();
        let mut capture_tys = Vec::new();
        for (id, slot) in &ctx.captures {
            captures.push(self.local_slot(*id, outer));
            inner.push(*slot);
            // A signal is captured as its handle, a word of `Ty::Signal` (ADR 0036, "Signals and UI").
            capture_tys.push(if self.signal_ids.contains(id) { Ty::Signal } else { self.ty(*id) });
        }
        // A closure is a function value (ADR 0036, G5): its type is the function type of its parameters and its body.
        let params = param_tys.len();
        let ty = Ty::Fn(param_tys, Box::new(body.ty.to_ty()));
        self.functions[func] = Function {
            name: "<closure>".to_string(),
            file: self.path.to_string(),
            ty: ty.clone(),
            params,
            slots: ctx.next_slot,
            captures: inner,
            capture_tys,
            body,
        };
        Expr { ty: ty.into(), span, kind: ExprKind::Lambda { func, captures } }
    }

    /// A fresh slot in the innermost frame, for a value that no name refers to.
    fn new_slot(&mut self) -> usize {
        let ctx = self.ctxs.last_mut().expect("a frame is open");
        let slot = ctx.next_slot;
        ctx.next_slot += 1;
        slot
    }

    /// The closure of a prop: a binding of its value (SPEC 10.2). The expression is lowered inside the closure.
    fn prop_binding(&mut self, src: Src, span: Span) -> Expr {
        self.closure(0, span, |lw| match src {
            Src::Ast(e) => lw.expr(e),
            Src::Lit(ty, kind) => Expr { ty: ty.into(), span, kind },
        })
    }

    /// The body of a `for` whose pattern destructures the item (ADR 0028, amendment). Parameter 0 is the item's cell.
    /// Each
    /// name the pattern binds becomes a `derived` value that reads the cell and projects the name's part of the item,
    /// so
    /// the names are signals like a plain name; a name the pattern does not bind is not made.
    fn destructured_item(&mut self, pattern: &Pattern, item: Ty, body: &[ElementEntry], span: Span) -> Expr {
        let top = self.top();
        let cell = cell_id(top);
        self.ctxs[top].slots.insert(cell, 0);
        self.signal_ids.insert(cell);
        let mut stmts = Vec::new();
        for (leaf, name) in pattern_names(pattern) {
            let leaf_ty = self.ty(leaf);
            let thunk = self.closure(0, span, |lw| {
                let top = lw.top();
                let cell_slot = lw.local_slot(cell, top);
                // The pattern binds every name in this frame: the leaf's own slot is the one it reads.
                let pat = lw.match_pat(pattern);
                let leaf_slot = lw.local_slot(leaf, top);
                let value = Expr { ty: leaf_ty.clone().into(), span, kind: ExprKind::Local(leaf_slot) };
                let scrutinee = Expr { ty: item.clone().into(), span, kind: ExprKind::Signal(cell_slot) };
                Expr {
                    ty: leaf_ty.clone().into(),
                    span,
                    kind: ExprKind::Match {
                        scrutinee: Box::new(scrutinee),
                        arms: vec![Arm { pat, guard: None, body: value }],
                    },
                }
            });
            let slot = self.bind(leaf);
            self.signal_ids.insert(leaf);
            stmts.push(Stmt::Let {
                slot,
                value: Expr {
                    ty: Ty::Signal.into(),
                    span,
                    kind: ExprKind::NewDerived { thunk: Box::new(thunk), name: label(&name) },
                },
            });
        }
        let kids = self.children_expr(body, span);
        Expr { ty: kids.ty.clone(), span, kind: ExprKind::Block { stmts, tail: Some(Box::new(kids)) } }
    }

    /// The children of a list of entries, as one expression: the children of a branch, an item or an arm (SPEC 10.2).
    /// Its
    /// value is the array of the children (`nodes::children_words`), so the closure that gives it returns that array.
    fn children_expr(&mut self, entries: &[ElementEntry], span: Span) -> Expr {
        let kids = entries.iter().map(|x| self.child(x)).collect();
        Expr { ty: Ty::Array(Box::new(Ty::Element)).into(), span, kind: ExprKind::Children(kids) }
    }

    /// `match` on the local in slot 0 (the item or value of a closure) with one pattern, whose body is `body`.
    fn match_one(&self, pat: MatchPat, body: Expr, scrutinee_ty: Ty, span: Span) -> Expr {
        let scrutinee = Expr { ty: scrutinee_ty.into(), span, kind: ExprKind::Local(0) };
        Expr {
            ty: body.ty.clone(),
            span,
            kind: ExprKind::Match { scrutinee: Box::new(scrutinee), arms: vec![Arm { pat, guard: None, body }] },
        }
    }

    /// The pair `(index, value)` of a region's selector, as an expression: `value` is `()` for `if`, of type
    /// `value_ty`.
    /// The pair has the tuple type of its items (the runtime builds it as a tuple, ADR 0036, "Interpreter (M3-08)").
    fn branch_pair(&self, index: usize, value: ExprKind, value_ty: Ty, span: Span) -> Expr {
        let items = vec![
            Expr { ty: Ty::Int.into(), span, kind: ExprKind::Int(index as i64) },
            Expr { ty: value_ty.clone().into(), span, kind: value },
        ];
        Expr { ty: Ty::Tuple(vec![Ty::Int, value_ty]).into(), span, kind: ExprKind::Tuple(items) }
    }

    /// An element (SPEC 10.1). Each prop is a closure of no parameters, a binding of the value given or of the built-in
    /// default (SPEC 10.2). The props are in label order, the order of a component's props record. Children keep their
    /// order.
    fn element(&mut self, e: &AExpr, entries: &[ElementEntry]) -> ExprKind {
        let span = self.span(&e.span);
        let target = self.model.res[e.id.0 as usize].clone();
        // The names of the props of the target: a bare name is one of them, or else a child (sema decides the same).
        let prop_names: Vec<String> = match &target {
            Some(Res::Element(ElementRef::Component(global))) => {
                self.props[global].iter().map(|(name, _)| name.to_string()).collect()
            }
            Some(Res::Element(builtin)) => {
                self.builtin_props(*builtin).into_iter().map(|(name, _, _)| name.to_string()).collect()
            }
            _ => Vec::new(),
        };
        let mut given: Vec<(Arc<str>, Src)> = Vec::new();
        let mut children = Vec::new();
        for entry in entries {
            match entry {
                ElementEntry::Prop(field) => given.push((label(&field.name.name), Src::Ast(&field.value))),
                ElementEntry::Bare(expr) => match &expr.kind {
                    AKind::Name(name) if prop_names.contains(name) => given.push((label(name), Src::Ast(expr))),
                    _ => children.push(self.child(entry)),
                },
                _ => children.push(self.child(entry)),
            }
        }
        let (kind, mut props) = match target {
            Some(Res::Element(ElementRef::Component(global))) => {
                // The props given. A prop left out takes its default when the instance is built (ADR 0023), so a panic
                // in
                // the default belongs to this component. Sema reports a required prop that is not set (E0305).
                let table = self.props;
                let mut props = Vec::new();
                for (name, _) in &table[&global] {
                    if let Some(src) = take_prop(&mut given, name) {
                        let value = self.prop_binding(src, span);
                        props.push((name.clone(), value));
                    }
                }
                (ElementKind::Component(global), props)
            }
            Some(Res::Element(builtin)) => {
                let kind = match builtin {
                    ElementRef::Text => ElementKind::Text,
                    ElementRef::Row => ElementKind::Row,
                    ElementRef::Column => ElementKind::Column,
                    ElementRef::Box => ElementKind::Box,
                    ElementRef::Scroll => ElementKind::Scroll,
                    ElementRef::TextField => ElementKind::TextField,
                    ElementRef::Popup => ElementKind::Popup,
                    ElementRef::Panel => ElementKind::Panel,
                    ElementRef::Window => ElementKind::Window,
                    ElementRef::Component(_) => unreachable!("a component is handled above"),
                };
                let mut props = Vec::new();
                for (name, ty, fill) in self.builtin_props(builtin) {
                    let src = match (take_prop(&mut given, name), fill) {
                        (Some(src), _) => Some(src),
                        (None, Fill::Default(default)) => Some(Src::Lit(ty, default)),
                        (None, Fill::Optional) => None,
                        // Sema reports a required prop that is not set (E0305).
                        (None, Fill::Required) => unreachable!("sema reports a missing required prop (E0305)"),
                    };
                    if let Some(src) = src {
                        // The animations of the prop are props of their own, named by the prop (ADR 0068).
                        let animations = match &src {
                            Src::Ast(e) => self.animated_props(name, e),
                            Src::Lit(..) => Vec::new(),
                        };
                        let value = self.prop_binding(src, span);
                        props.push((label(name), value));
                        for (animation, record) in animations {
                            let value = self.prop_binding(Src::Ast(record), span);
                            props.push((animation, value));
                        }
                    }
                }
                (kind, props)
            }
            _ => unreachable!("sema resolves every element of a checked package"),
        };
        props.sort_by(|a, b| a.0.cmp(&b.0));
        ExprKind::Element { kind, props, children }
    }

    /// The motions of the gliding arguments of the paints of a `paint` value (M6-07c, ADR 0077): for item K of the list
    /// literal (or of its inner value under a `~`), an argument ARG that is a `~` of a call of a `Paint` variant gives
    /// `$motion:{prefix}paint[K].ARG` with its motion. `prefix` is `hover:` or `pressed:` inside a modifier block.
    fn paint_arg_props<'e>(&self, prefix: &str, e: &'e AExpr) -> Vec<(Arc<str>, &'e AExpr)> {
        let list = match &e.kind {
            AKind::Motion { value, .. } => &**value,
            _ => e,
        };
        let AKind::Array(items) = &list.kind else { return Vec::new() };
        let mut out = Vec::new();
        for (k, item) in items.iter().enumerate() {
            let AKind::Call { callee, args } = &item.kind else { continue };
            // The `~` option of an image's `slice` glides by name, as a shader's parameter does (#175): `paint[K].slice`.
            if self.model.image_calls.contains(&item.id) {
                if let Some(AKind::Record(fields)) = args.get(1).map(|r| &r.kind) {
                    for f in fields {
                        if let AKind::Motion { motion, .. } = &f.value.kind {
                            out.push((label(&format!("$motion:{prefix}paint[{k}].{}", f.name.name)), &**motion));
                        }
                    }
                }
                continue;
            }
            // The `~` parameters of a shader glide by name (M7-07, ADR 0079): `paint[K].NAME`.
            if self.model.shader_calls.contains_key(&item.id) {
                if let Some(AKind::Record(fields)) = args.get(1).map(|r| &r.kind) {
                    for f in fields {
                        if let AKind::Motion { motion, .. } = &f.value.kind {
                            out.push((label(&format!("$motion:{prefix}paint[{k}].{}", f.name.name)), &**motion));
                        }
                    }
                }
                continue;
            }
            let Some(names) = self.paint_args_of(callee) else { continue };
            for (arg, arg_name) in args.iter().zip(names) {
                if let AKind::Motion { motion, .. } = &arg.kind {
                    out.push((label(&format!("$motion:{prefix}paint[{k}].{arg_name}")), &**motion));
                }
            }
        }
        out
    }

    /// The gliding arguments of a variant of the prelude's `Paint`, by position (`elements::PAINT_ARGS`), if `callee`
    /// is one.
    fn paint_args_of(&self, callee: &AExpr) -> Option<&'static [&'static str]> {
        let Some(Res::Variant { enum_id, tag }) = self.model.res[callee.id.0 as usize].clone() else { return None };
        let (paint, _) = self.enums.prelude_enum("Paint");
        let idx = *self.enums.index.get(&enum_id)?;
        if idx != paint {
            return None;
        }
        let variant = self.enums.names[idx].get(tag)?;
        elements::PAINT_ARGS.iter().find(|(n, _)| *n == variant.as_str()).map(|(_, args)| *args)
    }

    /// The animation props of a built-in prop given by `e` (a `~` on the value, on a modifier block's field or on a
    /// paint's
    /// argument).
    fn animated_props<'e>(&self, name: &str, e: &'e AExpr) -> Vec<(Arc<str>, &'e AExpr)> {
        let mut out = self.animated_prop_of(name, e);
        // A `~` on a gliding argument of a paint (M6-07c, ADR 0077): `$motion:paint[K].ARG`.
        if name == "paint" {
            out.extend(self.paint_arg_props("", e));
        }
        // A `~` on a gliding argument of an effect (#174): `$motion:effect.ARG`.
        if name == "effect" {
            out.extend(self.effect_arg_props("", e));
        }
        out
    }

    /// The `~` arguments of a `Shader(PATH, PARAMS, ...)` effect (#174): `$motion:{prefix}effect.NAME` for each
    /// parameter.
    fn effect_arg_props<'e>(&self, prefix: &str, e: &'e AExpr) -> Vec<(Arc<str>, &'e AExpr)> {
        if !self.model.shader_calls.contains_key(&e.id) {
            return Vec::new();
        }
        let AKind::Call { args, .. } = &e.kind else { return Vec::new() };
        let Some(AKind::Record(fields)) = args.get(1).map(|r| &r.kind) else { return Vec::new() };
        fields
            .iter()
            .filter_map(|f| match &f.value.kind {
                AKind::Motion { motion, .. } => {
                    Some((label(&format!("$motion:{prefix}effect.{}", f.name.name)), &**motion))
                }
                _ => None,
            })
            .collect()
    }

    /// The motion props of `e` as the value of the prop `name`, without the paint arguments (`animated_props`).
    fn animated_prop_of<'e>(&self, name: &str, e: &'e AExpr) -> Vec<(Arc<str>, &'e AExpr)> {
        // `value ~ motion` (M6, ADR 0077): the motion is the prop `$motion:NAME`; the value is the prop itself.
        if let AKind::Motion { motion, .. } = &e.kind {
            return vec![(label(&format!("$motion:{name}")), &**motion)];
        }
        // A `~` inside a modifier block (M6-07, ADR 0077; #139): `$motion:hover:NAME`, `$motion:pressed:NAME`,
        // `$motion:starting:NAME` or `$motion:exiting:NAME` for its field, and the `~` arguments of its `paint` field
        // (M6-07c).
        if let (true, AKind::Record(fields)) =
            (matches!(name, "hover" | "focused" | "pressed" | "starting" | "exiting"), &e.kind)
        {
            return fields
                .iter()
                .flat_map(|f| {
                    let mut found = Vec::new();
                    if let AKind::Motion { motion, .. } = &f.value.kind {
                        found.push((label(&format!("$motion:{name}:{}", f.name.name)), &**motion));
                    }
                    if f.name.name == "paint" {
                        found.extend(self.paint_arg_props(&format!("{name}:"), &f.value));
                    }
                    if f.name.name == "effect" {
                        found.extend(self.effect_arg_props(&format!("{name}:"), &f.value));
                    }
                    found
                })
                .collect();
        }
        Vec::new()
    }

    /// A child of an element: an element expression, or control flow, which is a region (SPEC 10.2). Not a property.
    fn child(&mut self, entry: &ElementEntry) -> Child {
        match entry {
            ElementEntry::Prop(_) => unreachable!("a property is given to its element, not a child"),
            ElementEntry::Bare(x) | ElementEntry::Child(x) => self.region_child(x),
            ElementEntry::If { branches, otherwise } => {
                let span = self.span(&branches[0].0.span);
                let conds: Vec<&AExpr> = branches.iter().map(|(c, _)| c).collect();
                let select = self.if_select(&conds, span);
                let mut bodies: Vec<Expr> =
                    branches.iter().map(|(_, body)| self.closure(1, span, |lw| lw.children_expr(body, span))).collect();
                let rest: &[ElementEntry] = otherwise.as_deref().unwrap_or(&[]);
                bodies.push(self.closure(1, span, |lw| lw.children_expr(rest, span)));
                Child::Select { select: Box::new(select), branches: bodies }
            }
            ElementEntry::For { pattern, iter, key, body } => {
                let iter_span = self.span(&iter.span);
                let items = self.closure(0, iter_span, |lw| lw.expr(iter));
                let Ty::Fn(_, iter_ty) = &*items.ty else { unreachable!("a closure has a function type") };
                let item = item_ty(iter_ty);
                let key_span = self.span(&key.span);
                let key = self.closure_of(vec![item.clone()], key_span, |lw| {
                    let pat = lw.match_pat(pattern);
                    let value = lw.expr(key);
                    lw.match_one(pat, value, item.clone(), key_span)
                });
                // Every item is a signal: the body gets its cell (parameter 0), so its readers follow the item (ADR
                // 0028,
                // amendment). A name is the cell itself; a destructuring pattern binds derived values of it.
                let body = self.closure_of(vec![Ty::Signal], key_span, |lw| {
                    if let Pattern::Bind { id, .. } = pattern {
                        lw.ctxs.last_mut().expect("a frame is open").slots.insert(*id, 0);
                        lw.signal_ids.insert(*id);
                        return lw.children_expr(body, key_span);
                    }
                    lw.destructured_item(pattern, item.clone(), body, key_span)
                });
                Child::Each { items: Box::new(items), key: Box::new(key), body: Box::new(body), key_span }
            }
            ElementEntry::Match { scrutinee, arms } => {
                let span = self.span(&scrutinee.span);
                let pats: Vec<(&Pattern, Option<&AExpr>)> =
                    arms.iter().map(|a| (&a.pattern, a.guard.as_ref())).collect();
                let select = self.match_select(scrutinee, &pats, span);
                // Each branch takes the value that the selector gives with its index: the scrutinee.
                let value_ty = selector_value_ty(&select.ty);
                let mut bodies = Vec::with_capacity(arms.len() + 1);
                for arm in arms {
                    bodies.push(self.closure_of(vec![value_ty.clone()], span, |lw| {
                        let pat = lw.match_pat(&arm.pattern);
                        let kids = lw.children_expr(std::slice::from_ref(&arm.body), span);
                        lw.match_one(pat, kids, value_ty.clone(), span)
                    }));
                }
                bodies.push(self.closure_of(vec![value_ty.clone()], span, |lw| lw.children_expr(&[], span)));
                Child::Select { select: Box::new(select), branches: bodies }
            }
        }
    }

    /// The selector of a `match` region: the index of the first arm whose pattern and guard hold (the number of arms
    /// when none does), with the scrutinee as the value.
    fn match_select(&mut self, scrutinee: &AExpr, arms: &[(&Pattern, Option<&AExpr>)], span: Span) -> Expr {
        let n = arms.len();
        // The selector stores the scrutinee in a slot, and gives the index of the first arm that matches with it.
        self.closure(0, span, |lw| {
            let slot = lw.new_slot();
            let value = lw.expr(scrutinee);
            let value_ty = value.ty.clone();
            let mut matched = Vec::with_capacity(n + 1);
            for (i, (pattern, guard)) in arms.iter().enumerate() {
                let pat = lw.match_pat(pattern);
                let guard = guard.map(|g| lw.expr(g));
                let body = lw.branch_pair(i, ExprKind::Local(slot), value_ty.to_ty(), span);
                matched.push(Arm { pat, guard, body });
            }
            let fallback = lw.branch_pair(n, ExprKind::Local(slot), value_ty.to_ty(), span);
            matched.push(Arm { pat: MatchPat::Wild, guard: None, body: fallback });
            let pair = Ty::Tuple(vec![Ty::Int, value_ty.to_ty()]);
            let test = Expr {
                ty: pair.clone().into(),
                span,
                kind: ExprKind::Match {
                    scrutinee: Box::new(Expr { ty: value_ty.clone(), span, kind: ExprKind::Local(slot) }),
                    arms: matched,
                },
            };
            Expr {
                ty: pair.into(),
                span,
                kind: ExprKind::Block { stmts: vec![Stmt::Let { slot, value }], tail: Some(Box::new(test)) },
            }
        })
    }

    /// The selector of an `if` region: the index of the first branch whose condition holds, else the number of
    /// conditions; conditions are tried in order.
    fn if_select(&mut self, conds: &[&AExpr], span: Span) -> Expr {
        let n = conds.len();
        self.closure(0, span, |lw| {
            let conds: Vec<Expr> = conds.iter().map(|c| lw.expr(c)).collect();
            let mut acc = lw.branch_pair(n, ExprKind::Unit, Ty::Unit, span);
            for (i, cond) in conds.into_iter().enumerate().rev() {
                let then = lw.branch_pair(i, ExprKind::Unit, Ty::Unit, span);
                acc = Expr {
                    ty: Ty::Tuple(vec![Ty::Int, Ty::Unit]).into(),
                    span,
                    kind: ExprKind::If { cond: Box::new(cond), then: Box::new(then), els: Box::new(acc) },
                };
            }
            acc
        })
    }

    /// The props of a built-in element (SPEC 10.1), in declaration order: its type and how each is filled in.
    fn builtin_props(&self, target: ElementRef) -> Vec<(&'static str, Ty, Fill)> {
        use elements::{PropFill, PropTy};
        if let ElementRef::Component(_) = target {
            unreachable!("a component's props are its own");
        }
        elements::element_props(target)
            .iter()
            .map(|spec| {
                let ty = match spec.ty {
                    PropTy::Str => Ty::Str,
                    PropTy::Bool => Ty::Bool,
                    PropTy::Length => Ty::Length,
                    PropTy::Int => Ty::Int,
                    PropTy::Color => Ty::Color,
                    PropTy::Float => Ty::Float,
                    // A placeholder: a block's type is its literal's, checked by `modifier_block` (sema) and taken from
                    // the
                    // model (lowering).
                    PropTy::Modifier => Ty::Unit,
                    PropTy::Handler => Ty::Fn(Vec::new(), Box::new(Ty::Unit)),
                    PropTy::KeyHandler => Ty::Fn(vec![elements::key_record_ty()], Box::new(Ty::Bool)),
                    PropTy::HoverHandler => Ty::Fn(vec![Ty::Bool], Box::new(Ty::Unit)),
                    PropTy::TextHandler => Ty::Fn(vec![Ty::Str], Box::new(Ty::Unit)),
                    PropTy::DragHandler => {
                        let (_, global) = self.enums.prelude_enum("Drag");
                        let phase = Ty::Enum { id: global, name: "Drag".into(), args: Vec::new() };
                        Ty::Fn(vec![elements::drag_record_ty(phase)], Box::new(Ty::Unit))
                    }
                    PropTy::WheelHandler => Ty::Fn(vec![elements::wheel_record_ty()], Box::new(Ty::Unit)),
                    PropTy::LoadHandler => {
                        let (_, global) = self.enums.prelude_enum("Result");
                        let result = Ty::Enum { id: global, name: "Result".into(), args: vec![Ty::Unit, Ty::Str] };
                        Ty::Fn(vec![result], Box::new(Ty::Unit))
                    }
                    PropTy::Enum(name) => {
                        let (_, global) = self.enums.prelude_enum(name);
                        Ty::Enum { id: global, name: name.into(), args: Vec::new() }
                    }
                    PropTy::Paints => {
                        let (_, global) = self.enums.prelude_enum("Paint");
                        Ty::Array(Box::new(Ty::Enum { id: global, name: "Paint".into(), args: Vec::new() }))
                    }
                };
                let fill = match spec.fill {
                    PropFill::Required => Fill::Required,
                    PropFill::Optional => Fill::Optional,
                    PropFill::Bool(b) => Fill::Default(ExprKind::Bool(b)),
                    PropFill::EmptyArray => Fill::Default(ExprKind::Array(Vec::new())),
                    PropFill::Pixels(px) => Fill::Default(ExprKind::Length(px)),
                    PropFill::Variant(variant) => {
                        // A variant of a prelude enum without payload (#118): its tag is its position in the enum.
                        let PropTy::Enum(name) = spec.ty else {
                            unreachable!("a variant default is the value of an enum prop");
                        };
                        let (enum_id, _) = self.enums.prelude_enum(name);
                        let tag = self.enums.names[enum_id]
                            .iter()
                            .position(|v| v == variant)
                            .expect("the prelude enum has the default variant");
                        Fill::Default(ExprKind::Variant { enum_id, tag, args: Vec::new() })
                    }
                };
                (spec.name, ty, fill)
            })
            .collect()
    }

    fn expr(&mut self, e: &AExpr) -> Expr {
        self.expr_in(e, false)
    }

    /// The expression `e`; `tail` says whether it is in tail position (SPEC 7). Only the positions that SPEC 7 names
    /// pass
    /// `true`: a function body, the tail of a block, the branches of an `if`, the arms of a `match`, the operand of
    /// `return`. Every other sub-expression is lowered by `expr`, which is never a tail position.
    fn expr_in(&mut self, e: &AExpr, tail: bool) -> Expr {
        // `value ~ motion` lowers to its value; the motion is a `$motion:NAME` prop (see `animated_props`).
        if let AKind::Motion { value, .. } = &e.kind {
            return self.expr_in(value, tail);
        }
        let ty = self.expr_ty(e);
        let span = self.span(&e.span);
        let kind = match &e.kind {
            AKind::Int(n) => ExprKind::Int(*n),
            AKind::Float(x) => ExprKind::Float(*x),
            AKind::Length(x) => ExprKind::Length(*x),
            AKind::Duration(n) => ExprKind::Duration(*n),
            AKind::Color(rgba) => ExprKind::Color(*rgba),
            AKind::Str(parts) => ExprKind::Str(
                parts
                    .iter()
                    .map(|part| match part {
                        StrPart::Text(text) => crate::StrPart::Text(text.as_str().into()),
                        StrPart::Expr(x) => crate::StrPart::Expr(self.expr(x)),
                    })
                    .collect(),
            ),
            AKind::Error(_) => unreachable!("a program with a syntax error is not lowered"),
            AKind::Bool(b) => ExprKind::Bool(*b),
            AKind::Unit => ExprKind::Unit,
            AKind::Tuple(items) => ExprKind::Tuple(items.iter().map(|x| self.expr(x)).collect()),
            AKind::Array(items) => ExprKind::Array(items.iter().map(|x| self.expr(x)).collect()),
            AKind::Index { base, index } => {
                ExprKind::Index { base: Box::new(self.expr(base)), index: Box::new(self.expr(index)) }
            }
            AKind::For { pattern, iter, body } => {
                // The iterable is lowered before the pattern binds, so it cannot see the names of the loop.
                let iter = Box::new(self.expr(iter));
                let pat = self.match_pat(pattern);
                ExprKind::For { pat, iter, body: Box::new(self.block(body, false)) }
            }
            AKind::Element { entries, .. } => self.element(e, entries),
            AKind::Record(fields) => {
                let mut written: Vec<(Arc<str>, Expr)> =
                    fields.iter().map(|f| (label(&f.name.name), self.expr(&f.value))).collect();
                // The options a literal leaves out take their defaults (M6, ADR 0076); the record's type has them all.
                if let Some(filled) = self.model.filled.get(&e.id) {
                    for (name, default) in filled {
                        let value = self.option_default(default, self.span(&e.span));
                        written.push((label(name), value));
                    }
                }
                ExprKind::Record(written)
            }
            AKind::RecordUpdate { base, fields } => ExprKind::RecordUpdate {
                base: Box::new(self.expr(base)),
                fields: fields.iter().map(|f| (label(&f.name.name), self.expr(&f.value))).collect(),
            },
            // A member without a resolution is a field access (SPEC 6.3); a package item is resolved.
            AKind::Member { base, name } if self.model.res[e.id.0 as usize].is_none() => {
                ExprKind::Field { base: Box::new(self.expr(base)), label: label(&name.name) }
            }
            AKind::Name(_) | AKind::Member { .. } => match self.model.res[e.id.0 as usize].clone() {
                Some(Res::Local(id)) => {
                    let top = self.top();
                    let slot = self.local_slot(id, top);
                    if self.signal_ids.contains(&id) {
                        ExprKind::Signal(slot)
                    } else {
                        ExprKind::Local(slot)
                    }
                }
                Some(Res::Item(g)) => match self.global_of[g] {
                    Some(global) if global.signal => self.package_signal(global.index, ty.clone(), self.span(&e.span)),
                    Some(global) => ExprKind::Global(global.index),
                    None => ExprKind::Function(g),
                },
                Some(Res::Builtin(b)) => ExprKind::Builtin(b),
                Some(Res::Element(_)) => unreachable!("an element is not a name"),
                // A payload-less variant is a value; one with a payload is its constructor function.
                Some(Res::Variant { enum_id, tag }) => {
                    let idx = self.enums.index[&enum_id];
                    match self.enums.constructors.get(&(idx, tag)) {
                        Some(&f) => ExprKind::Function(f),
                        None => ExprKind::Variant { enum_id: idx, tag, args: Vec::new() },
                    }
                }
                None => unreachable!("sema resolves every name it accepts"),
            },
            AKind::Lambda { params, body, .. } => self.lambda(params, body, ty.clone()),
            AKind::Call { callee, args } => match self.model.res[callee.id.0 as usize].clone() {
                // `Shader(PATH, PARAMS)` builds the paint, its parameters as `ShaderArg` values (M7, ADR 0079).
                Some(Res::Variant { enum_id, tag }) if self.model.shader_calls.contains_key(&e.id) => {
                    self.shader_paint(e, args, enum_id, tag)
                }
                // `Image(PATH, OPTIONS)` builds the paint with its options record, defaults filled in (#175).
                Some(Res::Variant { enum_id, tag }) if self.model.image_calls.contains(&e.id) => {
                    // The pixels of a `Bytes` are the variant `Pixels` (ADR 0106), a path the variant `Image`.
                    let tag = if self.model.pixel_calls.contains(&e.id) {
                        let names = &self.enums.names[self.enums.index[&enum_id]];
                        names.iter().position(|n| n == "Pixels").expect("the prelude's Paint has Pixels")
                    } else {
                        tag
                    };
                    self.image_paint(e, args, enum_id, tag)
                }
                // A call of a variant builds the value directly.
                Some(Res::Variant { enum_id, tag }) => ExprKind::Variant {
                    enum_id: self.enums.index[&enum_id],
                    tag,
                    args: args.iter().map(|a| self.expr(a)).collect(),
                },
                // A vector maker takes its components from the arguments in order (ADR 0084).
                Some(Res::Builtin(Builtin::Vec2 | Builtin::Vec3 | Builtin::Vec4)) => {
                    ExprKind::Vector { args: args.iter().map(|a| self.expr(a)).collect() }
                }
                // `assert(cond)` names its condition in the panic message (SPEC 7, E0504).
                Some(Res::Builtin(Builtin::Assert)) if args.len() == 1 => {
                    let arg = &args[0];
                    ExprKind::Assert {
                        cond: Box::new(self.expr(arg)),
                        text: self.text.get(arg.span.clone()).unwrap_or("").into(),
                    }
                }
                // `json.decode` is lowered with the type its call expects (ADR 0020); sema recorded that type.
                _ if self.model.json.contains_key(&e.id) => {
                    ExprKind::JsonDecode { schema: self.model.json[&e.id].clone(), arg: Box::new(self.expr(&args[0])) }
                }
                // `calls.offer` is lowered with the types of the function it offers (ADR 0111); sema recorded them.
                _ if self.model.offers.contains_key(&e.id) => self.offer(e, args),
                _ => ExprKind::Call {
                    callee: Box::new(self.expr(callee)),
                    args: args.iter().map(|a| self.expr(a)).collect(),
                    tail,
                },
            },
            AKind::Try { operand, .. } => {
                // The success variant of an `Option` is `Some`, of a `Result` `Ok`: sema admits only those two.
                let Ty::Enum { id, .. } = self.ty(operand.id) else {
                    unreachable!("sema checks that `try` takes an Option or a Result")
                };
                let names = &self.enums.names[self.enums.index[&id]];
                let ok_tag = names
                    .iter()
                    .position(|n| n == "Some" || n == "Ok")
                    .expect("Option and Result have a success variant");
                ExprKind::Try { operand: Box::new(self.expr(operand)), ok_tag }
            }
            AKind::Match { scrutinee, arms } => ExprKind::Match {
                scrutinee: Box::new(self.expr(scrutinee)),
                arms: arms.iter().map(|a| self.arm(a, tail)).collect(),
            },
            AKind::Unary { op, operand, .. } => {
                let operand = Box::new(self.expr(operand));
                match op {
                    UnOp::Neg => ExprKind::Neg(operand),
                    UnOp::Not => ExprKind::Not(operand),
                }
            }
            AKind::Motion { .. } => unreachable!("`~` is lowered to its value above"),
            AKind::Binary { op, lhs, rhs, .. } => {
                ExprKind::Binary { op: *op, lhs: Box::new(self.expr(lhs)), rhs: Box::new(self.expr(rhs)) }
            }
            AKind::If { cond, then, els, .. } => {
                let cond = Box::new(self.expr(cond));
                let then = Box::new(self.block(then, tail));
                let els = match els {
                    Some(e) => Box::new(self.expr_in(e, tail)),
                    None => Box::new(Expr { ty: Ty::Unit.into(), span, kind: ExprKind::Unit }),
                };
                ExprKind::If { cond, then, els }
            }
            AKind::While { cond, body } => {
                ExprKind::While { cond: Box::new(self.expr(cond)), body: Box::new(self.block(body, false)) }
            }
            AKind::Block(b) => return self.block(b, tail),
        };
        Expr { ty: ty.into(), span, kind }
    }
}

/// How the last expression of a block is lowered (ADR 0108): as a value, as the element of a component's body, or as
/// the children of a branch of a region.
#[derive(Clone, Copy)]
enum Last {
    Value { tail: bool },
    Element,
    Kids,
}

impl Default for Last {
    fn default() -> Self {
        Last::Value { tail: true }
    }
}

/// Whether a type has an element in it: such an argument of a call is not compared (ADR 0108, point 2).
fn has_element(ty: &Ty) -> bool {
    match ty {
        Ty::Element => true,
        Ty::Array(t) => has_element(t),
        Ty::Map(k, v) => has_element(k) || has_element(v),
        Ty::Tuple(ts) => ts.iter().any(has_element),
        Ty::Record(fields, _) => fields.iter().any(|(_, t)| has_element(t)),
        Ty::Enum { args, .. } => args.iter().any(has_element),
        Ty::Alias { ty, .. } => has_element(ty),
        Ty::Fn(params, ret) => params.iter().any(has_element) || has_element(ret),
        _ => false,
    }
}

/// A literal argument: its value is the same at every change of the scene, so a call with only these is made once.
fn is_literal(x: &AExpr) -> bool {
    match &x.kind {
        AKind::Int(_) | AKind::Float(_) | AKind::Length(_) | AKind::Duration(_) | AKind::Color(_) | AKind::Bool(_) => {
            true
        }
        AKind::Str(parts) => parts.iter().all(|p| matches!(p, StrPart::Text(_))),
        _ => false,
    }
}

/// A step of a place being assigned: the path step, and the type of the place after it.
struct PlaceStep {
    path: PathStep,
    ty: Ty,
}

/// Takes the value of the prop `name` out of the props that are given, if it is given.
/// Where the value of a prop comes from: the expression given (lowered inside the prop's closure), or a built-in
/// default.
enum Src<'b> {
    Ast(&'b AExpr),
    Lit(Ty, ExprKind),
}

fn take_prop<'b>(given: &mut Vec<(Arc<str>, Src<'b>)>, name: &str) -> Option<Src<'b>> {
    let at = given.iter().position(|(label, _)| &**label == name)?;
    Some(given.remove(at).1)
}

/// The props record of a component with the signal of each prop in its fields, not the prop's value: the runtime holds
/// a prop as its signal (SPEC 10.2, ADR 0036 "Interpreter (M3-08)", G6).
fn props_signal_ty(ty: &Ty) -> Ty {
    match ty {
        Ty::Record(fields, rest) => {
            Ty::Record(fields.iter().map(|(label, _)| (label.clone(), Ty::Signal)).collect(), *rest)
        }
        other => other.clone(),
    }
}

/// The type of each prop of a component, as its body binds it: the body's first `let` is the record of the props (SPEC
/// 10.2),
/// and each field's binding has the type sema gave it, with the component's type variables (70-D).
fn prop_types(first: Option<&AStmt>, types: &[Ty]) -> Vec<(Arc<str>, Ty)> {
    let Some(AStmt::Let { pattern: Pattern::Record { fields, .. }, .. }) = first else {
        return Vec::new();
    };
    fields
        .iter()
        .filter_map(|field| match &field.pattern {
            Pattern::Bind { id, .. } => Some((label(&field.name.name), types[id.0 as usize].clone())),
            _ => None,
        })
        .collect()
}

/// The node of the cell of a `for` item whose body is at frame `depth`. A cell is not a node of the source, so its id
/// is
/// taken from the top of the range; frames of one chain have different depths, so the ids of one chain differ.
fn cell_id(depth: usize) -> NodeId {
    NodeId(u32::MAX - depth as u32)
}

/// The names a pattern binds, each with its binding node, in the order of the pattern.
fn pattern_names(pattern: &Pattern) -> Vec<(NodeId, String)> {
    fn collect(pattern: &Pattern, out: &mut Vec<(NodeId, String)>) {
        match pattern {
            Pattern::Bind { name, id } => out.push((*id, name.name.clone())),
            Pattern::Tuple { items, .. } => items.iter().for_each(|p| collect(p, out)),
            Pattern::Record { fields, .. } => fields.iter().for_each(|f| collect(&f.pattern, out)),
            Pattern::Variant { args, .. } => args.iter().for_each(|p| collect(p, out)),
            Pattern::Error { .. } | Pattern::Wild { .. } | Pattern::Lit { .. } => {}
        }
    }
    let mut out = Vec::new();
    collect(pattern, &mut out);
    out
}

/// The bindings of the fields of a record pattern: the props of a component (SPEC 10.2).
fn record_binds(pattern: &Pattern) -> Vec<NodeId> {
    match pattern {
        Pattern::Record { fields, .. } => fields
            .iter()
            .filter_map(|f| match &f.pattern {
                Pattern::Bind { id, .. } => Some(*id),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// A string constant of the text `text`.
fn str_text(text: &str, span: &Span) -> Expr {
    Expr { ty: Ty::Str.into(), span: span.clone(), kind: ExprKind::Str(vec![crate::StrPart::Text(text.into())]) }
}
