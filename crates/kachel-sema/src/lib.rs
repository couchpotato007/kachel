//! Semantic analysis: package loading, name resolution and Hindley-Milner inference. `analyze` is the one
//! entry point; it returns all diagnostics and the typed model of every package that could be checked.

#![allow(clippy::result_large_err)] // the error of a check is a whole `Diagnostic`, by design

mod check;
pub mod complete;
mod cursor;
pub mod elements;
mod exhaust;
mod fonts;
pub mod help;
mod images;
mod load;
mod nodes;
pub mod query;
pub mod rename;
mod shaders;
mod types;

use fonts::FontFiles;

use images::ImageFiles;
use kachel_diag::{span_of, Diagnostic, Label, Severity};
/// Which system fonts a run may look at (M7-14); see `analyze_with`.
pub use kachel_font::system::Policy;
use kachel_std::{CallsOp, JsonOp, Native};
use kachel_syntax::ast::{File, NodeId};
use shaders::ShaderFiles;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};

pub use load::{canonical, Arg, Overlay};

/// What a valid `Shader(PATH, PARAMS)` call passes on: the path as written, and each parameter of the file's `Params`
/// with the variant of `ShaderArg` it is passed as (the index of the variant in `arg_enum`, which is a prelude enum).
#[derive(Debug, Clone, PartialEq)]
pub struct ShaderCall {
    pub path: String,
    pub args: Vec<(String, usize)>,
    pub arg_enum: usize,
    /// The use of the file: a paint, or an effect (#174).
    pub use_: kachel_shader::Use,
    /// The top-level function that a `Shader(NAME, PARAMS)` call names (ADR 0083, M8-07), by its global item id. `None`
    /// for a WGSL file.
    pub function: Option<usize>,
    /// For a function: each parameter of the function's `p`, in the function's record order, with the GPU
    /// type it takes (`float`, `int`, `bool` or `VecN`; a `Length` is a `float`). Zonked at the end of the package. Empty
    /// for a file.
    pub params: Vec<(String, Ty)>,
    /// For a function: the function type at this call, with the type variables of the function fixed by the
    /// call (zonked at the end of the package). A generic function has one instance per callee type.
    pub callee: Option<Ty>,
    /// For a function: the file (as the diagnostics name it) and the span of the `Shader` call, for the label
    /// that a refusal of the shader gives at the call.
    pub site: Option<(String, kachel_diag::Span)>,
}
pub use types::Ty;

/// What a name refers to. Item ids are global: the items of all checked packages, in package order,
/// then the intrinsics of each package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Res {
    /// A parameter or a `let` binding, by the id of its binding node.
    Local(NodeId),
    /// A top-level item or an intrinsic, by its global id.
    Item(usize),
    Builtin(Builtin),
    /// A variant of an enum: the global id of the enum and the tag (the declaration index) of the variant.
    Variant {
        enum_id: usize,
        tag: usize,
    },
    /// The element an element expression builds (SPEC 10.1).
    Element(ElementRef),
}

/// The element of an element expression: a built-in, or a component by its global item id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElementRef {
    /// `Text` (SPEC 10.1, built-in).
    Text,
    /// `Row` (SPEC 10.1, built-in).
    Row,
    /// `Column` (SPEC 10.1, built-in).
    Column,
    /// `Box` (SPEC 10.1, built-in).
    Box,
    /// `Scroll` (ADR 0100, built-in): shows a part of its children along one axis, vertical unless `horizontal`.
    Scroll,
    /// `TextField` (ADR 0101, built-in): one line of text the program owns; it takes no children.
    TextField,
    /// `Popup` (#118, built-in): anchored to its parent element, its children are its content.
    Popup,
    /// `Panel` (#120, built-in): a surface of its own on the output of the surface that holds it, with its children as
    /// its
    /// content.
    Panel,
    /// `Window` (ADR 0099, built-in): an ordinary window of the compositor, with its children as its content.
    Window,
    /// A component of the package, by global item id.
    Component(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Builtin {
    /// `forall a. fn(a) -> ()`
    Print,
    /// `forall a. fn(a) -> string`
    Show,
    /// `fn(float) -> int`, truncating toward zero
    Int,
    /// `forall a where conv a. fn(a) -> float`: an int, a `Length` (pixels) or a `Duration` (milliseconds) (M2).
    Float,
    /// `fn(float) -> Length` (M2).
    Px,
    /// `fn(int) -> Duration` (M2).
    Ms,
    /// `vec2(...)`, `vec3(...)`, `vec4(...)`: a vector of the given number of components. Each argument is a `float`
    /// or a vector, and the components must add up to the number asked for; `vec4` also takes one `Color` (ADR 0084).
    /// Only called: the checker refuses them as a value (E0343).
    Vec2,
    Vec3,
    Vec4,
    /// `forall a. fn([a]) -> int`: the number of elements of an array.
    Len,
    /// `forall a. fn([a], a) -> [a]`: the array with the value added at the end (in place when unshared).
    Append,
    /// `fn(int, int) -> Range`: the integers from the first up to, not including, the second.
    Range,
    /// `forall a where ord a. fn([a]) -> [a]`: the elements in ascending order; stable (SPEC 6.5).
    Sort,
    /// `forall a where ord a. fn(a, a) -> a`: the smaller of two values (the first one if equal).
    Min,
    /// `forall a where ord a. fn(a, a) -> a`: the greater of two values (the first one if equal).
    Max,
    /// `fn(bool) -> ()`: panics (E0504) when the condition is false (SPEC 7).
    Assert,
    /// `forall a. fn(string) -> a`: panics (E0505) with the message (SPEC 7).
    Panic,
}

impl Builtin {
    /// Every built-in, in the order name lookup tries them.
    pub const ALL: [Builtin; 17] = [
        Builtin::Print,
        Builtin::Show,
        Builtin::Int,
        Builtin::Float,
        Builtin::Len,
        Builtin::Append,
        Builtin::Range,
        Builtin::Assert,
        Builtin::Panic,
        Builtin::Sort,
        Builtin::Min,
        Builtin::Max,
        Builtin::Px,
        Builtin::Ms,
        Builtin::Vec2,
        Builtin::Vec3,
        Builtin::Vec4,
    ];

    /// The name the built-in is called by.
    pub fn name(self) -> &'static str {
        match self {
            Builtin::Print => "print",
            Builtin::Show => "show",
            Builtin::Int => "int",
            Builtin::Float => "float",
            Builtin::Len => "len",
            Builtin::Append => "append",
            Builtin::Range => "range",
            Builtin::Assert => "assert",
            Builtin::Panic => "panic",
            Builtin::Sort => "sort",
            Builtin::Min => "min",
            Builtin::Max => "max",
            Builtin::Px => "px",
            Builtin::Ms => "ms",
            Builtin::Vec2 => "vec2",
            Builtin::Vec3 => "vec3",
            Builtin::Vec4 => "vec4",
        }
    }
}

/// The result of inference for one package. `types` and `res` are indexed by the package-wide node
/// ids (expressions and blocks have a type; `res` is set for names). Entries for nodes that have no
/// type are `Ty::Unit`. `init_order` holds the global ids of the top-level lets in initialisation order.
#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    pub types: Vec<Ty>,
    pub res: Vec<Option<Res>>,
    pub init_order: Vec<usize>,
    /// The texts the queries show (`kachel query`), computed once by the checker.
    pub texts: Texts,
    /// Per `json.decode` call (its node id): the schema of the type the call expects (ADR 0020). `None` when that type has
    /// the variables of the enclosing function: the schema is made for each instance of the function (ADR 0124).
    pub json: HashMap<NodeId, Option<JsonSchema>>,
    /// Per `calls.offer` call (its node id): the types of the function it offers (ADR 0111).
    pub offers: HashMap<NodeId, OfferSchema>,
    /// Per component of the package (its global item id): the schema of its props record, if every prop satisfies
    /// `serde` (SPEC 10.1, ADR 0020).
    pub components: HashMap<usize, JsonSchema>,
    /// Per `state` declaration (its binding node id): the schema of its type, if it has one (ADR 0024).
    pub states: HashMap<NodeId, JsonSchema>,
    /// Per `state` declaration: its type as the checker prints it. A hot reload keeps a state only if this is unchanged
    /// (ADR 0034).
    pub state_types: HashMap<NodeId, String>,
    /// Per options record literal (its node id): the fields it leaves out and their defaults, in the order of
    /// `elements::OPTIONS` (M6, ADR 0076). Lowering adds them.
    pub filled: HashMap<NodeId, Vec<(String, elements::OptionDefault)>>,
    /// Per valid `Shader(PATH, PARAMS)` call (its node id): the path and the parameters, in the file's order (M7, ADR
    /// 0079).
    pub shader_calls: HashMap<NodeId, ShaderCall>,
    /// The valid `Image(PATH)` and `Image(PATH, OPTIONS)` calls, by node id (M7, ADR 0079, #175). Their value is the
    /// `Paint` variant `Image` with the path and the record of its options, defaults filled in.
    pub image_calls: std::collections::HashSet<NodeId>,
    /// The `Image(BYTES, OPTIONS)` calls among them: the pixels of a `Bytes` that `icons.pixels` made, held as the variant
    /// `Pixels` (M13, ADR 0106).
    pub pixel_calls: std::collections::HashSet<NodeId>,
    /// Every name of an enum or an alias written in a type, by its file and the start of the name (the queries).
    pub type_uses: BTreeMap<(usize, usize), TypeUse>,
}

/// A use of an enum or an alias in a written type: the span of its name, the span of its package qualifier, and the global
/// id of the declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeUse {
    pub name: std::ops::Range<usize>,
    pub qual: Option<std::ops::Range<usize>>,
    pub global: usize,
}

/// What `json.decode` needs: the shape of the decoded type, and the enums it uses (an enum refers to its entry
/// by index, so a recursive enum has a finite schema).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct JsonSchema {
    pub root: JsonShape,
    pub enums: Vec<JsonEnum>,
}

/// What `calls.offer` needs (ADR 0111): the types of the offered function's parameters and result, as the checker
/// prints them, and the schema of its arguments: the one parameter's shape, or the tuple of them.
#[derive(Debug, Clone, PartialEq)]
pub struct OfferSchema {
    pub params: Vec<types::Ty>,
    pub result: types::Ty,
    pub args: JsonSchema,
    pub param_texts: Vec<String>,
    pub result_text: String,
}

/// The JSON shape of a type that satisfies `serde` (ADR 0020). `Option` is its own shape: `None` is `null`
/// (and an absent record field), `Some(x)` is `x`. Other enums are externally tagged.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum JsonShape {
    Int,
    Float,
    Length,
    Duration,
    /// A `Time`: its milliseconds since the epoch, as an integer (ADR 0025).
    Time,
    Color,
    /// A vector of `float` components: a JSON array of exactly this many numbers (ADR 0084).
    Vec(u8),
    Bool,
    Str,
    Unit,
    Tuple(Vec<JsonShape>),
    /// A record: its fields sorted by label, as the checker prints them.
    Record(Vec<(String, JsonShape)>),
    Array(Box<JsonShape>),
    /// A map with string keys: a JSON object, in insertion order.
    Map(Box<JsonShape>),
    Option(Box<JsonShape>),
    /// An enum, by its index in `JsonSchema::enums`.
    Enum(usize),
}

/// An enum of a decoded type: its global id, its name and its variants by tag, with the shape of each payload.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct JsonEnum {
    pub id: usize,
    pub name: String,
    pub variants: Vec<(String, Vec<JsonShape>)>,
}

/// The type texts of one package for the queries (SPEC 11.1): annotation syntax, aliases by name, and the `where`
/// clause of constrained variables. A variable has the same name everywhere in one item.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Texts {
    /// Per node id: the type of an expression, or of a binding or parameter (`None` if it has none).
    pub nodes: Vec<Option<String>>,
    /// Per pattern that is not a binding: its type, by (file index, start, end) of its span.
    pub patterns: HashMap<(usize, usize, usize), String>,
    /// Per record value before a `.` (its node id): its known fields and their types (`Query::complete`).
    pub fields: HashMap<NodeId, Vec<(String, String)>>,
    /// Per item of the package (package order): its type and, for an enum, its constructor types.
    pub items: Vec<ItemText>,
    /// Per intrinsic of the package (table order): its type.
    pub intrinsics: Vec<String>,
}

/// The texts of one item (see `Texts::items`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ItemText {
    pub ty: Option<String>,
    pub variants: Vec<String>,
}

/// One source file of a checked package.
#[derive(Clone)]
pub struct CheckedFile {
    /// The path the file is reported under.
    pub path: String,
    /// The path on disk (empty for an embedded standard file).
    pub disk_path: PathBuf,
    pub text: String,
    pub file: Arc<File>,
}

/// The insertions that annotate one function (`kachel annotate`, SPEC 11.1): the file index in the package, whether
/// the function is `pub`, and the text to insert at each byte offset of that file, in order.
#[derive(Clone)]
pub struct Annotation {
    pub file: usize,
    pub public: bool,
    pub edits: Vec<(usize, String)>,
}

/// An intrinsic of a checked package.
#[derive(Clone)]
pub struct CheckedIntrinsic {
    pub name: String,
    pub global: usize,
    /// The type from the signature in the intrinsic table.
    pub ty: Ty,
    pub native: Native,
}

/// An enum of a checked package: its global id, its name, and its variants by tag, with the number of payload
/// fields of each.
#[derive(Clone)]
pub struct CheckedEnum {
    pub global: usize,
    pub name: String,
    /// The variables of the enum's type parameters, in declaration order (M3-08).
    pub params: Vec<u32>,
    /// The variants by tag, with the types of their payload fields (in the variables of `params`).
    pub variants: Vec<(String, Vec<Ty>)>,
}

/// A package after checking. Items of the files come first in global numbering (file order).
#[derive(Clone)]
pub struct CheckedPackage {
    /// The import path (`geo/shapes`, `std/math`), or `""` for a root package.
    pub name: String,
    pub files: Vec<CheckedFile>,
    /// The global id of the first item; the items of the files follow in order.
    pub item_base: usize,
    pub intrinsics: Vec<CheckedIntrinsic>,
    pub model: Model,
    /// The enums the package declares, in declaration order.
    pub enums: Vec<CheckedEnum>,
    /// Whether the package was named by the arguments (or lies inside a directory they name): `kachel annotate`
    /// writes only these. Standard packages and packages found through imports from elsewhere are not owned.
    pub owned: bool,
    /// The annotations of the package's functions that lack one (`kachel annotate`).
    pub annotations: Vec<Annotation>,
}

pub struct Analysis {
    pub diagnostics: Vec<Diagnostic>,
    /// The shader files that passed, by the path as written in `Shader(PATH)` (M7, ADR 0079).
    pub shaders: BTreeMap<(String, kachel_shader::Use), Arc<kachel_shader::Compiled>>,
    /// The pictures of the fixed `Image` paths that passed, by the path as written (M7, ADR 0079, #175).
    pub images: BTreeMap<String, kachel_image::Source>,
    /// The fonts of the project's `fonts/` directory, when a program uses `font` (M7-13, ADR 0079): a run finds its
    /// faces here.
    pub fonts: Option<kachel_font::Catalogue>,
    /// The system fonts of the run (M7-14): read when a name or a character first needs them.
    pub system_fonts: Arc<kachel_font::System>,
    /// The literal font names that no face of the project or the system has, which the checker warned about (W0018).
    pub unknown_fonts: Vec<String>,
    /// The project root: the directory that relative paths of `Shader` and `Image` are relative to (#175).
    pub root_dir: PathBuf,
    /// The packages that were checked, dependencies before the packages that import them.
    pub packages: Vec<Arc<CheckedPackage>>,
    /// The index in `packages` of the package of the first argument, if it was checked.
    pub root: Option<usize>,
    /// The number of user files (std files excluded) that were loaded.
    pub files_checked: usize,
    /// The number of global item ids.
    pub item_count: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    New,
    Open,
    Done,
}

/// Parses, resolves and type-checks the packages of the arguments and everything they import, also after syntax errors
/// (ADR 0087): where the parser could not go on, the tree has an error node.
pub fn analyze(args: &[Arg]) -> io::Result<Analysis> {
    analyze_with(args, Policy::Machine)
}

/// `analyze` with the system fonts of `policy` (M7-14): a headless run looks at `KACHEL_FONT_DIRS` only, so its check
/// and its run find the same fonts.
pub fn analyze_with(args: &[Arg], policy: Policy) -> io::Result<Analysis> {
    analyze_roots(args, &[], policy, &Overlay::default(), &mut Cache::default())
}

/// `analyze_overlay` that keeps the checked packages in `cache` for the next call (ADR 0097). A package whose files, item
/// ids and imports are those of the last call is not checked again. The result is that of `analyze_overlay`. A cache
/// belongs to one set of arguments.
pub fn analyze_again(args: &[Arg], policy: Policy, overlay: &Overlay, cache: &mut Cache) -> io::Result<Analysis> {
    analyze_roots(args, &[], policy, overlay, cache)
}

/// What an analysis keeps for the next one of the same arguments (ADR 0097).
pub struct Cache {
    /// Whether the analyses make what only the queries and `kachel annotate` read (`Model::texts`, `annotations`).
    queries: bool,
    parses: load::Parses,
    /// The checked packages of the last analysis, by import path and project root. A package that reads files (shaders,
    /// pictures, fonts) is not kept: its result depends on more than its text.
    packages: HashMap<(String, PathBuf), Kept>,
    /// The number of checks so far. Each result gets one, so that a package sees that an import was checked again.
    checks: u64,
}

impl Default for Cache {
    fn default() -> Self {
        Cache { queries: true, parses: Default::default(), packages: HashMap::new(), checks: 0 }
    }
}

impl Cache {
    /// The cache of a caller that runs or checks the program and asks no query of it: `Model::texts` and `annotations` stay
    /// empty, which saves a fifth of the check (#337).
    pub fn without_queries() -> Self {
        Cache { queries: false, ..Cache::default() }
    }
}

/// A checked package of the last analysis: what its result depends on, and the result.
struct Kept {
    inputs: Inputs,
    check: u64,
    diagnostics: Vec<Diagnostic>,
    package: Arc<CheckedPackage>,
    export: Arc<check::Export>,
}

/// Everything the check of a package reads, apart from files on disk. Two equal inputs give the same result.
#[derive(PartialEq)]
struct Inputs {
    /// The path and the text of each file, and the position of its item and node ids: the item base.
    files: Vec<(String, PathBuf, String)>,
    base: usize,
    /// Whether a file could not be read or has a syntax error.
    syntax_errors: bool,
    /// Per import, by file: the package it names, as (index, check), or None.
    imports: Vec<Vec<Option<(usize, u64)>>>,
    /// The packages every package may read: the prelude and those with vector forms, as (index, check).
    shared: Vec<(usize, Option<u64>)>,
    /// Whether the check makes what the queries read (the texts and annotations): a result without them is not kept for a query.
    queries: bool,
}

/// `analyze_with` where the texts of `overlay` (unsaved buffers of the language server, #203) replace the disk texts
/// of their files. A file of the overlay may be missing on disk.
pub fn analyze_overlay(args: &[Arg], policy: Policy, overlay: &Overlay) -> io::Result<Analysis> {
    analyze_roots(args, &[], policy, overlay, &mut Cache::default())
}

/// Analyses the embedded standard package `path` (such as `std/str`) and everything it imports. The root of
/// the result is that package; the queries use it to list a standard package without a project.
pub fn analyze_std(path: &str) -> io::Result<Analysis> {
    analyze_roots(&[], &[path], Policy::Machine, &Overlay::default(), &mut Cache::default())
}

/// The note of E0207 for an import of a package that was removed (M6-141): what to write instead.
fn removed_package_note(path: &str) -> Option<String> {
    match path {
        "kachel/style" => Some(
            "`kachel/style` was removed: the look is written as properties of the elements, see `kachel doc guide styles`".into(),
        ),
        "kachel/motion" => Some("`kachel/motion` was removed: a value glides with `~`, see `kachel doc guide motion`".into()),
        _ => None,
    }
}

fn analyze_roots(
    args: &[Arg],
    std_roots: &[&str],
    policy: Policy,
    overlay: &Overlay,
    cache: &mut Cache,
) -> io::Result<Analysis> {
    let loaded = load::load(args, std_roots, overlay, &mut cache.parses)?;
    let mut pkgs = loaded.packages;
    let mut diagnostics = loaded.unreadable;
    // The shader files are read and checked once for the whole analysis (M7, ADR 0079).
    let shader_files = RefCell::new(ShaderFiles::default());
    let image_files = RefCell::new(ImageFiles::default());
    let system =
        Arc::new(kachel_font::System::new(kachel_font::system::system_dirs(|name| std::env::var(name).ok(), policy)));
    let font_files = RefCell::new(FontFiles::new(system.clone()));
    let files_checked = pkgs.iter().filter(|p| !p.std).map(|p| p.files.len()).sum();
    let root_dir = loaded.roots.first().map(|&r| pkgs[r].root_dir.clone()).unwrap_or_default();

    for p in &pkgs {
        diagnostics.extend(p.syntax.iter().cloned());
    }
    for p in &pkgs {
        for edge in p.edges.iter().filter(|e| e.unknown) {
            let file = &p.files[edge.file];
            let imp = &p.asts[edge.file].imports[edge.decl];
            diagnostics.push(Diagnostic {
                code: "E0207".into(),
                severity: Severity::Error,
                message: format!("unknown package `{}`", imp.path),
                file: file.display.clone(),
                span: span_of(&file.text, imp.path_span.clone()),
                labels: vec![],
                notes: vec![removed_package_note(&imp.path)
                    .unwrap_or_else(|| format!("looked for the package in `{}`", edge.dir_display))],
                fixes: vec![],
            });
        }
    }

    // Import cycles (E0205): a depth-first walk over the packages; an import that reaches a package
    // still on the walk closes a cycle and is not followed.
    let mut state = vec![State::New; pkgs.len()];
    let mut order = Vec::new();
    let mut cycles = Vec::new();
    let mut stack = Vec::new();
    for p in 0..pkgs.len() {
        if state[p] == State::New {
            visit(&mut pkgs, p, &mut state, &mut stack, &mut order, &mut cycles);
        }
    }
    for cycle in &cycles {
        diagnostics.push(cycle_diagnostic(&pkgs, cycle));
    }

    // The prelude is loaded with every program; its enums are visible in every other package (SPEC 8).
    let prelude_index = pkgs.iter().position(|p| p.name == kachel_std::PRELUDE_PATH);
    // The functions with vector forms, each with the index in `exports` of its package (ADR 0084, #190).
    let vector_forms: Vec<(usize, &'static kachel_std::VectorForms)> = kachel_std::VECTOR_FORMS
        .iter()
        .filter_map(|form| Some((pkgs.iter().position(|p| p.name == form.package)?, form)))
        .collect();
    // The packages in dependency order, each with what its check reads, or its result of the last analysis.
    let mut total = 0;
    // The number of the check that gives each export (`Cache::checks`).
    let mut stamps: Vec<Option<u64>> = vec![None; pkgs.len()];
    let mut kept = std::mem::take(&mut cache.packages);
    let mut jobs: Vec<Job> = Vec::with_capacity(order.len());
    for &p in &order {
        let shared: Vec<usize> = prelude_index.into_iter().chain(vector_forms.iter().map(|(at, _)| *at)).collect();
        let mut job = Job::new(&pkgs[p], p, total, &shared, &stamps, cache.queries);
        total += job.items;
        job.found = kept.remove(&job.key).filter(|found| found.inputs == job.inputs);
        job.stamp = match &job.found {
            Some(found) => found.check,
            None => {
                cache.checks += 1;
                cache.checks
            }
        };
        stamps[p] = Some(job.stamp);
        jobs.push(job);
    }

    // Check the packages without syntax errors, each after the packages it reads. The built-in ones are checked side by side:
    // they read no files. Then the packages of the project, in order, with the files they name.
    let exports: Vec<OnceLock<Arc<check::Export>>> = pkgs.iter().map(|_| OnceLock::new()).collect();
    for job in &jobs {
        if let Some(found) = &job.found {
            let _ = exports[job.package].set(Arc::clone(&found.export));
        }
    }
    let checker = PackageChecker {
        pkgs: &pkgs,
        exports: &exports,
        prelude: prelude_index,
        vector_forms: &vector_forms,
        queries: cache.queries,
    };
    let files = Files { shaders: shader_files, images: image_files, fonts: font_files };
    let mut results = checker.check_built_in(&jobs, &system);
    for (job, result) in jobs.iter().zip(&mut results) {
        if job.found.is_none() && result.is_none() {
            *result = Some(checker.check(job, &files));
        }
    }

    let mut checked = Vec::new();
    let mut checked_index = vec![None; pkgs.len()];
    for (job, result) in jobs.into_iter().zip(results) {
        let p = job.package;
        checked_index[p] = Some(checked.len());
        if let Some(found) = job.found {
            diagnostics.extend(found.diagnostics.iter().cloned());
            checked.push(Arc::clone(&found.package));
            cache.packages.insert(job.key, found);
            continue;
        }
        let out = result.expect("a package without a kept result is checked");
        diagnostics.extend(out.diagnostics.iter().cloned());
        let export = exports[p].get().expect("a checked package has an export");
        let enums = export
            .enums
            .iter()
            .map(|e| CheckedEnum {
                global: e.global,
                name: e.name.clone(),
                params: e.params.clone(),
                variants: e.variants.iter().map(|v| (v.name.clone(), v.payload.clone())).collect(),
            })
            .collect();
        let package = &mut pkgs[p];
        let owned = owned_by(args, package);
        let files = std::mem::take(&mut package.files);
        let asts = std::mem::take(&mut package.asts);
        let done = Arc::new(CheckedPackage {
            name: package.name.clone(),
            files: files
                .into_iter()
                .zip(asts)
                .map(|(f, ast)| CheckedFile { path: f.display, disk_path: f.path, text: f.text, file: ast })
                .collect(),
            item_base: job.inputs.base,
            intrinsics: job
                .intrinsics
                .iter()
                .zip(out.intrinsic_tys)
                .map(|((i, native), ty)| CheckedIntrinsic {
                    name: i.name.clone(),
                    global: i.global,
                    ty,
                    native: *native,
                })
                .collect(),
            model: out.model,
            enums,
            owned,
            annotations: out.annotations,
        });
        checked.push(Arc::clone(&done));
        if !out.reads_files {
            let kept = Kept {
                inputs: job.inputs,
                check: job.stamp,
                diagnostics: out.diagnostics,
                package: done,
                export: Arc::clone(export),
            };
            cache.packages.insert(job.key, kept);
        }
    }

    let root = loaded.roots.first().and_then(|&r| checked_index[r]);
    let Files { shaders, images, fonts } = files;
    let shader_files = shaders.into_inner();
    diagnostics.extend(shader_files.diags.iter().cloned());
    let (font_catalogue, system_fonts, unknown_fonts) = fonts.into_inner().into_parts();
    // W0019 (M7-13): a file of `fonts/` that cannot be read as a font, once per file, at the start of the file.
    for broken in font_catalogue.iter().flat_map(|catalogue| catalogue.broken()) {
        diagnostics.push(Diagnostic {
            code: "W0019".into(),
            severity: Severity::Warning,
            message: format!(
                "the font file `{}` cannot be used: {}",
                fonts::display_path(&broken.file).display(),
                broken.reason
            ),
            file: fonts::display_path(&broken.file).display().to_string(),
            span: span_of("", 0..0),
            labels: vec![],
            notes: vec![],
            fixes: vec![],
        });
    }
    number_shader_names(&mut checked);
    Ok(Analysis {
        diagnostics,
        shaders: shader_files.compiled(),
        images: images.into_inner().decoded(),
        fonts: font_catalogue,
        system_fonts,
        unknown_fonts,
        root_dir,
        packages: checked,
        root,
        files_checked,
        item_count: total,
    })
}

/// One package of an analysis: what its check reads, and its result of the last analysis when that still holds (ADR 0097).
struct Job {
    /// The index of the package, and its key in `Cache::packages`.
    package: usize,
    key: (String, PathBuf),
    /// The number of item ids it takes: its items, then its intrinsics.
    items: usize,
    intrinsics: Vec<(check::IntrinsicIn, Native)>,
    /// Per file, its imports in source order.
    imports: Vec<Vec<check::ImportIn>>,
    /// The packages whose checks come before this one: its imports and the packages that every package may read.
    after: Vec<usize>,
    inputs: Inputs,
    found: Option<Kept>,
    /// The number of its check (`Cache::checks`): of the last one, or of the one to come.
    stamp: u64,
}

impl Job {
    /// The job of package `p`, whose item ids start at `base`. `stamps` holds the checks of the packages before it; `shared`
    /// names the packages that every package may read.
    fn new(
        package: &load::Package,
        p: usize,
        base: usize,
        shared: &[usize],
        stamps: &[Option<u64>],
        queries: bool,
    ) -> Job {
        let item_count: usize = package.asts.iter().map(|a| a.items.len()).sum();
        let intrinsics: Vec<(check::IntrinsicIn, Native)> = kachel_std::intrinsics_of(&package.name)
            .enumerate()
            .map(|(k, intr)| {
                let (sig, wheres) = kachel_syntax::parse_signature(intr.signature)
                    .unwrap_or_else(|e| panic!("intrinsic {} has a bad signature: {}", intr.name, e.message));
                let input = check::IntrinsicIn {
                    name: intr.name.to_string(),
                    sig,
                    wheres,
                    global: base + item_count + k,
                    public: intr.public,
                    decode: matches!(intr.native, Native::Json(JsonOp::Decode)),
                    offer: matches!(intr.native, Native::Calls(CallsOp::Offer)),
                };
                (input, intr.native)
            })
            .collect();
        let imports: Vec<Vec<check::ImportIn>> = package
            .asts
            .iter()
            .enumerate()
            .map(|(f, ast)| {
                ast.imports
                    .iter()
                    .enumerate()
                    .map(|(d, imp)| {
                        let target = package
                            .edges
                            .iter()
                            .find(|e| e.file == f && e.decl == d)
                            .and_then(|e| e.target)
                            .filter(|t| stamps[*t].is_some());
                        let (name, span) = match &imp.alias {
                            Some(alias) => (alias.name.clone(), alias.span.clone()),
                            None => (last_segment(&imp.path).to_string(), imp.path_span.clone()),
                        };
                        check::ImportIn { name, span, target }
                    })
                    .collect()
            })
            .collect();
        let inputs = Inputs {
            files: package.files.iter().map(|f| (f.display.clone(), f.path.clone(), f.text.clone())).collect(),
            base,
            syntax_errors: !package.syntax.is_empty(),
            imports: imports
                .iter()
                .map(|file| file.iter().map(|i| i.target.and_then(|t| Some((t, stamps[t]?)))).collect())
                .collect(),
            shared: shared.iter().map(|&at| (at, stamps[at])).collect(),
            queries,
        };
        let after = imports
            .iter()
            .flatten()
            .filter_map(|i| i.target)
            .chain(shared.iter().copied().filter(|&at| stamps[at].is_some()))
            .collect();
        Job {
            package: p,
            key: (package.name.clone(), package.root_dir.clone()),
            items: item_count + intrinsics.len(),
            intrinsics,
            imports,
            after,
            inputs,
            found: None,
            stamp: 0,
        }
    }
}

/// The files that the checks of an analysis read, each once.
struct Files {
    shaders: RefCell<ShaderFiles>,
    images: RefCell<ImageFiles>,
    fonts: RefCell<FontFiles>,
}

/// The result of a check, without the export, which is in `PackageChecker::exports`.
struct Checked {
    diagnostics: Vec<Diagnostic>,
    model: Model,
    annotations: Vec<Annotation>,
    intrinsic_tys: Vec<Ty>,
    /// Whether it read a shader, a picture or a font: its result depends on more than its text.
    reads_files: bool,
}

/// The most threads that check built-in packages. Their longest chain of imports takes a third of the whole work, so more
/// threads only wait, and each keeps some memory of its own (#337).
const CHECK_THREADS: usize = 4;

/// The stack of a thread that checks packages: that of a main thread, since the checker recurses with the program.
const CHECK_STACK: usize = 8 << 20;

/// What every check of an analysis reads.
struct PackageChecker<'a> {
    pkgs: &'a [load::Package],
    exports: &'a [OnceLock<Arc<check::Export>>],
    prelude: Option<usize>,
    vector_forms: &'a [(usize, &'static kachel_std::VectorForms)],
    queries: bool,
}

impl PackageChecker<'_> {
    /// Checks the package of `job`. The packages of `job.after` are checked already.
    fn check(&self, job: &Job, files: &Files) -> Checked {
        files.shaders.borrow_mut().used = false;
        files.images.borrow_mut().used = false;
        files.fonts.borrow_mut().used = false;
        let package = &self.pkgs[job.package];
        let out = check::check_package(&check::PackageIn {
            files: &package.files,
            asts: &package.asts,
            syntax_errors: !package.syntax.is_empty(),
            node_count: package.node_count,
            imports: &job.imports,
            exports: self.exports,
            prelude: self.prelude,
            vector_forms: self.vector_forms,
            base: job.inputs.base,
            intrinsics: &job.intrinsics,
            shaders: &files.shaders,
            images: &files.images,
            fonts: &files.fonts,
            shader_root: &package.root_dir,
            shader_root_display: &package.root_display,
            queries: self.queries,
        });
        let _ = self.exports[job.package].set(Arc::new(out.export));
        Checked {
            diagnostics: out.diags,
            model: out.model,
            annotations: out.annotations,
            intrinsic_tys: out.intrinsic_tys,
            reads_files: files.shaders.borrow().used || files.images.borrow().used || files.fonts.borrow().used,
        }
    }

    /// Checks the built-in packages of `jobs` that have no kept result, on a few threads (#337). The results are in the order
    /// of `jobs`, None for every other package. A built-in package reads no file: its text is in the binary.
    fn check_built_in(&self, jobs: &[Job], system: &Arc<kachel_font::System>) -> Vec<Option<Checked>> {
        let results: Vec<OnceLock<Checked>> = jobs.iter().map(|_| OnceLock::new()).collect();
        let open: Vec<usize> =
            (0..jobs.len()).filter(|&j| jobs[j].found.is_none() && self.pkgs[jobs[j].package].std).collect();
        let threads = std::thread::available_parallelism().map_or(1, usize::from).min(CHECK_THREADS).min(open.len());
        // The jobs that no thread has taken, in order. A thread takes the first one whose imports are checked; a check that
        // ends wakes the threads that found none.
        let waiting = Mutex::new(open);
        let ended = Condvar::new();
        let work = || {
            let _stop = StopOnPanic { waiting: &waiting, ended: &ended };
            let files = Files {
                shaders: RefCell::new(ShaderFiles::default()),
                images: RefCell::new(ImageFiles::default()),
                fonts: RefCell::new(FontFiles::new(Arc::clone(system))),
            };
            loop {
                let mut open = waiting.lock().unwrap_or_else(PoisonError::into_inner);
                let next = loop {
                    if open.is_empty() {
                        return;
                    }
                    let ready = |&j: &usize| jobs[j].after.iter().all(|&p| self.exports[p].get().is_some());
                    match open.iter().position(ready) {
                        Some(at) => break open.remove(at),
                        None => open = ended.wait(open).unwrap_or_else(PoisonError::into_inner),
                    }
                };
                drop(open);
                let result = self.check(&jobs[next], &files);
                assert!(!result.reads_files, "internal error: a built-in package names a file");
                let _ = results[next].set(result);
                // Taken and given back, so that no thread is between its look at the exports and its wait.
                drop(waiting.lock().unwrap_or_else(PoisonError::into_inner));
                ended.notify_all();
            }
        };
        std::thread::scope(|scope| {
            // A thread that the system refuses is not waited for. When none starts, this thread checks every job itself,
            // in the same order as the threads would (`work` ends when no job is left).
            let started = (0..threads)
                .filter(|_| std::thread::Builder::new().stack_size(CHECK_STACK).spawn_scoped(scope, work).is_ok())
                .count();
            if started == 0 {
                work();
            }
        });
        results.into_iter().map(OnceLock::into_inner).collect()
    }
}

/// Ends the other threads of `check_built_in` when this one panics (a bug of the checker): they would wait for its export.
struct StopOnPanic<'a> {
    waiting: &'a Mutex<Vec<usize>>,
    ended: &'a Condvar,
}

impl Drop for StopOnPanic<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.waiting.lock().unwrap_or_else(PoisonError::into_inner).clear();
            self.ended.notify_all();
        }
    }
}

/// Whether a package lies under one of the arguments: a file argument is the package itself, a directory argument
/// holds every package below it. Standard packages have no file on disk and are never owned.
fn owned_by(args: &[Arg], package: &load::Package) -> bool {
    if package.std {
        return false;
    }
    package.files.iter().any(|f| {
        let Ok(file) = std::fs::canonicalize(&f.path) else {
            return false;
        };
        args.iter().any(|arg| {
            let Ok(root) = std::fs::canonicalize(&arg.path) else {
                return false;
            };
            if arg.path.is_dir() {
                file.starts_with(&root)
            } else {
                file == root
            }
        })
    })
}

/// The last segment of an import path: the name a package is bound under.
fn last_segment(path: &str) -> &str {
    path.rsplit('/').find(|s| !s.is_empty()).unwrap_or(path)
}

/// Depth-first walk over the import edges. `order` receives the packages after their imports.
fn visit(
    pkgs: &mut [load::Package],
    p: usize,
    state: &mut [State],
    stack: &mut Vec<(usize, usize)>,
    order: &mut Vec<usize>,
    cycles: &mut Vec<Vec<(usize, usize)>>,
) {
    state[p] = State::Open;
    for e in 0..pkgs[p].edges.len() {
        let Some(t) = pkgs[p].edges[e].target else {
            continue;
        };
        match state[t] {
            State::New => {
                stack.push((p, e));
                visit(pkgs, t, state, stack, order, cycles);
                stack.pop();
            }
            State::Open => {
                // The cycle: the edges from `t` along the walk, then this edge back to `t`.
                let start = stack.iter().position(|&(q, _)| q == t).unwrap_or(stack.len());
                let mut cycle: Vec<(usize, usize)> = stack[start..].to_vec();
                cycle.push((p, e));
                pkgs[p].edges[e].target = None;
                pkgs[p].edges[e].cyclic = true;
                cycles.push(cycle);
            }
            State::Done => {}
        }
    }
    state[p] = State::Done;
    order.push(p);
}

/// The name of a package in messages: `.` for a root package.
fn package_name(pkgs: &[load::Package], p: usize) -> String {
    let name = &pkgs[p].name;
    if name.is_empty() {
        ".".to_string()
    } else {
        name.clone()
    }
}

/// E0205 for one import cycle, given as its edges (package, edge index). The message lists the
/// packages; the last edge is the one that closes the cycle and is the primary span.
fn cycle_diagnostic(pkgs: &[load::Package], cycle: &[(usize, usize)]) -> Diagnostic {
    let mut names: Vec<String> = cycle.iter().map(|&(q, _)| package_name(pkgs, q)).collect();
    names.push(names[0].clone());
    let edge_span = |&(q, e): &(usize, usize)| {
        let edge = &pkgs[q].edges[e];
        let file = &pkgs[q].files[edge.file];
        let span = pkgs[q].asts[edge.file].imports[edge.decl].path_span.clone();
        (file, span)
    };
    let (closing, closing_span) = edge_span(cycle.last().expect("a cycle has an edge"));
    let mut labels = Vec::new();
    for (k, entry) in cycle[..cycle.len() - 1].iter().enumerate() {
        let (file, span) = edge_span(entry);
        labels.push(Label {
            file: (file.display != closing.display).then(|| file.display.clone()),
            span: span_of(&file.text, span),
            message: format!("`{}` imports `{}`", names[k], names[k + 1]),
        });
    }
    Diagnostic {
        code: "E0205".into(),
        severity: Severity::Error,
        message: format!("import cycle: {}", names.join(" -> ")),
        file: closing.display.clone(),
        span: span_of(&closing.text, closing_span),
        labels,
        notes: vec![],
        fixes: vec![],
    }
}

/// The names of the shader functions of a program: the first (function, parameters) of a name is `fn NAME`,
/// the next ones `fn NAME #2`, `#3`, ... in the order of the function's item id and then the text of the parameters. The
/// names are program-wide, so two private functions of the same name in two files do not share a shader.
fn number_shader_names(packages: &mut [Arc<CheckedPackage>]) {
    let mut keys: BTreeSet<(String, usize, String)> = BTreeSet::new();
    for pkg in packages.iter() {
        for call in pkg.model.shader_calls.values() {
            if let Some(function) = call.function {
                keys.insert((call.path.clone(), function, format!("{:?}", call.params)));
            }
        }
    }
    let mut count: BTreeMap<String, usize> = BTreeMap::new();
    let mut names: BTreeMap<(String, usize, String), String> = BTreeMap::new();
    for key in keys {
        let n = count.entry(key.0.clone()).or_insert(0);
        *n += 1;
        let name = if *n == 1 { key.0.clone() } else { format!("{} #{}", key.0, n) };
        names.insert(key, name);
    }
    let renamed = |call: &ShaderCall| {
        let key = (call.path.clone(), call.function?, format!("{:?}", call.params));
        names.get(&key).filter(|name| **name != call.path).cloned()
    };
    // A package is shared with the cache, which keeps the names as written: only one that changes is copied.
    for pkg in packages.iter_mut() {
        if !pkg.model.shader_calls.values().any(|call| renamed(call).is_some()) {
            continue;
        }
        for call in Arc::make_mut(pkg).model.shader_calls.values_mut() {
            if let Some(name) = renamed(call) {
                call.path = name;
            }
        }
    }
}

#[cfg(test)]
mod again_tests;
