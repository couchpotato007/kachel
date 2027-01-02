//! The typed IR: lowering from the checked model (`lower`) and a tree-walking interpreter (`run`).

mod apps;
pub mod audio;
pub mod brightness;
pub mod clipboard;
mod covers;
pub(crate) mod dbus;
mod event;
mod follow;
mod fs;
mod hash;
pub mod http;
mod icons;
pub mod idle;
mod interp;
pub mod keyboard;
mod polkit;
pub use interp::{shorten_overflow, MAX_DEPTH};
mod json;
pub mod lock;
pub mod log;
mod lower;
mod memory;
mod mono;
pub mod nightlight;
mod niri;
mod niri_change;
mod niri_socket;
pub mod nodes;
mod picture;
mod proc;
pub mod pulse;
pub mod services;
mod shared_ty;
mod shell;
pub mod signal;
mod signature;
pub mod system;
mod watch;
mod zone;
pub use watch::FileEvent;
pub mod wgsl;
mod words;

#[cfg(test)]
mod change_tests;
#[cfg(test)]
mod event_change_tests;
#[cfg(test)]
mod json_tests;
#[cfg(test)]
mod leak_tests;
#[cfg(test)]
mod lower_tests;
#[cfg(test)]
mod mono_tests;
#[cfg(test)]
mod offer_tests;
#[cfg(test)]
mod shell_tests;
#[cfg(test)]
mod thread_tests;
#[cfg(test)]
mod verify_tests;

use std::sync::Arc;

pub use dbus::fake::{parse_fake_dbus, resolve_fake_dbus_paths, FakeCover, FakeDbus};
pub use dbus::hint::LockedHint;
pub use dbus::nmcli::allow as allow_nmcli;
pub use dbus::real::introspect;
pub use dbus::real::system_bus_address;
pub use event::{parse_fake_time, run_program, Clock, DetachedSession, Fake, PendingChange, Runtime, ServiceFakes};
pub use fs::FakeFs;
pub use hash::hash_function;
pub use icons::set_headless as set_icons_headless;
pub use interp::{
    call_from_compiled, run, ChangeError, Declared, ElementValue, Evaluator, Frame, Panic, Parts, Region, Session,
    SessionState, ROOT_OWNER,
};
pub use json::{decode_props, decode_value, decode_with, to_json_value, DecodeEnums};
pub use kachel_rt::{fingerprint, holds_closure, reach, Owned, Reach};
pub use kachel_sema::{Builtin, JsonEnum, JsonSchema, JsonShape, Ty};
pub use kachel_std::Native;
pub use kachel_syntax::ast::BinOp;
pub use lower::{lower, lower_for_run};
pub use memory::release_startup_memory;
pub use mono::{
    body_lines, body_lines_with, closed_type_args, monomorphize, monomorphize_all_lets, referenced_instances, Instance,
    MonoProgram, RefusalKind, MONO_COMPONENT_BASE,
};
pub use niri::{parse_fake_niri, FakeFile, FakeNiri, Happening, Scripted};
pub use shared_ty::SharedTy;
pub use shell::{Anchor, SurfaceEvent, SurfaceRequest};
pub use signal::NodeId;
pub use signature::{builtin_signature, native_type_args, native_type_tys, runs_on_words};
pub use watch::FileWatch;
pub use wgsl::{
    attach_and_lower, attach_shader_functions, generate as generate_wgsl, lower_with_shaders, CheckedShaders, Refusal,
    ShaderFunction,
};
pub use words::{builtin_of_word, install_enum_defs};
pub use words::{
    bytes_of, drag_argument, element_or_region, function_of, load_argument, owned_bool, owned_int, owned_record,
    owned_signal, owned_str, owned_unit, signal_of, text_of, wheel_argument, ElementOrRegion,
};

use kachel_diag::Span;

/// Index of a function in `Program::functions`.
pub type FnId = usize;

/// A whole program. Functions are never removed, so ids stay valid.
#[derive(Debug, Clone)]
pub struct Program {
    pub functions: Vec<Function>,
    /// The number of top-level `let` globals.
    pub global_count: usize,
    /// One initializer per global, in declaration order: (global index, function that computes it).
    pub inits: Vec<(usize, FnId)>,
    /// The `pub fn main()` with no parameters, if the program has one.
    pub main: Option<FnId>,
    /// The enums of the program. A variant value names its enum by the index here.
    pub enums: Vec<EnumDef>,
    /// The `test` blocks of all packages, in package order, then file, then position (SPEC 11.1).
    pub tests: Vec<Test>,
    /// The components of all packages, in global item order (SPEC 10.1). Their `function` is the global item id.
    pub components: Vec<Component>,
    /// The top-level lets that are sources: a global whose initializer is the native read of a zero-argument source
    /// (ADR 0027). Each read of the global is a read of the source, and its initializer never runs.
    pub sources: Vec<(usize, Native)>,
    /// The files the program was compiled from, with the text each was checked with: the path on disk and the text (the
    /// standard files, which have no path, are left out). A watch that starts after the compile asks for a reload when
    /// one of them differs or is gone (#265).
    pub compiled_files: Vec<(std::path::PathBuf, String)>,
    /// The compiled shader files of the program, by the path as written in `Shader(PATH)` (M7, ADR 0079). They are the
    /// files that were checked: a run draws them and reads no file of its own.
    pub shaders: std::collections::BTreeMap<(String, kachel_shader::Use), std::sync::Arc<kachel_shader::Compiled>>,
    /// The `Shader(NAME, PARAMS)` calls whose shader is a Kachel function (ADR 0083, M8-07), in a fixed order. Their
    /// WGSL is made by `wgsl::generate`.
    pub shader_functions: Vec<wgsl::ShaderFunction>,
    /// The pictures of the fixed paths of `Image(PATH)` that passed (M7, ADR 0079, #175), by the path as written. A run
    /// draws them and reads no file of its own for these paths.
    pub images: std::collections::BTreeMap<String, kachel_image::Source>,
    /// The project root, the directory that a computed `Image` path is relative to (#175).
    pub root_dir: std::path::PathBuf,
    /// The fonts of the project's `fonts/` directory, when the program uses `font` (M7-13, ADR 0079): a run finds the
    /// faces the checker found.
    pub fonts: Option<kachel_font::Catalogue>,
    /// The literal font names that the checker warned about (W0018): a run does not warn about them again.
    pub unknown_fonts: Vec<String>,
    /// The system fonts of the run (M7-14), read when a name or a missing character first needs them.
    pub system_fonts: std::sync::Arc<kachel_font::System>,
}

impl Program {
    /// Whether the program uses `kachel/clipboard`: an operation of the package is compiled into it, so the run records its
    /// copies from its start (ADR 0115). Static: no body of the program is run to find out.
    pub fn uses_clipboard(&self) -> bool {
        self.functions
            .iter()
            .any(|function| matches!(&function.body.kind, ExprKind::Native { native: Native::Clipboard(_), .. }))
    }

    /// Whether the program uses `kachel/nightlight`: an operation of the package is compiled into it, or a file of the program
    /// imports the package. Static, as `uses_clipboard`: a hot reload gives a carried night light back when this is false.
    pub fn uses_nightlight(&self) -> bool {
        self.functions
            .iter()
            .any(|function| matches!(&function.body.kind, ExprKind::Native { native: Native::Nightlight(_), .. }))
            || self
                .compiled_files
                .iter()
                .any(|(_, text)| text.lines().any(|line| line.trim() == "import \"kachel/nightlight\""))
    }

    /// Whether the program uses `time.format` (ADR 0025, amended for M17): a run with a real clock then follows the zone of the
    /// system. Static, as `uses_clipboard`.
    pub fn uses_time_format(&self) -> bool {
        self.functions.iter().any(|function| {
            matches!(&function.body.kind, ExprKind::Native { native: Native::Time(kachel_std::TimeOp::Format), .. })
        })
    }

    /// The native read of the source that global `global` is, if it is one.
    pub fn source_of(&self, global: usize) -> Option<Native> {
        self.sources.iter().find(|(g, _)| *g == global).map(|(_, native)| *native)
    }

    /// Whether the program is a shell (ADR 0110): it has a component, or an element is built in a function that `main` or
    /// an initializer reaches. Reached means statically: calls, function values, lambdas and interpreted calls are followed.
    /// A plain script, with no element in the functions it reaches, is no shell.
    pub fn is_shell(&self) -> bool {
        if !self.components.is_empty() {
            return true;
        }
        let mut seen = std::collections::BTreeSet::new();
        let mut todo: Vec<FnId> = self.main.into_iter().chain(self.inits.iter().map(|(_, f)| *f)).collect();
        while let Some(function) = todo.pop() {
            if !seen.insert(function) {
                continue;
            }
            let mut stack: Vec<&Expr> = vec![&self.functions[function].body];
            while let Some(e) = stack.pop() {
                match &e.kind {
                    ExprKind::Element { .. } => return true,
                    ExprKind::Function(callee)
                    | ExprKind::Lambda { func: callee, .. }
                    | ExprKind::InterpCall { function: callee, .. } => todo.push(*callee),
                    _ => {}
                }
                stack.extend(mono::children(e));
            }
        }
        false
    }
}

/// A component (SPEC 10.1): its function takes the props record and returns the `Element` it builds.
#[derive(Debug, Clone)]
pub struct Component {
    pub name: String,
    /// The function of the component (its global item id).
    pub function: FnId,
    /// The props in declaration order.
    pub props: Vec<Prop>,
    /// The JSON schema of the props record (ADR 0020), if every prop satisfies `serde`.
    pub schema: Option<JsonSchema>,
}

/// One prop of a component: its name, if it is optional the function that computes its default (no parameters), and its
/// type as the component's body sees it. The function's props record holds the signal of each prop (ADR 0036), so this
/// type is the only place a generic prop's variables show (70-D): mono matches them against the use site's prop.
#[derive(Debug, Clone)]
pub struct Prop {
    pub name: Arc<str>,
    pub default: Option<FnId>,
    pub ty: Ty,
}

/// What an element builds (SPEC 10.1): a built-in, or a component by its function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ElementKind {
    Text,
    Row,
    Column,
    Box,
    /// `Scroll` (ADR 0100): its prop `horizontal` is read by the UI; its children lie along its axis.
    Scroll,
    /// `TextField` (ADR 0101): its props `text`, `placeholder` and the colours are read by the UI; it takes no
    /// children.
    TextField,
    /// `Popup` (#118): its props `placement`, `align` and `offset` are read by the UI.
    Popup,
    /// `Panel` (#120): its props `position`, `margin`, `keyboard` and `exclusive_zone` are read by the UI.
    Panel,
    /// `Window` (ADR 0099): its props `title`, `app_id`, `min_width` and `min_height` are read by the UI.
    Window,
    Component(FnId),
    /// A component element of a monomorphized program (70-D): the instance (`MonoProgram::instances`) that the use
    /// site's props select, with the component's function. The interpreter's IR never has one, but the elements it
    /// makes of a generic component do; the session calls the instance.
    ComponentInstance {
        function: FnId,
        instance: usize,
    },
}

/// One child of an element, in order (SPEC 10.1). Control flow is a reactive region (SPEC 10.2): the interpreter gives
/// a
/// selector binding and closures that build the children of the branch or item taken.
#[derive(Debug, Clone)]
pub enum Child {
    /// An element expression: one child.
    One(Box<Expr>),
    /// `if` and `match`. `select` is a closure of no parameters that gives `(index, value)`: the index of the branch
    /// taken, and the value a `match` branch binds (`()` for `if`). `branches[index]` is a closure of one parameter,
    /// the
    /// value, that gives the children of that branch as an array. The last branch is the one taken when none is
    /// (empty).
    Select { select: Box<Expr>, branches: Vec<Expr> },
    /// `for`. `items` is a closure of no parameters that gives the items; `key` and `body` are closures of one
    /// parameter,
    /// an item: the key (E0508 when two items share one) and the children of the item. `key_span` is where the key is.
    /// The body gets the item as a signal (its cell), so an item whose key is kept keeps its instance when its
    /// value changes (ADR 0028). Every pattern is lowered so: a name is the cell, and each name of a destructuring
    /// pattern
    /// is a derived value of it (ADR 0028, amendment).
    Each { items: Box<Expr>, key: Box<Expr>, body: Box<Expr>, key_span: Span },
}

/// One `test` block: its name, its location, and the function that runs its body (no parameters).
#[derive(Debug, Clone)]
pub struct Test {
    pub name: String,
    pub file: String,
    pub span: Span,
    pub function: FnId,
}

/// An enum of the program: its name and its variants by tag, with the types of their payload fields (ADR 0036, M3-08).
#[derive(Debug, Clone)]
pub struct EnumDef {
    pub name: String,
    /// The global item id of the enum (sema's identity for it, used by `json.decode`).
    pub id: usize,
    /// Whether the enum is declared by the prelude (`Option`, `Result`): `json` treats `Option` specially.
    pub prelude: bool,
    /// The import path of the package that declares it (`kachel/niri`), or `""` for a root package.
    pub package: String,
    /// The type variables of the enum's parameters, in declaration order. The payload types are in these variables.
    pub params: Vec<u32>,
    pub variants: Vec<(String, Vec<Ty>)>,
}

#[derive(Debug, Clone)]
pub struct Function {
    pub name: String,
    pub file: String,
    /// The function's type, with its generic variables (the same variables the body's `Expr.ty` uses). For a lambda,
    /// its type in the enclosing function's variables; `Unit` for the synthetic closures of elements and regions.
    pub ty: Ty,
    /// Parameters occupy slots `0..params`.
    pub params: usize,
    /// The number of local slots, parameters included.
    pub slots: usize,
    /// For a lambda: the slots that hold its captured values, in the order of the closure's
    /// environment. Empty for a function item.
    pub captures: Vec<usize>,
    /// For a lambda: the type of each captured value, in the order of `captures` (the binding's type; a unit value has
    /// no words). Empty for a function item.
    pub capture_tys: Vec<Ty>,
    pub body: Expr,
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub ty: SharedTy,
    pub span: Span,
    pub kind: ExprKind,
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    Int(i64),
    Float(f64),
    /// A `Length` literal, in pixels (M2).
    Length(f64),
    /// A `Duration` literal, in milliseconds (M2).
    Duration(i64),
    /// A `Color` literal as RGBA bytes (M2).
    Color([u8; 4]),
    Str(Vec<StrPart>),
    Bool(bool),
    Unit,
    Local(usize),
    Global(usize),
    Function(FnId),
    /// An instance of a function of a mono program (ADR 0044): the index into `MonoProgram::instances`. It replaces
    /// `Function` in the bodies of a mono program, and is only found there.
    Instance(usize),
    /// A lambda value: its function, and the slots of the creating frame whose values it captures
    /// (copied, in order, into its environment).
    Lambda {
        func: FnId,
        captures: Vec<usize>,
    },
    /// A lambda of a mono program (ADR 0044): the instance that makes it, and the slots it captures. It replaces
    /// `Lambda`
    /// in the bodies of a mono program, and is only found there.
    LambdaInstance {
        instance: usize,
        captures: Vec<usize>,
    },
    Builtin(Builtin),
    /// `vec2(...)`, `vec3(...)` or `vec4(...)` (ADR 0084): the components of the arguments in order, each argument a
    /// `float`, a vector (its components) or, for `vec4` alone, a `Color` (premultiplied, each component from 0 to 1).
    Vector {
        args: Vec<Expr>,
    },
    /// An intrinsic of the standard library applied to its arguments. `tys` are its type arguments in a mono program
    /// (the
    /// solved type variables, the result type, then the parameter types: `native_type_tys`, ADR 0047); empty before
    /// monomorphization, where the interpreter takes them from the frame.
    Native {
        native: Native,
        args: Vec<Expr>,
        tys: Vec<Ty>,
    },
    /// A call of a function, a closure or a built-in. `tail` is set when the call is in tail position (SPEC 7, decided
    /// once by the lowering): a tail call of a Kachel function or closure does not grow the stack. Built-ins ignore it.
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
        tail: bool,
    },
    /// A call of a dynamic function (ADR 0050, Amendment) in a mono program: the function runs on the interpreter with
    /// `subst`, its substitution of the variables of the function (concrete, as the call makes it). Only a mono program
    /// has it: the interpreter runs the typed IR, where the call is a `Call`.
    InterpCall {
        function: FnId,
        subst: kachel_rt::subst::Subst,
        args: Vec<Expr>,
        /// The call is in tail position (SPEC 7): a panic of the function has no frame of the caller.
        tail: bool,
    },
    /// A tuple of values, in order.
    Tuple(Vec<Expr>),
    /// An array literal: its elements in order.
    Array(Vec<Expr>),
    /// The element `index` of an array (E0503 when out of bounds).
    Index {
        base: Box<Expr>,
        index: Box<Expr>,
    },
    /// A `for` loop: `pat` binds each element of `iter` in turn (an array, a range or a map's pairs), and
    /// `body` runs. Its value is `()`.
    For {
        pat: MatchPat,
        iter: Box<Expr>,
        body: Box<Expr>,
    },
    /// A record: its fields in source order (evaluated in that order, stored sorted by label).
    Record(Vec<(Arc<str>, Expr)>),
    /// A copy of `base` with the fields replaced. The fields exist in `base` (sema checks it).
    RecordUpdate {
        base: Box<Expr>,
        fields: Vec<(Arc<str>, Expr)>,
    },
    /// The field `label` of a record.
    Field {
        base: Box<Expr>,
        label: Arc<str>,
    },
    /// The item `index` of a tuple (used by destructuring).
    TupleItem {
        base: Box<Expr>,
        index: usize,
    },
    Neg(Box<Expr>),
    Not(Box<Expr>),
    Binary {
        op: BinOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    If {
        cond: Box<Expr>,
        then: Box<Expr>,
        els: Box<Expr>,
    },
    /// Runs `body` while `cond` holds; its value is `()`.
    While {
        cond: Box<Expr>,
        body: Box<Expr>,
    },
    Block {
        stmts: Vec<Stmt>,
        tail: Option<Box<Expr>>,
    },
    /// A variant of enum `enum_id` (an index into `Program::enums`) with its payload, in order.
    Variant {
        enum_id: usize,
        tag: usize,
        args: Vec<Expr>,
    },
    /// `try operand` (SPEC 7): the payload of the variant of `operand` whose tag is `ok_tag` (`Some` or `Ok`).
    /// Any other value (`None`, `Err`) is returned from the enclosing function as it is, which is the same value
    /// in the return type of the same enum.
    Try {
        operand: Box<Expr>,
        ok_tag: usize,
    },
    /// `assert(cond)` called directly: panics with E0504 and the message `assertion failed: TEXT` when `cond` is
    /// false. `text` is the source text of the condition.
    Assert {
        cond: Box<Expr>,
        text: Arc<str>,
    },
    /// `json.decode(arg)` for the type `schema` describes: `Ok(value)` or `Err(message)` (ADR 0020). `None` when the type
    /// has variables of the enclosing function: the type is the first argument of the expression's `Result` type in
    /// the frame's instance, and the schema is made from it (ADR 0124). Mono gives every instance its schema.
    JsonDecode {
        schema: Option<JsonSchema>,
        arg: Box<Expr>,
    },
    /// `match`: the first arm whose pattern matches, and whose guard holds, gives the value.
    Match {
        scrutinee: Box<Expr>,
        arms: Vec<Arm>,
    },
    /// An element (SPEC 10.1): its props and its children. Each prop is a closure of no parameters (a binding, SPEC
    /// 10.2): the interpreter makes a binding of it, so the element's description holds a signal per prop. A
    /// component's
    /// props are the ones given, sorted by label; the others take their defaults when the instance is built (ADR 0023).
    Element {
        kind: ElementKind,
        props: Vec<(Arc<str>, Expr)>,
        children: Vec<Child>,
    },
    /// The children of a branch or item, as an array of element or region values (see `Child`).
    Children(Vec<Child>),
    /// The value of a signal held by a slot: a `state`, a `derived` value, or a prop (SPEC 10.2). Reading it is
    /// tracked.
    Signal(usize),
    /// `state x = value`: a new cell, holding the value. `name` is the name, for the scene and for `--state`; `schema`
    /// is the JSON shape of its type, if it has one (ADR 0024); `ty` is the type as the checker prints it (ADR 0034).
    NewState {
        value: Box<Expr>,
        name: Arc<str>,
        schema: Option<JsonSchema>,
        ty: Option<String>,
    },
    /// `derived x = value`: a memo of the closure `thunk` (no parameters), with the value's equality as the cut-off.
    NewDerived {
        thunk: Box<Expr>,
        name: Arc<str>,
    },
}

/// One arm of a `match`. Its pattern binds slots of the frame the match is in.
#[derive(Debug, Clone)]
pub struct Arm {
    pub pat: MatchPat,
    pub guard: Option<Expr>,
    pub body: Expr,
}

/// A pattern at run time. Bindings store the matched value in a slot of the frame.
#[derive(Debug, Clone, Hash)]
pub enum MatchPat {
    Wild,
    Bind(usize),
    /// An int, string or bool value that must be equal.
    Lit(Literal),
    Variant {
        enum_id: usize,
        tag: usize,
        args: Vec<MatchPat>,
    },
    Tuple(Vec<MatchPat>),
    /// The labels the record pattern names, with their patterns.
    Record(Vec<(Arc<str>, MatchPat)>),
}

/// A literal constant of a pattern. The interpreter turns it into words when it matches.
#[derive(Debug, Clone, PartialEq, Hash)]
pub enum Literal {
    Int(i64),
    Str(Arc<str>),
    Bool(bool),
}

/// A piece of a string: fixed text, or an expression whose text is shown in place.
#[derive(Debug, Clone)]
pub enum StrPart {
    Text(Arc<str>),
    Expr(Expr),
}

/// One step of a place below a variable: a field, or an element whose index is in a slot.
#[derive(Debug, Clone, Hash)]
pub enum PathStep {
    Field(Arc<str>),
    Index(usize),
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Let {
        slot: usize,
        value: Expr,
    },
    /// Replaces the value of a `var` slot.
    Assign {
        slot: usize,
        value: Expr,
    },
    /// Writes the value of the `state` whose cell is in `slot` (SPEC 10.2). E0510 inside a binding or `derived` value.
    WriteState {
        slot: usize,
        value: Expr,
        name: Arc<str>,
        span: Span,
    },
    /// Replaces the part of the value of a `var` slot that `path` names by `value`. The variable then holds an
    /// updated copy, made in place when the copy is not shared (M1 ticket #11). `span` is the assignment, for
    /// panics.
    Update {
        slot: usize,
        /// The type of the variable (the root of the path). The interpreter reads the words of the variable at their
        /// own type.
        root: Ty,
        path: Vec<PathStep>,
        value: Expr,
        span: Span,
    },
    Expr(Expr),
    Return(Expr),
    Break,
    Continue,
}
