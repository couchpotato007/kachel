//! The checker: resolves names and infers types for one package (all its files together). Top-level items are inferred
//! per
//! strongly connected component of their reference graph, in dependency order, and each component is
//! generalised after it is inferred (SPEC 6.2: levels, value restriction). Every binding of a type
//! variable records where it came from, so that a mismatch can point back to its cause.

use crate::exhaust::{self, Pat, Sig, BOOL};
use crate::fonts::FontFiles;
use crate::images::ImageFiles;
use crate::load::SourceFile;
use crate::nodes::{visit_item, visit_test, Node};
use crate::shaders::{FileFail, ShaderFiles};
use crate::types::Ty;
use crate::{
    elements, Annotation, Builtin, ElementRef, ItemText, JsonEnum, JsonSchema, JsonShape, Model, OfferSchema, Res,
    Texts,
};
use crate::{ShaderCall, TypeUse};
use kachel_diag::{span_of, Diagnostic, Edit, Fix, Label, Severity};
use kachel_shader::{ParamTy, Use};
use kachel_std::Native;
use kachel_syntax::ast::*;
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::Path;
use std::sync::{Arc, OnceLock};

/// Where a label or a fix edit is: a file of the package being checked, or a file of an imported
/// package (`Other(package index, file index)`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Loc {
    Own(usize),
    Other(usize, usize),
}

/// A label of a diagnostic, in any file.
#[derive(Clone)]
struct Mark {
    loc: Loc,
    span: Range<usize>,
    msg: String,
}

impl Mark {
    /// Whether both labels are at the same place.
    fn is_at(&self, other: &Mark) -> bool {
        self.loc == other.loc && self.span == other.span
    }
}

/// A fix that replaces `span` of the file at `loc` with `text`.
struct FixEdit {
    message: String,
    loc: Loc,
    span: Range<usize>,
    text: String,
}

/// What a top-level name refers to in the package: an item of the package's files, or an intrinsic.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Top {
    Item(usize),
    Intrinsic(usize),
}

/// An `import` as the checker sees it: the name it binds, its span, and the package it resolved to
/// (`None` if it did not resolve; uses of it are then not reported).
#[derive(Clone)]
pub(crate) struct ImportIn {
    pub name: String,
    pub span: Range<usize>,
    pub target: Option<usize>,
}

/// An intrinsic of a standard package: its name, its type and the global id that calls it.
pub(crate) struct IntrinsicIn {
    pub name: String,
    /// The signature as written in the intrinsic table: a function type, and its `where` clause.
    pub sig: TypeExpr,
    pub wheres: Vec<WhereConstraint>,
    pub global: usize,
    /// Whether importing packages can use the intrinsic (`pub` in the table).
    pub public: bool,
    /// Whether the intrinsic is `json.decode`: its calls need the type they expect (ADR 0020).
    pub decode: bool,
    /// Whether the intrinsic is `calls.offer`: its function argument needs known types the call can carry (ADR 0111).
    pub offer: bool,
}

/// A use of an item whose scheme has variables that it decodes into (ADR 0124): the item that holds the use (`None` for a
/// test), the span of the use, the item used and the instance of each variable of its scheme at the use (empty for an
/// item that is still being inferred, whose variables are the use's own).
struct DecodeUse {
    /// The file of the use.
    file: usize,
    from: Option<usize>,
    span: Range<usize>,
    target: DecodeTarget,
    map: HashMap<u32, Ty>,
}

/// The item a `DecodeUse` names: an item of this package, by index, or the variables of a scheme of another package.
enum DecodeTarget {
    Own(usize),
    Foreign(Vec<u32>),
}

/// What an importing package can see of a checked package: its files (for labels in them) and its
/// top-level names.
pub(crate) struct Export {
    pub files: Vec<SourceFile>,
    pub names: HashMap<String, Named>,
    /// The enums of the package, in declaration order (their types and variants).
    pub enums: Vec<EnumExport>,
    /// The type aliases of the package, in declaration order.
    pub aliases: Vec<AliasExport>,
    /// The props of each component of the package, by name, in declaration order: the name and whether it has a
    /// default (SPEC 10.1).
    pub components: HashMap<String, Vec<(String, bool)>>,
    /// The names in the text that the parser skipped after a syntax error (`File::skipped`).
    pub skipped: BTreeSet<String>,
}

/// A type alias (SPEC 6.2) as the checker and the importing packages see it. The body is resolved once: its
/// parameters are the variables `params`, substituted at each use. `body` is `None` until it is resolved.
#[derive(Clone)]
pub(crate) struct AliasExport {
    pub name: String,
    /// The item index of the declaration in the package (for its file and body).
    pub item: usize,
    /// The global id of the declaration.
    pub global: usize,
    pub vis: Visibility,
    pub file: usize,
    pub name_span: Range<usize>,
    pub vis_span: Option<Range<usize>>,
    /// Where the `type` keyword starts (where `pub ` is inserted in a fix).
    pub item_start: usize,
    pub arity: usize,
    pub params: Vec<u32>,
    pub body: Option<Ty>,
}

/// Where a `where` clause can be written for an item: the file, the offset, and whether the clause already
/// exists (then new constraints extend it with `, ord a`) or must start after the signature (` where ord a`).
#[derive(Clone, Copy)]
pub(crate) struct WhereSpot {
    pub file: usize,
    pub at: usize,
    pub extend: bool,
}

/// A lower-case type variable of an annotation, rigid inside its top-level item (SPEC 6.2): what the
/// annotation says about it, for the messages.
#[derive(Clone)]
struct RigidInfo {
    name: String,
    /// A row variable (the tail of a record type).
    row: bool,
    file: usize,
    /// The first occurrence in the annotations of the item.
    span: Range<usize>,
    /// Where the item's `where` clause goes, if the item has a signature that can carry one.
    where_at: Option<WhereSpot>,
}

/// The annotation `kachel annotate` writes for one function: the offsets and the text to insert.
pub(crate) struct AnnotationOut {
    pub file: usize,
    pub public: bool,
    pub edits: Vec<(usize, String)>,
}

/// An enum as the checker and the importing packages see it (SPEC 6.4).
#[derive(Clone)]
pub(crate) struct EnumExport {
    pub name: String,
    /// The global item id; the enum's identity in `Ty::Enum` and `Res::Variant`.
    pub global: usize,
    pub vis: Visibility,
    pub file: usize,
    pub name_span: Range<usize>,
    pub vis_span: Option<Range<usize>>,
    /// Where the `enum` keyword starts (where `pub ` is inserted in a fix).
    pub item_start: usize,
    /// The number of type parameters.
    pub arity: usize,
    /// The variants by tag (the declaration index). Shared: every use of a variant copies the export.
    pub variants: Arc<[VariantExport]>,
    /// The type variables of the enum's parameters, in declaration order (the variables of `Ty::Enum`'s arguments).
    pub params: Vec<u32>,
}

/// One variant of an enum: its tag, its payload size and its constructor. The scheme quantifies the enum's
/// type parameters; it is a function from the payload to the enum type, or the enum type for a variant
/// without payload.
#[derive(Clone)]
pub(crate) struct VariantExport {
    pub name: String,
    pub tag: usize,
    pub name_span: Range<usize>,
    pub fields: usize,
    /// The types of the payload fields, in the variables of the enum's parameters (M3-08).
    pub payload: Vec<Ty>,
    pub scheme: Scheme,
}

impl EnumExport {
    fn variant(&self, name: &str) -> Option<&VariantExport> {
        self.variants.iter().find(|v| v.name == name)
    }

    /// The constructors for the exhaustiveness check: name and payload size, by tag.
    fn sig(&self) -> Sig {
        self.variants.iter().map(|v| (v.name.clone(), v.fields)).collect()
    }
}

/// The type a name in an annotation refers to: an enum or an alias.
#[derive(Clone)]
enum TypeRef {
    Enum(EnumExport),
    Alias(AliasExport),
}

/// One top-level name of a checked package.
pub(crate) struct Named {
    pub global: usize,
    pub vis: Visibility,
    pub file: usize,
    pub name_span: Range<usize>,
    pub vis_span: Option<Range<usize>>,
    /// Where the item's keyword starts (where `pub ` is inserted in a fix).
    pub item_start: usize,
    pub scheme: Scheme,
    /// Whether the name is `json.decode` (see `IntrinsicIn::decode`).
    pub decode: bool,
    /// Whether the name is `calls.offer` (see `IntrinsicIn::offer`).
    pub offer: bool,
    /// A top-level let that the value restriction kept monomorphic: its variables are not generalised.
    /// Every importing package shares one instance of them, so one use fixes the type for all.
    pub shared: bool,
    /// Set for package state (ADR 0090): only the package that declares it writes it.
    pub reactive: Option<ReactiveKind>,
}

/// The input of the checker for one package.
pub(crate) struct PackageIn<'a> {
    pub files: &'a [SourceFile],
    pub asts: &'a [Arc<File>],
    /// Whether a file of the package has a syntax error.
    pub syntax_errors: bool,
    pub node_count: usize,
    /// Per file, its imports in source order.
    pub imports: &'a [Vec<ImportIn>],
    /// Per package index, its export, once the package is checked.
    pub exports: &'a [OnceLock<Arc<Export>>],
    /// The index in `exports` of the prelude, whose enums and variants every package sees (SPEC 8).
    pub prelude: Option<usize>,
    /// The functions with vector forms (ADR 0084, #190), each with the index in `exports` of its package.
    pub vector_forms: &'a [(usize, &'static kachel_std::VectorForms)],
    /// The global id of the package's first item.
    pub base: usize,
    pub intrinsics: &'a [(IntrinsicIn, Native)],
    /// The shader files of the analysis, and the project root they are relative to, with its display path (ADR 0079).
    pub shaders: &'a RefCell<ShaderFiles>,
    /// The pictures of the analysis, read and decoded for `Image(PATH)` (M7, ADR 0079, #175).
    pub images: &'a RefCell<ImageFiles>,
    /// The project's fonts, read when a program uses `font` (M7-13, ADR 0079).
    pub fonts: &'a RefCell<FontFiles>,
    pub shader_root: &'a Path,
    pub shader_root_display: &'a str,
    /// Whether the type texts of the queries and the annotations of `kachel annotate` are made.
    pub queries: bool,
}

/// The output of the checker for one package.
pub(crate) struct PackageOut {
    pub diags: Vec<Diagnostic>,
    /// `init_order` holds the global ids of the package's lets in initialisation order.
    pub model: Model,
    pub export: Export,
    pub annotations: Vec<Annotation>,
    /// The type of each intrinsic, in the order of the input (a function type, possibly with variables).
    pub intrinsic_tys: Vec<Ty>,
}

/// Where a unification happened: the offending expression, optionally the origin of the expected type
/// with a short description (a label, e.g. "this annotation"), and what the found side is.
#[derive(Clone)]
struct Reason {
    span: Range<usize>,
    origin: Option<(Range<usize>, &'static str)>,
    /// What the found side is, for origin records: "this argument", "this literal", ...
    desc: &'static str,
}

/// A local binding: a parameter, a `let` or a `var`.
#[derive(Debug, Clone)]
struct Local {
    name: String,
    id: NodeId,
    ty: Ty,
    /// The generalised type of a `let` whose value is a syntactic value (SPEC 6.2).
    scheme: Option<Scheme>,
    /// Only a `var` can be assigned to.
    mutable: bool,
    /// The `let` keyword of a `let` binding (for the label and fix of E0203).
    let_kw: Option<Range<usize>>,
    /// The name where the binding is declared (for labels).
    decl: Range<usize>,
    /// Bound by a pattern of a `let` (`let (a, b) = ...`): assignment says so, and offers no fix.
    destructured: bool,
}

/// A constraint on a type variable (SPEC 6.5). The set is closed. The order is the order in which the
/// constraints are printed (`where num a, ord a, eq b`). `show` is satisfied by every type, so it is
/// never recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Constraint {
    Num,
    Eq,
    Ord,
    /// Nothing asks for `hash` before `Map` (M1 ticket #11) does.
    #[allow(dead_code)]
    Hash,
    /// `serde` (M2 ticket #22, ADR 0020): the values `std/json` can encode and decode. No function, no range,
    /// and a map only with string keys.
    Serde,
    /// Internal, not nameable in `where` (M2, ADR 0019): the argument of `float(x)`, an `int`, `Length` or
    /// `Duration`. It is printed as the list of those types.
    Conv,
}

impl Constraint {
    fn text(self) -> &'static str {
        match self {
            Constraint::Num => "num",
            Constraint::Eq => "eq",
            Constraint::Ord => "ord",
            Constraint::Hash => "hash",
            Constraint::Serde => "serde",
            Constraint::Conv => "int, Length or Duration",
        }
    }
}

/// Whether a scalar type (`int`, `float`, `string`, `bool`, `()`) satisfies a constraint. Compound types are
/// checked by `Checker::constrain`, which needs their parts.
fn scalar_holds(constraint: Constraint, t: &Ty) -> bool {
    match constraint {
        // A vector is `num` (per component, ADR 0084) and `eq`, but neither `ord` nor `hash`.
        Constraint::Num => matches!(t, Ty::Int | Ty::Float | Ty::Length | Ty::Duration | Ty::Vec(_)),
        Constraint::Eq => !matches!(t, Ty::Element),
        Constraint::Ord => matches!(t, Ty::Int | Ty::Float | Ty::Length | Ty::Duration | Ty::Time | Ty::Str | Ty::Bool),
        Constraint::Hash => !matches!(t, Ty::Float | Ty::Length | Ty::Element | Ty::Vec(_)),
        Constraint::Serde => !matches!(t, Ty::Element),
        Constraint::Conv => matches!(t, Ty::Int | Ty::Length | Ty::Duration),
    }
}

/// A component of an imported package as an element (SPEC 10.1): its global id, its function type, and its props by
/// name with whether each has a default.
type ImportedComponent = (usize, Ty, Vec<(String, bool)>);

/// How a missing prop of an element is filled in (SPEC 10.1): it must be set, it has a default, or it is optional and
/// has none (it is then left out of the element).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PropFill {
    Required,
    Default,
    Optional,
}

/// What an element allows as children: nothing known (the element is unknown), children, or none (E0307).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChildRule {
    Unknown,
    Allowed,
    Refused,
}

/// A constraint a type variable carries, with the operator that asked for it (for the message).
#[derive(Debug, Clone)]
struct Need {
    constraint: Constraint,
    op: &'static str,
    op_span: Range<usize>,
    /// The span of the expression that asked for the constraint (for E0317).
    at: Range<usize>,
    /// The file of both spans, a file of the package being checked.
    file: usize,
    /// Whether the constraint was copied from a scheme at an instantiation (not written at this use).
    from_scheme: bool,
}

impl Need {
    /// The label at the operator that asked for the constraint. A constraint of an intrinsic or of another package has no
    /// position (its `op_span` is empty) and no label.
    fn required_by(&self) -> Option<Mark> {
        let msg = format!("{} required by this {}", self.constraint.text(), self.op);
        (!self.op_span.is_empty()).then(|| Mark { loc: Loc::Own(self.file), span: self.op_span.clone(), msg })
    }
}

/// A type scheme: the quantified variables with their constraints, and the type that mentions them.
/// Instantiation copies the variables (and their constraints) at each use.
#[derive(Debug, Clone)]
pub(crate) struct Scheme {
    vars: Vec<(u32, Vec<Need>)>,
    ty: Ty,
    /// The variables that the function decodes into, directly or through the functions it uses (ADR 0124): a
    /// `json.decode` of such a variable is made at the type that each use of the function gives it.
    decodes: Vec<u32>,
}

/// Why a unification failed.
enum Clash {
    /// The two types clash; the pair is the innermost pair of types that do not match.
    Mismatch(Ty, Ty),
    /// A variable would contain itself.
    Infinite(u32, Ty),
    /// A constraint of a variable is not satisfied by the concrete type (or a part of it).
    Unsatisfied(Need, Ty),
    /// A function type (or a variable bound to one) has to be compared: E0316. The type is as it was found.
    Function(Need, Ty),
    /// A closed record lacks a field the other side has: the label, and the record that lacks it.
    Missing(String, Ty),
    /// A rigid variable (of an annotation) would be bound to this type: E0318.
    Rigid(u32, Ty),
    /// A rigid variable needs this constraint, which its annotation does not declare: E0319.
    Undeclared(Need, u32),
}

/// The names of the variables of an annotation that `kachel annotate` writes: type variables are `a`, `b`, ...
/// and row variables `r`, `r2`, ..., skipping the names the item's annotations already use.
#[derive(Default)]
struct AnnNamer {
    taken: Vec<String>,
    names: Vec<(u32, String)>,
    types: usize,
    rows: usize,
    /// The variables that got a name, in order of first appearance.
    order: Vec<u32>,
    /// Every variable the rendered text mentions, rigid ones included, with its name (for `where` clauses).
    seen: Vec<(u32, String)>,
    /// Whether an alias is written by its name (the queries) or expanded (`kachel annotate`).
    keep_alias: bool,
}

impl AnnNamer {
    fn name_for(&mut self, v: u32, row: bool) -> String {
        if let Some((_, name)) = self.names.iter().find(|(x, _)| *x == v) {
            return name.clone();
        }
        let name = loop {
            let candidate = if row {
                let c = row_name(self.rows);
                self.rows += 1;
                c
            } else {
                let c = letter_name(self.types);
                self.types += 1;
                c
            };
            if !self.taken.contains(&candidate) {
                break candidate;
            }
        };
        self.names.push((v, name.clone()));
        self.order.push(v);
        name
    }

    fn name_of(&self, v: u32) -> String {
        self.names.iter().find(|(x, _)| *x == v).map(|(_, n)| n.clone()).unwrap_or_default()
    }
}

/// The names of the variables of one message: type variables are `a`, `b`, ...; row variables are
/// `r`, `r2`, ... (SPEC 6.3). Each list keeps the variables in order of first appearance.
#[derive(Default)]
struct Namer {
    types: Vec<u32>,
    rows: Vec<u32>,
    /// Every variable in order of first appearance: `(is a row variable, variable)`.
    order: Vec<(bool, u32)>,
}

/// The name of the n-th row variable in a message: r, r2, r3, ...
fn row_name(index: usize) -> String {
    if index == 0 {
        "r".to_string()
    } else {
        format!("r{}", index + 1)
    }
}

/// The depth at which the check of nested enum types stops (see `Checker::constrain`).
const MAX_CHECK_DEPTH: usize = 64;

/// The note of E0306 for the removed prop `style` (M6-141): the look is written as properties of the element.
const STYLE_REMOVED_NOTE: &str =
    "the look is written as properties (`padding`, `radius`, `paint`, ...): see `kachel doc guide styles`";

/// The type of an annotation, without checks. Records and tuples are checked by `Checker::ann`; the
/// intrinsic signatures, which have no duplicate fields, use this function directly.
pub(crate) fn ty_of(t: &TypeExpr) -> Ty {
    match &t.kind {
        TypeKind::Error => Ty::Error,
        TypeKind::Int => Ty::Int,
        TypeKind::Float => Ty::Float,
        TypeKind::Length => Ty::Length,
        TypeKind::Duration => Ty::Duration,
        TypeKind::Color => Ty::Color,
        TypeKind::Vec(n) => Ty::Vec(*n),
        TypeKind::Regex => Ty::Regex,
        TypeKind::Bytes => Ty::Bytes,
        TypeKind::Time => Ty::Time,
        TypeKind::Element => Ty::Element,
        TypeKind::Bool => Ty::Bool,
        TypeKind::String => Ty::Str,
        TypeKind::Unit => Ty::Unit,
        TypeKind::Fn(params, ret) => Ty::Fn(params.iter().map(ty_of).collect(), Box::new(ty_of(ret))),
        TypeKind::Tuple(items) => Ty::Tuple(items.iter().map(ty_of).collect()),
        TypeKind::Array(item) => Ty::Array(Box::new(ty_of(item))),
        TypeKind::Record { fields, .. } => {
            record_of(fields.iter().map(|f| (f.name.name.clone(), ty_of(&f.ty))).collect())
        }
        TypeKind::Var(_) | TypeKind::Named { .. } => unreachable!("intrinsic signatures have no enum types"),
    }
}

/// A closed record type from its fields in any order. The fields are sorted by label; a label given
/// twice keeps its first occurrence (the checker reports the repetition).
fn record_of(mut fields: Vec<(String, Ty)>) -> Ty {
    fields.sort_by(|a, b| a.0.cmp(&b.0));
    fields.dedup_by(|later, first| later.0 == first.0);
    Ty::Record(fields, None)
}

/// The description of a value in origin records ("this literal", "this function", ...).
fn value_desc(e: &Expr) -> &'static str {
    match &e.kind {
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Length(_)
        | ExprKind::Duration(_)
        | ExprKind::Color(_)
        | ExprKind::Bool(_)
        | ExprKind::Str(_) => "this literal",
        ExprKind::Lambda { .. } => "this function",
        ExprKind::Tuple(_) => "this tuple",
        ExprKind::Record(_) => "this record",
        _ => "this value",
    }
}

/// The E0339 text of a `Shader` call whose first argument is no string literal and no top-level function.
const SHADER_NOT_FUNCTION: &str =
    "the first argument of `Shader` is a string literal (a WGSL file) or the name of a top-level function";

/// The E0339 text of a `Shader` call with the wrong arguments.
const SHADER_ARITY: &str = "`Shader` takes a path or a function and an optional record: `Shader(\"file.wgsl\", {...})`";

/// The `ShaderArg` variant that passes a value of a shader parameter (ADR 0083): a `Length` as `LengthArg`, a vector by
/// its size. A type that cannot go to the GPU is never passed (`gpu_type` refuses it first).
fn shader_arg_variant(found: &Ty) -> &'static str {
    match found {
        Ty::Length => "LengthArg",
        Ty::Int => "IntArg",
        Ty::Bool => "BoolArg",
        Ty::Color => "ColorArg",
        Ty::Vec(2) => "Vec2Arg",
        Ty::Vec(3) => "Vec3Arg",
        Ty::Vec(_) => "Vec4Arg",
        _ => "FloatArg",
    }
}

/// What a shader parameter of the given type takes, for a message (ADR 0083): `float` and `Length` alike.
fn takes_text(t: &Ty) -> String {
    match t {
        Ty::Float => "a float or a Length".into(),
        Ty::Int => "an int".into(),
        Ty::Bool => "a bool".into(),
        Ty::Vec(4) => "a Vec4 or a Color".into(),
        Ty::Vec(n) => format!("a Vec{n}"),
        other => format!("a {other}"),
    }
}

fn name_span(item: &Item) -> Range<usize> {
    match item {
        Item::Fn(f) => f.name.span.clone(),
        Item::Let(l) => l.pattern.span(),
        Item::Enum(en) => en.name.span.clone(),
        Item::Alias(a) => a.name.span.clone(),
    }
}

/// A parameter that a call can carry: `string`, `int`, `float` or `bool` (ADR 0111).
fn offer_param_ok(t: &Ty) -> bool {
    matches!(t, Ty::Str | Ty::Int | Ty::Float | Ty::Bool)
}

/// A result that a call can carry without `Result`: `()` or a parameter type (ADR 0111).
fn offer_result_ok(t: &Ty) -> bool {
    matches!(t, Ty::Unit) || offer_param_ok(t)
}

/// Whether a type still has a variable (a type that is not known yet, or a variable of a scheme).
fn has_var(t: &Ty) -> bool {
    match t {
        Ty::Var(_) => true,
        Ty::Fn(params, ret) => params.iter().any(has_var) || has_var(ret),
        Ty::Tuple(items) => items.iter().any(has_var),
        Ty::Record(fields, tail) => tail.is_some() || fields.iter().any(|(_, t)| has_var(t)),
        Ty::Enum { args, .. } => args.iter().any(has_var),
        Ty::Alias { args, ty, .. } => args.iter().any(has_var) || has_var(ty),
        Ty::Array(item) => has_var(item),
        Ty::Map(k, v) => has_var(k) || has_var(v),
        Ty::Int
        | Ty::Float
        | Ty::Length
        | Ty::Duration
        | Ty::Color
        | Ty::Vec(_)
        | Ty::Regex
        | Ty::Bytes
        | Ty::Time
        | Ty::Element
        | Ty::Bool
        | Ty::Str
        | Ty::Unit
        | Ty::Range
        | Ty::Signal
        | Ty::Error => false,
    }
}

/// The type without aliases: the type an alias stands for, everywhere inside (for the IR and the model).
pub(crate) fn unalias(t: &Ty) -> Ty {
    match t {
        Ty::Alias { ty, .. } => unalias(ty),
        Ty::Fn(params, ret) => Ty::Fn(params.iter().map(unalias).collect(), Box::new(unalias(ret))),
        Ty::Tuple(items) => Ty::Tuple(items.iter().map(unalias).collect()),
        Ty::Array(item) => Ty::Array(Box::new(unalias(item))),
        Ty::Map(k, v) => Ty::Map(Box::new(unalias(k)), Box::new(unalias(v))),
        Ty::Record(fields, tail) => Ty::Record(fields.iter().map(|(l, t)| (l.clone(), unalias(t))).collect(), *tail),
        Ty::Enum { id, name, args } => {
            Ty::Enum { id: *id, name: name.clone(), args: args.iter().map(unalias).collect() }
        }
        other => other.clone(),
    }
}

/// The constraint a `where` clause names (SPEC 6.5). `show` holds for every type and is not recorded.
fn constraint_of(name: &str) -> Option<Constraint> {
    match name {
        "num" => Some(Constraint::Num),
        "eq" => Some(Constraint::Eq),
        "ord" => Some(Constraint::Ord),
        "hash" => Some(Constraint::Hash),
        "serde" => Some(Constraint::Serde),
        _ => None,
    }
}

/// Whether every parameter and the return type of a function are annotated (SPEC 6.2).
fn fully_annotated(f: &FnItem) -> bool {
    f.ret.is_some() && f.params.iter().all(|p| p.ty.is_some())
}

/// Where the `where` clause of a function goes: after its last constraint, or after the signature.
fn where_spot(file: usize, f: &FnItem) -> WhereSpot {
    match f.where_clause.last() {
        Some(w) => WhereSpot { file, at: w.span.end, extend: true },
        None => WhereSpot { file, at: f.sig_end, extend: false },
    }
}

/// The text of a compound assignment operator, for messages.
fn compound_text(op: BinOp) -> &'static str {
    match op {
        BinOp::Add => "+=",
        BinOp::Sub => "-=",
        BinOp::Mul => "*=",
        BinOp::Div => "/=",
        BinOp::Rem => "%=",
        _ => unreachable!("only arithmetic operators have a compound form"),
    }
}

/// The name of a top-level `let` (`_` for a pattern that binds nothing).
fn let_name(item: &Item) -> String {
    match item {
        Item::Let(LetItem { pattern: Pattern::Bind { name, .. }, .. }) => name.name.clone(),
        _ => "_".to_string(),
    }
}

/// The state of a top-level let in the initialisation order.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Visit {
    New,
    OnPath,
    Done,
}

fn op_text(op: BinOp) -> &'static str {
    match op {
        BinOp::Add => "+",
        BinOp::Sub => "-",
        BinOp::Mul => "*",
        BinOp::Div => "/",
        BinOp::Rem => "%",
        _ => unreachable!("only arithmetic operators need a constraint"),
    }
}

/// The text of a comparison operator, for messages.
fn cmp_text(op: BinOp) -> &'static str {
    match op {
        BinOp::Eq => "==",
        BinOp::Ne => "!=",
        BinOp::Lt => "<",
        BinOp::Le => "<=",
        BinOp::Gt => ">",
        BinOp::Ge => ">=",
        _ => unreachable!("only comparison operators need a constraint"),
    }
}

/// The name of the n-th type variable in a message: a, b, ..., z, aa, ab, ...
fn letter_name(index: usize) -> String {
    let mut i = index;
    let mut name = String::new();
    loop {
        name.insert(0, (b'a' + (i % 26) as u8) as char);
        if i < 26 {
            break;
        }
        i = i / 26 - 1;
    }
    name
}

/// Whether a function item is the entry point: `pub fn main()` with no parameters.
fn is_main(f: &FnItem) -> bool {
    f.vis == Visibility::Pub && f.name.name == "main" && f.params.is_empty()
}

/// Substitutes the variables of an exported (zonked) type by `map`. Unlike `Checker::substitute` it does
/// not look variables up in the substitution of the checking package.
fn substitute_exported(t: &Ty, map: &HashMap<u32, Ty>) -> Ty {
    match t {
        Ty::Var(v) => map.get(v).cloned().unwrap_or(Ty::Var(*v)),
        Ty::Fn(params, ret) => Ty::Fn(
            params.iter().map(|p| substitute_exported(p, map)).collect(),
            Box::new(substitute_exported(ret, map)),
        ),
        Ty::Tuple(items) => Ty::Tuple(items.iter().map(|i| substitute_exported(i, map)).collect()),
        Ty::Array(item) => Ty::Array(Box::new(substitute_exported(item, map))),
        Ty::Map(k, v) => Ty::Map(Box::new(substitute_exported(k, map)), Box::new(substitute_exported(v, map))),
        Ty::Record(fields, tail) => {
            let fields = fields.iter().map(|(l, t)| (l.clone(), substitute_exported(t, map))).collect();
            substitute_row(fields, *tail, map)
        }
        Ty::Enum { id, name, args } => {
            Ty::Enum { id: *id, name: name.clone(), args: args.iter().map(|a| substitute_exported(a, map)).collect() }
        }
        Ty::Alias { name, args, ty } => Ty::Alias {
            name: name.clone(),
            args: args.iter().map(|a| substitute_exported(a, map)).collect(),
            ty: Box::new(substitute_exported(ty, map)),
        },
        other => other.clone(),
    }
}

/// The record type with the substituted fields and its tail substituted: a row variable mapped to a
/// variable stays a tail, and one mapped to a record adds its fields.
fn substitute_row(mut fields: Vec<(String, Ty)>, tail: Option<u32>, map: &HashMap<u32, Ty>) -> Ty {
    let mut tail = tail;
    if let Some(v) = tail {
        match map.get(&v) {
            Some(Ty::Var(w)) => tail = Some(*w),
            Some(Ty::Record(more, next)) => {
                fields.extend(more.iter().cloned());
                fields.sort_by(|a, b| a.0.cmp(&b.0));
                tail = *next;
            }
            _ => {}
        }
    }
    Ty::Record(fields, tail)
}

fn vis_of(item: &Item) -> Visibility {
    match item {
        Item::Fn(f) => f.vis,
        Item::Let(l) => l.vis,
        Item::Enum(en) => en.vis,
        Item::Alias(a) => a.vis,
    }
}

/// Checks one package: all its files together. Returns the diagnostics, the model (indexed by the
/// package-wide node ids and holding global item ids) and the export for the importing packages.
pub(crate) fn check_package(input: &PackageIn) -> PackageOut {
    let mut items: Vec<&Item> = Vec::new();
    let mut item_file = Vec::new();
    for (f, ast) in input.asts.iter().enumerate() {
        for item in &ast.items {
            items.push(item);
            item_file.push(f);
        }
    }
    let n = items.len();
    let mut c = Checker {
        files: input.files,
        items: &items,
        item_file,
        cur_file: 0,
        base: input.base,
        types: vec![None; input.node_count],
        res: vec![None; input.node_count],
        subst: Vec::new(),
        levels: Vec::new(),
        origin: Vec::new(),
        origin_file: None,
        cons: Vec::new(),
        level: 0,
        diags: Vec::new(),
        ambiguous: Vec::new(),
        body_ids: Vec::new(),
        unresolved_pattern: false,
        skipped: input.asts.iter().flat_map(|ast| ast.skipped.iter().cloned()).collect(),
        motion_args: std::collections::HashSet::new(),
        paint_items: std::collections::HashSet::new(),
        effect_items: std::collections::HashSet::new(),
        top: HashMap::new(),
        local: HashMap::new(),
        imports: input.imports.to_vec(),
        exports: input.exports,
        shared: HashMap::new(),
        intrinsics: input.intrinsics,
        intrinsic_schemes: Vec::new(),
        item_tys: vec![Ty::Unit; n],
        item_schemes: vec![None; n],
        param_spans: Vec::new(),
        scopes: Vec::new(),
        frame_base: 0,
        lambda_depth: 0,
        in_let: false,
        reactive: HashMap::new(),
        component_body: None,
        states: Vec::new(),
        ret: None,
        refs: vec![Vec::new(); n],
        quantified: Vec::new(),
        int_lits: Vec::new(),
        own_enums: Vec::new(),
        prelude: input.prelude,
        vector_forms: input.vector_forms,
        filled: HashMap::new(),
        shaders: input.shaders,
        images: input.images,
        fonts: input.fonts,
        image_calls: HashSet::new(),
        pixel_calls: HashSet::new(),
        type_uses: BTreeMap::new(),
        fit_values: HashSet::new(),
        shader_root: input.shader_root,
        shader_root_display: input.shader_root_display,
        shader_calls: HashMap::new(),
        shader_items: std::collections::HashSet::new(),
        shader_rows: std::collections::HashSet::new(),
        sigs: HashMap::from([(BOOL, vec![("false".to_string(), 0), ("true".to_string(), 0)])]),
        type_env: Vec::new(),
        aliases: Vec::new(),
        alias_stack: Vec::new(),
        closed: None,
        ann_scope: Vec::new(),
        item_scope: vec![Vec::new(); n],
        rigid: HashMap::new(),
        cur_where: None,
        item_where: vec![None; n],
        fully: vec![false; n],
        pat_tys: HashMap::new(),
        calling: None,
        decode_calls: Vec::new(),
        cur_item: None,
        decode_uses: Vec::new(),
        offer_calls: Vec::new(),
        offer_names: HashSet::new(),
    };
    let schemes: Vec<Scheme> = input.intrinsics.iter().map(|(i, _)| c.intrinsic_scheme(&i.sig, &i.wheres)).collect();
    c.intrinsic_schemes = schemes;
    c.collect_items();
    c.resolve_aliases();
    c.resolve_enums();
    let (refs, shader_items) = c.item_refs();
    c.refs = refs;
    c.shader_items = shader_items;
    c.declare_annotated();
    for scc in strongly_connected(&c.refs) {
        c.check_scc(&scc);
    }
    // Test blocks come last: nothing refers to them, and they see the generalised items of the package.
    let mut test_names: Vec<(&str, usize, Range<usize>)> = Vec::new();
    for (f, ast) in input.asts.iter().enumerate() {
        // A test without a name has a syntax error.
        for test in ast.tests.iter().filter(|t| !t.name_span.is_empty()) {
            match test_names.iter().find(|(name, _, _)| *name == test.name.as_str()) {
                Some((_, first_file, first)) => c.duplicate_test(test, *first_file, first.clone(), f),
                None => test_names.push((test.name.as_str(), f, test.name_span.clone())),
            }
            c.check_test(f, test);
        }
    }
    c.settle_package_state();
    let json = c.json_schemas();
    let offers = c.offer_schemas();
    let components = c.component_schemas();
    let states = c.state_schemas();
    let state_types = c.state_types();
    // E0317 is reported only when the package has no other error (ADR 0015 point 7). Warnings do not count.
    if !input.syntax_errors && !c.diags.iter().any(|d| d.severity == Severity::Error) {
        let ambiguous = std::mem::take(&mut c.ambiguous);
        c.diags.extend(ambiguous);
    }
    let init_order: Vec<usize> = c.order_inits().into_iter().map(|i| input.base + i).collect();
    let types = c.types.iter().map(|t| t.as_ref().map_or(Ty::Unit, |t| unalias(&c.zonk(t)))).collect();
    let annotations = if input.queries { c.annotations() } else { Vec::new() };
    let intrinsic_tys = c.intrinsic_schemes.iter().map(|s| c.zonk(&s.ty)).collect();
    let export = c.export();
    let texts = if input.queries { c.texts(input.asts, &export.enums) } else { Texts::default() };
    let filled = std::mem::take(&mut c.filled);
    let mut shader_calls = std::mem::take(&mut c.shader_calls);
    for call in shader_calls.values_mut() {
        for (_, ty) in call.params.iter_mut() {
            *ty = unalias(&c.zonk(ty));
        }
        if let Some(callee) = call.callee.as_mut() {
            *callee = unalias(&c.zonk(callee));
        }
    }
    let image_calls = std::mem::take(&mut c.image_calls);
    let pixel_calls = std::mem::take(&mut c.pixel_calls);
    let model = Model {
        types,
        res: c.res.clone(),
        init_order,
        texts,
        json,
        offers,
        components,
        states,
        state_types,
        filled,
        shader_calls,
        image_calls,
        pixel_calls,
        type_uses: std::mem::take(&mut c.type_uses),
    };
    PackageOut {
        diags: c.diags,
        model,
        export,
        annotations: annotations
            .into_iter()
            .map(|a| Annotation { file: a.file, public: a.public, edits: a.edits })
            .collect(),
        intrinsic_tys,
    }
}

/// Tarjan's algorithm. The components come out with every component before the ones that use it,
/// so a component can be inferred once the components it refers to are. Each component is sorted.
fn strongly_connected(graph: &[Vec<usize>]) -> Vec<Vec<usize>> {
    const UNVISITED: usize = usize::MAX;
    struct Tarjan<'g> {
        graph: &'g [Vec<usize>],
        index: Vec<usize>,
        low: Vec<usize>,
        on_stack: Vec<bool>,
        stack: Vec<usize>,
        next: usize,
        out: Vec<Vec<usize>>,
    }
    fn visit(v: usize, t: &mut Tarjan) {
        t.index[v] = t.next;
        t.low[v] = t.next;
        t.next += 1;
        t.stack.push(v);
        t.on_stack[v] = true;
        let graph = t.graph;
        for &w in &graph[v] {
            if t.index[w] == UNVISITED {
                visit(w, t);
                t.low[v] = t.low[v].min(t.low[w]);
            } else if t.on_stack[w] {
                t.low[v] = t.low[v].min(t.index[w]);
            }
        }
        if t.low[v] == t.index[v] {
            let mut component = Vec::new();
            loop {
                let w = t.stack.pop().expect("v is on the stack");
                t.on_stack[w] = false;
                component.push(w);
                if w == v {
                    break;
                }
            }
            component.sort_unstable();
            t.out.push(component);
        }
    }
    let n = graph.len();
    let mut t = Tarjan {
        graph,
        index: vec![UNVISITED; n],
        low: vec![0; n],
        on_stack: vec![false; n],
        stack: Vec::new(),
        next: 0,
        out: Vec::new(),
    };
    for v in 0..n {
        if t.index[v] == UNVISITED {
            visit(v, &mut t);
        }
    }
    t.out
}

/// Finds the top-level items a body refers to, skipping names that a local binding shadows.
struct RefFinder<'a> {
    top: &'a HashMap<String, Top>,
    local: &'a HashMap<(usize, String), usize>,
    /// The file of the item whose body is searched: it sees its own `local` items.
    file: usize,
    scopes: Vec<Vec<String>>,
    found: Vec<usize>,
    /// The top-level items named as the function of a `Shader(NAME, ...)` call (ADR 0083, M8-07).
    shader: Vec<usize>,
}

impl RefFinder<'_> {
    fn is_local(&self, name: &str) -> bool {
        self.scopes.iter().any(|s| s.iter().any(|n| n == name))
    }

    /// The top-level item a name refers to in this file: its own local item, else a top-level one.
    fn item_of(&self, name: &str) -> Option<usize> {
        match self.local.get(&(self.file, name.to_string())) {
            Some(&i) => Some(i),
            None => match self.top.get(name) {
                Some(Top::Item(i)) => Some(*i),
                _ => None,
            },
        }
    }

    fn name(&mut self, name: &str) {
        if !self.is_local(name) {
            if let Some(i) = self.item_of(name) {
                self.found.push(i);
            }
        }
    }

    fn bind(&mut self, name: &str) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.push(name.to_string());
        }
    }

    /// Declares every name a pattern binds.
    fn bind_pattern(&mut self, p: &Pattern) {
        match p {
            Pattern::Error { .. } | Pattern::Wild { .. } => {}
            Pattern::Bind { name, .. } => self.bind(&name.name),
            Pattern::Tuple { items, .. } => {
                for item in items {
                    self.bind_pattern(item);
                }
            }
            Pattern::Record { fields, .. } => {
                for f in fields {
                    self.bind_pattern(&f.pattern);
                }
            }
            Pattern::Variant { args, .. } => {
                for a in args {
                    self.bind_pattern(a);
                }
            }
            Pattern::Lit { .. } => {}
        }
    }

    fn block(&mut self, b: &Block) {
        self.scopes.push(Vec::new());
        for s in &b.stmts {
            self.stmt(s);
        }
        self.scopes.pop();
    }

    fn stmt(&mut self, s: &Stmt) {
        match s {
            Stmt::Let { pattern, value, .. } => {
                self.expr(value);
                self.bind_pattern(pattern);
            }
            Stmt::Var { name, value, .. } | Stmt::Reactive { name, value, .. } => {
                self.expr(value);
                self.bind(&name.name);
            }
            Stmt::Assign { target, value, .. } => {
                self.expr(target);
                self.expr(value);
            }
            Stmt::Return { value, .. } => {
                if let Some(v) = value {
                    self.expr(v);
                }
            }
            Stmt::Break { .. } | Stmt::Continue { .. } => {}
            Stmt::Expr(e) => self.expr(e),
        }
    }

    fn expr(&mut self, e: &Expr) {
        match &e.kind {
            ExprKind::Error(parts) => {
                for part in parts {
                    self.expr(part);
                }
            }
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Length(_)
            | ExprKind::Duration(_)
            | ExprKind::Color(_)
            | ExprKind::Bool(_)
            | ExprKind::Unit => {}
            ExprKind::Str(parts) => {
                for part in parts {
                    if let StrPart::Expr(x) = part {
                        self.expr(x);
                    }
                }
            }
            ExprKind::Name(n) => self.name(n),
            // The base of a field access may name an item; an import name is never an item of the package.
            ExprKind::Member { base, .. } => self.expr(base),
            ExprKind::Tuple(items) => {
                for item in items {
                    self.expr(item);
                }
            }
            ExprKind::Record(fields) => {
                for f in fields {
                    self.expr(&f.value);
                }
            }
            ExprKind::RecordUpdate { base, fields } => {
                self.expr(base);
                for f in fields {
                    self.expr(&f.value);
                }
            }
            ExprKind::Call { callee, args } => {
                // `Shader(NAME, ...)` with a name of a top-level function: that function is a shader (ADR 0083).
                if let (ExprKind::Name(callee_name), Some(first)) = (&callee.kind, args.first()) {
                    if let ExprKind::Name(function) = &first.kind {
                        if callee_name == "Shader" && !self.is_local(callee_name) && !self.is_local(function) {
                            if let Some(i) = self.item_of(function) {
                                self.shader.push(i);
                            }
                        }
                    }
                }
                self.expr(callee);
                for a in args {
                    self.expr(a);
                }
            }
            ExprKind::Unary { operand, .. } => self.expr(operand),
            ExprKind::Binary { lhs, rhs, .. } | ExprKind::Motion { value: lhs, motion: rhs } => {
                self.expr(lhs);
                self.expr(rhs);
            }
            ExprKind::If { cond, then, els, .. } => {
                self.expr(cond);
                self.block(then);
                if let Some(x) = els {
                    self.expr(x);
                }
            }
            ExprKind::While { cond, body } => {
                self.expr(cond);
                self.block(body);
            }
            ExprKind::Block(b) => self.block(b),
            ExprKind::Try { operand, .. } => self.expr(operand),
            ExprKind::Array(items) => {
                for item in items {
                    self.expr(item);
                }
            }
            ExprKind::Index { base, index } => {
                self.expr(base);
                self.expr(index);
            }
            ExprKind::For { pattern, iter, body } => {
                self.expr(iter);
                self.scopes.push(Vec::new());
                self.bind_pattern(pattern);
                self.block(body);
                self.scopes.pop();
            }
            ExprKind::Lambda { params, body, .. } => {
                self.scopes.push(params.iter().map(|p| p.name.name.clone()).collect());
                self.block(body);
                self.scopes.pop();
            }
            ExprKind::Match { scrutinee, arms } => {
                self.expr(scrutinee);
                for arm in arms {
                    self.scopes.push(Vec::new());
                    self.bind_pattern(&arm.pattern);
                    if let Some(g) = &arm.guard {
                        self.expr(g);
                    }
                    self.expr(&arm.body);
                    self.scopes.pop();
                }
            }
            ExprKind::Element { qual, name, entries } => {
                if qual.is_none() {
                    self.name(&name.name);
                }
                for entry in entries {
                    self.entry(entry);
                }
            }
        }
    }

    /// An element entry: its expressions, and for control flow the patterns (which bind for the entries they scope).
    fn entry(&mut self, entry: &ElementEntry) {
        match entry {
            ElementEntry::Prop(field) => self.expr(&field.value),
            ElementEntry::Bare(expr) | ElementEntry::Child(expr) => self.expr(expr),
            ElementEntry::If { branches, otherwise } => {
                for (cond, body) in branches {
                    self.expr(cond);
                    for e in body {
                        self.entry(e);
                    }
                }
                for e in otherwise.iter().flatten() {
                    self.entry(e);
                }
            }
            ElementEntry::For { pattern, iter, key, body } => {
                self.expr(iter);
                self.scopes.push(Vec::new());
                self.bind_pattern(pattern);
                self.expr(key);
                for e in body {
                    self.entry(e);
                }
                self.scopes.pop();
            }
            ElementEntry::Match { scrutinee, arms } => {
                self.expr(scrutinee);
                for arm in arms {
                    self.scopes.push(Vec::new());
                    self.bind_pattern(&arm.pattern);
                    if let Some(g) = &arm.guard {
                        self.expr(g);
                    }
                    self.entry(&arm.body);
                    self.scopes.pop();
                }
            }
        }
    }
}

struct Checker<'a> {
    files: &'a [SourceFile],
    /// The top-level items of all files of the package, in file order.
    items: &'a [&'a Item],
    /// The file (index into `files`) of each item.
    item_file: Vec<usize>,
    /// The file being checked. Diagnostics report in it unless a label or fix says otherwise.
    cur_file: usize,
    /// The global id of the first item of the package (items first, then intrinsics).
    base: usize,
    /// Type of each expression or block, by node id (before zonking).
    types: Vec<Option<Ty>>,
    res: Vec<Option<Res>>,
    /// Union-find style substitution: `subst[v]` is the binding of variable `v`.
    subst: Vec<Option<Ty>>,
    /// The level of each variable: the let-nesting depth it was created at (SPEC 6.2). Only
    /// variables above the level of a `let` are generalised by it.
    levels: Vec<u32>,
    /// Where each bound variable got its binding: the span and a short text, for origin chains.
    origin: Vec<Option<Mark>>,
    /// The file of `Reason::origin`, while an argument is unified with a parameter that another file declares.
    origin_file: Option<usize>,
    /// The constraints of each variable. Only roots (unbound variables) carry them.
    cons: Vec<Vec<Need>>,
    /// The current level.
    level: u32,
    diags: Vec<Diagnostic>,
    /// The E0317 diagnostics found so far. They are reported only if the package has no error (ADR 0015).
    ambiguous: Vec<Diagnostic>,
    /// The `id` literals of the built-in elements of the component body being checked, with their spans (W0015, #121).
    body_ids: Vec<(String, Range<usize>)>,
    /// Set when a variant pattern did not resolve, until the match that owns it reads it.
    unresolved_pattern: bool,
    /// The names in the text that the parser skipped after a syntax error (`File::skipped`).
    skipped: BTreeSet<String>,
    /// The `~` nodes that stand on a gliding argument of a paint (M6-07c, ADR 0077), by node id: the one place a `~` is
    /// allowed inside a call. Filled when the call of a paint item is typed (`mark_paint_call_args`).
    motion_args: std::collections::HashSet<u32>,
    /// The calls that are items of the list of a `paint` prop (M6-07c), by node id, marked before the list is typed.
    paint_items: std::collections::HashSet<u32>,
    /// The call nodes that are the value of an element's `effect` prop (#174).
    effect_items: std::collections::HashSet<u32>,
    /// Top-level names of the package: the non-local items and the intrinsics, and the first `local` item of each
    /// name. The `local` items of each file are in `local`.
    top: HashMap<String, Top>,
    /// The `local` items by file and name (ADR 0012 rule 4): each file sees its own.
    local: HashMap<(usize, String), usize>,
    /// The imports of each file, in source order.
    imports: Vec<Vec<ImportIn>>,
    /// The exports of the packages checked before this one.
    exports: &'a [OnceLock<Arc<Export>>],
    /// The instance of each shared (monomorphic) import, by global id.
    shared: HashMap<usize, Ty>,
    intrinsics: &'a [(IntrinsicIn, Native)],
    /// The scheme of each intrinsic, in the order of `intrinsics`.
    intrinsic_schemes: Vec<Scheme>,
    /// Per item: the monomorphic type while its component is inferred (a function type, or the type
    /// of a top-level `let`).
    item_tys: Vec<Ty>,
    /// Per item: the scheme once the item's component is generalised.
    item_schemes: Vec<Option<Scheme>>,
    /// Per item: the spans and labels of the parameters of a function (empty for lets): the annotation of
    /// an annotated parameter, else its name.
    param_spans: Vec<Vec<(Range<usize>, &'static str)>>,
    /// Local scopes, innermost last.
    scopes: Vec<Vec<Local>>,
    /// The index of the first scope of the current function or lambda. Locals in earlier scopes are captures.
    frame_base: usize,
    /// How many lambdas are open around the expression being checked. At 0 it runs with the item itself.
    lambda_depth: usize,
    /// Whether the value of a top-level `let` is checked. It is computed once, so it must not read package state (E0348).
    in_let: bool,
    /// The binding of each `state` and `derived` declaration (SPEC 10.2), by its node id.
    reactive: HashMap<NodeId, ReactiveKind>,
    /// The body block of the component being checked: only its direct statements may declare `state` or `derived`.
    component_body: Option<NodeId>,
    /// Each `state` declaration: its binding, its type and its name's span (for the JSON schema of `--state`).
    states: Vec<(NodeId, Ty, Range<usize>)>,
    /// The return type of the function being checked, with the span of its annotation if any.
    ret: Option<(Ty, Option<Range<usize>>)>,
    /// Per top-level item: the top-level items it refers to (by its body or value).
    refs: Vec<Vec<usize>>,
    /// The variables that `generalize` quantified (in any scheme of the package). An unresolved variable
    /// that is not quantified is ambiguous when it is found in `main` (E0317).
    quantified: Vec<u32>,
    /// The spans of all integer literals, so that a mismatch can offer `1.0` as a fix.
    int_lits: Vec<(usize, Range<usize>)>,
    /// The enums declared by this package, in declaration order.
    own_enums: Vec<EnumExport>,
    /// The index in `exports` of the prelude.
    prelude: Option<usize>,
    /// The functions with vector forms and the index in `exports` of their package (ADR 0084, #190).
    vector_forms: &'a [(usize, &'static kachel_std::VectorForms)],
    /// Per options record literal (its node id): the defaults it leaves out (M6, ADR 0076).
    filled: HashMap<NodeId, Vec<(String, elements::OptionDefault)>>,
    /// The shader files of the analysis, the project root they are relative to and its display path (ADR 0079).
    shaders: &'a RefCell<ShaderFiles>,
    /// The pictures of the analysis (M7, ADR 0079, #175).
    images: &'a RefCell<ImageFiles>,
    /// The project's fonts (M7-13, ADR 0079): read at the first `font` prop.
    fonts: &'a RefCell<FontFiles>,
    shader_root: &'a Path,
    shader_root_display: &'a str,
    /// Per `Shader(...)` call that is valid (its node id): the file, and the parameters in the file's order.
    shader_calls: HashMap<NodeId, ShaderCall>,
    /// The top-level functions of the package that are the first argument of a `Shader` call (ADR 0083, M8-07):
    /// their first parameter gets the known input record.
    shader_items: std::collections::HashSet<usize>,
    /// The row variables of the input records of shader functions: a field read on one of them gets the
    /// known type of an input field.
    shader_rows: std::collections::HashSet<u32>,
    /// The `Image(...)` calls (their node ids), and the expressions that are the value of a `fit` option (M7, ADR
    /// 0079, #175): a bare variant name in them is a variant of `Fit` first.
    image_calls: HashSet<NodeId>,
    /// The `Image` calls whose first argument is `Bytes` (M13, ADR 0106), a picture of pixels.
    pixel_calls: HashSet<NodeId>,
    /// The names of enums and aliases in written types (`Model::type_uses`).
    type_uses: BTreeMap<(usize, usize), TypeUse>,
    fit_values: HashSet<NodeId>,
    /// The constructors of every enum a pattern has named, by global id (for exhaustiveness).
    sigs: HashMap<usize, Sig>,
    /// The type parameters in scope while the payload of an enum is annotated: name and type variable.
    type_env: Vec<(String, Ty)>,
    /// The type aliases of the package (own aliases first, then none of the imported ones).
    aliases: Vec<AliasExport>,
    /// The aliases being resolved, innermost last (a cycle is E0216).
    alias_stack: Vec<usize>,
    /// Set while an alias body or an enum payload is resolved: a lower-case name must be a parameter (the
    /// text names what declares it).
    closed: Option<&'static str>,
    /// The type variables of the top-level item being checked (its annotations): name and variable.
    ann_scope: Vec<(String, u32)>,
    /// Per item: its annotation scope, kept until the item is checked.
    item_scope: Vec<Vec<(String, u32)>>,
    /// The rigid variables of annotations, by variable.
    rigid: HashMap<u32, RigidInfo>,
    /// Where the `where` clause of the item being checked goes.
    cur_where: Option<WhereSpot>,
    /// Per item: where its `where` clause goes.
    item_where: Vec<Option<WhereSpot>>,
    /// Per item: whether every parameter and the return type are annotated (SPEC 6.2): such a function has
    /// its declared scheme before inference and is not inferred.
    fully: Vec<bool>,
    /// The type of every pattern that is not a binding, by (file, start, end) of its span (for the queries).
    pat_tys: HashMap<(usize, usize, usize), Ty>,
    /// The call being checked and its callee (a name): the only place where `json.decode` may appear (E0324).
    calling: Option<(NodeId, NodeId)>,
    /// The calls of `json.decode` in this package: the call's node, its file, the top-level item it is in and its
    /// span. Checked after inference (E0323, ADR 0124).
    decode_calls: Vec<(NodeId, usize, Option<usize>, Range<usize>)>,
    /// The top-level item whose body is being checked (`None` for a test block): the item a decode or a use is in.
    cur_item: Option<usize>,
    /// The uses of a top-level item in this package, and of an item of another package, whose scheme has variables that
    /// are decoded into (ADR 0124). Checked after inference, with the instances of the uses.
    decode_uses: Vec<DecodeUse>,
    /// The calls of `calls.offer` in this package: the call's node, its file, the node of its function argument and
    /// that argument's span. Checked after inference (E0349).
    offer_calls: Vec<(NodeId, usize, NodeId, Range<usize>)>,
    /// The names that are `calls.offer`, by node: a callee of this set is the offer (of this package or of another).
    offer_names: HashSet<NodeId>,
}

impl<'a> Checker<'a> {
    // ----- items --------------------------------------------------------------------------------

    fn collect_items(&mut self) {
        let items = self.items;
        for (i, item) in items.iter().enumerate() {
            self.cur_file = self.item_file[i];
            match item {
                Item::Fn(f) => {
                    self.param_spans.push(
                        f.params
                            .iter()
                            .map(|p| match &p.ty {
                                Some(t) => (t.span.clone(), "this annotation"),
                                None => (p.name.span.clone(), "this parameter"),
                            })
                            .collect(),
                    );
                    self.declare(i, &f.name);
                }
                Item::Alias(a) => {
                    self.param_spans.push(Vec::new());
                    self.declare_alias(i, a);
                }
                Item::Let(l) => {
                    self.param_spans.push(Vec::new());
                    match &l.pattern {
                        Pattern::Bind { name, .. } => self.declare(i, name),
                        Pattern::Error { .. } | Pattern::Wild { .. } => {}
                        // The parser rejects every other top-level `let` pattern (E0101).
                        Pattern::Tuple { .. }
                        | Pattern::Record { .. }
                        | Pattern::Lit { .. }
                        | Pattern::Variant { .. } => {
                            unreachable!("the parser rejects a destructuring top-level let")
                        }
                    }
                }
                Item::Enum(en) => {
                    self.param_spans.push(Vec::new());
                    self.declare_enum(i, en);
                }
            }
        }
        for (k, (intrinsic, _)) in self.intrinsics.iter().enumerate() {
            self.top.entry(intrinsic.name.clone()).or_insert(Top::Intrinsic(k));
        }
        for file in 0..self.imports.len() {
            self.cur_file = file;
            self.check_imports(file);
        }
    }

    /// Whether the item `j` can be used in file `file`: `local` items only in their own file.
    fn visible(&self, j: usize, file: usize) -> bool {
        vis_of(self.items[j]) != Visibility::Local || self.item_file[j] == file
    }

    /// E0212 for an import name used twice in one file, E0202 for an import name that is also a
    /// visible item of the package.
    fn check_imports(&mut self, file: usize) {
        let imports = self.imports[file].clone();
        for (k, imp) in imports.iter().enumerate() {
            if imports[..k].iter().any(|first| first.name == imp.name) {
                let first = imports[..k].iter().find(|first| first.name == imp.name).expect("found above");
                self.push_marks(
                    "E0212",
                    format!("`{}` is already imported in this file", imp.name),
                    imp.span.clone(),
                    vec![Mark { loc: Loc::Own(file), span: first.span.clone(), msg: "first imported here".into() }],
                    vec![],
                    vec![],
                );
                continue;
            }
            match self.top_in(file, &imp.name) {
                Some(Top::Item(j)) if self.visible(j, file) => {
                    let label = Mark {
                        loc: Loc::Own(self.item_file[j]),
                        span: name_span(self.items[j]),
                        msg: format!("`{}` is defined here", imp.name),
                    };
                    self.push_marks(
                        "E0202",
                        format!("`{}` is already defined", imp.name),
                        imp.span.clone(),
                        vec![label],
                        vec![],
                        vec![],
                    );
                }
                Some(Top::Intrinsic(_)) => self.push_marks(
                    "E0202",
                    format!("`{}` is already defined", imp.name),
                    imp.span.clone(),
                    vec![],
                    vec![],
                    vec![],
                ),
                _ => {}
            }
        }
    }

    fn declare(&mut self, index: usize, name: &Ident) {
        let file = self.item_file[index];
        let local = vis_of(self.items[index]) == Visibility::Local;
        // A `local` item conflicts with the items of its own file and with the non-local items of the package;
        // a non-local item conflicts with every item of the name (ADR 0012 rule 4).
        let first = if local {
            match self.local.get(&(file, name.name.clone())) {
                Some(&j) => Some(Top::Item(j)),
                None => match self.top.get(&name.name).copied() {
                    Some(Top::Item(j)) if vis_of(self.items[j]) == Visibility::Local => None,
                    other => other,
                },
            }
        } else {
            self.top.get(&name.name).copied()
        };
        match first {
            Some(first) => {
                let label = match first {
                    Top::Item(first) => vec![Mark {
                        loc: Loc::Own(self.item_file[first]),
                        span: name_span(self.items[first]),
                        msg: "first defined here".into(),
                    }],
                    Top::Intrinsic(_) => vec![],
                };
                self.push_marks(
                    "E0202",
                    format!("`{}` is already defined", name.name),
                    name.span.clone(),
                    label,
                    vec![],
                    vec![],
                );
            }
            None => {
                if local {
                    self.local.insert((file, name.name.clone()), index);
                }
                self.top.entry(name.name.clone()).or_insert(Top::Item(index));
            }
        }
    }

    /// The top-level name `name` as seen from `file`: the file's own `local` item, else the package's name.
    fn top_in(&self, file: usize, name: &str) -> Option<Top> {
        match self.local.get(&(file, name.to_string())) {
            Some(&j) => Some(Top::Item(j)),
            None => self.top.get(name).copied(),
        }
    }

    // ----- enums (SPEC 6.4) ---------------------------------------------------------------------

    /// Declares an enum: its name and arity. Its variants are resolved by `resolve_enums`, once every enum of the
    /// package is known, because payloads may name any of them.
    fn declare_enum(&mut self, index: usize, en: &EnumItem) {
        if let Some(first) = self.own_enums.iter().find(|e| e.name == en.name.name).map(|e| e.name_span.clone()) {
            self.push_marks(
                "E0202",
                format!("`{}` is already defined", en.name.name),
                en.name.span.clone(),
                vec![Mark { loc: Loc::Own(self.cur_file), span: first, msg: "first defined here".into() }],
                vec![],
                vec![],
            );
        }
        self.own_enums.push(EnumExport {
            name: en.name.name.clone(),
            global: self.base + index,
            vis: en.vis,
            file: self.cur_file,
            name_span: en.name.span.clone(),
            vis_span: en.vis_span.clone(),
            item_start: en.span.start,
            arity: en.params.len(),
            variants: Arc::from([]),
            params: Vec::new(),
        });
    }

    /// Declares a type alias: its name, arity and where it is. Its body is resolved by `resolve_aliases`.
    /// Two aliases of one name are E0202 (an alias and an enum of one name are checked there too).
    fn declare_alias(&mut self, index: usize, a: &AliasItem) {
        if let Some(first) = self.aliases.iter().find(|x| x.name == a.name.name).map(|x| x.name_span.clone()) {
            self.push_marks(
                "E0202",
                format!("`{}` is already defined", a.name.name),
                a.name.span.clone(),
                vec![Mark { loc: Loc::Own(self.cur_file), span: first, msg: "first defined here".into() }],
                vec![],
                vec![],
            );
            return;
        }
        self.aliases.push(AliasExport {
            name: a.name.name.clone(),
            item: index,
            global: self.base + index,
            vis: a.vis,
            file: self.cur_file,
            name_span: a.name.span.clone(),
            vis_span: a.vis_span.clone(),
            item_start: a.span.start,
            arity: a.params.len(),
            params: Vec::new(),
            body: None,
        });
    }

    /// Resolves the body of every alias of the package (SPEC 6.2). Runs after the enums are declared, before their
    /// payloads, so that a payload can name an alias. An alias with the name of an enum is E0202.
    fn resolve_aliases(&mut self) {
        for k in 0..self.aliases.len() {
            let name = self.aliases[k].name.clone();
            if let Some(en) = self.own_enums.iter().find(|e| e.name == name).map(|e| e.name_span.clone()) {
                let span = self.aliases[k].name_span.clone();
                let file = self.aliases[k].file;
                self.push_marks(
                    "E0202",
                    format!("`{name}` is already defined"),
                    span,
                    vec![Mark { loc: Loc::Own(file), span: en, msg: "first defined here".into() }],
                    vec![],
                    vec![],
                );
                continue;
            }
            self.resolve_alias(k);
        }
    }

    /// The body of own alias `k`, resolved on first use. `None` if the alias is being resolved (a cycle; the
    /// caller reports it).
    fn resolve_alias(&mut self, k: usize) -> Option<Ty> {
        if let Some(body) = &self.aliases[k].body {
            return Some(body.clone());
        }
        if self.alias_stack.contains(&k) {
            return None;
        }
        let items = self.items;
        let index = self.aliases[k].item;
        let Item::Alias(a) = items[index] else { unreachable!("an alias is an alias item") };
        let saved_file = std::mem::replace(&mut self.cur_file, self.item_file[index]);
        self.alias_stack.push(k);
        let params: Vec<u32> = a
            .params
            .iter()
            .map(|_| match self.fresh() {
                Ty::Var(v) => v,
                _ => unreachable!("fresh makes a variable"),
            })
            .collect();
        let saved_env = std::mem::replace(
            &mut self.type_env,
            a.params.iter().zip(&params).map(|(p, v)| (p.name.clone(), Ty::Var(*v))).collect(),
        );
        let saved_closed = self.closed.replace("the alias");
        let body = self.ann(&a.body);
        self.closed = saved_closed;
        self.type_env = saved_env;
        self.alias_stack.pop();
        self.cur_file = saved_file;
        self.aliases[k].params = params;
        self.aliases[k].body = Some(body.clone());
        Some(body)
    }

    /// E0216 for an alias that refers to itself, directly or through other aliases. Each alias of the cycle is
    /// labelled with the alias it refers to next.
    fn report_alias_cycle(&mut self, k: usize, span: Range<usize>) {
        let start = self.alias_stack.iter().position(|&x| x == k).unwrap_or(0);
        let cycle: Vec<usize> = self.alias_stack[start..].to_vec();
        let marks = cycle
            .iter()
            .enumerate()
            .map(|(pos, &m)| {
                let next = cycle[(pos + 1) % cycle.len()];
                Mark {
                    loc: Loc::Own(self.aliases[m].file),
                    span: self.aliases[m].name_span.clone(),
                    msg: format!("`{}` refers to `{}`", self.aliases[m].name, self.aliases[next].name),
                }
            })
            .collect();
        let name = self.aliases[k].name.clone();
        self.push_marks(
            "E0216",
            format!("recursive type alias `{name}`"),
            span,
            marks,
            vec!["use an enum for recursive data".into()],
            vec![],
        );
    }

    /// Resolves the variants of every enum of the package: the payload types, with the enum's parameters in
    /// scope, and the constructor of each variant. A variant name twice in one enum, or a name that another item
    /// of the package has, is E0202.
    fn resolve_enums(&mut self) {
        let items = self.items;
        for k in 0..self.own_enums.len() {
            let index = self.own_enums[k].global - self.base;
            let Item::Enum(en) = items[index] else { unreachable!("an own enum is an enum item") };
            self.cur_file = self.item_file[index];
            let params: Vec<u32> = en
                .params
                .iter()
                .map(|_| match self.fresh() {
                    Ty::Var(v) => v,
                    _ => unreachable!("fresh makes a variable"),
                })
                .collect();
            self.type_env = en.params.iter().zip(&params).map(|(p, v)| (p.name.clone(), Ty::Var(*v))).collect();
            self.closed = Some("its enum");
            let global = self.own_enums[k].global;
            let enum_ty =
                Ty::Enum { id: global, name: en.name.name.clone(), args: params.iter().map(|v| Ty::Var(*v)).collect() };
            let mut variants: Vec<VariantExport> = Vec::new();
            for (tag, v) in en.variants.iter().enumerate() {
                let name = v.name.name.clone();
                if let Some(first) = variants.iter().find(|x| x.name == name).map(|x| x.name_span.clone()) {
                    self.push_marks(
                        "E0202",
                        format!("variant `{name}` is already defined"),
                        v.name.span.clone(),
                        vec![Mark { loc: Loc::Own(self.cur_file), span: first, msg: "first defined here".into() }],
                        vec![],
                        vec![],
                    );
                } else if let Some(top) = self.top_in(self.cur_file, &name) {
                    let labels = match top {
                        Top::Item(j) => vec![Mark {
                            loc: Loc::Own(self.item_file[j]),
                            span: name_span(items[j]),
                            msg: format!("`{name}` is defined here"),
                        }],
                        Top::Intrinsic(_) => vec![],
                    };
                    self.push_marks(
                        "E0202",
                        format!("`{name}` is already defined"),
                        v.name.span.clone(),
                        labels,
                        vec![],
                        vec![],
                    );
                }
                let fields: Vec<Ty> = v.fields.iter().map(|f| self.ann(&f.ty)).collect();
                let ty =
                    if fields.is_empty() { enum_ty.clone() } else { Ty::Fn(fields.clone(), Box::new(enum_ty.clone())) };
                variants.push(VariantExport {
                    name,
                    tag,
                    name_span: v.name.span.clone(),
                    fields: fields.len(),
                    payload: fields.clone(),
                    scheme: Scheme { vars: params.iter().map(|v| (*v, Vec::new())).collect(), ty, decodes: Vec::new() },
                });
            }
            self.type_env.clear();
            self.closed = None;
            self.own_enums[k].variants = variants.into();
            self.own_enums[k].params = params.clone();
            let sig = self.own_enums[k].sig();
            self.sigs.insert(global, sig);
        }
    }

    fn prelude_export(&self) -> Option<&Export> {
        self.prelude.and_then(|p| self.exports[p].get().map(|x| &**x))
    }

    /// The enum a name refers to in a type or a qualified variant: a package enum, else a prelude enum.
    fn enum_named(&self, name: &str) -> Option<EnumExport> {
        self.own_enums
            .iter()
            .find(|e| e.name == name)
            .cloned()
            .or_else(|| self.prelude_export()?.enums.iter().find(|e| e.name == name).cloned())
    }

    /// The variants a bare name can refer to: those of the package's enums, or, if the package has none of that
    /// name, those of the prelude (package items shadow prelude variants, SPEC 6.4).
    fn variant_candidates(&self, name: &str) -> Vec<(EnumExport, usize)> {
        let found = |e: &EnumExport| e.variant(name).map(|v| (e.clone(), v.tag));
        let own: Vec<_> = self.own_enums.iter().filter_map(found).collect();
        if !own.is_empty() {
            return own;
        }
        // `Fit` is found by `fit_variant` only, so that `Stretch` elsewhere stays `Align`'s (M7, ADR 0079, #175).
        self.prelude_export()
            .map(|p| p.enums.iter().filter(|e| e.name != "Fit").filter_map(found).collect())
            .unwrap_or_default()
    }

    /// The variant of the prelude's `Fit` that a bare name is, when the name is the value of a `fit` option and no
    /// package enum has a variant of that name (M7, ADR 0079, #175).
    fn fit_variant(&mut self, id: NodeId, name: &Ident) -> Option<(EnumExport, usize)> {
        if !self.fit_values.contains(&id) || self.own_enums.iter().any(|e| e.variant(&name.name).is_some()) {
            return None;
        }
        let en = self.prelude_export()?.enums.iter().find(|e| e.name == "Fit")?.clone();
        let tag = en.variant(&name.name)?.tag;
        self.sigs.entry(en.global).or_insert_with(|| en.sig());
        Some((en, tag))
    }

    /// Resolves a variant: `Name`, `Enum.Name` or `pkg.Name` (SPEC 4). `Ok(None)` if a bare name is no
    /// variant at all, `Err(())` after a diagnostic. The constructor's signature is recorded for exhaustiveness.
    fn resolve_variant(&mut self, qual: Option<&Ident>, name: &Ident) -> Result<Option<(EnumExport, usize)>, ()> {
        let found = match qual {
            None => {
                let mut cands = self.variant_candidates(&name.name);
                match cands.len() {
                    0 => return Ok(None),
                    1 => cands.remove(0),
                    _ => {
                        self.ambiguous_variant(name, &cands, None);
                        return Err(());
                    }
                }
            }
            Some(q) => match self.enum_named(&q.name) {
                Some(en) => match en.variant(&name.name).map(|v| v.tag) {
                    Some(tag) => (en, tag),
                    None => {
                        self.error(
                            "E0214",
                            format!("enum `{}` has no variant `{}`", en.name, name.name),
                            name.span.clone(),
                            vec![(name.span.clone(), "not a variant of this enum".into())],
                        );
                        return Err(());
                    }
                },
                None => return self.package_variant(q, name),
            },
        };
        self.sigs.entry(found.0.global).or_insert_with(|| found.0.sig());
        Ok(Some(found))
    }

    /// `pkg.Name` for a variant of an imported package: a pub enum's variant, E0210 if there is none.
    fn package_variant(&mut self, q: &Ident, name: &Ident) -> Result<Option<(EnumExport, usize)>, ()> {
        let import = self.imports[self.cur_file].iter().find(|i| i.name == q.name).cloned();
        let Some(import) = import else {
            self.error(
                "E0201",
                format!("undefined name `{}`", q.name),
                q.span.clone(),
                vec![(q.span.clone(), "not defined in this scope".into())],
            );
            return Err(());
        };
        let Some(target) = import.target else {
            return Err(());
        };
        let cands: Vec<(EnumExport, usize)> = match self.exports[target].get() {
            Some(export) => {
                export.enums.iter().filter_map(|e| e.variant(&name.name).map(|v| (e.clone(), v.tag))).collect()
            }
            None => return Err(()),
        };
        match cands.len() {
            0 => {
                self.error(
                    "E0210",
                    format!("package `{}` has no item `{}`", q.name, name.name),
                    name.span.clone(),
                    vec![(name.span.clone(), "not defined in this package".into())],
                );
                Err(())
            }
            1 => {
                let (en, tag) = cands[0].clone();
                if en.vis != Visibility::Pub {
                    self.not_pub_enum(&en, target, name);
                }
                self.sigs.entry(en.global).or_insert_with(|| en.sig());
                Ok(Some((en, tag)))
            }
            _ => {
                self.ambiguous_variant(name, &cands, Some(target));
                Err(())
            }
        }
    }

    /// E0213 for a variant name that two enums of the same scope have. Each candidate gets a fix that qualifies
    /// the name with its enum; an imported package has no such spelling, so it gets no fix.
    fn ambiguous_variant(&mut self, name: &Ident, cands: &[(EnumExport, usize)], target: Option<usize>) {
        let mut marks = Vec::new();
        let mut fixes = Vec::new();
        for (en, tag) in cands {
            let loc = match target {
                Some(t) => Loc::Other(t, en.file),
                None => Loc::Own(en.file),
            };
            marks.push(Mark {
                loc,
                span: en.variants[*tag].name_span.clone(),
                msg: format!("`{}` is a variant of `{}`", name.name, en.name),
            });
            if target.is_none() {
                fixes.push(FixEdit {
                    message: format!("write `{}.{}`", en.name, name.name),
                    loc: Loc::Own(self.cur_file),
                    span: name.span.clone(),
                    text: format!("{}.{}", en.name, name.name),
                });
            }
        }
        self.push_marks("E0213", format!("ambiguous variant `{}`", name.name), name.span.clone(), marks, vec![], fixes);
    }

    /// E0208 for an enum of an imported package that is not pub; the fix makes it pub.
    fn not_pub_enum(&mut self, en: &EnumExport, target: usize, name: &Ident) {
        let fix = match (en.vis, &en.vis_span) {
            (Visibility::Local, Some(vis)) => FixEdit {
                message: "replace local with pub".into(),
                loc: Loc::Other(target, en.file),
                span: vis.clone(),
                text: "pub".into(),
            },
            _ => FixEdit {
                message: "write pub before the declaration".into(),
                loc: Loc::Other(target, en.file),
                span: en.item_start..en.item_start,
                text: "pub ".into(),
            },
        };
        let mark = Mark {
            loc: Loc::Other(target, en.file),
            span: en.name_span.clone(),
            msg: format!("`{}` is declared here", en.name),
        };
        self.push_marks("E0208", format!("`{}` is not pub", en.name), name.span.clone(), vec![mark], vec![], vec![fix]);
    }

    /// `find_type_name`, and the use is kept for the queries (`Model::type_uses`).
    fn resolve_type_name(&mut self, qual: Option<&Ident>, name: &Ident, span: &Range<usize>) -> Option<TypeRef> {
        let found = self.find_type_name(qual, name, span)?;
        let global = match &found {
            TypeRef::Enum(en) => en.global,
            TypeRef::Alias(al) => al.global,
        };
        let qual = qual.map(|q| q.span.clone());
        self.type_uses.insert((self.cur_file, name.span.start), TypeUse { name: name.span.clone(), qual, global });
        Some(found)
    }

    /// The type a name in an annotation refers to: an enum or an alias of this package or the prelude, or of an
    /// imported package (`pkg.Name`). E0215 if there is none; E0216 for an alias that is being resolved again.
    fn find_type_name(&mut self, qual: Option<&Ident>, name: &Ident, span: &Range<usize>) -> Option<TypeRef> {
        let Some(q) = qual else {
            if let Some(en) = self.own_enums.iter().find(|e| e.name == name.name).cloned() {
                return Some(TypeRef::Enum(en));
            }
            if let Some(k) = self.aliases.iter().position(|a| a.name == name.name) {
                return self.own_alias_ref(k, span);
            }
            if let Some(en) = self.prelude_export().and_then(|p| p.enums.iter().find(|e| e.name == name.name)).cloned()
            {
                return Some(TypeRef::Enum(en));
            }
            // A prelude alias, such as `ShaderInput`.
            if let Some(al) =
                self.prelude_export().and_then(|p| p.aliases.iter().find(|a| a.name == name.name)).cloned()
            {
                return Some(TypeRef::Alias(al));
            }
            self.error(
                "E0215",
                format!("unknown type name `{}`", name.name),
                span.clone(),
                vec![(span.clone(), "no enum of this name".into())],
            );
            return None;
        };
        let import = self.imports[self.cur_file].iter().find(|i| i.name == q.name).cloned();
        let Some(import) = import else {
            self.error(
                "E0201",
                format!("undefined name `{}`", q.name),
                q.span.clone(),
                vec![(q.span.clone(), "not defined in this scope".into())],
            );
            return None;
        };
        let target = import.target?;
        let exports = self.exports;
        let export = exports[target].get()?;
        if let Some(en) = export.enums.iter().find(|e| e.name == name.name).cloned() {
            if en.vis != Visibility::Pub {
                self.not_pub_enum(&en, target, name);
            }
            return Some(TypeRef::Enum(en));
        }
        if let Some(al) = export.aliases.iter().find(|a| a.name == name.name).cloned() {
            if al.vis != Visibility::Pub {
                self.not_pub_alias(&al, target, name);
            }
            return Some(TypeRef::Alias(al));
        }
        self.error(
            "E0215",
            format!("unknown type name `{}.{}`", q.name, name.name),
            span.clone(),
            vec![(span.clone(), "no enum of this name in the package".into())],
        );
        None
    }

    /// Own alias `k` as a type name: resolved on first use. Its own cycle is E0216.
    fn own_alias_ref(&mut self, k: usize, span: &Range<usize>) -> Option<TypeRef> {
        if self.alias_stack.contains(&k) {
            self.report_alias_cycle(k, span.clone());
            return None;
        }
        self.resolve_alias(k);
        Some(TypeRef::Alias(self.aliases[k].clone()))
    }

    /// E0208 for an alias of an imported package that is not pub; the fix makes it pub.
    fn not_pub_alias(&mut self, al: &AliasExport, target: usize, name: &Ident) {
        let fix = match (al.vis, &al.vis_span) {
            (Visibility::Local, Some(vis)) => FixEdit {
                message: "replace local with pub".into(),
                loc: Loc::Other(target, al.file),
                span: vis.clone(),
                text: "pub".into(),
            },
            _ => FixEdit {
                message: "write pub before the declaration".into(),
                loc: Loc::Other(target, al.file),
                span: al.item_start..al.item_start,
                text: "pub ".into(),
            },
        };
        let mark = Mark {
            loc: Loc::Other(target, al.file),
            span: al.name_span.clone(),
            msg: format!("`{}` is declared here", al.name),
        };
        self.push_marks("E0208", format!("`{}` is not pub", al.name), name.span.clone(), vec![mark], vec![], vec![fix]);
    }

    /// Whether `e` is a value in the sense of SPEC 6.2 (the right-hand sides a `let` is generalised for):
    /// lambdas, literals, tuples and records of values, variant names, and variants applied to values.
    fn is_value(&self, e: &Expr) -> bool {
        match &e.kind {
            ExprKind::Lambda { .. }
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Length(_)
            | ExprKind::Duration(_)
            | ExprKind::Color(_)
            | ExprKind::Bool(_)
            | ExprKind::Unit => true,
            ExprKind::Str(parts) => parts.iter().all(|p| matches!(p, StrPart::Text(_))),
            ExprKind::Tuple(items) | ExprKind::Array(items) => items.iter().all(|i| self.is_value(i)),
            ExprKind::Record(fields) => fields.iter().all(|f| self.is_value(&f.value)),
            ExprKind::Name(_) | ExprKind::Member { .. } => {
                matches!(self.res[e.id.0 as usize], Some(Res::Variant { .. }))
            }
            ExprKind::Call { callee, args } => {
                matches!(self.res[callee.id.0 as usize], Some(Res::Variant { .. }))
                    && args.iter().all(|a| self.is_value(a))
            }
            _ => false,
        }
    }

    /// A warning, not an error: the diagnostic is recorded as an error and then marked as a warning.
    fn warn(&mut self, code: &'static str, message: String, span: Range<usize>, labels: Vec<(Range<usize>, String)>) {
        let before = self.diags.len();
        self.error(code, message, span, labels);
        self.diags[before].severity = Severity::Warning;
    }

    /// The reference graph of the top-level items: for each item, the items its body or value uses.
    fn item_refs(&self) -> (Vec<Vec<usize>>, std::collections::HashSet<usize>) {
        let mut shader_items = std::collections::HashSet::new();
        let refs = self
            .items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let mut finder = RefFinder {
                    top: &self.top,
                    local: &self.local,
                    file: self.item_file[index],
                    scopes: Vec::new(),
                    found: Vec::new(),
                    shader: Vec::new(),
                };
                match item {
                    Item::Fn(f) => {
                        finder.scopes.push(f.params.iter().map(|p| p.name.name.clone()).collect());
                        finder.block(&f.body);
                        for prop in f.component.iter().flat_map(|c| &c.props) {
                            if let Some(default) = &prop.default {
                                finder.expr(default);
                            }
                        }
                    }
                    Item::Let(l) => finder.expr(&l.value),
                    Item::Enum(_) | Item::Alias(_) => {}
                }
                shader_items.extend(finder.shader);
                let mut found = finder.found;
                found.sort_unstable();
                found.dedup();
                found
            })
            .collect();
        (refs, shader_items)
    }

    /// Infers one strongly connected component of items: declares their monomorphic types, checks
    /// their bodies and values, then generalises them (SPEC 6.2). Inside the component uses are
    /// monomorphic, because the items have no schemes yet; a fully annotated function already has its scheme.
    fn check_scc(&mut self, component: &[usize]) {
        let items = self.items;
        // Enums and aliases are declared before inference and have no type of their own to infer.
        let component: Vec<usize> =
            component.iter().copied().filter(|&i| !matches!(items[i], Item::Enum(_) | Item::Alias(_))).collect();
        let component = component.as_slice();
        self.level = 1;
        for &i in component {
            if self.fully[i] {
                continue;
            }
            self.cur_file = self.item_file[i];
            self.ann_scope.clear();
            self.cur_where = None;
            self.item_tys[i] = match &items[i] {
                Item::Fn(f) => {
                    self.cur_where = Some(where_spot(self.item_file[i], f));
                    // The first parameter of a shader function is the input record, known before its body is inferred
                    // (ADR 0083, M8-07), so `input.pos * 0.5` is a `Vec2`.
                    let shader = self.shader_items.contains(&i);
                    let params = f
                        .params
                        .iter()
                        .enumerate()
                        .map(|(k, p)| match &p.ty {
                            Some(t) => self.ann(t),
                            None if k == 0 && shader => self.shader_input(),
                            None => self.fresh(),
                        })
                        .collect();
                    let ret = match &f.ret {
                        Some(t) => self.ann(t),
                        None => self.fresh(),
                    };
                    self.apply_where(&f.where_clause);
                    Ty::Fn(params, Box::new(ret))
                }
                Item::Let(l) => match &l.ty {
                    Some(t) => self.ann(t),
                    None => self.fresh(),
                },
                Item::Enum(_) | Item::Alias(_) => unreachable!("filtered out of the component"),
            };
            self.item_scope[i] = std::mem::take(&mut self.ann_scope);
            self.item_where[i] = self.cur_where.take();
        }
        for &i in component {
            self.cur_file = self.item_file[i];
            self.cur_item = Some(i);
            self.ann_scope = self.item_scope[i].clone();
            self.cur_where = self.item_where[i];
            match &items[i] {
                Item::Fn(f) => {
                    let before = self.subst.len();
                    self.body_ids.clear();
                    self.check_fn(i, f);
                    if is_main(f) {
                        self.default_nums_from(before);
                        self.check_ambiguous(before, name_span(items[i]));
                    }
                }
                Item::Let(l) => self.check_let(i, l),
                Item::Enum(_) | Item::Alias(_) => unreachable!("filtered out of the component"),
            }
            self.ann_scope.clear();
        }
        self.cur_item = None;
        self.level = 0;
        for &i in component {
            if self.fully[i] {
                continue;
            }
            let ty = self.item_tys[i].clone();
            let rigid: Vec<u32> = self.item_scope[i].iter().map(|(_, v)| *v).collect();
            let generalise = match &items[i] {
                Item::Fn(_) => true,
                // Package state has one type: its cell is written at the type it is read (ADR 0090).
                Item::Let(l) => l.reactive.is_none() && self.is_value(&l.value),
                Item::Enum(_) | Item::Alias(_) => false,
            };
            if generalise {
                self.item_schemes[i] = Some(self.generalize_with(&ty, &rigid));
            } else {
                self.demote(&ty);
            }
        }
    }

    fn check_fn(&mut self, index: usize, f: &FnItem) {
        let (params, ret) = match &self.item_tys[index] {
            Ty::Fn(params, ret) => (params.clone(), (**ret).clone()),
            other => unreachable!("a function item has a function type, found {other}"),
        };
        // The parameters' types are recorded at their binding nodes too, so a function's type can be read from the
        // model (M3-08); a parameter that is never used would have no type otherwise.
        for (p, t) in f.params.iter().zip(&params) {
            self.types[p.id.0 as usize] = Some(t.clone());
        }
        let bindings = f
            .params
            .iter()
            .zip(params.clone())
            .map(|(p, t)| Local {
                name: p.name.name.clone(),
                id: p.id,
                ty: t,
                scheme: None,
                mutable: false,
                let_kw: None,
                decl: p.name.span.clone(),
                destructured: false,
            })
            .collect();
        self.scopes = vec![bindings];
        let origin = f.ret.as_ref().map(|t| t.span.clone());
        self.ret = Some((ret.clone(), origin.clone()));
        let saved_body = std::mem::replace(&mut self.component_body, f.component.as_ref().map(|_| f.body.id));
        let body = self.block(&f.body);
        self.component_body = saved_body;
        let body_reason =
            Reason { span: f.body.span.clone(), origin: origin.map(|o| (o, "this annotation")), desc: "this body" };
        self.unify(&ret, &body, &body_reason);
        if let Some(spec) = &f.component {
            self.component_props(&params[0], spec, f.name.span.clone());
        }
        self.scopes.clear();
        self.ret = None;
    }

    fn check_let(&mut self, index: usize, l: &LetItem) {
        self.scopes.clear();
        self.in_let = l.reactive.is_none();
        let value = self.expr(&l.value);
        self.in_let = false;
        let declared = self.item_tys[index].clone();
        if let (Some(ReactiveKind::State), Pattern::Bind { name, id }) = (l.reactive, &l.pattern) {
            self.states.push((*id, declared.clone(), name.span.clone()));
        }
        let origin = l.ty.as_ref().map(|t| (t.span.clone(), "this annotation"));
        self.unify(&declared, &value, &Reason { span: l.value.span.clone(), origin, desc: value_desc(&l.value) });
    }

    /// A `test` block (SPEC 4) is checked like a function body that returns `()`. Its unresolved `num` variables
    /// default to `int`, and any other ambiguity is E0317, as in `main` (SPEC 6.5). It has no return type, so `try`
    /// does not apply to it (E0322).
    fn check_test(&mut self, file: usize, test: &TestItem) {
        self.cur_file = file;
        self.scopes.clear();
        self.ret = None;
        self.ann_scope.clear();
        self.cur_where = None;
        self.level = 1;
        let before = self.subst.len();
        let body = self.block(&test.body);
        self.unify(&Ty::Unit, &body, &Reason { span: test.body.span.clone(), origin: None, desc: "this body" });
        self.level = 0;
        self.scopes.clear();
        self.default_nums_from(before);
        self.check_ambiguous(before, test.name_span.clone());
    }

    /// E0202 for a test whose name is already the name of an earlier test of the package (possibly in another
    /// file, which the label then names).
    fn duplicate_test(&mut self, test: &TestItem, first_file: usize, first: Range<usize>, file: usize) {
        self.cur_file = file;
        self.push_marks(
            "E0202",
            format!("test \"{}\" is already defined", test.name),
            test.name_span.clone(),
            vec![Mark { loc: Loc::Own(first_file), span: first, msg: "first defined here".into() }],
            vec![],
            vec![],
        );
    }

    // ----- blocks and statements ----------------------------------------------------------------

    fn block(&mut self, b: &Block) -> Ty {
        self.scopes.push(Vec::new());
        let mut result = Ty::Unit;
        for s in &b.stmts {
            result = match s {
                Stmt::Let { pattern, ty, value, span } => {
                    // The value is one level deeper: its variables are generalised below if it is a value.
                    self.level += 1;
                    let vt = self.expr(value);
                    self.level -= 1;
                    let bound = match ty {
                        Some(t) => {
                            let at = self.ann(t);
                            let origin = Some((t.span.clone(), "this annotation"));
                            self.unify(&at, &vt, &Reason { span: value.span.clone(), origin, desc: value_desc(value) });
                            at
                        }
                        None => vt,
                    };
                    match pattern {
                        Pattern::Bind { name, id } => {
                            // A value without variables to generalise keeps its own type, which still
                            // points at where the value was built (origin labels, SPEC 6.2).
                            let scheme = if self.is_value(value) {
                                let s = self.generalize(&bound);
                                if s.vars.is_empty() {
                                    self.demote(&bound);
                                    None
                                } else {
                                    Some(s)
                                }
                            } else {
                                self.demote(&bound);
                                None
                            };
                            let local = Local {
                                name: name.name.clone(),
                                id: *id,
                                ty: bound,
                                scheme,
                                mutable: false,
                                let_kw: Some(span.start..span.start + "let".len()),
                                decl: name.span.clone(),
                                destructured: false,
                            };
                            self.declare_local(local);
                        }
                        other => {
                            let pat = self.bind_pattern(other, bound);
                            self.check_irrefutable(other.span(), pat);
                        }
                    }
                    Ty::Unit
                }
                Stmt::Reactive { kind, name, id, ty, value, span } => {
                    let keyword = kind.keyword();
                    if self.component_body != Some(b.id) {
                        let at = span.start..span.start + keyword.len();
                        self.error(
                            "E0325",
                            format!("`{keyword}` outside a component body"),
                            at.clone(),
                            vec![(
                                at,
                                "only a package and the body of a component declare state and derived values".into(),
                            )],
                        );
                    }
                    let vt = self.expr(value);
                    let bound = match ty {
                        Some(t) => {
                            let at = self.ann(t);
                            let origin = Some((t.span.clone(), "this annotation"));
                            self.unify(&at, &vt, &Reason { span: value.span.clone(), origin, desc: value_desc(value) });
                            at
                        }
                        None => vt,
                    };
                    self.demote(&bound);
                    if *kind == ReactiveKind::State {
                        self.states.push((*id, bound.clone(), name.span.clone()));
                    }
                    self.reactive.insert(*id, *kind);
                    self.declare_local(Local {
                        name: name.name.clone(),
                        id: *id,
                        ty: bound,
                        scheme: None,
                        mutable: false,
                        let_kw: None,
                        decl: name.span.clone(),
                        destructured: false,
                    });
                    Ty::Unit
                }
                Stmt::Var { name, id, ty, value, .. } => {
                    let vt = self.expr(value);
                    let bound = match ty {
                        Some(t) => {
                            let at = self.ann(t);
                            let origin = Some((t.span.clone(), "this annotation"));
                            self.unify(&at, &vt, &Reason { span: value.span.clone(), origin, desc: value_desc(value) });
                            at
                        }
                        None => vt,
                    };
                    // A `var` is never generalised.
                    self.demote(&bound);
                    let local = Local {
                        name: name.name.clone(),
                        id: *id,
                        ty: bound,
                        scheme: None,
                        mutable: true,
                        let_kw: None,
                        decl: name.span.clone(),
                        destructured: false,
                    };
                    self.declare_local(local);
                    Ty::Unit
                }
                Stmt::Assign { target, op, op_span, value, .. } => {
                    self.assign(target, *op, op_span, value);
                    Ty::Unit
                }
                Stmt::Break { .. } | Stmt::Continue { .. } => {
                    // Like `return`: a jump diverges, so the block fits any type.
                    self.fresh()
                }
                Stmt::Return { value, span } => {
                    let vt = match value {
                        Some(v) => self.expr(v),
                        None => Ty::Unit,
                    };
                    let at = value.as_ref().map_or(span.clone(), |v| v.span.clone());
                    let desc = value.as_ref().map_or("this return", value_desc);
                    if let Some((ret, origin)) = self.ret.clone() {
                        self.unify(
                            &ret,
                            &vt,
                            &Reason { span: at, origin: origin.map(|o| (o, "this annotation")), desc },
                        );
                    }
                    // A block that ends in `return` diverges, so it fits any type.
                    self.fresh()
                }
                Stmt::Expr(e) => self.expr(e),
            };
        }
        self.scopes.pop();
        self.types[b.id.0 as usize] = Some(result.clone());
        result
    }

    // ----- expressions --------------------------------------------------------------------------

    fn expr(&mut self, e: &Expr) -> Ty {
        let ty = match &e.kind {
            ExprKind::Error(parts) => {
                for part in parts {
                    self.unfinished(part);
                }
                Ty::Error
            }
            ExprKind::Int(_) => {
                self.int_lits.push((self.cur_file, e.span.clone()));
                Ty::Int
            }
            ExprKind::Float(_) => Ty::Float,
            ExprKind::Length(_) => Ty::Length,
            ExprKind::Duration(_) => Ty::Duration,
            ExprKind::Color(_) => Ty::Color,
            ExprKind::Str(parts) => {
                // An interpolated value can have any type: every type has `show`.
                for part in parts {
                    if let StrPart::Expr(x) = part {
                        self.expr(x);
                    }
                }
                Ty::Str
            }
            ExprKind::Bool(_) => Ty::Bool,
            ExprKind::Unit => Ty::Unit,
            ExprKind::Name(name) => self.name(e, name),
            ExprKind::Array(items) => {
                let elem = self.fresh();
                for item in items {
                    let item_ty = self.expr(item);
                    self.unify(
                        &elem,
                        &item_ty,
                        &Reason { span: item.span.clone(), origin: None, desc: value_desc(item) },
                    );
                }
                Ty::Array(Box::new(elem))
            }
            ExprKind::Index { base, index } => {
                let base_ty = self.expr(base);
                let index_ty = self.expr(index);
                self.element_ty(base_ty, base.span.clone(), index, index_ty)
            }
            ExprKind::For { pattern, iter, body } => self.for_loop(pattern, iter, body),
            ExprKind::Member { base, name } => self.member(e, base, name),
            ExprKind::Tuple(items) => self.tuple_expr(e, items),
            ExprKind::Record(fields) => self.record_literal(e, fields),
            ExprKind::RecordUpdate { base, fields } => self.record_update(base, fields),
            ExprKind::Call { callee, args } => self.call(e, callee, args),
            ExprKind::Unary { op, op_span, operand } => {
                let t = self.expr(operand);
                match op {
                    UnOp::Neg => {
                        let a = self.fresh_need(Need {
                            constraint: Constraint::Num,
                            from_scheme: false,
                            op: "-",
                            op_span: op_span.clone(),
                            at: op_span.start..operand.span.end,
                            file: self.cur_file,
                        });
                        self.unify(
                            &a,
                            &t,
                            &Reason {
                                span: operand.span.clone(),
                                origin: Some((op_span.clone(), "this operator")),
                                desc: "this operand",
                            },
                        );
                        a
                    }
                    UnOp::Not => {
                        self.unify(
                            &Ty::Bool,
                            &t,
                            &Reason {
                                span: operand.span.clone(),
                                origin: Some((op_span.clone(), "this operator")),
                                desc: "this operand",
                            },
                        );
                        Ty::Bool
                    }
                }
            }
            ExprKind::Binary { op, op_span, lhs, rhs } => self.binary(*op, op_span, lhs, rhs),
            ExprKind::If { kw_span, cond, then, els } => self.if_expr(kw_span, cond, then, els.as_deref()),
            ExprKind::Block(b) => self.block(b),
            ExprKind::Match { scrutinee, arms } => self.match_expr(scrutinee, arms),
            ExprKind::Try { op_span, operand } => self.try_expr(op_span, operand),
            ExprKind::Lambda { params, ret, body } => self.lambda(params, ret.as_ref(), body),
            ExprKind::Element { qual, name, entries } => self.element(e, qual.as_ref(), name, entries),
            // `~` is only the value of an element's property (M6, ADR 0077), handled in `element`. Anywhere else it is
            // E0327; both sides are typed, and the node has the type of `value`, so no second error follows.
            ExprKind::Motion { value, motion } if self.motion_args.contains(&e.id.0) => {
                self.paint_arg_motion(value, motion)
            }
            ExprKind::Motion { value, motion } => {
                self.push(
                    "E0327",
                    "`~` animates a property of an element or an argument of a paint".into(),
                    e.span.clone(),
                    vec![(e.span.clone(), "not the value of an element's property".into())],
                    vec!["write it at the property: `Box { width = w ~ Bouncy }`".into()],
                    vec![],
                );
                let vt = self.expr(value);
                let mt = self.expr(motion);
                let motion_ty = self.motion_ty();
                self.unify(&motion_ty, &mt, &Reason { span: motion.span.clone(), origin: None, desc: "a motion" });
                vt
            }
            ExprKind::While { cond, body } => {
                let ct = self.expr(cond);
                self.unify(&Ty::Bool, &ct, &Reason { span: cond.span.clone(), origin: None, desc: "this condition" });
                // The body's value is discarded, so it can have any type.
                self.block(body);
                Ty::Unit
            }
        };
        self.types[e.id.0 as usize] = Some(ty.clone());
        ty
    }

    /// The part of an error node: an expression that can be unfinished (ADR 0087). A name is checked if it is a value: it
    /// can be the start of `package.item` or of `label = value`. A `~` can belong to a property.
    fn unfinished(&mut self, part: &Expr) {
        match &part.kind {
            ExprKind::Name(name) => {
                if self.lookup_local(name).is_some() || self.top_in(self.cur_file, name).is_some() {
                    self.expr(part);
                }
            }
            ExprKind::Motion { value, motion } => {
                self.expr(value);
                self.expr(motion);
            }
            _ => {
                self.expr(part);
            }
        }
    }

    /// An element `Name { entries }` (SPEC 10.1). The name is a built-in element or a component of the package; a name
    /// that is neither is E0217 and its entries are only checked for their own types. Each property is checked against
    /// the prop of the target (E0306 if there is none, or it is set twice); a required prop that is not set is E0305;
    /// a child must be an `Element` (E0307 if the target takes no children). The value is an `Element`.
    fn element(&mut self, e: &Expr, qual: Option<&Ident>, name: &Ident, entries: &[ElementEntry]) -> Ty {
        // A component of an imported package: its function type and props come from the export.
        let mut foreign: Option<(Ty, Vec<(String, bool)>)> = None;
        let target = match qual {
            Some(q) => self.imported_component(q, name).map(|(global, ty, props)| {
                foreign = Some((ty, props));
                ElementRef::Component(global)
            }),
            None => match self.top_in(self.cur_file, &name.name) {
                Some(Top::Item(i)) => match &self.items[i] {
                    Item::Fn(f) if f.component.is_some() && !f.unfinished => Some(ElementRef::Component(self.base + i)),
                    _ => None,
                },
                Some(Top::Intrinsic(_)) => None,
                None => match name.name.as_str() {
                    "Text" => Some(ElementRef::Text),
                    "Row" => Some(ElementRef::Row),
                    "Column" => Some(ElementRef::Column),
                    "Box" => Some(ElementRef::Box),
                    "Scroll" => Some(ElementRef::Scroll),
                    "TextField" => Some(ElementRef::TextField),
                    "Popup" => Some(ElementRef::Popup),
                    "Panel" => Some(ElementRef::Panel),
                    "Window" => Some(ElementRef::Window),
                    _ => None,
                },
            },
        };
        // The props of the target: name, type, and how a missing one is filled in. A component's props are the fields
        // of its props record; if that is not known yet (its component is inferred), it is unified later.
        let mut open_props = None;
        let (expected, rule): (Vec<(String, Ty, PropFill)>, ChildRule) = match target {
            Some(ElementRef::Component(global)) => {
                let (fn_ty, spec_props) = match foreign.take() {
                    Some(found) => found,
                    None => {
                        let i = global - self.base;
                        let spec = match &self.items[i] {
                            Item::Fn(f) => f.component.clone().expect("a component has props"),
                            _ => unreachable!("a component is a function item"),
                        };
                        let spec_props =
                            spec.props.iter().map(|p| (p.name.name.clone(), p.default.is_some())).collect();
                        (self.item_use(i, name.span.clone()), spec_props)
                    }
                };
                let Ty::Fn(params, _) = fn_ty else {
                    unreachable!("a component has a function type");
                };
                let props_ty = params[0].clone();
                let fields = match self.zonk(&self.shallow(&props_ty)) {
                    Ty::Record(fields, _) => Some(fields),
                    _ => None,
                };
                if fields.is_none() {
                    open_props = Some(props_ty);
                }
                let mut expected = Vec::new();
                for (prop, has_default) in &spec_props {
                    let ty = match fields.as_ref().and_then(|fs| fs.iter().find(|(l, _)| l == prop)) {
                        Some((_, t)) => t.clone(),
                        None => self.fresh(),
                    };
                    let fill = if *has_default { PropFill::Default } else { PropFill::Required };
                    expected.push((prop.clone(), ty, fill));
                }
                (expected, ChildRule::Refused)
            }
            Some(builtin) => {
                let rule = match builtin {
                    ElementRef::Text | ElementRef::TextField | ElementRef::Component(_) => ChildRule::Refused,
                    _ => ChildRule::Allowed,
                };
                (self.builtin_props(builtin), rule)
            }
            None => {
                // A qualified name that did not resolve was reported by `imported_component`.
                if qual.is_none() {
                    // `Button` was a built-in element until M6; the note points to its replacement.
                    let notes = if name.name == "Button" {
                        vec!["a button is a component on `Box` with `on_click` and the blocks `hover` and `pressed`: see `kachel doc guide styles`".to_string()]
                    } else {
                        vec![]
                    };
                    self.push(
                        "E0217",
                        format!("`{}` is not an element", name.name),
                        name.span.clone(),
                        vec![(name.span.clone(), "no built-in element or component of this name".into())],
                        notes,
                        vec![],
                    );
                }
                (Vec::new(), ChildRule::Unknown)
            }
        };
        let elem_name = name.name.clone();
        // The built-in element of this element expression, if any: only its props glide (M6, ADR 0077).
        let builtin_target = match target {
            Some(t) if !matches!(t, ElementRef::Component(_)) => Some(t),
            _ => None,
        };
        let mut set = vec![false; expected.len()];
        for entry in entries {
            // A property: `name = value`, or a bare name that is a prop of the element (SPEC 10.1).
            let prop = match entry {
                ElementEntry::Prop(field) => Some((field.name.name.clone(), field.name.span.clone(), &field.value)),
                ElementEntry::Bare(expr) => match &expr.kind {
                    ExprKind::Name(n) if expected.iter().any(|(p, _, _)| p == n) => {
                        Some((n.clone(), expr.span.clone(), expr))
                    }
                    _ => None,
                },
                _ => None,
            };
            if let Some((prop_name, prop_span, value)) = prop {
                if prop_name == "paint" && builtin_target.is_some() {
                    self.mark_paint_args(value);
                }
                let found = expected.iter().position(|(n, _, _)| *n == prop_name);
                match found {
                    Some(k) if !set[k] && target.is_some() => {
                        set[k] = true;
                        if matches!(prop_name.as_str(), "hover" | "focused" | "pressed" | "starting" | "exiting")
                            && !matches!(target, Some(ElementRef::Component(_)))
                        {
                            // A modifier block is checked entry by entry, not as one value of the prop's type (ADR
                            // 0076).
                            self.modifier_block(&prop_name, &elem_name, value, &expected, builtin_target);
                        } else if let (ExprKind::Motion { value: inner, motion }, Some(builtin)) =
                            (&value.kind, builtin_target)
                        {
                            // `prop = value ~ motion` on a built-in element (M6, ADR 0077).
                            let glides = prop_glides(builtin, &prop_name);
                            if prop_name == "effect" {
                                self.mark_effect_calls(inner);
                            }
                            let ty = expected[k].1.clone();
                            self.motion_prop(&prop_name, &ty, value, inner, motion, glides);
                        } else if prop_name == "effect" && target.is_some() {
                            let ty = expected[k].1.clone();
                            self.effect_prop(value, &ty);
                        } else {
                            let t = self.expr(value);
                            let ty = expected[k].1.clone();
                            self.unify(
                                &ty,
                                &t,
                                &Reason { span: value.span.clone(), origin: None, desc: value_desc(value) },
                            );
                        }
                        if !matches!(target, Some(ElementRef::Component(_))) {
                            self.literal_checks(&prop_name, value);
                        }
                        if prop_name == "id" && matches!(target, Some(t) if !matches!(t, ElementRef::Component(_))) {
                            self.element_id(value);
                        }
                    }
                    _ => {
                        self.expr(value);
                        if target.is_some() {
                            if found.is_some() {
                                self.error(
                                    "E0306",
                                    format!("prop `{prop_name}` is set twice"),
                                    prop_span.clone(),
                                    vec![(prop_span, "set again here".into())],
                                );
                            } else {
                                self.unknown_prop(&elem_name, &prop_name, prop_span.clone(), &expected);
                            }
                        }
                    }
                }
                continue;
            }
            // A child, or control flow that yields children.
            self.child_entry(entry, rule, &elem_name);
        }
        // With a syntax error among the entries, a prop can be in the text that was not read (ADR 0087).
        let broken = entries.iter().any(is_error_entry);
        if target.is_some() && !broken {
            for (k, (prop, _, fill)) in expected.iter().enumerate() {
                if !set[k] && *fill == PropFill::Required {
                    let notes = if target == Some(ElementRef::Window) {
                        vec!["the window closes when it is no longer rendered: `on_close` changes the state that shows it, \
                              or keeps the window open"
                            .into()]
                    } else {
                        vec![]
                    };
                    self.push(
                        "E0305",
                        format!("missing required prop `{prop}` of `{elem_name}`"),
                        name.span.clone(),
                        vec![(name.span.clone(), format!("`{prop}` has no default and is not set"))],
                        notes,
                        vec![],
                    );
                }
            }
        }
        if let Some(props_ty) = open_props.filter(|_| !broken) {
            // The component's props record is not known yet: it is the record of the props this element sets.
            let fields =
                expected.iter().zip(&set).filter(|(_, s)| **s).map(|((n, t, _), _)| (n.clone(), t.clone())).collect();
            let closed = record_of(fields);
            self.unify(&props_ty, &closed, &Reason { span: e.span.clone(), origin: None, desc: "this element" });
        }
        if let Some(target) = target {
            self.res[e.id.0 as usize] = Some(Res::Element(target));
        }
        Ty::Element
    }

    /// The `pub` component `name` of the package imported as `qual` (SPEC 10.1): its global id, its function type and
    /// its props, by name with whether each has a default. E0201 for an unknown package name, E0217 for a name that is
    /// not a component of it, E0208 for one that is not `pub`.
    fn imported_component(&mut self, qual: &Ident, name: &Ident) -> Option<ImportedComponent> {
        let import = self.imports[self.cur_file].iter().find(|i| i.name == qual.name).cloned();
        let Some(import) = import else {
            self.error(
                "E0201",
                format!("undefined name `{}`", qual.name),
                qual.span.clone(),
                vec![(qual.span.clone(), "not defined in this scope".into())],
            );
            return None;
        };
        let target = import.target?;
        let exports = self.exports;
        let export = exports[target].get()?;
        let named = export.names.get(&name.name).map(|n| (n.global, n.vis, n.scheme.clone()));
        let props = export.components.get(&name.name).cloned();
        let (Some((global, vis, scheme)), Some(props)) = (named, props) else {
            self.error(
                "E0217",
                format!("`{}.{}` is not an element", qual.name, name.name),
                name.span.clone(),
                vec![(name.span.clone(), "no component of this name in the package".into())],
            );
            return None;
        };
        if vis != Visibility::Pub {
            self.error(
                "E0208",
                format!("`{}` is not pub", name.name),
                name.span.clone(),
                vec![(name.span.clone(), "a component of another package must be pub".into())],
            );
            return None;
        }
        let ty = self.foreign_use(&scheme, name.span.clone());
        Some((global, ty, props))
    }

    /// The props of a built-in element, in declaration order (SPEC 10.1), each with its type and how it is filled in
    /// when it is left out. Every element also takes `width` and `height`, which are optional.
    /// A modifier block, `hover = {...}`, `pressed = {...}`, `starting = {...}` or `exiting = {...}` (M6, ADR 0076;
    /// #139): a
    /// record literal of the element's own properties.
    /// Each entry is checked like the element's own property of that name: E0334 if the block may not hold it, E0306 if
    /// the
    /// element has no such prop, and E0333 if the value is not a literal block at all.
    fn modifier_block(
        &mut self,
        prop_name: &str,
        elem_name: &str,
        value: &Expr,
        expected: &[(String, Ty, PropFill)],
        builtin: Option<ElementRef>,
    ) {
        let ExprKind::Record(fields) = &value.kind else {
            if self.is_error_node(value) {
                return;
            }
            self.push(
                "E0333",
                format!("`{prop_name}` takes a block of properties"),
                value.span.clone(),
                vec![(value.span.clone(), "not a block".into())],
                vec![format!("write the properties it changes: `{prop_name} = {{ color = #ffffff }}`")],
                vec![],
            );
            self.expr(value);
            return;
        };
        let names: Vec<&Ident> = fields.iter().map(|f| &f.name).collect();
        self.check_duplicates(&names, "a modifier block");
        let mut pairs = Vec::new();
        for f in fields {
            let name = f.name.name.as_str();
            if elements::NOT_IN_BLOCK.contains(&name) {
                self.push(
                    "E0334",
                    format!("`{name}` cannot change in a modifier"),
                    f.name.span.clone(),
                    vec![(f.name.span.clone(), format!("not allowed in `{prop_name}`"))],
                    vec![
                        "a modifier block holds look and layout properties; handlers, `id`, `text`, `place`, `style` and other \
                         modifiers are not allowed"
                            .into(),
                    ],
                    vec![],
                );
                self.expr(&f.value);
                continue;
            }
            match expected.iter().find(|(n, _, _)| n.as_str() == name) {
                Some((_, ty, _)) => {
                    if name == "paint" && builtin.is_some() {
                        self.mark_paint_args(&f.value);
                    }
                    if name == "effect" && builtin.is_some() && !matches!(f.value.kind, ExprKind::Motion { .. }) {
                        let ty = ty.clone();
                        self.effect_prop(&f.value, &ty);
                        pairs.push((name.to_string(), ty));
                        continue;
                    }
                    if let (ExprKind::Motion { value: inner, motion }, Some(builtin)) = (&f.value.kind, builtin) {
                        // `name = value ~ motion` in a block (M6-07, ADR 0077): checked as the element's own `~` is.
                        let glides = prop_glides(builtin, name);
                        if name == "effect" {
                            self.mark_effect_calls(inner);
                        }
                        self.motion_prop(name, ty, &f.value, inner, motion, glides);
                    } else {
                        let t = self.expr(&f.value);
                        let reason = Reason { span: f.value.span.clone(), origin: None, desc: value_desc(&f.value) };
                        self.unify(ty, &t, &reason);
                        self.literal_checks(name, &f.value);
                    }
                    pairs.push((name.to_string(), ty.clone()));
                }
                None => {
                    self.expr(&f.value);
                    self.unknown_prop(elem_name, name, f.name.span.clone(), expected);
                }
            }
        }
        // The block's type is the record of the entries it holds, as a record literal's is (`record_literal`).
        let record = record_of(pairs);
        let t = self.fresh();
        self.unify(&t, &record, &Reason { span: value.span.clone(), origin: None, desc: "this modifier block" });
        self.types[value.id.0 as usize] = Some(t);
    }

    /// E0306 for a prop the element does not have: the prop of the element with the closest name, as a note and a fix.
    fn unknown_prop(
        &mut self,
        elem_name: &str,
        prop_name: &str,
        prop_span: Range<usize>,
        expected: &[(String, Ty, PropFill)],
    ) {
        // `style` was removed (M6-141): the look is written as properties, so no name is suggested for it.
        if prop_name == "style" {
            self.push(
                "E0306",
                format!("`{elem_name}` has no prop `{prop_name}`"),
                prop_span.clone(),
                vec![(prop_span, "not a prop of this element".into())],
                vec![STYLE_REMOVED_NOTE.to_string()],
                vec![],
            );
            return;
        }
        let names = expected.iter().map(|(n, _, _)| n.as_str());
        let hint = elements::closest_name(prop_name, names).map(str::to_string);
        let notes = hint.iter().map(|h| format!("did you mean `{h}`?")).collect();
        let fixes = hint.iter().map(|h| (format!("rename the prop to `{h}`"), prop_span.clone(), h.clone())).collect();
        self.push(
            "E0306",
            format!("`{elem_name}` has no prop `{prop_name}`"),
            prop_span.clone(),
            vec![(prop_span, "not a prop of this element".into())],
            notes,
            fixes,
        );
    }

    /// Marks the calls that are an element's `effect` (#174): the value itself, or the tail of each branch of an `if`
    /// that is
    /// the value, as `paint = if ... end` takes its paints. Another value is left to the type check.
    fn mark_effect_calls(&mut self, value: &Expr) {
        match &value.kind {
            ExprKind::Call { .. } => {
                self.effect_items.insert(value.id.0);
            }
            ExprKind::If { then, els, .. } => {
                self.mark_block_tail(then);
                if let Some(els) = els {
                    self.mark_effect_calls(els);
                }
            }
            ExprKind::Block(block) => self.mark_block_tail(block),
            _ => {}
        }
    }

    /// `mark_effect_calls` for the tail expression of a block, if it ends with one.
    fn mark_block_tail(&mut self, block: &kachel_syntax::ast::Block) {
        if let Some(kachel_syntax::ast::Stmt::Expr(tail)) = block.stmts.last() {
            self.mark_effect_calls(tail);
        }
    }

    /// Whether `callee` is the variant `Effect` of the prelude's `Effect` (#174): made only by `Shader` in an `effect`.
    fn is_effect_callee(&self, callee: &Expr) -> bool {
        match self.res[callee.id.0 as usize].clone() {
            Some(Res::Variant { enum_id, .. }) => self
                .prelude_export()
                .and_then(|p| p.enums.iter().find(|e| e.global == enum_id))
                .is_some_and(|en| en.name == "Effect"),
            _ => false,
        }
    }

    /// The type of an element's `effect`: the prelude enum `Effect` (#174).
    fn effect_ty(&self) -> Ty {
        let en = self.prelude_enum("Effect").expect("the prelude declares `Effect`");
        Ty::Enum { id: en.global, name: en.name.clone(), args: Vec::new() }
    }

    /// The type of a motion: the prelude enum `Motion` (M6, ADR 0077).
    fn motion_ty(&self) -> Ty {
        let en = self.prelude_enum("Motion").expect("the prelude declares `Motion`");
        Ty::Enum { id: en.global, name: en.name.clone(), args: Vec::new() }
    }

    /// Marks the `~` nodes on the gliding arguments of the paints of a `paint` value (M6-07c, ADR 0077): the value
    /// itself, or
    /// its inner value under a `~`, is a list literal, and each item that is a call of a variant of `Paint` marks its
    /// `~` arguments at the positions `elements::PAINT_ARGS` lists. Other `~` stay E0327.
    fn mark_paint_args(&mut self, value: &Expr) {
        let list = match &value.kind {
            ExprKind::Motion { value: inner, .. } => &**inner,
            _ => value,
        };
        let ExprKind::Array(items) = &list.kind else { return };
        for item in items {
            if matches!(item.kind, ExprKind::Call { .. }) {
                self.paint_items.insert(item.id.0);
            }
        }
    }

    /// Marks the `~` arguments of a paint item at the gliding positions (`mark_paint_args`). Called once the callee is
    /// typed,
    /// since its resolution is what says which variant it is.
    fn mark_paint_call_args(&mut self, callee: &Expr, args: &[Expr]) {
        let Some(gliding) = self.paint_glides(callee) else { return };
        for (k, arg) in args.iter().enumerate() {
            if k < gliding.len() && matches!(arg.kind, ExprKind::Motion { .. }) {
                self.motion_args.insert(arg.id.0);
            }
        }
    }

    /// The gliding argument names of a variant of the prelude's `Paint`, by position, if `callee` is one
    /// (`PAINT_ARGS`).
    fn paint_glides(&self, callee: &Expr) -> Option<&'static [&'static str]> {
        let Some(Res::Variant { enum_id, tag }) = self.res[callee.id.0 as usize].clone() else { return None };
        let en = self.prelude_export()?.enums.iter().find(|e| e.global == enum_id)?;
        if en.name != "Paint" {
            return None;
        }
        let variant = en.variants.get(tag)?;
        elements::PAINT_ARGS.iter().find(|(n, _)| *n == variant.name).map(|(_, args)| *args)
    }

    /// A `~` on a gliding argument of a paint (M6-07c, ADR 0077): the value has the argument's type, the motion is a
    /// `Motion`, and the whole expression has the type of the value, so the variant's own check still applies. A
    /// chained
    /// `a ~ b ~ c` is E0327 (`~` does not chain), as for a prop.
    fn paint_arg_motion(&mut self, value: &Expr, motion: &Expr) -> Ty {
        let mut animated = value;
        if let ExprKind::Motion { value: inner, motion: m2 } = &value.kind {
            self.push(
                "E0327",
                "`~` does not chain".into(),
                value.span.clone(),
                vec![(value.span.clone(), "a second `~`".into())],
                vec!["write one motion: `Fill(c ~ Smooth)`".into()],
                vec![],
            );
            let mt = self.expr(m2);
            let motion_ty = self.motion_ty();
            self.unify(&motion_ty, &mt, &Reason { span: m2.span.clone(), origin: None, desc: "a motion" });
            animated = inner;
        }
        let vt = self.expr(animated);
        let mt = self.expr(motion);
        let motion_ty = self.motion_ty();
        self.unify(&motion_ty, &mt, &Reason { span: motion.span.clone(), origin: None, desc: "a motion" });
        vt
    }

    /// `prop = value ~ motion` on a built-in element (M6, ADR 0077): the value has the prop's type and the motion is a
    /// `Motion`. A prop that does not glide is E0335. `value` is the whole `~` expression, which gets the prop's type.
    /// A chained `a ~ b ~ c` is E0327 (`~` does not chain); its inner motion is typed, and the outer one is the motion.
    fn motion_prop(&mut self, prop_name: &str, prop_ty: &Ty, value: &Expr, inner: &Expr, motion: &Expr, glides: bool) {
        let mut animated = inner;
        if let ExprKind::Motion { value: v2, motion: m2 } = &inner.kind {
            self.push(
                "E0327",
                "`~` does not chain".into(),
                inner.span.clone(),
                vec![(inner.span.clone(), "a second `~`".into())],
                vec!["write one motion: `width = w ~ Bouncy`".into()],
                vec![],
            );
            let mt = self.expr(m2);
            let motion_ty = self.motion_ty();
            self.unify(&motion_ty, &mt, &Reason { span: m2.span.clone(), origin: None, desc: "a motion" });
            animated = v2;
        }
        let t = self.expr(animated);
        self.unify(prop_ty, &t, &Reason { span: animated.span.clone(), origin: None, desc: value_desc(animated) });
        self.literal_checks(prop_name, animated);
        let mt = self.expr(motion);
        let motion_ty = self.motion_ty();
        self.unify(&motion_ty, &mt, &Reason { span: motion.span.clone(), origin: None, desc: "a motion" });
        if !glides {
            let shown = self.show(prop_ty);
            self.push(
                "E0335",
                format!("`{prop_name}` does not glide"),
                value.span.clone(),
                vec![(value.span.clone(), format!("this property is `{shown}`"))],
                vec!["lengths, floats, colors and paint stacks glide; other properties change at once".into()],
                vec![],
            );
        }
        self.types[value.id.0 as usize] = Some(prop_ty.clone());
    }

    /// The literal checks of a prop's value: the spacing props are 0px or more (E0329) and a literal opacity is 0.0 to
    /// 1.0
    /// (E0331, ADR 0076). The caller leaves out a component's props.
    fn literal_checks(&mut self, prop_name: &str, value: &Expr) {
        if prop_name == "font" {
            self.font_name(value);
        }
        // E0329 (M6, ADR 0076): padding and gap are 0px or more; a margin may be negative.
        if (prop_name.starts_with("padding") || prop_name == "gap") && is_negative_length(value) {
            self.push(
                "E0329",
                format!("`{prop_name}` cannot be negative"),
                value.span.clone(),
                vec![(value.span.clone(), "a negative length".into())],
                vec!["padding and gap are 0px or more".into()],
                vec![],
            );
        }
        // E0331 (M6, ADR 0076): a literal opacity is 0.0 to 1.0; a computed one is clamped.
        if prop_name == "opacity" && is_float_outside_unit(value) {
            self.push(
                "E0331",
                "`opacity` must be between 0.0 and 1.0".into(),
                value.span.clone(),
                vec![(value.span.clone(), "outside 0.0 to 1.0".into())],
                vec!["0.0 is invisible, 1.0 is opaque; a computed value is clamped".into()],
                vec![],
            );
        }
    }

    /// The `font` prop's value (M7-13, ADR 0079): the project's fonts are read now, so the program carries them. A
    /// literal name that no face of `fonts/` has is W0018 at the literal, with the similar names of
    /// the project; the empty name is the bundled font, and a computed name is checked when the program runs.
    fn font_name(&mut self, value: &Expr) {
        let fixed = match &value.kind {
            ExprKind::Str(parts) => match parts.as_slice() {
                [] => Some(String::new()),
                [StrPart::Text(text)] => Some(text.clone()),
                _ => None,
            },
            _ => None,
        };
        let (found, similar) = {
            let mut files = self.fonts.borrow_mut();
            match &fixed {
                Some(name) if !name.is_empty() => {
                    (files.has_family(self.shader_root, name), files.similar(self.shader_root, name, 3))
                }
                // A computed name is looked up by the run, in the catalogue that the program carries.
                _ => {
                    files.project(self.shader_root);
                    (true, Vec::new())
                }
            }
        };
        let Some(name) = fixed else { return };
        if found {
            return;
        }
        self.fonts.borrow_mut().note_unknown(&name);
        let mut notes = Vec::new();
        match similar.as_slice() {
            [] => {}
            [one] => notes.push(format!("did you mean `{one}`?")),
            [init @ .., last] => {
                let init: Vec<String> = init.iter().map(|s| format!("`{s}`")).collect();
                notes.push(format!("did you mean {} or `{last}`?", init.join(", ")));
            }
        }
        notes.push("the bundled font is used instead".into());
        let before = self.diags.len();
        self.push(
            "W0018",
            format!("the font `{name}` is not in the project"),
            value.span.clone(),
            vec![(value.span.clone(), "no font file of this family in fonts/".into())],
            notes,
            vec![],
        );
        self.diags[before].severity = Severity::Warning;
    }

    fn builtin_props(&self, target: ElementRef) -> Vec<(String, Ty, PropFill)> {
        use elements::{PropFill as Fill, PropTy};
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
                        let en = self.prelude_enum("Drag").expect("the prelude declares `Drag`");
                        let phase = Ty::Enum { id: en.global, name: en.name.clone(), args: Vec::new() };
                        Ty::Fn(vec![elements::drag_record_ty(phase)], Box::new(Ty::Unit))
                    }
                    PropTy::WheelHandler => Ty::Fn(vec![elements::wheel_record_ty()], Box::new(Ty::Unit)),
                    PropTy::LoadHandler => {
                        let en = self.prelude_enum("Result").expect("the prelude declares `Result`");
                        let result = Ty::Enum { id: en.global, name: en.name.clone(), args: vec![Ty::Unit, Ty::Str] };
                        Ty::Fn(vec![result], Box::new(Ty::Unit))
                    }
                    PropTy::Enum(name) => {
                        let en = self.prelude_enum(name).expect("the prelude declares the enum of a built-in prop");
                        Ty::Enum { id: en.global, name: en.name.clone(), args: Vec::new() }
                    }
                    PropTy::Paints => {
                        let en = self.prelude_enum("Paint").expect("the prelude declares `Paint`");
                        Ty::Array(Box::new(Ty::Enum { id: en.global, name: en.name.clone(), args: Vec::new() }))
                    }
                };
                let fill = match spec.fill {
                    Fill::Required => PropFill::Required,
                    Fill::Optional => PropFill::Optional,
                    Fill::Bool(_) | Fill::EmptyArray | Fill::Variant(_) | Fill::Pixels(_) => PropFill::Default,
                };
                (spec.name.to_string(), ty, fill)
            })
            .collect()
    }

    /// The `id` prop of a built-in element (#121). A literal id that an element of the same component body already has
    /// gives
    /// W0015 at this id, with the first one as a second label. Ids that are not literals are not compared.
    fn element_id(&mut self, value: &Expr) {
        let ExprKind::Str(parts) = &value.kind else { return };
        let mut id = String::new();
        for part in parts {
            match part {
                StrPart::Text(text) => id.push_str(text),
                StrPart::Expr(_) => return,
            }
        }
        if let Some((_, first)) = self.body_ids.iter().find(|(known, _)| *known == id) {
            let first = first.clone();
            self.warn(
                "W0015",
                format!("duplicate element id `{id}`"),
                value.span.clone(),
                vec![(value.span.clone(), "this id is already used".into()), (first, "the first use".into())],
            );
        } else {
            self.body_ids.push((id, value.span.clone()));
        }
    }

    /// E0330 (M6-02, ADR 0076): `place`, `x` and `y` work on a child of a `Box` only. A built-in element written as a
    /// child of a `Row`, `Column` or `Scroll` that sets one of them is an error on the prop.
    fn placed_in_line(&mut self, child: &Expr, parent: &str) {
        if !matches!(parent, "Row" | "Column" | "Scroll") {
            return;
        }
        let ExprKind::Element { qual: None, name, entries } = &child.kind else {
            return;
        };
        let builtin = matches!(
            name.name.as_str(),
            "Text" | "TextField" | "Row" | "Column" | "Box" | "Scroll" | "Popup" | "Panel" | "Window"
        );
        if !builtin || self.top_in(self.cur_file, &name.name).is_some() {
            return;
        }
        for entry in entries {
            let ElementEntry::Prop(field) = entry else {
                continue;
            };
            let label = field.name.name.as_str();
            if !matches!(label, "place" | "x" | "y") {
                continue;
            }
            let span = field.name.span.clone();
            self.push(
                "E0330",
                format!("`{label}` only works on a child of a `Box`"),
                span.clone(),
                vec![(span, format!("the parent is a `{parent}`"))],
                vec![format!("a `{parent}` lays its children out in a line; put the child in a `Box` to place it")],
                vec![],
            );
        }
    }

    /// An entry that is a child, or control flow that yields children (SPEC 10.1). `rule` says what the element allows;
    /// the expressions are checked in every case.
    fn child_entry(&mut self, entry: &ElementEntry, rule: ChildRule, elem: &str) {
        match entry {
            ElementEntry::Prop(_) => unreachable!("an element's own properties are handled by the element"),
            ElementEntry::Bare(child) | ElementEntry::Child(child) => {
                self.placed_in_line(child, elem);
                let t = self.expr(child);
                match rule {
                    _ if *self.seen(&t) == Ty::Error => {}
                    ChildRule::Unknown => {}
                    ChildRule::Allowed => self.unify(
                        &Ty::Element,
                        &t,
                        &Reason { span: child.span.clone(), origin: None, desc: value_desc(child) },
                    ),
                    ChildRule::Refused => self.error(
                        "E0307",
                        format!("`{elem}` takes no children"),
                        child.span.clone(),
                        vec![(child.span.clone(), "a child is not allowed here".into())],
                    ),
                }
            }
            ElementEntry::If { branches, otherwise } => {
                for (cond, body) in branches {
                    let ct = self.expr(cond);
                    self.unify(
                        &Ty::Bool,
                        &ct,
                        &Reason { span: cond.span.clone(), origin: None, desc: "this condition" },
                    );
                    for entry in body {
                        self.child_entry(entry, rule, elem);
                    }
                }
                for entry in otherwise.iter().flatten() {
                    self.child_entry(entry, rule, elem);
                }
            }
            ElementEntry::For { pattern, iter, key, body } => {
                let iter_ty = self.expr(iter);
                let item = self.iter_elem(iter, &iter_ty);
                self.scopes.push(Vec::new());
                let pat = self.bind_pattern(pattern, item);
                self.check_irrefutable(pattern.span(), pat);
                // The key tells the items apart, so it needs `eq` and `hash` (SPEC 10.1).
                let kt = self.expr(key);
                for constraint in [Constraint::Eq, Constraint::Hash] {
                    let need = Need {
                        constraint,
                        from_scheme: false,
                        op: "key",
                        op_span: key.span.clone(),
                        at: key.span.clone(),
                        file: self.cur_file,
                    };
                    if let Err(clash) = self.constrain(&need, &kt, &mut Vec::new()) {
                        self.report_constraint(clash, key.span.clone(), true);
                    }
                }
                for entry in body {
                    self.child_entry(entry, rule, elem);
                }
                self.scopes.pop();
            }
            ElementEntry::Match { scrutinee, arms } => {
                let heads: Vec<(&Pattern, Option<&Expr>)> =
                    arms.iter().map(|a| (&a.pattern, a.guard.as_ref())).collect();
                let unfinished = arms.iter().any(|a| is_error_entry(&a.body));
                self.match_arms(scrutinee, &heads, unfinished, |s, i| s.child_entry(&arms[i].body, rule, elem));
            }
        }
    }

    /// Checks an error node that stands where only a certain kind of expression may, and tells whether `e` is one.
    fn is_error_node(&mut self, e: &Expr) -> bool {
        let found = matches!(e.kind, ExprKind::Error(_));
        if found {
            self.expr(e);
        }
        found
    }

    /// The props of a component are the closed record its bindings describe (SPEC 10.1). Called after the body is
    /// checked: the record is closed, and each default has the type of its prop. A default sees no local name.
    fn component_props(&mut self, props_ty: &Ty, spec: &ComponentSpec, name_span: Range<usize>) {
        let fields = match self.zonk(&self.shallow(props_ty)) {
            Ty::Record(fields, _) => fields,
            _ => Vec::new(),
        };
        self.unify(
            props_ty,
            &Ty::Record(fields.clone(), None),
            &Reason { span: name_span, origin: None, desc: "this component" },
        );
        for prop in &spec.props {
            let Some(default) = &prop.default else {
                continue;
            };
            let saved = std::mem::take(&mut self.scopes);
            let found = self.expr(default);
            self.scopes = saved;
            if let Some((_, ty)) = fields.iter().find(|(l, _)| *l == prop.name.name) {
                let ty = ty.clone();
                self.unify(
                    &ty,
                    &found,
                    &Reason { span: default.span.clone(), origin: None, desc: value_desc(default) },
                );
            }
        }
    }

    /// `fn(params) [: type] body end`: the parameters are fresh (or annotated) and the body sees the
    /// names around the lambda, which it captures by value (SPEC 7).
    fn lambda(&mut self, params: &[Param], ret: Option<&TypeExpr>, body: &Block) -> Ty {
        let ptys: Vec<Ty> = params
            .iter()
            .map(|p| match &p.ty {
                Some(t) => self.ann(t),
                None => self.fresh(),
            })
            .collect();
        let rty = match ret {
            Some(t) => self.ann(t),
            None => self.fresh(),
        };
        for (p, t) in params.iter().zip(&ptys) {
            self.types[p.id.0 as usize] = Some(t.clone());
        }
        let locals = params
            .iter()
            .zip(&ptys)
            .map(|(p, t)| Local {
                name: p.name.name.clone(),
                id: p.id,
                ty: t.clone(),
                scheme: None,
                mutable: false,
                let_kw: None,
                decl: p.name.span.clone(),
                destructured: false,
            })
            .collect();
        let saved_base = std::mem::replace(&mut self.frame_base, self.scopes.len());
        self.lambda_depth += 1;
        self.scopes.push(locals);
        let saved = self.ret.replace((rty.clone(), ret.map(|t| t.span.clone())));
        let bt = self.block(body);
        let body_reason = Reason {
            span: body.span.clone(),
            origin: ret.map(|t| (t.span.clone(), "this annotation")),
            desc: "this body",
        };
        self.unify(&rty, &bt, &body_reason);
        self.ret = saved;
        self.frame_base = saved_base;
        self.lambda_depth -= 1;
        self.scopes.pop();
        Ty::Fn(ptys, Box::new(rty))
    }

    /// `json.decode` was named at `e`: it must be the callee of a call (E0324), whose type is checked at the end
    /// of the package (E0323).
    fn decode_use(&mut self, e: &Expr) {
        match self.calling {
            Some((call, callee)) if callee == e.id => {
                self.decode_calls.push((call, self.cur_file, self.cur_item, e.span.clone()))
            }
            _ => self.error(
                "E0324",
                "json.decode must be called".into(),
                e.span.clone(),
                vec![(e.span.clone(), "json.decode is used here as a value".into())],
            ),
        }
    }

    /// `calls.offer` was named at `e`: it must be the callee of a call (E0350). Its function's types are checked at the
    /// end of the package (E0349).
    fn offer_use(&mut self, e: &Expr) {
        self.offer_names.insert(e.id);
        if !matches!(self.calling, Some((_, callee)) if callee == e.id) {
            self.error(
                "E0350",
                "calls.offer must be called".into(),
                e.span.clone(),
                vec![(e.span.clone(), "calls.offer is used here as a value".into())],
            );
        }
    }

    /// Whether `callee` names `calls.offer` (ADR 0111), once `callee` has been checked.
    fn is_offer(&self, callee: &Expr) -> bool {
        self.offer_names.contains(&callee.id)
    }

    /// An enum of the prelude (`Option`, `Result`), by name.
    fn prelude_enum(&self, name: &str) -> Option<EnumExport> {
        self.prelude_export()?.enums.iter().find(|e| e.name == name).cloned()
    }

    /// `try e` (SPEC 7). `e` is an `Option[a]` or a `Result[a, e]`; the value is `a`. The enclosing function returns
    /// early with `None` or `Err`, so its return type must be an `Option` (`Result`, respectively, with the same error
    /// type). An operand of unknown type takes the kind of the return type, and otherwise is an `Option`.
    fn try_expr(&mut self, op_span: &Range<usize>, operand: &Expr) -> Ty {
        let (Some(option), Some(result)) = (self.prelude_enum("Option"), self.prelude_enum("Result")) else {
            unreachable!("the prelude declares Option and Result")
        };
        let ot = self.expr(operand);
        let ret = self.ret.clone();
        if *self.seen(&ot) == Ty::Error {
            return Ty::Error;
        }
        let is_kind = |t: &Ty, en: &EnumExport| matches!(t, Ty::Enum { id, .. } if *id == en.global);
        let operand_shape = self.shallow(&ot);
        let kind_is_result = if is_kind(&operand_shape, &result) {
            true
        } else if is_kind(&operand_shape, &option) {
            false
        } else {
            match &ret {
                Some((rt, _)) => {
                    let rs = self.shallow(rt);
                    is_kind(&rs, &result)
                }
                None => false,
            }
        };
        let payload = self.fresh();
        let err = self.fresh();
        let (own, want_args) = if kind_is_result {
            (&result, vec![payload.clone(), err.clone()])
        } else {
            (&option, vec![payload.clone()])
        };
        let operand_want = Ty::Enum { id: own.global, name: own.name.clone(), args: want_args };
        self.unify(&operand_want, &ot, &Reason { span: operand.span.clone(), origin: None, desc: value_desc(operand) });

        match ret {
            None => {
                let labels = vec![(op_span.clone(), "`try` is used here".to_string())];
                let notes =
                    vec!["`try` returns early from a function; a top-level `let` and a `test` block are not functions"
                        .into()];
                self.push_marks(
                    "E0322",
                    "try needs a function that returns Option or Result".into(),
                    op_span.clone(),
                    labels.into_iter().map(|(span, msg)| Mark { loc: Loc::Own(self.cur_file), span, msg }).collect(),
                    notes,
                    vec![],
                );
            }
            Some((rt, origin)) => {
                let back_args = if kind_is_result { vec![self.fresh(), err.clone()] } else { vec![self.fresh()] };
                let back = Ty::Enum { id: own.global, name: own.name.clone(), args: back_args };
                let rs = self.shallow(&rt);
                if matches!(rs, Ty::Var(_) | Ty::Error) || is_kind(&rs, own) {
                    self.unify(
                        &rt,
                        &back,
                        &Reason {
                            span: operand.span.clone(),
                            origin: origin.clone().map(|o| (o, "this annotation")),
                            desc: "this `try`",
                        },
                    );
                } else {
                    let shown = self.show(&rs);
                    let mut labels = vec![self.mark(op_span.clone(), "`try` is used here".into())];
                    match &origin {
                        Some(o) => {
                            labels.push(self.mark(o.clone(), format!("this annotation gives the return type {shown}")))
                        }
                        None => labels.extend(self.chain(&rt)),
                    }
                    let needed = if kind_is_result {
                        format!("Result[_, {}]", self.show(&err))
                    } else {
                        "Option[_]".to_string()
                    };
                    self.push_marks(
                        "E0322",
                        "try needs a function that returns Option or Result".into(),
                        op_span.clone(),
                        labels,
                        vec![format!("the function must return {needed}")],
                        vec![],
                    );
                }
            }
        }
        payload
    }

    fn declare_local(&mut self, local: Local) {
        // The type of the binding, by its node id, for the queries (`type-at`, `defs`).
        self.types[local.id.0 as usize] = Some(local.ty.clone());
        if let Some(scope) = self.scopes.last_mut() {
            scope.push(local);
        }
    }

    /// Whether the innermost binding of `name` lies outside the current function or lambda.
    fn is_captured(&self, name: &str) -> bool {
        for (i, scope) in self.scopes.iter().enumerate().rev() {
            if scope.iter().any(|l| l.name == name) {
                return i < self.frame_base;
            }
        }
        false
    }

    fn lookup_local(&self, name: &str) -> Option<Local> {
        for scope in self.scopes.iter().rev() {
            if let Some(local) = scope.iter().rev().find(|l| l.name == name) {
                return Some(local.clone());
            }
        }
        None
    }

    /// The type of a use of a local: a fresh instance of its scheme, or its type.
    fn local_ty(&mut self, local: &Local) -> Ty {
        match &local.scheme {
            Some(s) => {
                let s = s.clone();
                self.instantiate(&s)
            }
            None => local.ty.clone(),
        }
    }

    /// The type of an assignment target that is a name. Only a `var` can be assigned to (E0203), and a
    /// closure cannot assign to a captured variable (E0206).
    fn assign_target(&mut self, name: &Ident, id: NodeId) -> Ty {
        let target_ty = match self.lookup_local(&name.name) {
            Some(local) => {
                self.res[id.0 as usize] = Some(Res::Local(local.id));
                // A captured `let` gets the same E0206 as a captured `var` (ADR 0011): replacing the `let`
                // with a `var` would only lead to this error.
                if let Some(kind) = self.reactive.get(&local.id).copied() {
                    // A state is written by a closure of the component body, which captures the cell (SPEC 10.2).
                    // Writing it directly in the body is E0326; a derived value is not a var (E0203).
                    match kind {
                        ReactiveKind::State if self.is_captured(&name.name) => {}
                        ReactiveKind::State => self.error(
                            "E0326",
                            format!("cannot write `{}` in the body of its component", name.name),
                            name.span.clone(),
                            vec![
                                (name.span.clone(), "written directly in the body".into()),
                                (local.decl.clone(), format!("`{}` is declared with state here", name.name)),
                            ],
                        ),
                        ReactiveKind::Derived => self.push(
                            "E0203",
                            format!("cannot assign to `{}`, which is not a var", name.name),
                            name.span.clone(),
                            vec![
                                (name.span.clone(), "assigned here".into()),
                                (local.decl.clone(), format!("`{}` is declared with derived here", name.name)),
                            ],
                            vec![],
                            vec![],
                        ),
                    }
                } else if self.is_captured(&name.name) && (local.mutable || local.let_kw.is_some()) {
                    let keyword = if local.mutable { "var" } else { "let" };
                    self.push(
                        "E0206",
                        format!("cannot assign to `{}`: closures capture by value", name.name),
                        name.span.clone(),
                        vec![
                            (name.span.clone(), "assigned inside a closure".into()),
                            (local.decl.clone(), format!("`{}` is declared with {keyword} here", name.name)),
                        ],
                        vec![format!("a closure gets a copy of `{}`; return the new value instead", name.name)],
                        vec![],
                    );
                } else if !local.mutable {
                    let mut labels = vec![(name.span.clone(), format!("`{}` is a parameter", name.name))];
                    let mut fixes = vec![];
                    if local.destructured {
                        labels = vec![(local.decl.clone(), format!("`{}` is bound by a pattern here", name.name))];
                    } else if let Some(kw) = &local.let_kw {
                        labels = vec![(kw.clone(), format!("`{}` is declared with let here", name.name))];
                        fixes.push(("replace let with var".to_string(), kw.clone(), "var".to_string()));
                    }
                    self.push(
                        "E0203",
                        format!("cannot assign to `{}`, which is not a var", name.name),
                        name.span.clone(),
                        labels,
                        vec![],
                        fixes,
                    );
                }
                self.local_ty(&local)
            }
            None => match self.top_in(self.cur_file, &name.name) {
                Some(Top::Item(index)) if !self.visible(index, self.cur_file) => {
                    self.push_marks(
                        "E0209",
                        format!("`{}` is local to another file", name.name),
                        name.span.clone(),
                        vec![Mark {
                            loc: Loc::Own(self.item_file[index]),
                            span: name_span(self.items[index]),
                            msg: format!("`{}` is declared local here", name.name),
                        }],
                        vec![],
                        vec![],
                    );
                    self.fresh()
                }
                Some(Top::Item(index)) => {
                    // A top-level item is never a var. Its `let` cannot become a `var` (a top-level
                    // `var` is E0106), so there is no fix.
                    self.res[id.0 as usize] = Some(Res::Item(self.base + index));
                    if let Item::Let(LetItem { reactive: Some(ReactiveKind::State), .. }) = self.items[index] {
                        // Package state is written by the functions and handlers of its package (ADR 0090). The body of
                        // a component runs when it is built, as for a component's own state.
                        if self.component_body.is_some() && self.lambda_depth == 0 {
                            let written = self.mark(name.span.clone(), "written directly in the body".into());
                            let declared = Mark {
                                loc: Loc::Own(self.item_file[index]),
                                span: name_span(self.items[index]),
                                msg: format!("`{}` is declared with state here", name.name),
                            };
                            self.push_marks(
                                "E0326",
                                format!("cannot write `{}` in the body of a component", name.name),
                                name.span.clone(),
                                vec![written, declared],
                                vec![],
                                vec![],
                            );
                        }
                        let ty = self.item_use(index, name.span.clone());
                        self.types[id.0 as usize] = Some(ty.clone());
                        return ty;
                    }
                    let mark = match self.items[index] {
                        Item::Let(l) => Mark {
                            loc: Loc::Own(self.item_file[index]),
                            span: l.span.start..l.span.start + l.keyword().len(),
                            msg: format!("`{}` is declared with {} here", name.name, l.keyword()),
                        },
                        Item::Fn(f) => Mark {
                            loc: Loc::Own(self.item_file[index]),
                            span: f.name.span.clone(),
                            msg: format!("`{}` is a function", name.name),
                        },
                        Item::Enum(_) | Item::Alias(_) => unreachable!("an enum is not a name that can be assigned"),
                    };
                    self.push_marks(
                        "E0203",
                        format!("cannot assign to `{}`, which is not a var", name.name),
                        name.span.clone(),
                        vec![mark],
                        vec![],
                        vec![],
                    );
                    self.item_use(index, name.span.clone())
                }
                Some(Top::Intrinsic(k)) => {
                    self.res[id.0 as usize] = Some(Res::Item(self.intrinsics[k].0.global));
                    self.error(
                        "E0203",
                        format!("cannot assign to `{}`, which is not a var", name.name),
                        name.span.clone(),
                        vec![],
                    );
                    self.fresh()
                }
                None => {
                    self.error(
                        "E0201",
                        format!("undefined name `{}`", name.name),
                        name.span.clone(),
                        vec![(name.span.clone(), "not defined in this scope".into())],
                    );
                    self.fresh()
                }
            },
        };
        self.types[id.0 as usize] = Some(target_ty.clone());
        target_ty
    }

    /// The type of an assignment target, a place (SPEC 4): a name, or a field or an element below one. Every step
    /// records its type. The root is a name, and it must be a `var` (checked by `assign_target`).
    fn place(&mut self, target: &Expr) -> Ty {
        let ty = match &target.kind {
            ExprKind::Name(name) => {
                let ident = Ident { name: name.clone(), span: target.span.clone() };
                self.assign_target(&ident, target.id)
            }
            ExprKind::Member { base, name } if self.is_package(base) => self.assign_foreign(target, base, name),
            ExprKind::Member { base, name } => {
                let base_ty = self.place(base);
                let vector = matches!(*self.seen(&base_ty), Ty::Vec(_));
                let ty = self.field_ty(base_ty, name, base.span.clone());
                // A component is a place; a swizzle of several letters is a value only (E0343).
                if vector && matches!(*self.seen(&ty), Ty::Vec(_)) {
                    self.error(
                        "E0343",
                        format!("the swizzle `.{}` cannot be assigned", name.name),
                        name.span.clone(),
                        vec![(name.span.clone(), "assign one component, such as `.x`".into())],
                    );
                    return self.fresh();
                }
                ty
            }
            ExprKind::Index { base, index } => {
                let base_ty = self.place(base);
                let index_ty = self.expr(index);
                self.element_ty(base_ty, base.span.clone(), index, index_ty)
            }
            _ => unreachable!("the parser accepts only places as assignment targets"),
        };
        self.types[target.id.0 as usize] = Some(ty.clone());
        ty
    }

    /// Whether an expression is the name of an imported package.
    fn is_package(&self, e: &Expr) -> bool {
        let ExprKind::Name(n) = &e.kind else { return false };
        self.lookup_local(n).is_none() && self.imports[self.cur_file].iter().any(|i| i.name == *n)
    }

    /// `pkg.name = value`: an item of another package cannot be written. For package state that is E0347, because its own
    /// package may write it (ADR 0090); anything else is not a var (E0203).
    fn assign_foreign(&mut self, target: &Expr, base: &Expr, name: &Ident) -> Ty {
        let before = self.diags.len();
        let ty = self.member(target, base, name);
        let ExprKind::Name(package) = &base.kind else { unreachable!("a package is a name") };
        let import = self.imports[self.cur_file].iter().find(|i| i.name == *package).and_then(|i| i.target);
        let Some((at, item)) = import.and_then(|t| Some((t, self.exports[t].get()?.names.get(&name.name)?))) else {
            return ty;
        };
        let declared = Mark {
            loc: Loc::Other(at, item.file),
            span: item.name_span.clone(),
            msg: format!("`{}` is declared here", name.name),
        };
        let marks = if item.name_span.is_empty() { vec![] } else { vec![declared] };
        let shown = format!("{package}.{}", name.name);
        let state = item.reactive == Some(ReactiveKind::State);
        // That the state is not `pub` is not the point: `pub` would not allow the write.
        self.diags.truncate(before);
        if state {
            self.push_marks(
                "E0347",
                format!("cannot write `{shown}`: only its own package writes package state"),
                target.span.clone(),
                marks,
                vec![format!("add a function to `{package}` that writes `{}`, and call it here", name.name)],
                vec![],
            );
        } else {
            let message = format!("cannot assign to `{shown}`, which is not a var");
            self.push_marks("E0203", message, target.span.clone(), marks, vec![], vec![]);
        }
        ty
    }

    /// E0348 if package state is read where the value of a top-level `let` is computed: the `let` would keep the first
    /// value for ever. A lambda in the value reads it later, at each call.
    fn read_state(&mut self, name: &str, kind: Option<ReactiveKind>, span: &Range<usize>, declared: Mark) {
        let Some(kind) = kind.filter(|_| self.in_let && self.lambda_depth == 0) else { return };
        let read = self.mark(span.clone(), "read once, when the program starts".into());
        self.push_marks(
            "E0348",
            format!("a top-level `let` reads the {} value `{name}`", kind.keyword()),
            span.clone(),
            vec![read, declared],
            vec!["declare it with `derived` instead of `let`, so that it follows the value".into()],
            vec![],
        );
    }

    /// `target = value` or `target op= value`: the target is checked first, then the value.
    fn assign(&mut self, target: &Expr, op: AssignOp, op_span: &Range<usize>, value: &Expr) {
        let target_ty = self.place(target);
        let value_ty = self.expr(value);
        let (label_span, label) = match &target.kind {
            ExprKind::Name(_) => (target.span.clone(), "this variable"),
            ExprKind::Member { name, .. } => (name.span.clone(), "this field"),
            _ => (target.span.clone(), "this element"),
        };
        match op {
            AssignOp::Set => self.unify(
                &target_ty,
                &value_ty,
                &Reason { span: value.span.clone(), origin: Some((label_span, label)), desc: value_desc(value) },
            ),
            AssignOp::Compound(bin) => {
                let need = Need {
                    constraint: Constraint::Num,
                    from_scheme: false,
                    op: compound_text(bin),
                    op_span: op_span.clone(),
                    at: target.span.start..value.span.end,
                    file: self.cur_file,
                };
                self.numeric(need, target.span.clone(), value.span.clone(), &target_ty, &value_ty, true);
            }
        }
    }

    /// The element type of `base` indexed by `index` (SPEC 4, M1 ticket #11): the index is an int, and the base an
    /// array. A base that is still unknown becomes an array. Anything else is E0321.
    fn element_ty(&mut self, base: Ty, base_span: Range<usize>, index: &Expr, index_ty: Ty) -> Ty {
        self.unify(&Ty::Int, &index_ty, &Reason { span: index.span.clone(), origin: None, desc: "this index" });
        match self.shallow(&base) {
            Ty::Error => Ty::Error,
            Ty::Array(item) => *item,
            Ty::Var(_) => {
                let item = self.fresh();
                self.unify(
                    &Ty::Array(Box::new(item.clone())),
                    &base,
                    &Reason { span: base_span, origin: None, desc: "this indexed value" },
                );
                item
            }
            other => {
                let shown = self.show(&other);
                self.error(
                    "E0321",
                    format!("only an array can be indexed, found {shown}"),
                    base_span.clone(),
                    vec![(base_span, "this value is not an array".into())],
                );
                self.fresh()
            }
        }
    }

    /// The type of the elements a `for` loop binds (M1 ticket #11): an array gives its elements, a range ints and a
    /// map `(key, value)` pairs. A type that is not known yet is taken to be an array. Anything else is E0320.
    fn iter_elem(&mut self, iter: &Expr, t: &Ty) -> Ty {
        match self.shallow(t) {
            Ty::Error => Ty::Error,
            Ty::Array(item) => *item,
            Ty::Range => Ty::Int,
            Ty::Map(k, v) => Ty::Tuple(vec![*k, *v]),
            Ty::Var(_) => {
                let item = self.fresh();
                self.unify(
                    &Ty::Array(Box::new(item.clone())),
                    t,
                    &Reason { span: iter.span.clone(), origin: None, desc: "this iterable" },
                );
                item
            }
            other => {
                let shown = self.show(&other);
                self.error(
                    "E0320",
                    format!("{shown} cannot be iterated; for works on arrays, ranges and maps"),
                    iter.span.clone(),
                    vec![(iter.span.clone(), "not iterable".into())],
                );
                self.fresh()
            }
        }
    }

    /// `for pattern in iter do body end` (M1 ticket #11): the pattern is irrefutable and binds each element in turn.
    fn for_loop(&mut self, pattern: &Pattern, iter: &Expr, body: &Block) -> Ty {
        let iter_ty = self.expr(iter);
        let elem = self.iter_elem(iter, &iter_ty);
        self.scopes.push(Vec::new());
        let pat = self.bind_pattern(pattern, elem);
        self.check_irrefutable(pattern.span(), pat);
        // The body's value is discarded, so it can have any type.
        self.block(body);
        self.scopes.pop();
        Ty::Unit
    }

    /// The scheme of an intrinsic's signature (M1 ticket #11): its type variables are quantified, and each `where`
    /// constraint is a need of its variable. The needs have no position in a file, so their labels are left out.
    fn intrinsic_scheme(&mut self, sig: &TypeExpr, wheres: &[WhereConstraint]) -> Scheme {
        let mut vars: Vec<(String, u32)> = Vec::new();
        let ty = self.intrinsic_ty(sig, &mut vars);
        for w in wheres {
            let Some(constraint) = constraint_of(&w.class.name) else {
                unreachable!("internal error: an intrinsic has a constraint that is not a class")
            };
            let Some(&(_, v)) = vars.iter().find(|(n, _)| *n == w.var.name) else {
                unreachable!("internal error: an intrinsic constrains a variable its signature lacks")
            };
            self.push_need(
                v,
                Need { constraint, from_scheme: false, op: constraint.text(), op_span: 0..0, at: 0..0, file: 0 },
            );
        }
        let mut quantified = Vec::new();
        for &(_, v) in &vars {
            self.quantified.push(v);
            quantified.push((v, self.cons[v as usize].clone()));
        }
        Scheme { vars: quantified, ty, decodes: Vec::new() }
    }

    /// The type of an intrinsic signature. Each lower-case name is a variable, made once per signature.
    fn intrinsic_ty(&mut self, t: &TypeExpr, vars: &mut Vec<(String, u32)>) -> Ty {
        match &t.kind {
            TypeKind::Var(name) => {
                if let Some(&(_, v)) = vars.iter().find(|(n, _)| n == name) {
                    return Ty::Var(v);
                }
                let Ty::Var(v) = self.fresh() else { unreachable!("fresh makes a variable") };
                vars.push((name.clone(), v));
                Ty::Var(v)
            }
            TypeKind::Fn(params, ret) => {
                let ps = params.iter().map(|p| self.intrinsic_ty(p, vars)).collect();
                Ty::Fn(ps, Box::new(self.intrinsic_ty(ret, vars)))
            }
            TypeKind::Tuple(items) => Ty::Tuple(items.iter().map(|i| self.intrinsic_ty(i, vars)).collect()),
            TypeKind::Array(item) => Ty::Array(Box::new(self.intrinsic_ty(item, vars))),
            TypeKind::Named { qual: None, name, args } if name.name == "Map" && args.len() == 2 => {
                let k = self.intrinsic_ty(&args[0], vars);
                let v = self.intrinsic_ty(&args[1], vars);
                Ty::Map(Box::new(k), Box::new(v))
            }
            TypeKind::Named { qual: None, name, args } if name.name == "Range" && args.is_empty() => Ty::Range,
            // `Result[a, e]` in a signature of the standard library (`std/json`): the prelude's enum.
            TypeKind::Named { qual: None, name, args } if name.name == "Result" && args.len() == 2 => {
                let Some(result) = self.prelude_enum("Result") else { unreachable!("the prelude declares Result") };
                let args = args.iter().map(|a| self.intrinsic_ty(a, vars)).collect();
                Ty::Enum { id: result.global, name: result.name.clone(), args }
            }
            // `Option[a]` in a signature of the standard library (`std/re`): the prelude's enum.
            TypeKind::Named { qual: None, name, args } if name.name == "Option" && args.len() == 1 => {
                let Some(option) = self.prelude_enum("Option") else { unreachable!("the prelude declares Option") };
                let args = args.iter().map(|a| self.intrinsic_ty(a, vars)).collect();
                Ty::Enum { id: option.global, name: option.name.clone(), args }
            }
            _ => ty_of(t),
        }
    }

    /// The type of a use of a top-level item: its scheme instance, or its monomorphic type while its
    /// component is being inferred.
    fn item_use(&mut self, index: usize, span: Range<usize>) -> Ty {
        if matches!(self.items[index], Item::Fn(f) if f.unfinished) {
            return Ty::Error;
        }
        match self.item_schemes[index].clone() {
            Some(s) => {
                let (ty, map) = self.instantiate_map(&s);
                self.decode_uses.push(DecodeUse {
                    file: self.cur_file,
                    from: self.cur_item,
                    span,
                    target: DecodeTarget::Own(index),
                    map,
                });
                ty
            }
            // Its component is being inferred: the use shares the variables of the item (no instance).
            None => {
                self.decode_uses.push(DecodeUse {
                    file: self.cur_file,
                    from: self.cur_item,
                    span,
                    target: DecodeTarget::Own(index),
                    map: HashMap::new(),
                });
                self.item_tys[index].clone()
            }
        }
    }

    fn name(&mut self, e: &Expr, name: &str) -> Ty {
        if let Some(local) = self.lookup_local(name) {
            self.res[e.id.0 as usize] = Some(Res::Local(local.id));
            return self.local_ty(&local);
        }
        if self.imports[self.cur_file].iter().any(|i| i.name == name) {
            self.error(
                "E0211",
                format!("`{name}` is a package, not a value"),
                e.span.clone(),
                vec![(e.span.clone(), format!("use `{name}.item` to reach an item of the package"))],
            );
            return self.fresh();
        }
        match self.top_in(self.cur_file, name) {
            Some(Top::Item(index)) => {
                if !self.visible(index, self.cur_file) {
                    self.push_marks(
                        "E0209",
                        format!("`{name}` is local to another file"),
                        e.span.clone(),
                        vec![Mark {
                            loc: Loc::Own(self.item_file[index]),
                            span: name_span(self.items[index]),
                            msg: format!("`{name}` is declared local here"),
                        }],
                        vec![],
                        vec![],
                    );
                    return self.fresh();
                }
                self.res[e.id.0 as usize] = Some(Res::Item(self.base + index));
                if let Item::Let(l) = self.items[index] {
                    let declared = Mark {
                        loc: Loc::Own(self.item_file[index]),
                        span: name_span(self.items[index]),
                        msg: format!("`{name}` is declared here"),
                    };
                    self.read_state(name, l.reactive, &e.span, declared);
                }
                return self.item_use(index, e.span.clone());
            }
            Some(Top::Intrinsic(k)) => {
                self.res[e.id.0 as usize] = Some(Res::Item(self.intrinsics[k].0.global));
                if self.intrinsics[k].0.decode {
                    self.decode_use(e);
                }
                if self.intrinsics[k].0.offer {
                    self.offer_use(e);
                }
                let scheme = self.intrinsic_schemes[k].clone();
                return self.instantiate(&scheme);
            }
            None => {}
        }
        // A variant of the package, or of the prelude (SPEC 6.4), comes after the package's own names.
        let bare = Ident { name: name.to_string(), span: e.span.clone() };
        let found = match self.fit_variant(e.id, &bare) {
            Some(found) => Ok(Some(found)),
            None => self.resolve_variant(None, &bare),
        };
        match found {
            Ok(Some((en, tag))) => {
                if self.shader_not_called(e, en.global, tag) {
                    return self.fresh();
                }
                self.res[e.id.0 as usize] = Some(Res::Variant { enum_id: en.global, tag });
                let scheme = en.variants[tag].scheme.clone();
                return self.instantiate_foreign(&scheme);
            }
            Ok(None) => {}
            Err(()) => return self.fresh(),
        }
        let builtin = Builtin::ALL.into_iter().find(|b| b.name() == name);
        if let Some(b) = builtin {
            self.res[e.id.0 as usize] = Some(Res::Builtin(b));
            if matches!(b, Builtin::Vec2 | Builtin::Vec3 | Builtin::Vec4) {
                // A maker is only called: `let f = vec2` has no type that the arguments could fill (E0343).
                if !matches!(self.calling, Some((_, callee)) if callee == e.id) {
                    self.error(
                        "E0343",
                        format!("`{name}` is only called: `{name}(...)` makes a vector"),
                        e.span.clone(),
                        vec![],
                    );
                    return self.fresh();
                }
                return self.fresh();
            }
            return match b {
                Builtin::Print => {
                    let v = self.fresh();
                    Ty::Fn(vec![v], Box::new(Ty::Unit))
                }
                Builtin::Show => {
                    let v = self.fresh();
                    Ty::Fn(vec![v], Box::new(Ty::Str))
                }
                Builtin::Int => Ty::Fn(vec![Ty::Float], Box::new(Ty::Int)),
                Builtin::Float => {
                    // `float` takes an int, a `Length` or a `Duration`: the constraint is asked for at the name.
                    let arg = self.fresh_need(Need {
                        constraint: Constraint::Conv,
                        from_scheme: false,
                        op: b.name(),
                        op_span: e.span.clone(),
                        at: e.span.clone(),
                        file: self.cur_file,
                    });
                    Ty::Fn(vec![arg], Box::new(Ty::Float))
                }
                Builtin::Px => Ty::Fn(vec![Ty::Float], Box::new(Ty::Length)),
                Builtin::Ms => Ty::Fn(vec![Ty::Int], Box::new(Ty::Duration)),
                Builtin::Len => {
                    let item = self.fresh();
                    Ty::Fn(vec![Ty::Array(Box::new(item))], Box::new(Ty::Int))
                }
                Builtin::Append => {
                    let item = self.fresh();
                    Ty::Fn(vec![Ty::Array(Box::new(item.clone())), item.clone()], Box::new(Ty::Array(Box::new(item))))
                }
                Builtin::Range => Ty::Fn(vec![Ty::Int, Ty::Int], Box::new(Ty::Range)),
                Builtin::Sort | Builtin::Min | Builtin::Max => {
                    // `forall a where ord a`: the constraint is asked for at the name (SPEC 6.5).
                    let item = self.fresh_need(Need {
                        constraint: Constraint::Ord,
                        from_scheme: false,
                        op: b.name(),
                        op_span: e.span.clone(),
                        at: e.span.clone(),
                        file: self.cur_file,
                    });
                    match b {
                        Builtin::Sort => {
                            Ty::Fn(vec![Ty::Array(Box::new(item.clone()))], Box::new(Ty::Array(Box::new(item))))
                        }
                        _ => Ty::Fn(vec![item.clone(), item.clone()], Box::new(item)),
                    }
                }
                Builtin::Assert => Ty::Fn(vec![Ty::Bool], Box::new(Ty::Unit)),
                Builtin::Panic => {
                    let v = self.fresh();
                    Ty::Fn(vec![Ty::Str], Box::new(v))
                }
                Builtin::Vec2 | Builtin::Vec3 | Builtin::Vec4 => unreachable!("a maker returns above"),
            };
        }
        // A pub item of an imported package with this name gets the fix `m.name`.
        let fixes = match self.pub_import_of(name) {
            Some(m) => vec![FixEdit {
                message: format!("write `{m}.{name}`"),
                loc: Loc::Own(self.cur_file),
                span: e.span.start..e.span.start,
                text: format!("{m}."),
            }],
            None => vec![],
        };
        self.push_marks(
            "E0201",
            format!("undefined name `{name}`"),
            e.span.clone(),
            vec![Mark { loc: Loc::Own(self.cur_file), span: e.span.clone(), msg: "not defined in this scope".into() }],
            vec![],
            fixes,
        );
        self.fresh()
    }

    /// The name of an import of the current file whose package has a `pub` item called `name`.
    fn pub_import_of(&self, name: &str) -> Option<String> {
        self.imports[self.cur_file].iter().find_map(|imp| {
            let export = self.exports.get(imp.target?)?.get()?;
            let named = export.names.get(name)?;
            (named.vis == Visibility::Pub).then(|| imp.name.clone())
        })
    }

    /// `base.name`: a `pub` item of an imported package (ADR 0007), or a field of a record (SPEC 6.3). A
    /// name that is an import, and not shadowed by a local, is a package; anything else is a value.
    /// `Enum.Name` or `pkg.Name` used as a value: a variant, with its constructor's type.
    fn variant_value(&mut self, e: &Expr, qual: Option<&Ident>, name: &Ident) -> Ty {
        match self.resolve_variant(qual, name) {
            Ok(Some((en, tag))) => {
                if self.shader_not_called(e, en.global, tag) {
                    return self.fresh();
                }
                self.res[e.id.0 as usize] = Some(Res::Variant { enum_id: en.global, tag });
                let scheme = en.variants[tag].scheme.clone();
                self.instantiate_foreign(&scheme)
            }
            _ => self.fresh(),
        }
    }

    fn member(&mut self, e: &Expr, base: &Expr, name: &Ident) -> Ty {
        if name.name.is_empty() {
            // `base.` without a name (ADR 0087). The name of an enum or a package is not a value: it is not checked.
            let known = match &base.kind {
                ExprKind::Name(n) => {
                    self.lookup_local(n).is_none()
                        && (self.enum_named(n).is_some() || self.imports[self.cur_file].iter().any(|i| i.name == *n))
                }
                _ => false,
            };
            if !known {
                self.expr(base);
            }
            return Ty::Error;
        }
        // `Option.Some`: a variant of an enum named by a bare name, unless a local or an item shadows it.
        if let ExprKind::Name(n) = &base.kind {
            if self.lookup_local(n).is_none() && self.top_in(self.cur_file, n).is_none() && self.enum_named(n).is_some()
            {
                let qual = Ident { name: n.clone(), span: base.span.clone() };
                return self.variant_value(e, Some(&qual), name);
            }
        }
        let import = match &base.kind {
            ExprKind::Name(n) if self.lookup_local(n).is_none() => {
                self.imports[self.cur_file].iter().find(|i| i.name == *n).cloned()
            }
            _ => None,
        };
        let Some(import) = import else {
            let bt = self.expr(base);
            return self.field_ty(bt, name, base.span.clone());
        };
        let base_name = import.name.clone();
        let Some(target) = import.target else {
            // The import did not resolve; that error is reported where the import is.
            return self.fresh();
        };
        let Some(export) = self.exports[target].get() else {
            return self.fresh();
        };
        let Some(named) = export.names.get(&name.name) else {
            // Not an item: a variant of an enum of the package (`pkg.Name`), or E0210.
            let qual = Ident { name: base_name.clone(), span: base.span.clone() };
            return self.variant_value(e, Some(&qual), name);
        };
        if named.vis != Visibility::Pub {
            let fix = match (named.vis, &named.vis_span) {
                (Visibility::Local, Some(vis)) => FixEdit {
                    message: "replace local with pub".into(),
                    loc: Loc::Other(target, named.file),
                    span: vis.clone(),
                    text: "pub".into(),
                },
                _ => FixEdit {
                    message: "write pub before the declaration".into(),
                    loc: Loc::Other(target, named.file),
                    span: named.item_start..named.item_start,
                    text: "pub ".into(),
                },
            };
            let mark = Mark {
                loc: Loc::Other(target, named.file),
                span: named.name_span.clone(),
                msg: format!("`{}` is declared here", name.name),
            };
            self.push_marks(
                "E0208",
                format!("`{}` is not pub", name.name),
                name.span.clone(),
                vec![mark],
                vec![],
                vec![fix],
            );
        }
        let scheme = named.scheme.clone();
        let global = named.global;
        let shared = named.shared;
        let reactive = named.reactive;
        let declared = Mark {
            loc: Loc::Other(target, named.file),
            span: named.name_span.clone(),
            msg: format!("`{}` is declared here", name.name),
        };
        let decode = named.decode;
        let offer = named.offer;
        self.read_state(&format!("{base_name}.{}", name.name), reactive, &e.span, declared);
        if let Some((_, form)) = self.vector_item(global).filter(|(_, form)| form.vector_only) {
            if !matches!(self.calling, Some((_, callee)) if callee == e.id) {
                // A function without a number form is only called: its vector form is chosen by the arguments (E0344).
                self.error(
                    "E0344",
                    format!("the size of the vector is not known here: `{}` is only called with a vector", form.name),
                    e.span.clone(),
                    vec![(
                        e.span.clone(),
                        format!(
                            "as a value, write a function that takes the vector: `fn(v: Vec2) math.{}(v) end`",
                            form.name
                        ),
                    )],
                );
                return self.fresh();
            }
        }
        self.res[e.id.0 as usize] = Some(Res::Item(global));
        if decode {
            self.decode_use(e);
        }
        if offer {
            self.offer_use(e);
        }
        if !shared {
            return self.foreign_use(&scheme, e.span.clone());
        }
        // A monomorphic let of another package: its variables become variables of this package, one
        // instance per item, so that all uses in this package agree on the type.
        if let Some(t) = self.shared.get(&global) {
            return t.clone();
        }
        let mut map = HashMap::new();
        for (v, cons) in &scheme.vars {
            let t = self.fresh();
            if let Ty::Var(nv) = t {
                self.cons[nv as usize] = cons.clone();
                self.levels[nv as usize] = 0;
            }
            map.insert(*v, t);
        }
        // The exported type is zonked, and its variables are numbered by the exporting package: it is
        // substituted structurally, without consulting this package's bindings.
        let ty = substitute_exported(&scheme.ty, &map);
        self.shared.insert(global, ty.clone());
        ty
    }

    // ----- annotate (SPEC 11.1) -----------------------------------------------------------------

    /// The insertions `kachel annotate` makes: for each function with an unannotated parameter or return type, the
    /// inferred types of those parts, and the `where` clause of the new constraints. Annotations that exist are
    /// not touched. Runs after every item is inferred.
    fn annotations(&mut self) -> Vec<AnnotationOut> {
        let items = self.items;
        let mut out = Vec::new();
        for i in 0..items.len() {
            let Item::Fn(f) = items[i] else {
                continue;
            };
            // A component without props has no props type to write (`component Name()`, ADR 0022).
            let no_props = f.component.as_ref().is_some_and(|c| c.props.is_empty());
            let missing: Vec<usize> =
                if no_props { Vec::new() } else { (0..f.params.len()).filter(|&k| f.params[k].ty.is_none()).collect() };
            // A component's `ret` is `Element`, implied by the header: it never gets a return type.
            if missing.is_empty() && f.ret.is_some() {
                continue;
            }
            let Some(scheme) = self.item_schemes[i].clone() else {
                continue;
            };
            let Ty::Fn(params, ret) = unalias(&self.zonk(&scheme.ty)) else {
                continue;
            };
            // A generic `float` argument needs the internal `conv` constraint, which cannot be written (ADR 0019).
            if scheme.vars.iter().any(|(_, needs)| needs.iter().any(|n| n.constraint == Constraint::Conv)) {
                continue;
            }
            let file = self.item_file[i];
            let mut namer =
                AnnNamer { taken: self.item_scope[i].iter().map(|(n, _)| n.clone()).collect(), ..AnnNamer::default() };
            let texts: Vec<String> = missing.iter().map(|&k| self.ann_text(&params[k], file, &mut namer)).collect();
            let ret_text = match f.ret {
                Some(_) => None,
                None => Some(self.ann_text(&ret, file, &mut namer)),
            };
            let mut clauses = Vec::new();
            for &v in &namer.order {
                let mut kinds: Vec<Constraint> = self.cons[v as usize].iter().map(|n| n.constraint).collect();
                kinds.sort();
                kinds.dedup();
                for kind in kinds {
                    clauses.push(format!("{} {}", kind.text(), namer.name_of(v)));
                }
            }
            // The grammar has no `where` clause for a component, so its props type is written only without constraints.
            if f.component.is_some() && !clauses.is_empty() {
                continue;
            }
            let mut edits = Vec::new();
            for (text, &k) in texts.iter().zip(&missing) {
                // A component's props type goes after the `}` of its props, before the `)` that `params_end` ends.
                let at = if f.component.is_some() { f.params_end - 1 } else { f.params[k].name.span.end };
                edits.push((at, format!(": {text}")));
            }
            if let Some(text) = ret_text {
                edits.push((f.params_end, format!(": {text}")));
            }
            if !clauses.is_empty() {
                match f.where_clause.last() {
                    Some(w) => edits.push((w.span.end, format!(", {}", clauses.join(", ")))),
                    None => edits.push((f.sig_end, format!(" where {}", clauses.join(", ")))),
                }
            }
            out.push(AnnotationOut { file, public: f.vis == Visibility::Pub, edits });
        }
        out
    }

    /// The source text of a type for an annotation: the names of rigid variables, the names `namer` gives the
    /// other variables, and enum names qualified as the file imports them.
    fn ann_text(&self, t: &Ty, file: usize, namer: &mut AnnNamer) -> String {
        match t {
            Ty::Int => "int".into(),
            Ty::Float => "float".into(),
            Ty::Length => "Length".into(),
            Ty::Duration => "Duration".into(),
            Ty::Color => "Color".into(),
            Ty::Vec(n) => format!("Vec{n}"),
            Ty::Regex => "Regex".into(),
            Ty::Bytes => "Bytes".into(),
            Ty::Time => "Time".into(),
            Ty::Element => "Element".into(),
            Ty::Str => "string".into(),
            Ty::Bool => "bool".into(),
            Ty::Unit => "()".into(),
            Ty::Fn(params, ret) => {
                let ps: Vec<String> = params.iter().map(|p| self.ann_text(p, file, namer)).collect();
                format!("fn({}) -> {}", ps.join(", "), self.ann_text(ret, file, namer))
            }
            Ty::Tuple(items) => {
                let parts: Vec<String> = items.iter().map(|i| self.ann_text(i, file, namer)).collect();
                format!("({})", parts.join(", "))
            }
            Ty::Record(fields, tail) => {
                let parts: Vec<String> =
                    fields.iter().map(|(label, t)| format!("{label}: {}", self.ann_text(t, file, namer))).collect();
                let mut text = parts.join(", ");
                if let Some(v) = tail {
                    let name = self.var_name(*v, true, namer);
                    text.push_str(if text.is_empty() { "| " } else { " | " });
                    text.push_str(&name);
                }
                format!("{{{text}}}")
            }
            Ty::Enum { id, name, args } => {
                let shown = self.enum_text(*id, name, file);
                if args.is_empty() {
                    return shown;
                }
                let parts: Vec<String> = args.iter().map(|a| self.ann_text(a, file, namer)).collect();
                format!("{shown}[{}]", parts.join(", "))
            }
            Ty::Alias { name, args, ty } => {
                if !namer.keep_alias {
                    return self.ann_text(ty, file, namer);
                }
                if args.is_empty() {
                    return name.clone();
                }
                let parts: Vec<String> = args.iter().map(|a| self.ann_text(a, file, namer)).collect();
                format!("{name}[{}]", parts.join(", "))
            }
            Ty::Array(item) => format!("[{}]", self.ann_text(item, file, namer)),
            Ty::Map(k, v) => format!("Map[{}, {}]", self.ann_text(k, file, namer), self.ann_text(v, file, namer)),
            Ty::Range => "Range".into(),
            Ty::Signal => "signal".into(),
            Ty::Error => "?".into(),
            Ty::Var(v) => self.var_name(*v, false, namer),
        }
    }

    /// The name of a variable in an annotation: a rigid variable keeps the name of its annotation.
    fn var_name(&self, v: u32, row: bool, namer: &mut AnnNamer) -> String {
        let name = match self.rigid.get(&v) {
            Some(info) => info.name.clone(),
            None => namer.name_for(v, row),
        };
        if !namer.seen.iter().any(|(x, _)| *x == v) {
            namer.seen.push((v, name.clone()));
        }
        name
    }

    /// The type as the queries show it: annotation syntax, aliases by name, and the `where` clause of its variables.
    fn typed_text(&self, t: &Ty, file: usize, namer: &mut AnnNamer) -> String {
        let text = self.ann_text(t, file, namer);
        let mut vars = Vec::new();
        self.free_vars(t, &mut vars);
        let mut clauses = Vec::new();
        for v in vars {
            let Some((_, name)) = namer.seen.iter().find(|(x, _)| *x == v).cloned() else {
                continue;
            };
            let mut kinds: Vec<Constraint> = self.cons[v as usize].iter().map(|n| n.constraint).collect();
            kinds.sort();
            kinds.dedup();
            for kind in kinds {
                clauses.push(format!("{} {name}", kind.text()));
            }
        }
        if clauses.is_empty() {
            text
        } else {
            format!("{text} where {}", clauses.join(", "))
        }
    }

    /// The query texts of one package: the type of every expression and binding (by node id), of every pattern
    /// that is not a binding, of every item and intrinsic, and the constructor type of every variant. The names
    /// of the variables are those of the item's signature, so one item uses one name per variable.
    fn texts(&self, asts: &[Arc<File>], enums: &[EnumExport]) -> Texts {
        let items = self.items;
        let mut texts = Texts {
            nodes: vec![None; self.types.len()],
            patterns: HashMap::new(),
            fields: HashMap::new(),
            items: vec![ItemText::default(); items.len()],
            intrinsics: Vec::new(),
        };
        for (i, item) in items.iter().enumerate() {
            let file = self.item_file[i];
            let mut namer = AnnNamer {
                taken: self.item_scope[i].iter().map(|(n, _)| n.clone()).collect(),
                keep_alias: true,
                ..AnnNamer::default()
            };
            // A `let` whose value is not generalised (a call) has no scheme, but a type.
            let ty = match (&self.item_schemes[i], item) {
                (Some(scheme), _) => Some(&scheme.ty),
                (None, Item::Let(_)) => Some(&self.item_tys[i]),
                (None, _) => None,
            };
            if let Some(ty) = ty {
                let ty = self.zonk(ty);
                texts.items[i].ty = Some(self.typed_text(&ty, file, &mut namer));
            }
            let mut visit = |v: Node| self.visit_text(&mut texts, v, file, &mut namer);
            visit_item(item, &mut visit);
        }
        for (file, ast) in asts.iter().enumerate() {
            for test in &ast.tests {
                let mut namer = AnnNamer { keep_alias: true, ..AnnNamer::default() };
                let mut visit = |v: Node| self.visit_text(&mut texts, v, file, &mut namer);
                visit_test(test, &mut visit);
            }
        }
        for s in self.intrinsic_schemes.iter() {
            let mut namer = AnnNamer { keep_alias: true, ..AnnNamer::default() };
            let ty = self.zonk(&s.ty);
            texts.intrinsics.push(self.typed_text(&ty, 0, &mut namer));
        }
        for en in enums {
            let index = en.global - self.base;
            for variant in en.variants.iter() {
                let mut namer = AnnNamer { keep_alias: true, ..AnnNamer::default() };
                let ty = self.zonk(&variant.scheme.ty);
                let text = self.typed_text(&ty, 0, &mut namer);
                texts.items[index].variants.push(text);
            }
        }
        texts
    }

    /// Adds the query text of one visited node (see `texts`).
    fn visit_text(&self, texts: &mut Texts, v: Node, file: usize, namer: &mut AnnNamer) {
        match v {
            Node::Stmt(_) => {}
            Node::Expr(e) => {
                self.node_text(texts, e.id, file, namer);
                let ExprKind::Member { base, .. } = &e.kind else { return };
                let base_ty = self.types[base.id.0 as usize].as_ref().map(|t| self.shallow(t));
                if let Some(Ty::Record(fields, _)) = base_ty.map(|t| self.zonk(&t)) {
                    let fields = fields.iter().map(|(l, t)| (l.clone(), self.typed_text(t, file, namer))).collect();
                    texts.fields.insert(base.id, fields);
                }
            }
            Node::Param(p) => self.node_text(texts, p.id, file, namer),
            Node::VarName(_, id) => self.node_text(texts, id, file, namer),
            Node::Pattern(Pattern::Bind { id, .. }) => self.node_text(texts, *id, file, namer),
            Node::Pattern(p) => {
                let span = p.span();
                if let Some(t) = self.pat_tys.get(&(file, span.start, span.end)).cloned() {
                    let t = self.zonk(&t);
                    let text = self.typed_text(&t, file, namer);
                    texts.patterns.insert((file, span.start, span.end), text);
                }
            }
        }
    }

    /// The type text of a node with a type in `types` (an expression, a binding or a parameter), by node id.
    fn node_text(&self, texts: &mut Texts, id: NodeId, file: usize, namer: &mut AnnNamer) {
        if let Some(t) = self.types[id.0 as usize].clone() {
            let t = self.zonk(&t);
            texts.nodes[id.0 as usize] = Some(self.typed_text(&t, file, namer));
        }
    }

    /// The name of an enum in a file: its own name, or `pkg.Name` for an enum of a package the file imports.
    fn enum_text(&self, id: usize, name: &str, file: usize) -> String {
        let own = self.own_enums.iter().any(|e| e.global == id);
        let prelude = self.prelude_export().is_some_and(|p| p.enums.iter().any(|e| e.global == id));
        if own || prelude {
            return name.to_string();
        }
        for imp in &self.imports[file] {
            let Some(target) = imp.target else {
                continue;
            };
            let found = self
                .exports
                .get(target)
                .and_then(OnceLock::get)
                .is_some_and(|x| x.enums.iter().any(|e| e.global == id));
            if found {
                return format!("{}.{name}", imp.name);
            }
        }
        name.to_string()
    }

    // ----- tuples and records -------------------------------------------------------------------

    /// The text of a span of the current file.
    fn text_of(&self, span: &Range<usize>) -> String {
        self.files[self.cur_file].text[span.clone()].to_string()
    }

    /// The type of an annotation. A repeated field of a record type is E0313 and a 1-tuple is E0108. A lower-case
    /// name is a rigid variable of the item (`ann_var`); an enum or alias is its type.
    fn ann(&mut self, t: &TypeExpr) -> Ty {
        match &t.kind {
            TypeKind::Tuple(items) => {
                if let [only] = items.as_slice() {
                    let inner = self.text_of(&only.span);
                    self.one_tuple(
                        t.span.clone(),
                        vec![("remove the parentheses and comma".into(), t.span.clone(), inner)],
                        "use the type itself, without the parentheses".into(),
                    );
                }
                Ty::Tuple(items.iter().map(|i| self.ann(i)).collect())
            }
            TypeKind::Record { fields, row } => {
                let names: Vec<&Ident> = fields.iter().map(|f| &f.name).collect();
                self.check_duplicates(&names, "a record type");
                let pairs = fields.iter().map(|f| (f.name.name.clone(), self.ann(&f.ty))).collect();
                let Ty::Record(sorted, _) = record_of(pairs) else {
                    unreachable!("record_of makes a record");
                };
                let tail = row.as_ref().map(|r| match self.ann_var(&r.name, &r.span, true) {
                    Ty::Var(v) => v,
                    _ => unreachable!("a row variable is a variable"),
                });
                Ty::Record(sorted, tail)
            }
            TypeKind::Fn(params, ret) => {
                let ps = params.iter().map(|p| self.ann(p)).collect();
                Ty::Fn(ps, Box::new(self.ann(ret)))
            }
            TypeKind::Var(name) => self.ann_var(name, &t.span, false),
            TypeKind::Named { qual, name, args } => self.ann_named(qual.as_ref(), name, args, &t.span),
            TypeKind::Array(item) => Ty::Array(Box::new(self.ann(item))),
            _ => ty_of(t),
        }
    }

    /// A lower-case name in an annotation. In an enum payload or an alias body it must be a parameter. In an item's
    /// annotations it is the item's rigid variable of that name, created at its first occurrence (SPEC 6.2).
    fn ann_var(&mut self, name: &str, span: &Range<usize>, row: bool) -> Ty {
        if let Some((_, t)) = self.type_env.iter().rev().find(|(n, _)| n == name) {
            return t.clone();
        }
        if let Some(closed) = self.closed {
            self.error(
                "E0215",
                format!("unknown type name `{name}`"),
                span.clone(),
                vec![(span.clone(), format!("a type parameter must be declared by {closed}"))],
            );
            return self.fresh();
        }
        if let Some((_, v)) = self.ann_scope.iter().find(|(n, _)| n == name) {
            return Ty::Var(*v);
        }
        let t = self.fresh();
        let Ty::Var(v) = t else { unreachable!("fresh makes a variable") };
        self.rigid.insert(
            v,
            RigidInfo {
                name: name.to_string(),
                row,
                file: self.cur_file,
                span: span.clone(),
                where_at: self.cur_where,
            },
        );
        self.ann_scope.push((name.to_string(), v));
        t
    }

    /// `Name[args]` or `pkg.Name[args]`: an enum, or an alias expanded with its arguments (SPEC 6.2). The argument
    /// count must match (E0315); an unknown name is E0215.
    fn ann_named(&mut self, qual: Option<&Ident>, name: &Ident, args: &[TypeExpr], span: &Range<usize>) -> Ty {
        let mut arg_tys: Vec<Ty> = args.iter().map(|a| self.ann(a)).collect();
        // `Map[k, v]` and `Range` are built-in types (M1 ticket #11); an unqualified name refers to them. A wrong
        // number of arguments is E0315, as for enums and aliases.
        if qual.is_none() && (name.name == "Map" || name.name == "Range") {
            let arity = if name.name == "Map" { 2 } else { 0 };
            if arg_tys.len() != arity {
                let plural = if arity == 1 { "argument" } else { "arguments" };
                self.error(
                    "E0315",
                    format!(
                        "wrong number of type arguments for `{}`: expected {arity}, found {}",
                        name.name,
                        arg_tys.len()
                    ),
                    span.clone(),
                    vec![(span.clone(), format!("{arity} {plural} expected"))],
                );
            }
            arg_tys.truncate(arity);
            while arg_tys.len() < arity {
                arg_tys.push(self.fresh());
            }
            if arity == 0 {
                return Ty::Range;
            }
            let v = arg_tys.pop().expect("two type arguments");
            let k = arg_tys.pop().expect("two type arguments");
            return Ty::Map(Box::new(k), Box::new(v));
        }
        let Some(found) = self.resolve_type_name(qual, name, span) else {
            return self.fresh();
        };
        if matches!(&found, TypeRef::Alias(al) if al.body == Some(Ty::Error)) {
            return Ty::Error;
        }
        let (what, arity) = match &found {
            TypeRef::Enum(en) => (en.name.clone(), en.arity),
            TypeRef::Alias(al) => (al.name.clone(), al.arity),
        };
        if arg_tys.len() != arity {
            let (n, m) = (arity, arg_tys.len());
            let plural = |k: usize| if k == 1 { "argument" } else { "arguments" };
            self.error(
                "E0315",
                format!("wrong number of type arguments for `{what}`: expected {n}, found {m}"),
                span.clone(),
                vec![(span.clone(), format!("{} {} expected", n, plural(n)))],
            );
        }
        arg_tys.truncate(arity);
        while arg_tys.len() < arity {
            arg_tys.push(self.fresh());
        }
        match found {
            TypeRef::Enum(en) => Ty::Enum { id: en.global, name: en.name.clone(), args: arg_tys },
            TypeRef::Alias(al) => {
                let body = al.body.clone().unwrap_or(Ty::Unit);
                let map: HashMap<u32, Ty> = al.params.iter().copied().zip(arg_tys.iter().cloned()).collect();
                let ty = substitute_exported(&body, &map);
                Ty::Alias { name: al.name.clone(), args: arg_tys, ty: Box::new(ty) }
            }
        }
    }

    /// Declares the constraints of a `where` clause on their variables (SPEC 6.5). `show` always holds and is
    /// not recorded.
    fn apply_where(&mut self, clause: &[WhereConstraint]) {
        for wc in clause {
            let Some(constraint) = constraint_of(&wc.class.name) else {
                continue;
            };
            if let Ty::Var(v) = self.ann_var(&wc.var.name, &wc.var.span, false) {
                self.push_need(
                    v,
                    Need {
                        constraint,
                        from_scheme: false,
                        op: "where clause",
                        op_span: wc.class.span.clone(),
                        at: wc.span.clone(),
                        file: self.cur_file,
                    },
                );
            }
        }
    }

    /// Declares the functions whose parameters and return type are all annotated (SPEC 6.2). Their declared
    /// scheme is known before inference, so every use, also inside their component, is at that type.
    fn declare_annotated(&mut self) {
        let items = self.items;
        for i in 0..items.len() {
            let Item::Fn(f) = items[i] else {
                continue;
            };
            if !fully_annotated(f) {
                continue;
            }
            self.cur_file = self.item_file[i];
            self.ann_scope.clear();
            self.cur_where = Some(where_spot(self.item_file[i], f));
            let params: Vec<Ty> =
                f.params.iter().map(|p| self.ann(p.ty.as_ref().expect("a fully annotated parameter"))).collect();
            let ret = self.ann(f.ret.as_ref().expect("a fully annotated return type"));
            self.apply_where(&f.where_clause);
            let ty = Ty::Fn(params, Box::new(ret));
            let mut vars = Vec::new();
            self.free_vars(&ty, &mut vars);
            let vars = vars.into_iter().map(|v| (v, self.cons[v as usize].clone())).collect();
            self.item_tys[i] = ty.clone();
            self.item_schemes[i] = Some(Scheme { vars, ty, decodes: Vec::new() });
            self.fully[i] = true;
            self.item_scope[i] = std::mem::take(&mut self.ann_scope);
            self.item_where[i] = self.cur_where.take();
        }
    }

    /// Whether `v` is a rigid variable of an annotation.
    fn is_rigid(&self, v: u32) -> bool {
        self.rigid.contains_key(&v)
    }

    /// Adds a constraint to a variable. A rigid variable must declare it (E0319): it is only checked here.
    fn need_on_var(&mut self, v: u32, need: &Need) -> Result<(), Clash> {
        if self.is_rigid(v) {
            if self.cons[v as usize].iter().any(|n| n.constraint == need.constraint) {
                return Ok(());
            }
            return Err(Clash::Undeclared(need.clone(), v));
        }
        self.push_need(v, need.clone());
        Ok(())
    }

    /// E0318: a rigid variable of an annotation would have to be a concrete type (or another rigid variable).
    /// The label is on the annotation that declares the variable.
    fn report_rigid(&mut self, v: u32, t: &Ty, reason: &Reason) {
        let info = self.rigid[&v].clone();
        let what = if info.row { "any set of fields" } else { "any type" };
        let shown = self.show(t);
        let message = format!("the annotation says `{}` can be {what}, but this requires {shown}", info.name);
        let mark = Mark {
            loc: Loc::Own(info.file),
            span: info.span.clone(),
            msg: format!("`{}` is declared here", info.name),
        };
        self.push_marks("E0318", message, reason.span.clone(), vec![mark], vec![], vec![]);
    }

    /// E0319: a rigid variable needs a constraint its annotation does not declare. The fix adds it to the
    /// `where` clause of the function (or starts one).
    fn report_undeclared(&mut self, need: &Need, v: u32, span: Range<usize>) {
        let info = self.rigid[&v].clone();
        let class = need.constraint.text();
        let message = format!("{} needs `{class}` here", info.name);
        let mut marks = Vec::new();
        marks.extend(need.required_by());
        marks.push(Mark {
            loc: Loc::Own(info.file),
            span: info.span.clone(),
            msg: format!("`{}` is declared here without `{class}`", info.name),
        });
        let mut fixes = Vec::new();
        if let Some(spot) = info.where_at {
            let (message, text) = if spot.extend {
                (format!("add `{class} {}` to the where clause", info.name), format!(", {class} {}", info.name))
            } else {
                (format!("add `where {class} {}`", info.name), format!(" where {class} {}", info.name))
            };
            fixes.push(FixEdit { message, loc: Loc::Own(spot.file), span: spot.at..spot.at, text });
        }
        self.push_marks("E0319", message, span, marks, vec![], fixes);
    }

    /// E0108: a tuple with one item. `fixes` make it an ordinary value; `note` says what to write instead.
    fn one_tuple(&mut self, whole: Range<usize>, fixes: Vec<(String, Range<usize>, String)>, note: String) {
        self.push("E0108", "there are no 1-tuples".into(), whole, vec![], vec![note], fixes);
    }

    /// E0313 for each field whose label already appeared in `names`. The first occurrence is labelled.
    fn check_duplicates(&mut self, names: &[&Ident], what: &str) {
        for (k, name) in names.iter().enumerate() {
            if let Some(first) = names[..k].iter().find(|n| n.name == name.name) {
                let label =
                    Mark { loc: Loc::Own(self.cur_file), span: first.span.clone(), msg: "first given here".into() };
                self.push_marks(
                    "E0313",
                    format!("duplicate field `{}` in {what}", name.name),
                    name.span.clone(),
                    vec![label],
                    vec![],
                    vec![],
                );
            }
        }
    }

    /// `(a, b, ...)`. A single item is a 1-tuple (E0108); the item is then taken as the value.
    fn tuple_expr(&mut self, e: &Expr, items: &[Expr]) -> Ty {
        let tys: Vec<Ty> = items.iter().map(|i| self.expr(i)).collect();
        if let [only] = items {
            self.one_tuple(
                e.span.clone(),
                vec![("remove the comma".into(), only.span.end..e.span.end, ")".into())],
                "write (x) for grouping or use the value itself".into(),
            );
            return tys[0].clone();
        }
        Ty::Tuple(tys)
    }

    /// `{x = a, y}`. Each field's value is bound to a variable of its own, so that a later error can point
    /// at the field; the record itself is bound to a variable that points at the literal.
    fn record_literal(&mut self, e: &Expr, fields: &[FieldInit]) -> Ty {
        let names: Vec<&Ident> = fields.iter().map(|f| &f.name).collect();
        self.check_duplicates(&names, "a record literal");
        let mut pairs = Vec::new();
        for f in fields {
            let vt = self.expr(&f.value);
            let v = self.fresh();
            let reason = Reason { span: f.name.span.start..f.value.span.end, origin: None, desc: "this field" };
            self.unify(&v, &vt, &reason);
            pairs.push((f.name.name.clone(), v));
        }
        let record = record_of(pairs);
        let t = self.fresh();
        self.unify(&t, &record, &Reason { span: e.span.clone(), origin: None, desc: "this record" });
        t
    }

    /// Whether a variant is `Shader` of the prelude's `Paint` (M7, ADR 0079).
    fn is_shader_variant(&self, enum_id: usize, tag: usize) -> bool {
        self.paint_variant_is(enum_id, tag, "Shader")
    }

    /// Whether a variant is the variant `name` of the prelude's `Paint` (M7, ADR 0079, #175).
    fn paint_variant_is(&self, enum_id: usize, tag: usize, name: &str) -> bool {
        self.prelude_export()
            .and_then(|p| p.enums.iter().find(|e| e.global == enum_id))
            .is_some_and(|en| en.name == "Paint" && en.variants.get(tag).is_some_and(|v| v.name == name))
    }

    fn is_shader_callee(&self, callee: &Expr) -> bool {
        match self.res[callee.id.0 as usize].clone() {
            Some(Res::Variant { enum_id, tag }) => self.is_shader_variant(enum_id, tag),
            _ => false,
        }
    }

    /// Whether the callee is the variant `Pixels`, which is never written: `Image(BYTES, OPTIONS)` makes it (M13, ADR 0106).
    fn is_pixels_callee(&self, callee: &Expr) -> bool {
        match self.res[callee.id.0 as usize].clone() {
            Some(Res::Variant { enum_id, tag }) => self.paint_variant_is(enum_id, tag, "Pixels"),
            _ => false,
        }
    }

    fn is_image_callee(&self, callee: &Expr) -> bool {
        match self.res[callee.id.0 as usize].clone() {
            Some(Res::Variant { enum_id, tag }) => self.paint_variant_is(enum_id, tag, "Image"),
            _ => false,
        }
    }

    /// Marks the expression that is the value of a `fit` option and, through the branches of an `if` and a `match`, the
    /// values of those branches (M7, ADR 0079, #175).
    fn mark_fit(&mut self, e: &Expr) {
        self.fit_values.insert(e.id);
        match &e.kind {
            ExprKind::If { then, els, .. } => {
                self.mark_fit_tail(then);
                if let Some(els) = els {
                    self.mark_fit(els);
                }
            }
            ExprKind::Block(block) => self.mark_fit_tail(block),
            ExprKind::Match { arms, .. } => {
                for arm in arms {
                    self.mark_fit(&arm.body);
                }
            }
            _ => {}
        }
    }

    /// The value of a block is its last expression statement (see `mark_fit`).
    fn mark_fit_tail(&mut self, block: &Block) {
        if let Some(Stmt::Expr(tail)) = block.stmts.last() {
            self.mark_fit(tail);
        }
    }

    /// `Image(PATH)` or `Image(PATH, OPTIONS)` (M7, ADR 0079, #175). The path is a string of any kind. A literal without
    /// interpolation is a fixed path: its picture is read and decoded once per analysis, and one that cannot be used is
    /// E0336 at the literal, with the reason. The options are a record literal written in the call (E0339 otherwise),
    /// checked as the options of the other paints (E0332 for an unknown one), and a negative `slice` is E0329. The
    /// value is a `Paint`.
    fn image_call(&mut self, e: &Expr, paint_ty: Ty, args: &[Expr]) -> Ty {
        let (path_arg, record) = match args {
            [path] => (path, None),
            [path, record] => (path, Some(record)),
            _ => {
                self.error(
                    "E0339",
                    "`Image` takes a path and an optional record: `Image(\"file.png\", {...})`".into(),
                    e.span.clone(),
                    vec![],
                );
                for a in args {
                    self.expr(a);
                }
                return paint_ty;
            }
        };
        self.image_calls.insert(e.id);
        let path_ty = self.expr(path_arg);
        // The first argument decides: `Bytes` makes a picture of pixels; anything else, or a type not known yet, is a path.
        let pixels = matches!(self.shallow(&path_ty), Ty::Bytes);
        if pixels {
            self.pixel_calls.insert(e.id);
        } else {
            let reason = Reason { span: path_arg.span.clone(), origin: None, desc: "this path" };
            self.unify(&Ty::Str, &path_ty, &reason);
        }
        let fixed = match &path_arg.kind {
            ExprKind::Str(parts) => match parts.as_slice() {
                [] => Some(String::new()),
                [StrPart::Text(text)] => Some(text.clone()),
                _ => None,
            },
            _ => None,
        };
        if let Some(path) = fixed.filter(|_| !pixels) {
            let picture = self.images.borrow_mut().get(self.shader_root, &path);
            if let Err(why) = picture {
                self.error("E0336", format!("the image `{path}` cannot be used: {why}"), path_arg.span.clone(), vec![]);
            }
        }
        let Some(record) = record else { return paint_ty };
        let ExprKind::Record(fields) = &record.kind else {
            self.error(
                "E0339",
                "the options of `Image` are a record literal: `{slice = 6px, fit = Cover}`".into(),
                record.span.clone(),
                vec![],
            );
            self.expr(record);
            return paint_ty;
        };
        if let Some(fit) = fields.iter().find(|f| f.name.name == "fit") {
            self.mark_fit(&fit.value);
        }
        // A `~` on `slice` glides like a length argument of a shader (#175): `paint[K].slice`.
        for f in fields.iter().filter(|f| f.name.name == "slice") {
            if matches!(f.value.kind, ExprKind::Motion { .. }) {
                self.motion_args.insert(f.value.id.0);
            }
        }
        let ty = self.options_literal(record, "Image", fields, elements::options_of("Paint", "Image").unwrap_or(&[]));
        self.types[record.id.0 as usize] = Some(ty);
        for f in fields.iter().filter(|f| f.name.name == "slice") {
            if is_negative_length(&f.value) {
                self.push(
                    "E0329",
                    "`slice` cannot be negative".into(),
                    f.value.span.clone(),
                    vec![(f.value.span.clone(), "a negative length".into())],
                    vec!["a slice is 0px or more".into()],
                    vec![],
                );
            }
        }
        paint_ty
    }

    /// `Shader` written without a call is E0339: a shader is made by `Shader(PATH, PARAMS)`. Returns whether it was
    /// reported: the value of such a name is then open, so no type error follows it.
    fn shader_not_called(&mut self, e: &Expr, enum_id: usize, tag: usize) -> bool {
        let called = matches!(self.calling, Some((_, callee)) if callee == e.id);
        if !called && self.is_shader_variant(enum_id, tag) {
            self.error(
                "E0339",
                "`Shader` is written as a call: `Shader(\"file.wgsl\", {...})`".into(),
                e.span.clone(),
                vec![],
            );
            return true;
        }
        if !called && self.paint_variant_is(enum_id, tag, "Pixels") {
            self.error(
                "E0339",
                "`Pixels` is made by `Image(BYTES, {...})`, not written as a variant".into(),
                e.span.clone(),
                vec![],
            );
            return true;
        }
        if !called && self.paint_variant_is(enum_id, tag, "Image") {
            self.error(
                "E0339",
                "`Image` is written as a call: `Image(\"file.png\", {...})`".into(),
                e.span.clone(),
                vec![],
            );
            return true;
        }
        false
    }

    /// The `ShaderArg` variant of a parameter whose value has the type `found`: an open type becomes the one the
    /// parameter takes (a `float` for `f32`). `Err` holds what the parameter takes and what was found.
    fn shader_arg(
        &mut self,
        ty: ParamTy,
        found: &Ty,
        span: &Range<usize>,
    ) -> Result<&'static str, (&'static str, String)> {
        let (open, accepted, takes): (Ty, Vec<(Ty, &'static str)>, &'static str) = match ty {
            ParamTy::F32 => {
                (Ty::Float, vec![(Ty::Float, "FloatArg"), (Ty::Length, "LengthArg")], "a float or a Length")
            }
            ParamTy::I32 => (Ty::Int, vec![(Ty::Int, "IntArg")], "an int"),
            ParamTy::U32 => (Ty::Bool, vec![(Ty::Bool, "BoolArg")], "a bool"),
            ParamTy::Color => (Ty::Color, vec![(Ty::Color, "ColorArg")], "a Color"),
            // A file has no vector parameters (`kachel-shader` refuses them): only generated code has these.
            ParamTy::Vec2 => (Ty::Vec(2), vec![(Ty::Vec(2), "Vec2Arg")], "a Vec2"),
            ParamTy::Vec3 => (Ty::Vec(3), vec![(Ty::Vec(3), "Vec3Arg")], "a Vec3"),
        };
        let shown = self.shallow(found);
        if matches!(shown, Ty::Var(_)) {
            let reason = Reason { span: span.clone(), origin: None, desc: "this parameter" };
            self.unify(&open, &shown, &reason);
            return Ok(accepted[0].1);
        }
        if shown == Ty::Error {
            return Ok(accepted[0].1);
        }
        match accepted.iter().find(|(t, _)| *t == shown) {
            Some((_, variant)) => Ok(variant),
            None => Err((takes, self.show(&shown))),
        }
    }

    /// `Shader(PATH)` or `Shader(PATH, PARAMS)` (M7, ADR 0079). The path is a string literal without interpolation; the
    /// file is read and checked once per analysis (E0336 at the path when it cannot be read; E0337 and E0340 in the
    /// file itself); the record is checked against the file's parameters (E0338). The value is a `Paint`. Every
    /// argument is checked in any case.
    fn shader_call(&mut self, e: &Expr, paint_ty: Ty, args: &[Expr], use_: Use) -> Ty {
        if args.first().is_some_and(|a| !matches!(a.kind, ExprKind::Str(_))) {
            return self.shader_function_call(e, paint_ty, args, use_);
        }
        let (path_arg, record, margin_arg) = match args {
            [path] => (path, None, None),
            [path, record] => (path, Some(record), None),
            [path, record, margin] if use_ == Use::Effect => (path, Some(record), Some(margin)),
            _ => {
                self.error(
                    "E0339",
                    "`Shader` takes a path and an optional record: `Shader(\"file.wgsl\", {...})`".into(),
                    e.span.clone(),
                    vec![],
                );
                for a in args {
                    self.expr(a);
                }
                return paint_ty;
            }
        };
        let margin = margin_arg.map_or(Some(()), |m| self.effect_margin(m));
        let path = match &path_arg.kind {
            ExprKind::Str(parts) => match parts.as_slice() {
                [] => Some(String::new()),
                [StrPart::Text(text)] => Some(text.clone()),
                _ => None,
            },
            _ => None,
        };
        let fields = match record.map(|r| &r.kind) {
            None => Some(None),
            Some(ExprKind::Record(fields)) => Some(Some(fields)),
            Some(_) => None,
        };
        let path_bad = path.is_none();
        let (Some(path), Some(fields)) = (path, fields) else {
            let at = if path_bad { path_arg.span.clone() } else { record.map_or(e.span.clone(), |r| r.span.clone()) };
            self.error(
                "E0339",
                "`Shader` takes a string literal path and a record literal: `Shader(\"file.wgsl\", {...})`".into(),
                at,
                vec![],
            );
            for a in args {
                self.expr(a);
            }
            return paint_ty;
        };

        let names: Vec<&Ident> = fields.into_iter().flatten().map(|f| &f.name).collect();
        self.check_duplicates(&names, "a shader record");
        let file = self.shaders.borrow_mut().get(self.shader_root, self.shader_root_display, &path, use_);
        let compiled = match file {
            Ok(compiled) => compiled,
            Err(fail) => {
                if let FileFail::Read(reason) = fail {
                    self.error(
                        "E0336",
                        format!("cannot read the shader file `{path}`: {reason}"),
                        path_arg.span.clone(),
                        vec![],
                    );
                }
                for field in fields.into_iter().flatten() {
                    self.expr(&field.value);
                }
                return paint_ty;
            }
        };

        let (arg_enum, arg_names) = self
            .prelude_export()
            .and_then(|p| p.enums.iter().find(|en| en.name == "ShaderArg"))
            .map(|en| (en.global, en.variants.iter().map(|v| v.name.clone()).collect::<Vec<_>>()))
            .expect("the prelude declares ShaderArg");
        let names: Vec<String> = compiled.params.iter().map(|p| p.name.clone()).collect();
        let mut ok = true;
        let mut chosen: Vec<Option<&'static str>> = vec![None; names.len()];
        let mut present = vec![false; names.len()];
        for field in fields.into_iter().flatten() {
            let field_name = field.name.name.clone();
            let index = names.iter().position(|n| *n == field_name);
            // A `~` on a float, Length or Color parameter glides (M7-07, ADR 0079); an int or a bool jumps, so its
            // `~` stays E0327.
            if let (Some(i), ExprKind::Motion { .. }) = (index, &field.value.kind) {
                if matches!(compiled.params[i].ty, ParamTy::F32 | ParamTy::Color) {
                    self.motion_args.insert(field.value.id.0);
                }
            }
            let found = self.expr(&field.value);
            match index {
                None => {
                    ok = false;
                    let close = elements::closest_name(&field_name, names.iter().map(String::as_str));
                    let mut notes = vec![if names.is_empty() {
                        "the shader takes no parameters".to_string()
                    } else {
                        format!("the parameters are {}", names.join(", "))
                    }];
                    notes.extend(close.map(|c| format!("did you mean `{c}`?")));
                    self.push(
                        "E0338",
                        format!("the shader has no parameter `{field_name}`"),
                        field.name.span.clone(),
                        vec![(field.name.span.clone(), "not a parameter".into())],
                        notes,
                        vec![],
                    );
                }
                Some(i) => {
                    present[i] = true;
                    let ty = compiled.params[i].ty;
                    match self.shader_arg(ty, &found, &field.value.span.clone()) {
                        Ok(variant) => chosen[i] = Some(variant),
                        Err((takes, found)) => {
                            ok = false;
                            self.error(
                                "E0338",
                                format!("parameter `{field_name}` takes {takes}, found {found}"),
                                field.value.span.clone(),
                                vec![],
                            );
                        }
                    }
                }
            }
        }
        if let Some(record) = record {
            self.types[record.id.0 as usize] = Some(Ty::Unit);
        }
        let missing: Vec<&str> = names.iter().zip(&present).filter(|(_, p)| !**p).map(|(n, _)| n.as_str()).collect();
        if !missing.is_empty() {
            ok = false;
            let at = record.map_or(e.span.clone(), |r| r.span.clone());
            self.error(
                "E0338",
                format!(
                    "the shader is missing the parameter{} {}",
                    if missing.len() == 1 { "" } else { "s" },
                    missing.join(", ")
                ),
                at,
                vec![],
            );
        }
        if !ok {
            return paint_ty;
        }
        if margin.is_none() {
            return paint_ty;
        }
        let args: Vec<(String, usize)> = names
            .into_iter()
            .zip(chosen)
            .map(|(name, variant)| {
                let variant = variant.expect("every parameter is chosen when the call is ok");
                (name, arg_names.iter().position(|n| n == variant).expect("the variant is in ShaderArg"))
            })
            .collect();
        self.shader_calls.insert(
            e.id,
            ShaderCall { path, args, arg_enum, use_, function: None, params: Vec::new(), callee: None, site: None },
        );
        paint_ty
    }

    /// The type of a field of the input of a shader function (ADR 0083): `pointer`, `pos` and `size` are
    /// `Vec2`, `scale` and `time` are `float`, and `content` (an effect only) is `fn(Vec2) -> Vec4`. `None` for another name.
    fn input_field_ty(label: &str) -> Option<Ty> {
        Some(match label {
            "pointer" | "pos" | "size" => Ty::Vec(2),
            "scale" | "time" => Ty::Float,
            "content" => Ty::Fn(vec![Ty::Vec(2)], Box::new(Ty::Vec(4))),
            _ => return None,
        })
    }

    /// The input of a shader function whose first parameter has no annotation: a record with no fields and an
    /// open row. A field the function reads is added with its known type (`field_ty`), so the function asks only for what
    /// it reads.
    fn shader_input(&mut self) -> Ty {
        let row = self.fresh_row();
        self.shader_rows.insert(row);
        Ty::Record(Vec::new(), Some(row))
    }

    /// Adds field `label` with its known input type to the open input record with row `row`.
    fn seed_input_field(&mut self, row: u32, label: &str, known: Ty, span: Range<usize>) -> Ty {
        let rest = self.fresh_row();
        self.shader_rows.insert(rest);
        let want = Ty::Record(vec![(label.to_string(), known.clone())], Some(rest));
        let have = Ty::Record(Vec::new(), Some(row));
        self.unify(&want, &have, &Reason { span, origin: None, desc: "this field of the shader input" });
        // The unification gives the input a new tail: that one is the open row of the input from now on.
        if let Ty::Record(_, Some(tail)) = self.shallow(&have) {
            self.shader_rows.insert(tail);
        }
        known
    }

    /// The input of a shader function at its call: every field of the record is a field of the input with the
    /// type the input has (`input_field_ty`); `content` is E0345 in a paint, and an unknown field or a wrong type is E0345
    /// naming the field. The open row is closed. Returns false after an error.
    fn check_input(
        &mut self,
        input: &Ty,
        name: &str,
        call: Range<usize>,
        decl: (Loc, Range<usize>),
        use_: Use,
    ) -> bool {
        let reason = Reason { span: call.clone(), origin: None, desc: "the input of the shader" };
        let at_decl = |msg: String| Mark { loc: decl.0, span: decl.1.clone(), msg };
        let (fields, tail) = match self.shallow(input) {
            Ty::Var(v) => {
                let closed = Ty::Record(Vec::new(), None);
                self.unify(&closed, &Ty::Var(v), &reason);
                return true;
            }
            Ty::Record(fields, tail) => (fields, tail),
            other => {
                let shown = self.show(&other);
                let label = format!("it takes {shown}, not an input record");
                self.push_marks(
                    "E0345",
                    format!("`{name}` takes its input as {shown}: the first parameter is the input of a shader"),
                    call,
                    vec![at_decl(label)],
                    vec![],
                    vec![],
                );
                return false;
            }
        };
        let mut ok = true;
        for (label, found) in &fields {
            if label == "content" && use_ == Use::Paint {
                ok = false;
                self.push_marks(
                    "E0345",
                    format!("`{name}` reads `content`, which exists only in an `effect`"),
                    call.clone(),
                    vec![at_decl("this function reads `content`".into())],
                    vec![],
                    vec![],
                );
                continue;
            }
            let Some(known) = Self::input_field_ty(label) else {
                ok = false;
                self.push_marks(
                    "E0345",
                    format!("`{name}` reads `{label}`, which is not a field of the input"),
                    call.clone(),
                    vec![at_decl("not a field of the input".into())],
                    vec!["the input has pointer, pos, scale, size and time".into()],
                    vec![],
                );
                continue;
            };
            if self.try_unify(&known, found, &reason).is_err() {
                ok = false;
                let shown = self.show(&self.shallow(found));
                self.push_marks(
                    "E0345",
                    format!("`{name}` reads `{label}` as {shown}, but the input's `{label}` is {}", self.show(&known)),
                    call.clone(),
                    vec![at_decl(format!("`{label}` has the wrong type"))],
                    vec![],
                    vec![],
                );
            }
        }
        if let Some(row) = tail {
            let closed = Ty::Record(Vec::new(), None);
            let _ = self.try_unify(&Ty::Var(row), &closed, &reason);
        }
        ok
    }

    /// `Shader(NAME)` or `Shader(NAME, PARAMS)` where NAME is a top-level function (ADR 0083, M8-07). The function takes
    /// `(input)` or `(input, p)` and returns a `Vec4` (E0345 at the function otherwise). Its input may read the fields
    /// of `input_fields` only; `content` is E0345 in a paint. Each field of the record is a parameter of `p` (E0338 for a
    /// missing or an unknown one, for a value that does not fit or that cannot go to the GPU). The function is instantiated
    /// at the call, so a generic one has an instance per call. A call that is not valid records no `ShaderCall`.
    fn shader_function_call(&mut self, e: &Expr, paint_ty: Ty, args: &[Expr], use_: Use) -> Ty {
        let (path_arg, record, margin_arg) = match args {
            [path] => (path, None, None),
            [path, record] => (path, Some(record), None),
            [path, record, margin] if use_ == Use::Effect => (path, Some(record), Some(margin)),
            _ => {
                self.error("E0339", SHADER_ARITY.into(), e.span.clone(), vec![]);
                for a in args {
                    self.expr(a);
                }
                return paint_ty;
            }
        };
        let margin = margin_arg.map_or(Some(()), |m| self.effect_margin(m));
        let path_ty = self.expr(path_arg);
        let function = match self.res[path_arg.id.0 as usize].clone() {
            Some(Res::Item(g)) if g < self.base || g - self.base >= self.items.len() => Some(g),
            Some(Res::Item(g)) if matches!(self.items[g - self.base], Item::Fn(_)) => Some(g),
            _ => None,
        };
        if *self.seen(&path_ty) == Ty::Error || self.is_skipped(&self.text_of(&path_arg.span)) {
            if let Some(record) = record {
                self.expr(record);
            }
            return paint_ty;
        }
        let shape = match (function, self.shallow(&path_ty)) {
            (Some(function), Ty::Fn(params, ret)) => Some((function, params, *ret)),
            _ => None,
        };
        let Some((function, params, ret)) = shape else {
            // An undefined name is E0201 already.
            let undefined = matches!(path_arg.kind, ExprKind::Name(_)) && self.res[path_arg.id.0 as usize].is_none();
            if !undefined {
                self.error("E0339", SHADER_NOT_FUNCTION.into(), path_arg.span.clone(), vec![]);
            }
            if let Some(record) = record {
                self.expr(record);
            }
            return paint_ty;
        };
        // The name as written: `gloss`, or `pkg.gloss` for a function of another package.
        let name = match &path_arg.kind {
            ExprKind::Name(n) => n.clone(),
            ExprKind::Member { base, name } => match &base.kind {
                ExprKind::Name(pkg) => format!("{pkg}.{}", name.name),
                _ => name.name.clone(),
            },
            _ => String::new(),
        };
        // The function's name, which can be in another file of the package.
        let decl_at = if function >= self.base && function - self.base < self.items.len() {
            let item = function - self.base;
            (Loc::Own(self.item_file[item]), name_span(&self.items[item]))
        } else {
            (Loc::Own(self.cur_file), path_arg.span.clone())
        };
        if *self.seen(&ret) == Ty::Error {
            // The function has a syntax error (ADR 0087).
            if let Some(record) = record {
                self.expr(record);
            }
            return paint_ty;
        }
        let not_shader =
            format!("`{name}` is no shader function: a shader takes `(input)` or `(input, p)` and returns a Vec4");
        if !matches!(params.len(), 1 | 2) || !self.returns_vec4(&ret, &path_arg.span) {
            let label = if matches!(params.len(), 1 | 2) {
                let shown = self.shallow(&ret);
                format!("it returns a {}", self.show(&shown))
            } else {
                format!("it takes {} parameters", params.len())
            };
            let mark = Mark { loc: decl_at.0, span: decl_at.1, msg: label };
            self.push_marks("E0345", not_shader, path_arg.span.clone(), vec![mark], vec![], vec![]);
            if let Some(record) = record {
                self.expr(record);
            }
            return paint_ty;
        }

        // The input (ADR 0083, point 2): each field of the function's input record must be a field of the input
        // with its known type; an open row is closed, so the call asks for no more than the function reads.
        let input_ok = self.check_input(&params[0], &name, path_arg.span.clone(), decl_at.clone(), use_);
        if !input_ok {
            if let Some(record) = record {
                self.expr(record);
            }
            return paint_ty;
        }

        // The parameters: the fields the function reads from `p` (ADR 0083, point 3).
        let expected: Vec<(String, Ty)> = match params.get(1).map(|p| self.shallow(p)) {
            Some(Ty::Record(fields, _)) => fields,
            _ => Vec::new(),
        };
        let names: Vec<String> = expected.iter().map(|(n, _)| n.clone()).collect();
        let fields: Vec<&FieldInit> = match record.map(|r| &r.kind) {
            None => Vec::new(),
            Some(ExprKind::Record(fields)) => fields.iter().collect(),
            Some(_) => {
                self.error("E0339", SHADER_ARITY.into(), record.map_or(e.span.clone(), |r| r.span.clone()), vec![]);
                return paint_ty;
            }
        };
        let idents: Vec<&Ident> = fields.iter().map(|f| &f.name).collect();
        self.check_duplicates(&idents, "a shader record");
        let mut ok = true;
        let mut present = vec![false; expected.len()];
        let mut chosen: Vec<(String, Ty)> = Vec::new();
        for field in &fields {
            let label = field.name.name.clone();
            let index = expected.iter().position(|(n, _)| *n == label);
            let want = index.map(|i| self.shallow(&expected[i].1));
            if let (Some(Ty::Float | Ty::Length | Ty::Color | Ty::Vec(4)), ExprKind::Motion { .. }) =
                (&want, &field.value.kind)
            {
                self.motion_args.insert(field.value.id.0);
            }
            let found = self.expr(&field.value);
            // A `~` glides a float, a `Length` or a `Color` argument, as for a file; a vector jumps, so `~` on a
            // vector argument is E0327 (a vector parameter is also a `Vec4` for a colour, which does glide).
            if let ExprKind::Motion { .. } = field.value.kind {
                if matches!(*self.seen(&found), Ty::Vec(_)) {
                    self.push(
                        "E0327",
                        format!("`{label}` is a vector, and `~` does not animate a vector parameter"),
                        field.value.span.clone(),
                        vec![(field.value.span.clone(), "a vector does not glide".into())],
                        vec!["a `Color` glides; a vector jumps: write the value without `~`".into()],
                        vec![],
                    );
                }
            }
            let Some(i) = index else {
                ok = false;
                let close = elements::closest_name(&label, names.iter().map(String::as_str));
                let mut notes = vec![if names.is_empty() {
                    "the shader takes no parameters".to_string()
                } else {
                    format!("the parameters are {}", names.join(", "))
                }];
                notes.extend(close.map(|c| format!("did you mean `{c}`?")));
                self.push(
                    "E0338",
                    format!("the shader has no parameter `{label}`"),
                    field.name.span.clone(),
                    vec![(field.name.span.clone(), "not a parameter".into())],
                    notes,
                    vec![],
                );
                continue;
            };
            present[i] = true;
            let want_ty = expected[i].1.clone();
            let takes = takes_text(want.as_ref().unwrap_or(&Ty::Float));
            let shown = self.shallow(&found);
            let fits = match &shown {
                Ty::Error => true,
                _ if want == Some(Ty::Error) => true,
                Ty::Var(_) => {
                    let w = self.shallow(&want_ty);
                    let target = if matches!(w, Ty::Var(_)) { Ty::Float } else { w };
                    let reason = Reason { span: field.value.span.clone(), origin: None, desc: "this parameter" };
                    self.unify(&target, &found, &reason);
                    if matches!(want.as_ref(), Some(Ty::Var(_))) {
                        self.unify(&want_ty, &target, &reason);
                    }
                    true
                }
                _ => match Self::gpu_type(&shown) {
                    Some(m) => {
                        let w = self.shallow(&want_ty);
                        if matches!(w, Ty::Var(_)) {
                            let reason =
                                Reason { span: field.value.span.clone(), origin: None, desc: "this parameter" };
                            self.unify(&w, &m, &reason);
                            true
                        } else {
                            // A parameter written as `Length` or `Color` takes a value of that type, not one of its
                            // GPU type.
                            w == m || (matches!(w, Ty::Length | Ty::Color) && w == shown)
                        }
                    }
                    None => false,
                },
            };
            if !fits {
                ok = false;
                let mut notes = Vec::new();
                if Self::gpu_type(&shown).is_none() {
                    notes.push(format!("a {} cannot be passed to a shader", self.show(&shown)));
                } else if matches!(want, Some(Ty::Record(..))) {
                    // The function reads components (`p.tint.rgb`) of a parameter whose type it does not know.
                    if let Some(gpu) = Self::gpu_type(&shown) {
                        notes.push(format!("write the type in the function: `p: {{{label}: {}}}`", self.show(&gpu)));
                    }
                }
                self.push(
                    "E0338",
                    format!("parameter `{label}` takes {takes}, found {}", self.show(&shown)),
                    field.value.span.clone(),
                    vec![],
                    notes,
                    vec![],
                );
            } else {
                chosen.push((label, found));
            }
        }
        if let Some(record) = record {
            self.types[record.id.0 as usize] = Some(Ty::Unit);
        }
        let missing: Vec<&str> =
            expected.iter().zip(&present).filter(|(_, p)| !**p).map(|((n, _), _)| n.as_str()).collect();
        if !missing.is_empty() {
            ok = false;
            let at = record.map_or(e.span.clone(), |r| r.span.clone());
            self.error(
                "E0338",
                format!(
                    "the shader is missing the parameter{} {}",
                    if missing.len() == 1 { "" } else { "s" },
                    missing.join(", ")
                ),
                at,
                vec![],
            );
        }
        if !ok || margin.is_none() {
            return paint_ty;
        }
        let (arg_enum, arg_names) = self
            .prelude_export()
            .and_then(|p| p.enums.iter().find(|en| en.name == "ShaderArg"))
            .map(|en| (en.global, en.variants.iter().map(|v| v.name.clone()).collect::<Vec<_>>()))
            .expect("the prelude declares ShaderArg");
        let args: Vec<(String, usize)> = chosen
            .iter()
            .map(|(label, found)| {
                let variant = shader_arg_variant(&self.shallow(found));
                (label.clone(), arg_names.iter().position(|n| n == variant).expect("the variant is in ShaderArg"))
            })
            .collect();
        // The parameters are the GPU types the function takes, in its record's order (a `Length` argument is a
        // `float` for a `float` parameter; the value's own type stays in `args`). The function's `p` is the record of them,
        // so a generic `p` is fixed by the call (B2).
        // A parameter written as `Length` or `Color` keeps that type in the function's `p` (ADR 0083); the GPU takes it
        // as a float or as four of them.
        let takes: Vec<(String, Ty)> = expected
            .iter()
            .map(|(n, t)| {
                let t = self.shallow(t);
                let kept = matches!(t, Ty::Length | Ty::Color);
                (n.clone(), if kept { t } else { Self::gpu_type(&t).unwrap_or(Ty::Float) })
            })
            .collect();
        if params.len() == 2 {
            let reason = Reason { span: e.span.clone(), origin: None, desc: "the parameters of the shader" };
            self.unify(&params[1], &Ty::Record(takes.clone(), None), &reason);
        }
        let callee = Some(Ty::Fn(params.clone(), Box::new(ret.clone())));
        let (file, text) = self.source(Loc::Own(self.cur_file));
        let site = Some((file.to_string(), kachel_diag::span_of(text, e.span.clone())));
        self.shader_calls.insert(
            e.id,
            ShaderCall {
                path: format!("fn {name}"),
                args,
                arg_enum,
                use_,
                function: Some(function),
                params: takes,
                callee,
                site,
            },
        );
        paint_ty
    }

    /// Whether a shader function's result is a `Vec4`, fixing an open result to it. Otherwise it is no shader.
    fn returns_vec4(&mut self, ret: &Ty, at: &Range<usize>) -> bool {
        match self.shallow(ret) {
            Ty::Vec(4) => true,
            Ty::Var(_) => {
                let reason = Reason { span: at.clone(), origin: None, desc: "the result of the shader" };
                self.unify(&Ty::Vec(4), ret, &reason);
                true
            }
            _ => false,
        }
    }

    /// The type a value of a call has as the function's parameter (ADR 0083, point 4): `float` and `Length` are a
    /// `float`, `Color` a `Vec4`. `None` for a type that cannot go to the GPU.
    fn gpu_type(found: &Ty) -> Option<Ty> {
        match found {
            Ty::Float | Ty::Length => Some(Ty::Float),
            Ty::Int => Some(Ty::Int),
            Ty::Bool => Some(Ty::Bool),
            Ty::Color => Some(Ty::Vec(4)),
            Ty::Vec(n) => Some(Ty::Vec(*n)),
            _ => None,
        }
    }

    /// The record `{margin = LENGTH}` of an effect's `Shader(PATH, PARAMS, {...})` (#174): its one option, a length of
    /// 0px or
    /// more (E0329 for a negative literal, E0332 for any other option, E0339 for a value that is not a record literal).
    /// `None` when it is not valid; every field is still checked.
    fn effect_margin(&mut self, arg: &Expr) -> Option<()> {
        let ExprKind::Record(fields) = &arg.kind else {
            if self.is_error_node(arg) {
                return None;
            }
            self.error(
                "E0339",
                "the options of an effect are a record literal: `{margin = 12px}`".into(),
                arg.span.clone(),
                vec![],
            );
            self.expr(arg);
            return None;
        };
        let mut margin = Some(());
        for f in fields {
            if f.name.name != "margin" {
                self.push(
                    "E0332",
                    format!("`Shader` has no option `{}`", f.name.name),
                    f.name.span.clone(),
                    vec![(f.name.span.clone(), "not an option".into())],
                    vec!["the one option of an effect is `margin`".into()],
                    vec![],
                );
                self.expr(&f.value);
                margin = None;
                continue;
            }
            if is_negative_length(&f.value) {
                self.push(
                    "E0329",
                    "`margin` cannot be negative".into(),
                    f.value.span.clone(),
                    vec![(f.value.span.clone(), "a negative length".into())],
                    vec!["an effect's margin is 0px or more".into()],
                    vec![],
                );
                margin = None;
            }
            let t = self.expr(&f.value);
            let reason = Reason { span: f.value.span.clone(), origin: None, desc: "this option" };
            self.unify(&Ty::Length, &t, &reason);
        }
        self.types[arg.id.0 as usize] = Some(Ty::Unit);
        margin
    }

    /// The value of an element's `effect` prop (#174): a `Shader(PATH, PARAMS)` call, marked as an effect before its
    /// callee is
    /// checked, so that `call` checks it with the effect's use.
    fn effect_prop(&mut self, value: &Expr, ty: &Ty) {
        self.mark_effect_calls(value);
        let t = self.expr(value);
        let reason = Reason { span: value.span.clone(), origin: None, desc: value_desc(value) };
        self.unify(ty, &t, &reason);
    }

    /// The options of a call's callee when it is a variant of a prelude enum that takes options (M6, ADR 0076): the
    /// variant's
    /// name and its options.
    fn options_callee(&self, callee: &Expr) -> Option<(String, &'static [(&'static str, elements::OptionDefault)])> {
        let Some(Res::Variant { enum_id, tag }) = self.res[callee.id.0 as usize].clone() else { return None };
        let en = self.prelude_export()?.enums.iter().find(|e| e.global == enum_id)?;
        let variant = en.variants.get(tag)?;
        let options = elements::options_of(&en.name, &variant.name)?;
        Some((variant.name.clone(), options))
    }

    /// A record literal written directly as the argument of an options variant (M6, ADR 0076). The fields it leaves out
    /// get
    /// their defaults, recorded in `filled`; a field the options do not have is E0332 and is not part of the type.
    fn options_literal(
        &mut self,
        e: &Expr,
        variant: &str,
        fields: &[FieldInit],
        options: &[(&str, elements::OptionDefault)],
    ) -> Ty {
        let names: Vec<&Ident> = fields.iter().map(|f| &f.name).collect();
        self.check_duplicates(&names, "a record literal");
        let option_names: Vec<&str> = options.iter().map(|(n, _)| *n).collect();
        let mut pairs = Vec::new();
        for f in fields {
            let vt = self.expr(&f.value);
            if !option_names.contains(&f.name.name.as_str()) {
                let list = option_names.join(", ");
                let notes = vec![format!("the options are {list}")];
                let close = elements::closest_name(&f.name.name, option_names.iter().copied());
                let notes = notes.into_iter().chain(close.map(|c| format!("did you mean `{c}`?"))).collect();
                self.push(
                    "E0332",
                    format!("`{variant}` has no option `{}`", f.name.name),
                    f.name.span.clone(),
                    vec![(f.name.span.clone(), "not an option".into())],
                    notes,
                    vec![],
                );
                continue;
            }
            let v = self.fresh();
            let reason = Reason { span: f.name.span.start..f.value.span.end, origin: None, desc: "this field" };
            self.unify(&v, &vt, &reason);
            pairs.push((f.name.name.clone(), v));
        }
        let mut filled = Vec::new();
        for (name, default) in options {
            if fields.iter().any(|f| f.name.name == *name) {
                continue;
            }
            let ty = match default {
                elements::OptionDefault::Length(_) => Ty::Length,
                elements::OptionDefault::Color(_) => Ty::Color,
                elements::OptionDefault::Variant { enum_name, .. } => {
                    let en = self.prelude_export().and_then(|p| p.enums.iter().find(|e| e.name == *enum_name));
                    let en = en.expect("the prelude declares the enum of an option default");
                    Ty::Enum { id: en.global, name: en.name.clone(), args: Vec::new() }
                }
            };
            pairs.push((name.to_string(), ty));
            filled.push((name.to_string(), *default));
        }
        self.filled.insert(e.id, filled);
        let record = record_of(pairs);
        let t = self.fresh();
        self.unify(&t, &record, &Reason { span: e.span.clone(), origin: None, desc: "this record" });
        t
    }

    /// `{base with x = v}`: the fields must exist in `base` and keep their types (E0312, E0314). The result
    /// has the type of `base`.
    fn record_update(&mut self, base: &Expr, fields: &[FieldInit]) -> Ty {
        let bt = self.expr(base);
        let names: Vec<&Ident> = fields.iter().map(|f| &f.name).collect();
        self.check_duplicates(&names, "a record update");
        for f in fields {
            let ft = self.field_ty(bt.clone(), &f.name, base.span.clone());
            let vt = self.expr(&f.value);
            self.update_field(&f.name, &ft, &vt, &f.value);
        }
        bt
    }

    /// The new value of an updated field must have the field's type (E0314).
    fn update_field(&mut self, name: &Ident, ft: &Ty, vt: &Ty, value: &Expr) {
        let reason = Reason {
            span: value.span.clone(),
            origin: Some((name.span.clone(), "this field")),
            desc: value_desc(value),
        };
        let Err(clash) = self.try_unify(ft, vt, &reason) else {
            return;
        };
        match clash {
            Clash::Mismatch(..) => {
                let from = self.show(ft);
                let to = self.show(vt);
                let labels = self.chain(ft);
                self.push_marks(
                    "E0314",
                    format!("update changes the type of `{}` from {from} to {to}", name.name),
                    value.span.clone(),
                    labels,
                    vec![],
                    vec![],
                );
            }
            other => self.report_clash(other, ft, vt, &reason),
        }
    }

    /// A component or a swizzle of a vector (ADR 0084): one letter is a `float`, two to four letters are a vector. The
    /// letters are `x y z w`, and only those the vector has (E0341).
    fn vector_field(&mut self, n: u8, name: &Ident) -> Ty {
        let letters: Vec<char> = name.name.chars().collect();
        let index = |c: char| "xyzw".find(c).filter(|i| *i < usize::from(n));
        if let Some(bad) = letters.iter().find(|c| index(**c).is_none()) {
            let has: String =
                "xyzw".chars().take(usize::from(n)).map(|c| format!("`{c}`")).collect::<Vec<_>>().join(", ");
            self.error(
                "E0341",
                format!("`Vec{n}` has no component `{bad}`"),
                name.span.clone(),
                vec![(
                    name.span.clone(),
                    format!(
                        "the components of `Vec{n}` are {has}; a swizzle repeats or reorders them, of 1 to 4 letters"
                    ),
                )],
            );
            return self.fresh();
        }
        match letters.len() {
            1 => Ty::Float,
            k @ 2..=4 => Ty::Vec(k as u8),
            _ => {
                self.error(
                    "E0341",
                    format!("`.{}` is not a component or a swizzle of `Vec{n}`", name.name),
                    name.span.clone(),
                    vec![(name.span.clone(), "a swizzle has 1 to 4 letters, such as `.x` or `.xy`".into())],
                );
                self.fresh()
            }
        }
    }

    /// The type of field `name` of a value of type `base` (`base.name`, SPEC 6.3). A record without the field
    /// is E0312, and a value that is not a record is E0301. A record with a row variable, or a type not known
    /// yet, gets the field in its row.
    fn field_ty(&mut self, base: Ty, name: &Ident, base_span: Range<usize>) -> Ty {
        if name.name.is_empty() {
            // `base.` without a name (ADR 0087).
            return Ty::Error;
        }
        match self.shallow(&base) {
            Ty::Error => return Ty::Error,
            Ty::Vec(n) => return self.vector_field(n, name),
            Ty::Record(fields, _) => {
                if let Some((_, t)) = fields.iter().find(|(l, _)| *l == name.name) {
                    return t.clone();
                }
            }
            Ty::Var(_) => {}
            other => {
                let shown = self.show(&other);
                self.error(
                    "E0301",
                    format!("expected a record with field `{}`, found {shown}", name.name),
                    base_span,
                    vec![],
                );
                return self.fresh();
            }
        }
        if let Ty::Record(fields, Some(row)) = self.shallow(&base) {
            if self.shader_rows.contains(&row) && !fields.iter().any(|(l, _)| *l == name.name) {
                if let Some(known) = Self::input_field_ty(&name.name) {
                    return self.seed_input_field(row, &name.name, known, name.span.clone());
                }
            }
        }
        let field = self.fresh();
        let row = self.fresh_row();
        let expected = Ty::Record(vec![(name.name.clone(), field.clone())], Some(row));
        self.unify(&expected, &base, &Reason { span: name.span.clone(), origin: None, desc: "this field access" });
        field
    }

    /// Declares the names of a pattern of a `let` whose value has type `t` (SPEC 4). A tuple pattern needs a
    /// tuple of the same length; a record pattern needs a record with at least its fields (SPEC 4).
    /// Checks a pattern against the type `t` of the value it matches, and declares the names it binds. Returns the
    /// pattern in the form the exhaustiveness check uses (bindings are wildcards there).
    fn bind_pattern(&mut self, p: &Pattern, t: Ty) -> Pat {
        if !matches!(p, Pattern::Bind { .. }) {
            let span = p.span();
            self.pat_tys.insert((self.cur_file, span.start, span.end), t.clone());
        }
        match p {
            Pattern::Error { span } => {
                self.unresolved_pattern = true;
                self.demote(&t);
                // It can declare any name: a local without a name stands for it (`is_skipped`).
                if let Some(scope) = self.scopes.last_mut() {
                    scope.push(Local {
                        name: String::new(),
                        id: NodeId(0),
                        ty: Ty::Error,
                        scheme: None,
                        mutable: false,
                        let_kw: None,
                        decl: span.clone(),
                        destructured: true,
                    });
                }
                Pat::Wild
            }
            Pattern::Wild { .. } => {
                self.demote(&t);
                Pat::Wild
            }
            Pattern::Lit { value, span } => {
                let (lit_ty, pat) = match value {
                    LitValue::Int(n) => (Ty::Int, Pat::Lit(n.to_string())),
                    LitValue::Str(s) => (Ty::Str, Pat::Lit(format!("{s:?}"))),
                    LitValue::Bool(b) => {
                        (Ty::Bool, Pat::Ctor { enum_id: BOOL, tag: usize::from(*b), args: Vec::new() })
                    }
                };
                self.unify(&t, &lit_ty, &Reason { span: span.clone(), origin: None, desc: "this pattern" });
                pat
            }
            Pattern::Variant { qual, name, args, id, span } => {
                self.variant_pattern(qual.as_ref(), name, args, *id, span, t)
            }
            Pattern::Bind { name, id } => {
                self.demote(&t);
                self.declare_local(Local {
                    name: name.name.clone(),
                    id: *id,
                    ty: t,
                    scheme: None,
                    mutable: false,
                    let_kw: None,
                    decl: name.span.clone(),
                    destructured: true,
                });
                Pat::Wild
            }
            Pattern::Tuple { items, span } => {
                if let [only] = items.as_slice() {
                    let inner = self.text_of(&only.span());
                    self.one_tuple(
                        span.clone(),
                        vec![("remove the parentheses and comma".into(), span.clone(), inner)],
                        "use the pattern itself, without the parentheses".into(),
                    );
                }
                let shape: Vec<Ty> = items.iter().map(|_| self.fresh()).collect();
                let reason = Reason { span: span.clone(), origin: None, desc: "this pattern" };
                self.unify(&Ty::Tuple(shape.clone()), &t, &reason);
                let subs = items.iter().zip(shape).map(|(item, v)| self.bind_pattern(item, v)).collect();
                Pat::Tuple(subs)
            }
            Pattern::Record { fields, span } => {
                let names: Vec<&Ident> = fields.iter().map(|f| &f.name).collect();
                self.check_duplicates(&names, "a record pattern");
                // A pattern on the input of a shader function gives its fields their known types.
                let input_row = matches!(self.shallow(&t), Ty::Record(_, Some(r)) if self.shader_rows.contains(&r));
                let mut vars: Vec<Ty> = Vec::new();
                for f in fields {
                    let known = if input_row { Self::input_field_ty(&f.name.name) } else { None };
                    vars.push(match known {
                        Some(k) => k,
                        None => self.fresh(),
                    });
                }
                let labelled = fields.iter().zip(&vars).map(|(f, v)| (f.name.name.clone(), v.clone())).collect();
                let Ty::Record(sorted, _) = record_of(labelled) else {
                    unreachable!("record_of makes a record");
                };
                let row = self.fresh_row();
                let shape = Ty::Record(sorted, Some(row));
                self.unify(&shape, &t, &Reason { span: span.clone(), origin: None, desc: "this pattern" });
                if input_row {
                    if let Ty::Record(_, Some(tail)) = self.shallow(&t) {
                        self.shader_rows.insert(tail);
                    }
                }
                let subs = fields
                    .iter()
                    .zip(vars)
                    .map(|(f, v)| (f.name.name.clone(), self.bind_pattern(&f.pattern, v)))
                    .collect();
                Pat::Record(subs)
            }
        }
    }

    /// A variant pattern: its enum type, the payload patterns checked against the payload types (E0403 if the
    /// number differs), and the resolution recorded at the pattern's node (for the IR).
    #[allow(clippy::too_many_arguments)]
    fn variant_pattern(
        &mut self,
        qual: Option<&Ident>,
        name: &Ident,
        args: &[Pattern],
        id: NodeId,
        span: &Range<usize>,
        t: Ty,
    ) -> Pat {
        let resolved = self.resolve_variant(qual, name);
        let Ok(Some((en, tag))) = resolved else {
            // Unknown or erroneous: the payload still declares its names, so that later uses are not reported too.
            // The pattern is then a wildcard, which the match check must not take for a real one.
            self.unresolved_pattern = true;
            if let Ok(None) = resolved {
                self.error(
                    "E0201",
                    format!("undefined name `{}`", name.name),
                    name.span.clone(),
                    vec![(name.span.clone(), "not a variant of any enum in scope".into())],
                );
            }
            for a in args {
                let v = self.fresh();
                self.bind_pattern(a, v);
            }
            return Pat::Wild;
        };
        self.res[id.0 as usize] = Some(Res::Variant { enum_id: en.global, tag });
        let scheme = en.variants[tag].scheme.clone();
        let inst = self.instantiate_foreign(&scheme);
        let (fields, enum_ty) = match inst {
            Ty::Fn(params, ret) => (params, *ret),
            other => (Vec::new(), other),
        };
        self.unify(&enum_ty, &t, &Reason { span: span.clone(), origin: None, desc: "this pattern" });
        if args.len() != fields.len() {
            let (n, m) = (fields.len(), args.len());
            let fields_word = if n == 1 { "field" } else { "fields" };
            self.error(
                "E0403",
                format!("variant `{}` has {n} {fields_word}, the pattern has {m}", name.name),
                span.clone(),
                vec![(span.clone(), format!("{n} {fields_word} expected"))],
            );
        }
        let mut subs = Vec::new();
        for (k, a) in args.iter().enumerate() {
            let ft = fields.get(k).cloned().unwrap_or_else(|| self.fresh());
            subs.push(self.bind_pattern(a, ft));
        }
        subs.resize(fields.len(), Pat::Wild);
        Pat::Ctor { enum_id: en.global, tag, args: subs }
    }

    /// The constructors the exhaustiveness check needs, as a closure over the enums named so far.
    fn sig_fn(&self) -> impl Fn(usize) -> Sig {
        let table = self.sigs.clone();
        move |id| table.get(&id).cloned().unwrap_or_else(|| unreachable!("the enum of a pattern was resolved"))
    }

    /// E0402 for a refutable pattern in a `let`: the first value it does not match is the example.
    fn check_irrefutable(&mut self, span: Range<usize>, pat: Pat) {
        let sigs = self.sig_fn();
        let missing = exhaust::missing(vec![vec![pat.clone()]], 1, &sigs, 1);
        if let Some(row) = missing.first() {
            let shown = exhaust::show(&row[0], &sigs);
            self.error(
                "E0402",
                format!("refutable pattern in `let`: `{shown}` is not matched"),
                span.clone(),
                vec![(span, "this pattern does not match every value".into())],
            );
            let last = self.diags.last_mut().expect("the error was just pushed");
            last.notes.push("use `match` to handle every case".into());
        }
    }

    /// `match scrutinee arm+ end` (SPEC 4). The arm bodies unify (W0001 for an arm no value reaches, E0401 for
    /// values no arm matches). Guarded arms do not count toward exhaustiveness.
    fn match_expr(&mut self, scrutinee: &Expr, arms: &[Arm]) -> Ty {
        let rt = self.fresh();
        let mut first_body: Option<Range<usize>> = None;
        let heads: Vec<(&Pattern, Option<&Expr>)> = arms.iter().map(|a| (&a.pattern, a.guard.as_ref())).collect();
        let unfinished = arms.iter().any(|a| matches!(a.body.kind, ExprKind::Error(_)));
        self.match_arms(scrutinee, &heads, unfinished, |s, i| {
            let arm = &arms[i];
            let bt = s.expr(&arm.body);
            let origin = first_body.clone().map(|span| (span, "the first arm"));
            s.unify(&rt, &bt, &Reason { span: arm.body.span.clone(), origin, desc: value_desc(&arm.body) });
            first_body.get_or_insert_with(|| arm.body.span.clone());
        });
        rt
    }

    /// The checks of a `match` that do not depend on what the arms produce (SPEC 4): the scrutinee, then for each arm
    /// its pattern and guard in the scope of its bindings, then `body(i)` for arm `i` in that scope. Then W0001 and
    /// E0401. `arms` holds each arm's pattern and guard. With an `unfinished` arm, one without its body, the `match` is
    /// being written: neither is reported.
    fn match_arms(
        &mut self,
        scrutinee: &Expr,
        arms: &[(&Pattern, Option<&Expr>)],
        unfinished: bool,
        mut body: impl FnMut(&mut Self, usize),
    ) {
        let st = self.expr(scrutinee);
        let mut rows: Vec<Vec<Pat>> = Vec::new();
        // The arms no value reaches. They are reported after the loop, and only when every pattern resolved:
        // an unresolved pattern is a wildcard, and the arms after it would look unreachable.
        let mut unreachable: Vec<Range<usize>> = Vec::new();
        let mut unresolved = unfinished;
        for (i, (pattern, guard)) in arms.iter().enumerate() {
            self.scopes.push(Vec::new());
            self.unresolved_pattern = false;
            let pat = self.bind_pattern(pattern, st.clone());
            unresolved |= self.unresolved_pattern;
            if let Some(g) = guard {
                let gt = self.expr(g);
                self.unify(&Ty::Bool, &gt, &Reason { span: g.span.clone(), origin: None, desc: "this guard" });
            }
            body(self, i);
            self.scopes.pop();

            let sigs = self.sig_fn();
            if !exhaust::useful(&rows, std::slice::from_ref(&pat), &sigs) {
                unreachable.push(pattern.span());
            }
            if guard.is_none() {
                rows.push(vec![pat]);
            }
        }
        if unresolved {
            return;
        }
        for span in unreachable {
            self.warn(
                "W0001",
                "unreachable match arm".into(),
                span.clone(),
                vec![(span, "no value reaches this arm".into())],
            );
        }
        let sigs = self.sig_fn();
        let missing = exhaust::missing(rows, 1, &sigs, 3);
        if let Some(first) = missing.first() {
            let shown: Vec<String> = missing.iter().map(|row| format!("`{}`", exhaust::show(&row[0], &sigs))).collect();
            self.error(
                "E0401",
                format!("match is not exhaustive: missing `{}`", exhaust::show(&first[0], &sigs)),
                scrutinee.span.clone(),
                vec![(scrutinee.span.clone(), "this value is not matched by every arm".into())],
            );
            if shown.len() > 1 {
                let list = shown.join(", ");
                let last = self.diags.last_mut().expect("the error was just pushed");
                last.notes.push(format!("missing examples: {list}"));
            }
        }
    }

    /// The function with vector forms that the global item `global` is, with the index in `exports` of its package
    /// (ADR 0084, #190).
    fn vector_item(&self, global: usize) -> Option<(usize, &'static kachel_std::VectorForms)> {
        self.vector_forms.iter().copied().find(|&(pkg, form)| {
            self.exports[pkg]
                .get()
                .is_some_and(|export| export.names.get(form.name).is_some_and(|n| n.global == global))
        })
    }

    /// The function with vector forms that `callee` names, with the index in `exports` of its package (ADR 0084, #190).
    fn vector_form_of(&self, callee: &Expr) -> Option<(usize, &'static kachel_std::VectorForms)> {
        match self.res[callee.id.0 as usize] {
            Some(Res::Item(global)) => self.vector_item(global),
            // The builtins `min` and `max` have their forms in the prelude.
            Some(Res::Builtin(b)) => self
                .vector_forms
                .iter()
                .copied()
                .find(|&(pkg, form)| Some(pkg) == self.prelude && form.name == b.name()),
            _ => None,
        }
    }

    /// The form of size `n` of a function with vector forms, as its global id and its type instance (ADR 0084, #190).
    /// `None` when the package has no such form.
    fn vector_form_ty(&mut self, pkg: usize, form: &kachel_std::VectorForms, n: u8) -> Option<(usize, Ty)> {
        let name = form.forms.get(usize::from(n).checked_sub(2)?)?;
        let (global, scheme) = {
            let named = self.exports[pkg].get()?.names.get(*name)?;
            (named.global, named.scheme.clone())
        };
        Some((global, self.instantiate_foreign(&scheme)))
    }

    /// Drops the needs of the variables of a function type that is not used any more (ADR 0084, #190): a number form
    /// that gave way to a vector form asked for `ord` or `num` on its variables, which must not be reported.
    fn clear_needs(&mut self, t: &Ty) {
        match self.shallow(t) {
            Ty::Var(v) => self.cons[v as usize].clear(),
            Ty::Fn(params, ret) => {
                for p in &params {
                    self.clear_needs(p);
                }
                self.clear_needs(&ret);
            }
            _ => {}
        }
    }

    /// `vec2(...)`, `vec3(...)` and `vec4(...)` (ADR 0084): each argument is a `float` (an open type counts as one) or
    /// a vector, and `vec4` also takes one `Color`. The components of the arguments must add up to the number asked
    /// for.
    fn maker_call(&mut self, e: &Expr, b: Builtin, args: &[Expr]) -> Ty {
        let n: usize = match b {
            Builtin::Vec2 => 2,
            Builtin::Vec3 => 3,
            _ => 4,
        };
        let mut have = 0;
        // An argument with a syntax error can have any number of components.
        let mut unknown = false;
        for a in args {
            let t = self.expr(a);
            match self.shallow(&t) {
                Ty::Error => unknown = true,
                Ty::Vec(k) => have += usize::from(k),
                Ty::Color if n == 4 && args.len() == 1 => have += 4,
                _ => {
                    // An open argument is a `float`, and so is every other one that is not a vector: a mismatch is
                    // E0301.
                    let found = Reason { span: a.span.clone(), origin: None, desc: "this argument" };
                    self.unify(&Ty::Float, &t, &found);
                    have += 1;
                }
            }
        }
        let name = b.name();
        if have != n && !unknown {
            let forms = match n {
                2 => "`vec2(x, y)` or `vec2(xy)`: each part a `float` or a vector",
                3 => "`vec3(x, y, z)`, `vec3(xy, z)`, `vec3(x, yz)` or `vec3(xyz)`: each part a `float` or a vector",
                _ => "`vec4(x, y, z, w)`, `vec4(xyz, w)`, `vec4(xy, zw)`, `vec4(xyzw)` or `vec4(color)`",
            };
            self.error(
                "E0342",
                format!("`{name}` needs {n} components, found {have}"),
                e.span.clone(),
                vec![(e.span.clone(), forms.to_string())],
            );
        }
        Ty::Vec(n as u8)
    }

    /// A call with a syntax error (ADR 0087): the callee or an argument is an error node. The arguments before the first
    /// error node are checked against the parameters, but not their number. The type is what the function returns, if it
    /// does not depend on the arguments.
    fn broken_call(&mut self, callee: &Expr, callee_ty: &Ty, args: &[Expr]) -> Ty {
        let special = self.is_shader_callee(callee)
            || self.is_image_callee(callee)
            || self.is_effect_callee(callee)
            || self.vector_form_of(callee).is_some()
            || self.options_callee(callee).is_some();
        let shape = match self.shallow(callee_ty) {
            Ty::Fn(params, ret) if !special => Some((params, *ret)),
            _ => None,
        };
        let mut before = true;
        for (i, a) in args.iter().enumerate() {
            let t = self.expr(a);
            before &= !matches!(a.kind, ExprKind::Error(_));
            if let Some(p) = shape.as_ref().and_then(|(params, _)| params.get(i)).filter(|_| before) {
                self.unify(p, &t, &Reason { span: a.span.clone(), origin: None, desc: "this argument" });
            }
        }
        match shape {
            Some((_, ret)) if !self.has_open(&ret) => ret,
            _ => Ty::Error,
        }
    }

    /// Whether a type has a variable in it.
    fn has_open(&self, t: &Ty) -> bool {
        has_var(&self.zonk(t))
    }

    fn call(&mut self, e: &Expr, callee: &Expr, args: &[Expr]) -> Ty {
        let saved = self.calling.replace((e.id, callee.id));
        let callee_ty = self.expr(callee);
        self.calling = saved;
        if args.len() == 3 && self.is_offer(callee) {
            self.offer_calls.push((e.id, self.cur_file, args[2].id, args[2].span.clone()));
        }
        let unknown = *self.seen(&callee_ty) == Ty::Error;
        if unknown || args.iter().any(|a| matches!(a.kind, ExprKind::Error(_))) {
            return self.broken_call(callee, &callee_ty, args);
        }
        if self.paint_items.contains(&e.id.0) {
            self.mark_paint_call_args(callee, args);
        }
        if self.is_shader_callee(callee) {
            let paint = match self.shallow(&callee_ty) {
                Ty::Fn(_, ret) => *ret,
                _ => self.fresh(),
            };
            if self.effect_items.contains(&e.id.0) {
                let effect = self.effect_ty();
                return self.shader_call(e, effect, args, Use::Effect);
            }
            return self.shader_call(e, paint, args, Use::Paint);
        }
        if self.is_pixels_callee(callee) {
            self.error(
                "E0339",
                "`Pixels` is made by `Image(BYTES, {...})`, not written as a variant".into(),
                e.span.clone(),
                vec![],
            );
            for a in args {
                self.expr(a);
            }
            return Ty::Error;
        }
        if self.is_image_callee(callee) {
            let paint = match self.shallow(&callee_ty) {
                Ty::Fn(_, ret) => *ret,
                _ => self.fresh(),
            };
            return self.image_call(e, paint, args);
        }
        if self.is_effect_callee(callee) {
            // The variant `Effect` is made by `Shader(PATH, PARAMS)` in an `effect` only (#174).
            self.error(
                "E0339",
                "`Effect` is made by `Shader(\"file.wgsl\", {...})` as the `effect` of an element".into(),
                e.span.clone(),
                vec![],
            );
            for a in args {
                self.expr(a);
            }
            return self.fresh();
        }
        if self.effect_items.contains(&e.id.0) {
            // An `effect` is written as `Shader(PATH, PARAMS)` only (#174): any other call is E0339.
            self.error(
                "E0339",
                "`effect` takes a shader: `effect = Shader(\"file.wgsl\", {...})`".into(),
                e.span.clone(),
                vec![],
            );
            for a in args {
                self.expr(a);
            }
            return self.fresh();
        }
        if let Some(Res::Builtin(b @ (Builtin::Vec2 | Builtin::Vec3 | Builtin::Vec4))) = self.res[callee.id.0 as usize]
        {
            return self.maker_call(e, b, args);
        }
        let options = self.options_callee(callee);
        let arg_tys: Vec<Ty> = match (options, args) {
            (Some((variant, options)), [arg]) if matches!(arg.kind, ExprKind::Record(_)) => {
                let ExprKind::Record(fields) = &arg.kind else { unreachable!("matched above") };
                let ty = self.options_literal(arg, &variant, fields, options);
                self.types[arg.id.0 as usize] = Some(ty.clone());
                vec![ty]
            }
            _ => args.iter().map(|a| self.expr(a)).collect(),
        };
        // A function with vector forms takes the form of the vector among its arguments (ADR 0084, #190). The form is
        // an ordinary function from here on: its parameters are checked as for any call.
        let mut callee_ty = callee_ty;
        let mut chosen: Option<(&'static kachel_std::VectorForms, u8)> = None;
        if let Some((pkg, form)) = self.vector_form_of(callee) {
            let known = arg_tys.iter().find_map(|t| match self.shallow(t) {
                Ty::Vec(n) => Some(n),
                _ => None,
            });
            match known {
                Some(n) => {
                    if let Some((global, ty)) = self.vector_form_ty(pkg, form, n) {
                        // The number form's variables (with its `num` or `ord` needs) are dropped with it.
                        self.clear_needs(&callee_ty);
                        self.res[callee.id.0 as usize] = Some(Res::Item(global));
                        self.types[callee.id.0 as usize] = Some(ty.clone());
                        callee_ty = ty;
                        chosen = Some((form, n));
                    }
                }
                None if form.vector_only && arg_tys.iter().any(|t| matches!(*self.seen(t), Ty::Var(_))) => {
                    // The size of the vector is open here: the form cannot be chosen (E0344, #190).
                    self.error(
                        "E0344",
                        format!("the size of the vector is not known here, so `{}` cannot take its form", form.name),
                        e.span.clone(),
                        vec![(callee.span.clone(), "write the type of the parameter, `v: Vec2`".to_string())],
                    );
                    return self.fresh();
                }
                None => {}
            }
        }
        let origins_file = match self.res[callee.id.0 as usize] {
            Some(Res::Item(g)) if g >= self.base && g - self.base < self.items.len() => {
                Some(self.item_file[g - self.base]).filter(|&file| file != self.cur_file)
            }
            _ => None,
        };
        let origins: Option<Vec<(Range<usize>, &'static str)>> = match &self.res[callee.id.0 as usize] {
            Some(Res::Item(g)) if *g >= self.base && *g - self.base < self.items.len() => {
                match self.items[*g - self.base] {
                    Item::Fn(_) => Some(self.param_spans[*g - self.base].clone()),
                    Item::Let(_) | Item::Enum(_) | Item::Alias(_) => None,
                }
            }
            _ => None,
        };
        match self.shallow(&callee_ty) {
            Ty::Fn(params, ret) => {
                if params.len() != args.len() {
                    let n = params.len();
                    let m = args.len();
                    self.error(
                        "E0302",
                        format!("expected {n} {}, found {m}", if n == 1 { "argument" } else { "arguments" }),
                        e.span.clone(),
                        vec![],
                    );
                    return *ret;
                }
                for (i, (p, a)) in params.iter().zip(arg_tys.iter()).enumerate() {
                    if let Some((form, n)) = chosen {
                        // The vector form takes vectors only: a number beside a vector is named as the mismatch (ADR 0084).
                        let (pt, at) = (self.shallow(p), self.shallow(a));
                        if matches!(pt, Ty::Vec(_)) && !matches!(at, Ty::Var(_) | Ty::Vec(_) | Ty::Error) {
                            let found = self.show(&at);
                            let want = self.show(&pt);
                            self.error(
                                "E0301",
                                format!("expected {want}, found {found}"),
                                args[i].span.clone(),
                                vec![(args[i].span.clone(), "this argument is no vector".to_string())],
                            );
                            let note = format!(
                                "`{}` takes its vector form here, because an argument is a vector: every argument is a \
                                 `Vec{n}`; write a vector, for example `vec{n}(0.0, 0.0)`",
                                form.name
                            );
                            let last = self.diags.last_mut().expect("the error was just pushed");
                            last.notes.push(note);
                            continue;
                        }
                    }
                    let origin = origins.as_ref().and_then(|o| o.get(i)).map(|(s, desc)| (s.clone(), *desc));
                    self.origin_file = origins_file;
                    self.unify(p, a, &Reason { span: args[i].span.clone(), origin, desc: "this argument" });
                    self.origin_file = None;
                }
                *ret
            }
            Ty::Var(_) => {
                let params: Vec<Ty> = args.iter().map(|_| self.fresh()).collect();
                let ret = self.fresh();
                let shape = Ty::Fn(params.clone(), Box::new(ret.clone()));
                self.unify(
                    &callee_ty,
                    &shape,
                    &Reason { span: callee.span.clone(), origin: None, desc: "this function" },
                );
                for ((p, a), arg) in params.iter().zip(arg_tys.iter()).zip(args) {
                    self.unify(p, a, &Reason { span: arg.span.clone(), origin: None, desc: "this argument" });
                }
                ret
            }
            other => {
                let shown = self.show(&other);
                self.error(
                    "E0303",
                    format!("called value is not a function, found {shown}"),
                    callee.span.clone(),
                    vec![],
                );
                self.fresh()
            }
        }
    }

    fn binary(&mut self, op: BinOp, op_span: &Range<usize>, lhs: &Expr, rhs: &Expr) -> Ty {
        let lt = self.expr(lhs);
        let rt = self.expr(rhs);
        match op {
            BinOp::Concat => {
                let origin = Some((op_span.clone(), "this operator"));
                self.unify(
                    &Ty::Str,
                    &lt,
                    &Reason { span: lhs.span.clone(), origin: origin.clone(), desc: "this operand" },
                );
                self.unify(&Ty::Str, &rt, &Reason { span: rhs.span.clone(), origin, desc: "this operand" });
                Ty::Str
            }
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => {
                let need = Need {
                    constraint: Constraint::Num,
                    from_scheme: false,
                    op: op_text(op),
                    op_span: op_span.clone(),
                    at: lhs.span.start..rhs.span.end,
                    file: self.cur_file,
                };
                self.numeric(need, lhs.span.clone(), rhs.span.clone(), &lt, &rt, false)
            }
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::Eq | BinOp::Ne => {
                let lt = if *self.seen(&lt) == Ty::Error { rt.clone() } else { lt };
                self.unify(
                    &lt,
                    &rt,
                    &Reason {
                        span: rhs.span.clone(),
                        origin: Some((lhs.span.clone(), "this operand")),
                        desc: "this operand",
                    },
                );
                let constraint = if matches!(op, BinOp::Eq | BinOp::Ne) { Constraint::Eq } else { Constraint::Ord };
                let need = Need {
                    constraint,
                    from_scheme: false,
                    op: cmp_text(op),
                    op_span: op_span.clone(),
                    at: lhs.span.start..rhs.span.end,
                    file: self.cur_file,
                };
                if let Err(clash) = self.constrain(&need, &lt, &mut Vec::new()) {
                    self.report_constraint(clash, lhs.span.clone(), true);
                }
                Ty::Bool
            }
            BinOp::And | BinOp::Or => {
                let op_origin = Some((op_span.clone(), "this operator"));
                self.unify(
                    &Ty::Bool,
                    &lt,
                    &Reason { span: lhs.span.clone(), origin: op_origin.clone(), desc: "this operand" },
                );
                self.unify(&Ty::Bool, &rt, &Reason { span: rhs.span.clone(), origin: op_origin, desc: "this operand" });
                Ty::Bool
            }
        }
    }

    /// An arithmetic operator: both operands and the result have one type that satisfies `num`.
    /// The right operand is not checked if the left one already failed, to avoid a second error.
    /// `compound` is `target op= value`, whose target is a place (ADR 0084: `vector_mix`).
    fn numeric(&mut self, need: Need, lhs: Range<usize>, rhs: Range<usize>, lt: &Ty, rt: &Ty, compound: bool) -> Ty {
        if let Some(ty) = self.vector_mix(&need, &lhs, &rhs, lt, rt, compound) {
            return ty;
        }
        if *self.seen(lt) == Ty::Error || *self.seen(rt) == Ty::Error {
            // The other operand can be a vector or a number: only that it is one of them is checked.
            for (t, span) in [(lt, &lhs), (rt, &rhs)] {
                if let Err(clash) = self.constrain(&need, t, &mut Vec::new()) {
                    self.report_constraint(clash, span.clone(), true);
                }
            }
            return Ty::Error;
        }
        let op_span = need.op_span.clone();
        let result = self.fresh_need(need);
        let before = self.diags.len();
        self.unify(
            &result,
            lt,
            &Reason { span: lhs.clone(), origin: Some((op_span, "this operator")), desc: "this operand" },
        );
        if self.diags.len() == before {
            self.unify(&result, rt, &Reason { span: rhs, origin: Some((lhs, "this operand")), desc: "this operand" });
        }
        result
    }

    /// `*` and `/` with a vector and a `float` (ADR 0084). The rule reads what is known at this place, left to right:
    /// `Vec op float` is a vector, `float * Vec` is a vector, and `float / Vec` is refused. An operand that is still
    /// open beside a vector becomes a `float`, except the target of a compound assignment and the left operand of
    /// `/`, which keep the old rule (they become the vector). `None` leaves the operands to `numeric`: every other
    /// case, so a program without vectors infers the same types as before.
    fn vector_mix(
        &mut self,
        need: &Need,
        lhs: &Range<usize>,
        rhs: &Range<usize>,
        lt: &Ty,
        rt: &Ty,
        compound: bool,
    ) -> Option<Ty> {
        let mul = need.op.starts_with('*');
        let div = need.op.starts_with('/');
        if !(mul || div) {
            return None;
        }
        let (l, r) = (self.shallow(lt), self.shallow(rt));
        let op_reason = |span: &Range<usize>| Reason {
            span: span.clone(),
            origin: Some((need.op_span.clone(), "this operator")),
            desc: "this operand",
        };
        match (&l, &r) {
            (Ty::Vec(n), Ty::Float) => Some(Ty::Vec(*n)),
            (Ty::Float, Ty::Vec(n)) if mul && !compound => Some(Ty::Vec(*n)),
            (Ty::Float, Ty::Vec(n)) if div && !compound => {
                let ones = vec!["1.0"; usize::from(*n)].join(", ");
                let notes =
                    vec![format!("a number is not divided by a vector: write the vector first, `vec{n}({ones}) / v`")];
                let labels = vec![(lhs.clone(), "a number, not a vector".to_string())];
                let found = self.show(&r);
                self.push("E0301", format!("expected float, found {found}"), rhs.clone(), labels, notes, vec![]);
                Some(Ty::Vec(*n))
            }
            (Ty::Vec(n), Ty::Var(_)) => {
                self.unify(rt, &Ty::Float, &Reason { span: rhs.clone(), origin: None, desc: "this operand" });
                Some(Ty::Vec(*n))
            }
            (Ty::Var(_), Ty::Vec(n)) if mul && !compound => {
                self.unify(lt, &Ty::Float, &op_reason(lhs));
                Some(Ty::Vec(*n))
            }
            _ => None,
        }
    }

    fn if_expr(&mut self, kw: &Range<usize>, cond: &Expr, then: &Block, els: Option<&Expr>) -> Ty {
        let ct = self.expr(cond);
        self.unify(
            &Ty::Bool,
            &ct,
            &Reason { span: cond.span.clone(), origin: Some((kw.clone(), "this `if`")), desc: "this condition" },
        );
        let tt = self.block(then);
        match els {
            None => {
                self.unify(
                    &Ty::Unit,
                    &tt,
                    &Reason {
                        span: then.span.clone(),
                        origin: Some((kw.clone(), "this `if` without `else`")),
                        desc: "this branch",
                    },
                );
                Ty::Unit
            }
            Some(e) => {
                let et = self.expr(e);
                self.unify(
                    &tt,
                    &et,
                    &Reason {
                        span: e.span.clone(),
                        origin: Some((then.span.clone(), "this branch")),
                        desc: "this branch",
                    },
                );
                tt
            }
        }
    }

    /// Gives every still unbound variable from `start` on that carries `num` the type `int` (SPEC 6.5).
    /// Used for the body of `pub fn main()`; a test body (M1 ticket #12) calls it the same way.
    fn default_nums_from(&mut self, start: usize) {
        for v in start..self.subst.len() {
            if self.subst[v].is_none()
                && !self.is_rigid(v as u32)
                && self.cons[v].iter().any(|n| n.constraint == Constraint::Num)
            {
                self.subst[v] = Some(Ty::Int);
            }
        }
    }

    /// The type of package state is fully known when its package is checked (ADR 0090): a number that nothing fixed is an
    /// `int`, and a type that is still open is E0317, reported if the package has no other error.
    fn settle_package_state(&mut self) {
        for i in 0..self.items.len() {
            let Item::Let(l) = self.items[i] else { continue };
            let Some(kind) = l.reactive else { continue };
            let mut open = Vec::new();
            self.free_vars(&self.zonk(&self.item_tys[i]), &mut open);
            for v in open {
                if self.cons[v as usize].iter().any(|n| n.constraint == Constraint::Num) {
                    self.subst[v as usize] = Some(Ty::Int);
                }
            }
            let ty = self.zonk(&self.item_tys[i]);
            if !has_var(&ty) {
                continue;
            }
            self.cur_file = self.item_file[i];
            let at = name_span(self.items[i]);
            let shown = self.show(&ty);
            let before = self.diags.len();
            self.push(
                "E0317",
                format!("cannot infer the type of the {} value `{}`: {shown}", kind.keyword(), let_name(self.items[i])),
                at.clone(),
                vec![(at, "nothing in the package fixes its type".into())],
                vec!["add an annotation".to_string()],
                vec![],
            );
            let found = self.diags.split_off(before);
            self.ambiguous.extend(found);
        }
    }

    // ----- initialisation order -----------------------------------------------------------------

    /// The order in which the top-level lets are initialised (item indices): each let comes after
    /// the lets it needs, where a let needs the lets its value reaches through the bodies of the
    /// functions it refers to. A cycle is E0204.
    fn order_inits(&mut self) -> Vec<usize> {
        let items = self.items;
        let n = items.len();
        let lets: Vec<usize> = (0..n).filter(|&i| matches!(items[i], Item::Let(_))).collect();

        let mut deps: Vec<Vec<usize>> = vec![Vec::new(); n];
        for &l in &lets {
            let mut seen = vec![false; n];
            let mut stack = vec![l];
            while let Some(i) = stack.pop() {
                for &j in &self.refs[i] {
                    if seen[j] {
                        continue;
                    }
                    seen[j] = true;
                    if matches!(items[j], Item::Let(_)) {
                        deps[l].push(j);
                    } else {
                        stack.push(j);
                    }
                }
            }
        }

        let mut state = vec![Visit::New; n];
        let mut path = Vec::new();
        let mut order = Vec::new();
        for &l in &lets {
            if state[l] == Visit::New {
                self.visit_init(l, &deps, &mut state, &mut path, &mut order);
            }
        }
        order
    }

    fn visit_init(
        &mut self,
        l: usize,
        deps: &[Vec<usize>],
        state: &mut [Visit],
        path: &mut Vec<usize>,
        order: &mut Vec<usize>,
    ) {
        state[l] = Visit::OnPath;
        path.push(l);
        for &m in &deps[l] {
            match state[m] {
                Visit::New => self.visit_init(m, deps, state, path, order),
                Visit::OnPath => {
                    let start = path.iter().position(|&x| x == m).expect("m is on the path");
                    let cycle = path[start..].to_vec();
                    self.report_cycle(&cycle);
                }
                Visit::Done => {}
            }
        }
        path.pop();
        state[l] = Visit::Done;
        order.push(l);
    }

    /// E0204 for a cycle of lets, each labelled with the let it needs next.
    fn report_cycle(&mut self, cycle: &[usize]) {
        let labels = cycle
            .iter()
            .enumerate()
            .map(|(k, &i)| {
                let next = cycle[(k + 1) % cycle.len()];
                Mark {
                    loc: Loc::Own(self.item_file[i]),
                    span: name_span(self.items[i]),
                    msg: format!("`{}` needs `{}`", let_name(self.items[i]), let_name(self.items[next])),
                }
            })
            .collect();
        let first = cycle[0];
        let primary = name_span(self.items[first]);
        let saved = std::mem::replace(&mut self.cur_file, self.item_file[first]);
        self.push_marks("E0204", "cyclic initialization of top-level let".into(), primary, labels, vec![], vec![]);
        self.cur_file = saved;
    }

    // ----- type variables -----------------------------------------------------------------------

    fn fresh(&mut self) -> Ty {
        self.subst.push(None);
        self.cons.push(Vec::new());
        self.levels.push(self.level);
        self.origin.push(None);
        Ty::Var((self.subst.len() - 1) as u32)
    }

    /// A fresh variable that carries one constraint.
    fn fresh_need(&mut self, need: Need) -> Ty {
        let t = self.fresh();
        if let Ty::Var(v) = t {
            self.cons[v as usize].push(need);
        }
        t
    }

    /// The type with the bindings of its variables followed at the top level. An alias is kept.
    fn peel<'t>(&'t self, mut t: &'t Ty) -> &'t Ty {
        while let Ty::Var(v) = t {
            match &self.subst[*v as usize] {
                Some(bound) => t = bound,
                None => break,
            }
        }
        t
    }

    /// Follows variable bindings and alias tags at the top level: the type an alias stands for. A record is
    /// returned with its row merged: a row variable that is bound to a row contributes that row's fields (SPEC 6.3).
    fn shallow(&self, t: &Ty) -> Ty {
        self.seen(t).into_owned()
    }

    /// `shallow` without a copy of the type, unless a row must be merged. A walk over a type uses it: `shallow` copies the
    /// whole type at each level.
    fn seen<'t>(&'t self, t: &'t Ty) -> Cow<'t, Ty> {
        let mut t = self.peel(t);
        while let Ty::Alias { ty, .. } = t {
            t = self.peel(ty);
        }
        match t {
            Ty::Record(fields, Some(tail)) if self.subst[*tail as usize].is_some() => {
                let (fields, tail) = self.merge_row(fields.clone(), Some(*tail));
                Cow::Owned(Ty::Record(fields, tail))
            }
            other => Cow::Borrowed(other),
        }
    }

    /// The fields and tail of a row with the bindings of its row variables followed.
    fn merge_row(&self, mut fields: Vec<(String, Ty)>, mut tail: Option<u32>) -> (Vec<(String, Ty)>, Option<u32>) {
        while let Some(v) = tail {
            match self.subst[v as usize].clone() {
                None => break,
                Some(Ty::Record(more, next)) => {
                    fields.extend(more);
                    fields.sort_by(|a, b| a.0.cmp(&b.0));
                    tail = next;
                }
                Some(Ty::Var(w)) => tail = Some(w),
                Some(other) => unreachable!("a row variable is bound to a row, found {other}"),
            }
        }
        (fields, tail)
    }

    /// The type with all bindings substituted. Aliases stay, so that messages print their names.
    fn zonk(&self, t: &Ty) -> Ty {
        match self.peel(t) {
            Ty::Alias { name, args, ty } => Ty::Alias {
                name: name.clone(),
                args: args.iter().map(|a| self.zonk(a)).collect(),
                ty: Box::new(self.zonk(ty)),
            },
            other => match &*self.seen(other) {
                Ty::Fn(params, ret) => Ty::Fn(params.iter().map(|p| self.zonk(p)).collect(), Box::new(self.zonk(ret))),
                Ty::Tuple(items) => Ty::Tuple(items.iter().map(|i| self.zonk(i)).collect()),
                Ty::Array(item) => Ty::Array(Box::new(self.zonk(item))),
                Ty::Map(k, v) => Ty::Map(Box::new(self.zonk(k)), Box::new(self.zonk(v))),
                Ty::Enum { id, name, args } => {
                    Ty::Enum { id: *id, name: name.clone(), args: args.iter().map(|a| self.zonk(a)).collect() }
                }
                Ty::Record(fields, tail) => {
                    Ty::Record(fields.iter().map(|(l, t)| (l.clone(), self.zonk(t))).collect(), *tail)
                }
                other => other.clone(),
            },
        }
    }

    /// The unbound variables of a type, in order of appearance (row variables included).
    fn free_vars(&self, t: &Ty, out: &mut Vec<u32>) {
        match &*self.seen(t) {
            Ty::Var(v) => {
                if !out.contains(v) {
                    out.push(*v);
                }
            }
            Ty::Fn(params, ret) => {
                for p in params {
                    self.free_vars(p, out);
                }
                self.free_vars(ret, out);
            }
            Ty::Tuple(items) => {
                for i in items {
                    self.free_vars(i, out);
                }
            }
            Ty::Array(item) => self.free_vars(item, out),
            Ty::Map(k, v) => {
                self.free_vars(k, out);
                self.free_vars(v, out);
            }
            Ty::Enum { args, .. } => {
                for a in args {
                    self.free_vars(a, out);
                }
            }
            Ty::Record(fields, tail) => {
                for (_, t) in fields {
                    self.free_vars(t, out);
                }
                if let Some(v) = tail {
                    if !out.contains(v) {
                        out.push(*v);
                    }
                }
            }
            _ => {}
        }
    }

    fn occurs(&self, v: u32, t: &Ty) -> bool {
        match &*self.seen(t) {
            Ty::Var(w) => *w == v,
            Ty::Fn(params, ret) => params.iter().any(|p| self.occurs(v, p)) || self.occurs(v, ret),
            Ty::Tuple(items) => items.iter().any(|i| self.occurs(v, i)),
            Ty::Array(item) => self.occurs(v, item),
            Ty::Map(k, val) => self.occurs(v, k) || self.occurs(v, val),
            Ty::Enum { args, .. } => args.iter().any(|a| self.occurs(v, a)),
            Ty::Record(fields, tail) => *tail == Some(v) || fields.iter().any(|(_, t)| self.occurs(v, t)),
            _ => false,
        }
    }

    /// Lowers the level of every variable in `t` to the current level (at most): they escape a `let`
    /// that is not generalised, so no enclosing generalisation may quantify them away.
    fn demote(&mut self, t: &Ty) {
        let level = self.level;
        self.lower_levels(t, level);
    }

    fn lower_levels(&mut self, t: &Ty, level: u32) {
        let mut vars = Vec::new();
        self.free_vars(t, &mut vars);
        for v in vars {
            let l = &mut self.levels[v as usize];
            *l = (*l).min(level);
        }
    }

    /// Quantifies the variables of `t` above the current level (SPEC 6.2). Rigid variables are not quantified here.
    fn generalize(&mut self, t: &Ty) -> Scheme {
        self.generalize_with(t, &[])
    }

    /// Quantifies the variables of `t` above the current level, and the rigid variables `rigid` of the item being
    /// generalised (an item is generalised over its annotations' variables, SPEC 6.2).
    fn generalize_with(&mut self, t: &Ty, rigid: &[u32]) -> Scheme {
        let mut vars = Vec::new();
        self.free_vars(t, &mut vars);
        let level = self.level;
        let vars: Vec<(u32, Vec<Need>)> = vars
            .into_iter()
            .filter(|&v| (self.levels[v as usize] > level && !self.is_rigid(v)) || rigid.contains(&v))
            .map(|v| (v, self.cons[v as usize].clone()))
            .collect();
        self.quantified.extend(vars.iter().map(|(v, _)| *v));
        Scheme { vars, ty: self.zonk(t), decodes: Vec::new() }
    }

    /// A copy of a scheme with fresh variables (and their constraints) at the current level.
    /// `instantiate` for the scheme of an item of another package, whose variables are numbered there.
    fn instantiate_foreign(&mut self, s: &Scheme) -> Ty {
        self.instantiate_foreign_map(s).0
    }

    /// `instantiate_foreign`, with the instance of each variable of the scheme.
    fn instantiate_foreign_map(&mut self, s: &Scheme) -> (Ty, HashMap<u32, Ty>) {
        let mut map = HashMap::new();
        for (v, needs) in &s.vars {
            let fresh = self.fresh();
            if let Ty::Var(w) = fresh {
                self.cons[w as usize] = needs
                    .iter()
                    // The spans are of a file of the other package: such a constraint has no position here.
                    .map(|n| Need { from_scheme: true, op_span: 0..0, at: 0..0, file: 0, ..n.clone() })
                    .collect();
            }
            map.insert(*v, fresh);
        }
        let ty = substitute_exported(&s.ty, &map);
        (ty, map)
    }

    /// The use of a scheme of another package at `span`: its instance, recorded when it decodes into a variable (ADR
    /// 0124).
    fn foreign_use(&mut self, s: &Scheme, span: Range<usize>) -> Ty {
        let (ty, map) = self.instantiate_foreign_map(s);
        if !s.decodes.is_empty() {
            let target = DecodeTarget::Foreign(s.decodes.clone());
            self.decode_uses.push(DecodeUse { file: self.cur_file, from: self.cur_item, span, target, map });
        }
        ty
    }

    fn instantiate(&mut self, s: &Scheme) -> Ty {
        self.instantiate_map(s).0
    }

    /// `instantiate`, with the instance of each variable of the scheme.
    fn instantiate_map(&mut self, s: &Scheme) -> (Ty, HashMap<u32, Ty>) {
        let mut map = HashMap::new();
        for (v, needs) in &s.vars {
            let fresh = self.fresh();
            if let Ty::Var(w) = fresh {
                self.cons[w as usize] = needs.iter().map(|n| Need { from_scheme: true, ..n.clone() }).collect();
            }
            map.insert(*v, fresh);
        }
        let ty = self.substitute(&s.ty, &map);
        (ty, map)
    }

    fn substitute(&self, t: &Ty, map: &HashMap<u32, Ty>) -> Ty {
        match self.peel(t) {
            Ty::Var(v) => map.get(v).cloned().unwrap_or(Ty::Var(*v)),
            Ty::Alias { name, args, ty } => Ty::Alias {
                name: name.clone(),
                args: args.iter().map(|a| self.substitute(a, map)).collect(),
                ty: Box::new(self.substitute(ty, map)),
            },
            other => match &*self.seen(other) {
                Ty::Fn(params, ret) => Ty::Fn(
                    params.iter().map(|p| self.substitute(p, map)).collect(),
                    Box::new(self.substitute(ret, map)),
                ),
                Ty::Tuple(items) => Ty::Tuple(items.iter().map(|i| self.substitute(i, map)).collect()),
                Ty::Array(item) => Ty::Array(Box::new(self.substitute(item, map))),
                Ty::Map(k, v) => Ty::Map(Box::new(self.substitute(k, map)), Box::new(self.substitute(v, map))),
                Ty::Enum { id, name, args } => Ty::Enum {
                    id: *id,
                    name: name.clone(),
                    args: args.iter().map(|a| self.substitute(a, map)).collect(),
                },
                Ty::Record(fields, tail) => {
                    let fields = fields.iter().map(|(l, t)| (l.clone(), self.substitute(t, map))).collect();
                    substitute_row(fields, *tail, map)
                }
                other => other.clone(),
            },
        }
    }

    fn try_unify(&mut self, a: &Ty, b: &Ty, reason: &Reason) -> Result<(), Clash> {
        let sa = self.shallow(a);
        let sb = self.shallow(b);
        match (&sa, &sb) {
            (Ty::Var(x), Ty::Var(y)) if x == y => Ok(()),
            // A rigid variable is not bound to it.
            (Ty::Error, Ty::Var(v)) | (Ty::Var(v), Ty::Error) if self.is_rigid(*v) => Ok(()),
            (Ty::Var(x), _) => self.bind(*x, &sb, reason),
            (_, Ty::Var(y)) => self.bind(*y, &sa, reason),
            (Ty::Error, _) | (_, Ty::Error) => Ok(()),
            (Ty::Vec(x), Ty::Vec(y)) if x == y => Ok(()),
            (Ty::Int, Ty::Int)
            | (Ty::Float, Ty::Float)
            | (Ty::Length, Ty::Length)
            | (Ty::Duration, Ty::Duration)
            | (Ty::Color, Ty::Color)
            | (Ty::Regex, Ty::Regex)
            | (Ty::Bytes, Ty::Bytes)
            | (Ty::Time, Ty::Time)
            | (Ty::Element, Ty::Element)
            | (Ty::Str, Ty::Str)
            | (Ty::Bool, Ty::Bool)
            | (Ty::Unit, Ty::Unit) => Ok(()),
            (Ty::Fn(ps, r), Ty::Fn(qs, s)) if ps.len() == qs.len() => {
                for (p, q) in ps.iter().zip(qs.iter()) {
                    self.try_unify(p, q, reason)?;
                }
                self.try_unify(r, s, reason)
            }
            (Ty::Tuple(xs), Ty::Tuple(ys)) if xs.len() == ys.len() => {
                for (x, y) in xs.iter().zip(ys.iter()) {
                    self.try_unify(x, y, reason)?;
                }
                Ok(())
            }
            (Ty::Array(x), Ty::Array(y)) => self.try_unify(x, y, reason),
            (Ty::Map(k1, v1), Ty::Map(k2, v2)) => {
                self.try_unify(k1, k2, reason)?;
                self.try_unify(v1, v2, reason)
            }
            (Ty::Range, Ty::Range) => Ok(()),
            (Ty::Record(..), Ty::Record(..)) => self.unify_records(&sa, &sb, reason),
            (Ty::Enum { id: a, args: xs, .. }, Ty::Enum { id: b, args: ys, .. }) if a == b && xs.len() == ys.len() => {
                for (x, y) in xs.iter().zip(ys.iter()) {
                    self.try_unify(x, y, reason)?;
                }
                Ok(())
            }
            _ => Err(Clash::Mismatch(a.clone(), b.clone())),
        }
    }

    /// Row unification (SPEC 6.3, Rémy): the labels both rows have unify. A label that only one row has must
    /// be added to the tail of the other row, which gets the row variable `rest` as its own tail. A closed row
    /// cannot get a label, so a closed row that lacks one is `Missing`.
    fn unify_records(&mut self, a: &Ty, b: &Ty, reason: &Reason) -> Result<(), Clash> {
        let (Ty::Record(fa, ta), Ty::Record(fb, tb)) = (a, b) else {
            unreachable!("unify_records is called with two records");
        };
        let mut only_a = Vec::new();
        for (label, t) in fa {
            match fb.iter().find(|(l, _)| l == label) {
                Some((_, u)) => self.try_unify(t, u, reason)?,
                None => only_a.push((label.clone(), t.clone())),
            }
        }
        let only_b: Vec<(String, Ty)> = fb.iter().filter(|(l, _)| !fa.iter().any(|(m, _)| m == l)).cloned().collect();
        if only_a.is_empty() && only_b.is_empty() {
            return match (*ta, *tb) {
                (None, None) => Ok(()),
                (Some(v), None) | (None, Some(v)) if self.is_rigid(v) => {
                    let closed = if *ta == Some(v) { fb.clone() } else { fa.clone() };
                    Err(Clash::Rigid(v, Ty::Record(closed, None)))
                }
                (Some(v), None) | (None, Some(v)) => self.bind(v, &Ty::Record(Vec::new(), None), reason),
                (Some(v), Some(w)) if v == w => Ok(()),
                (Some(v), Some(w)) => self.bind(v, &Ty::Record(Vec::new(), Some(w)), reason),
            };
        }
        // Two closed records with different labels are a mismatch; E0312 is for a row that could have
        // had the field (an open row). One row variable would also have to hold labels it already has.
        if (ta.is_none() && tb.is_none()) || (ta.is_some() && ta == tb) {
            return Err(Clash::Mismatch(a.clone(), b.clone()));
        }
        let rest = self.fresh_row();
        self.bind_tail(*ta, only_b, rest, Ty::Record(fa.clone(), None), reason)?;
        self.bind_tail(*tb, only_a, rest, Ty::Record(fb.clone(), None), reason)
    }

    /// Gives the tail of a row the labels `extra` and the row variable `rest`. `owner` is the closed row
    /// that would lack the labels if the tail is missing.
    fn bind_tail(
        &mut self,
        tail: Option<u32>,
        extra: Vec<(String, Ty)>,
        rest: u32,
        owner: Ty,
        reason: &Reason,
    ) -> Result<(), Clash> {
        match tail {
            Some(v) => self.bind(v, &Ty::Record(extra, Some(rest)), reason),
            None => match extra.into_iter().next() {
                Some((label, _)) => Err(Clash::Missing(label, owner)),
                None => self.bind(rest, &Ty::Record(Vec::new(), None), reason),
            },
        }
    }

    /// A fresh row variable: a type variable that is used as the tail of a record.
    fn fresh_row(&mut self) -> u32 {
        match self.fresh() {
            Ty::Var(v) => v,
            _ => unreachable!("fresh makes a variable"),
        }
    }

    /// Binds the root variable `v` to `t` (shallow). The binding records its origin, moves the
    /// levels and constraints, and checks constraints against a concrete type. The binding is made
    /// even when a constraint fails, so that one mistake is reported once.
    fn bind(&mut self, v: u32, t: &Ty, reason: &Reason) -> Result<(), Clash> {
        if self.is_rigid(v) {
            // A rigid variable stands for any type: it is never bound, so a use that needs a concrete type is E0318.
            return match t {
                Ty::Var(w) if !self.is_rigid(*w) => self.bind(*w, &Ty::Var(v), reason),
                _ => Err(Clash::Rigid(v, t.clone())),
            };
        }
        if self.occurs(v, t) {
            return Err(Clash::Infinite(v, t.clone()));
        }
        let text = match t {
            Ty::Var(_) => format!("the same type because of {}", reason.desc),
            _ => format!("{} because of {}", self.show(t), reason.desc),
        };
        self.origin[v as usize] = Some(Mark { loc: Loc::Own(self.cur_file), span: reason.span.clone(), msg: text });
        let level = self.levels[v as usize];
        self.lower_levels(t, level);
        let needs = std::mem::take(&mut self.cons[v as usize]);
        self.subst[v as usize] = Some(t.clone());
        match t {
            Ty::Var(w) => {
                for need in needs {
                    self.need_on_var(*w, &need)?;
                }
                Ok(())
            }
            _ => {
                let mut active = Vec::new();
                for need in needs {
                    self.constrain(&need, &Ty::Var(v), &mut active)?;
                }
                Ok(())
            }
        }
    }

    /// Adds a constraint to the root variable `v`. A kind of constraint is kept once: the first request.
    fn push_need(&mut self, v: u32, need: Need) {
        let list = &mut self.cons[v as usize];
        if !list.iter().any(|n| n.constraint == need.constraint) {
            list.push(need);
        }
    }

    /// Checks that the type `src` satisfies `need` (SPEC 6.5). A variable gets the constraint. A compound type
    /// passes it on to its parts: tuple elements, record fields and the row variable of a record, and the type
    /// arguments and payloads of an enum. `active` holds the enum types whose check is under way: an enum type
    /// that is reached again is assumed to satisfy the constraint (a co-inductive check), so a recursive enum
    /// is checked once. A depth limit stops enums that grow with each level.
    fn constrain(&mut self, need: &Need, src: &Ty, active: &mut Vec<(Ty, Constraint)>) -> Result<(), Clash> {
        let t = self.shallow(src);
        if let Ty::Var(v) = t {
            return self.need_on_var(v, need);
        }
        if need.constraint == Constraint::Num {
            return match t {
                Ty::Error => Ok(()),
                Ty::Int | Ty::Float | Ty::Length | Ty::Duration | Ty::Vec(_) => Ok(()),
                other => Err(Clash::Unsatisfied(need.clone(), other)),
            };
        }
        if need.constraint == Constraint::Conv {
            return match t {
                Ty::Error => Ok(()),
                Ty::Int | Ty::Length | Ty::Duration => Ok(()),
                other => Err(Clash::Unsatisfied(need.clone(), other)),
            };
        }
        match &t {
            Ty::Error => Ok(()),
            // A function is not data: `serde` reports it as an unsatisfied constraint, not as a comparison (ADR 0020).
            Ty::Fn(..) if need.constraint == Constraint::Serde => Err(Clash::Unsatisfied(need.clone(), t.clone())),
            Ty::Fn(..) => Err(Clash::Function(need.clone(), src.clone())),
            // A regex has no constraint at all (ADR 0021): it is neither equal, ordered, hashed, numeric nor data.
            Ty::Regex | Ty::Bytes | Ty::Element | Ty::Signal => Err(Clash::Unsatisfied(need.clone(), t.clone())),
            Ty::Int
            | Ty::Float
            | Ty::Length
            | Ty::Duration
            | Ty::Color
            | Ty::Vec(_)
            | Ty::Time
            | Ty::Str
            | Ty::Bool
            | Ty::Unit => {
                if scalar_holds(need.constraint, &t) {
                    Ok(())
                } else {
                    Err(Clash::Unsatisfied(need.clone(), t))
                }
            }
            Ty::Tuple(items) => {
                for item in items {
                    self.constrain(need, item, active)?;
                }
                Ok(())
            }
            Ty::Record(fields, tail) => {
                // Records are not `ord` (SPEC 6.5); the other constraints pass to the fields and the row.
                if need.constraint == Constraint::Ord {
                    return Err(Clash::Unsatisfied(need.clone(), t));
                }
                for (_, field) in fields {
                    self.constrain(need, field, active)?;
                }
                if let Some(v) = tail {
                    self.need_on_var(*v, need)?;
                }
                Ok(())
            }
            Ty::Enum { id, args, .. } => {
                let key = (unalias(&self.zonk(&t)), need.constraint);
                if active.contains(&key) || active.len() > MAX_CHECK_DEPTH {
                    return Ok(());
                }
                let (id, args) = (*id, args.clone());
                active.push(key);
                let result = self.constrain_enum(need, id, &args, active);
                active.pop();
                result
            }
            Ty::Array(item) => {
                let item = (**item).clone();
                self.constrain(need, &item, active)
            }
            Ty::Map(k, v) => match need.constraint {
                // A map is neither ordered nor hashable; equality ignores the order of the entries.
                Constraint::Ord | Constraint::Hash => Err(Clash::Unsatisfied(need.clone(), t.clone())),
                // JSON object keys are strings, so a serde map has string keys. A variable key becomes a string.
                Constraint::Serde => {
                    let (k, v) = ((**k).clone(), (**v).clone());
                    match self.shallow(&k) {
                        Ty::Str => {}
                        Ty::Var(_) => {
                            let reason = Reason { span: need.at.clone(), origin: None, desc: "this value" };
                            self.try_unify(&k, &Ty::Str, &reason)?;
                        }
                        _ => return Err(Clash::Unsatisfied(need.clone(), t.clone())),
                    }
                    self.constrain(need, &v, active)
                }
                _ => {
                    let (k, v) = ((**k).clone(), (**v).clone());
                    self.constrain(need, &k, active)?;
                    self.constrain(need, &v, active)
                }
            },
            Ty::Range => match need.constraint {
                Constraint::Ord | Constraint::Serde => Err(Clash::Unsatisfied(need.clone(), t.clone())),
                _ => Ok(()),
            },
            Ty::Var(_) | Ty::Alias { .. } => unreachable!("a variable and an alias are handled above"),
        }
    }

    /// The parts of an enum type with the arguments `args`: the arguments, then the payload of every variant
    /// with the parameters replaced by the arguments.
    fn constrain_enum(
        &mut self,
        need: &Need,
        id: usize,
        args: &[Ty],
        active: &mut Vec<(Ty, Constraint)>,
    ) -> Result<(), Clash> {
        for arg in args {
            self.constrain(need, arg, active)?;
        }
        let Some((params, payloads)) = self.enum_payloads(id) else {
            return Ok(());
        };
        let map: HashMap<u32, Ty> = params.into_iter().zip(args.iter().cloned()).collect();
        for fields in payloads {
            for field in fields {
                let ft = substitute_exported(&field, &map);
                self.constrain(need, &ft, active)?;
            }
        }
        Ok(())
    }

    /// The type parameters of the enum `id` (its global id) and the payload types of its variants, in terms of
    /// the parameters. The enum is an own enum of the package or one of an imported package.
    /// The export of the enum `id` (its global id): an enum of this package or of an imported one.
    fn enum_export(&self, id: usize) -> Option<EnumExport> {
        self.own_enums.iter().find(|e| e.global == id).cloned().or_else(|| {
            self.exports.iter().filter_map(OnceLock::get).flat_map(|x| x.enums.iter()).find(|e| e.global == id).cloned()
        })
    }

    /// The checks of `json.decode` calls, once inference of the package is done (ADR 0020, ADR 0124). The type each call
    /// expects must be known: its variables must be variables of the type of the item it is in, which the item decodes
    /// into and which its callers fix (E0323). A call whose type has variables has no schema here: the schema is made
    /// for each instance (`None`). The schemes of the items get the variables they decode into, which is found as a
    /// fixpoint over the items, since a function that uses another decodes what that one decodes (`decodes`).
    /// The shapes of the closed types are returned by call.
    fn json_schemas(&mut self) -> HashMap<NodeId, Option<JsonSchema>> {
        let items = self.items.len();
        // The variables of each item's scheme: the only variables an item may decode into.
        let own: Vec<Vec<u32>> = (0..items)
            .map(|i| self.item_schemes[i].as_ref().map_or(Vec::new(), |s| s.vars.iter().map(|(v, _)| *v).collect()))
            .collect();
        let mut decodes: Vec<Vec<u32>> = vec![Vec::new(); items];
        let mut out = HashMap::new();
        for (call, file, from, span) in std::mem::take(&mut self.decode_calls) {
            self.cur_file = file;
            let Some(found) = self.types[call.0 as usize].clone() else {
                continue;
            };
            let found = unalias(&self.zonk(&found));
            let Ty::Enum { args, .. } = &found else {
                continue;
            };
            let decoded = args[0].clone();
            let mut vars = Vec::new();
            self.free_vars(&decoded, &mut vars);
            if vars.is_empty() {
                let mut enums = Vec::new();
                let mut memo = Vec::new();
                let root = self.json_shape(&decoded, &mut enums, &mut memo);
                out.insert(call, Some(JsonSchema { root, enums }));
                continue;
            }
            let mut fixed = true;
            for v in vars {
                match from {
                    Some(i) if own[i].contains(&v) => {
                        if !decodes[i].contains(&v) {
                            decodes[i].push(v);
                        }
                    }
                    _ => fixed = false,
                }
            }
            if !fixed {
                self.error(
                    "E0323",
                    "the type decoded by json.decode must be known here; annotate it, or give the function a type variable in its result with `where serde a`".into(),
                    span.clone(),
                    vec![(span, "the type this call expects is not known".into())],
                );
                continue;
            }
            out.insert(call, None);
        }
        // The uses of the items: the variables each one decodes into are the variables of its instance.
        let uses: Vec<DecodeUse> = std::mem::take(&mut self.decode_uses)
            .into_iter()
            .map(|u| {
                let map = u.map.iter().map(|(v, t)| (*v, unalias(&self.zonk(t)))).collect();
                DecodeUse { map, ..u }
            })
            .collect();
        let targets = |target: &DecodeTarget, decodes: &[Vec<u32>]| -> Vec<u32> {
            match target {
                DecodeTarget::Own(g) => decodes[*g].clone(),
                DecodeTarget::Foreign(vars) => vars.clone(),
            }
        };
        let mut changed = true;
        while changed {
            changed = false;
            for u in &uses {
                let Some(i) = u.from else {
                    continue;
                };
                for w in targets(&u.target, &decodes) {
                    let inst = u.map.get(&w).cloned().unwrap_or(Ty::Var(w));
                    let mut vars = Vec::new();
                    self.free_vars(&inst, &mut vars);
                    for v in vars {
                        if own[i].contains(&v) && !decodes[i].contains(&v) {
                            decodes[i].push(v);
                            changed = true;
                        }
                    }
                }
            }
        }
        for u in &uses {
            for w in targets(&u.target, &decodes) {
                let inst = u.map.get(&w).cloned().unwrap_or(Ty::Var(w));
                let mut vars = Vec::new();
                self.free_vars(&inst, &mut vars);
                let fixed = vars.is_empty() || u.from.is_some_and(|i| vars.iter().all(|v| own[i].contains(v)));
                if !fixed {
                    self.cur_file = u.file;
                    let span = u.span.clone();
                    self.error(
                        "E0323",
                        "the type decoded by the function used here must be known here; annotate the place where the value is used, or give the function a type variable in its result with `where serde a`".into(),
                        span.clone(),
                        vec![(span, "a type this function decodes into is not known here".into())],
                    );
                    break;
                }
            }
        }
        for (i, vars) in decodes.into_iter().enumerate() {
            if let Some(scheme) = self.item_schemes[i].as_mut() {
                scheme.decodes = vars;
            }
        }
        out
    }

    /// The checks of `calls.offer` calls, once inference of the package is done (ADR 0111): the function's parameters
    /// are `string`, `int`, `float` or `bool`, and its result `()`, one of those, or `Result[r, string]` with such an
    /// `r` (E0349). A parameter or result whose type is still open is not known (E0349 as well).
    fn offer_schemas(&mut self) -> HashMap<NodeId, OfferSchema> {
        let mut out = HashMap::new();
        let result_id = self.prelude_enum("Result").map(|e| e.global);
        for (call, file, f, span) in std::mem::take(&mut self.offer_calls) {
            self.cur_file = file;
            let Some(found) = self.types[f.0 as usize].clone() else {
                continue;
            };
            let found = unalias(&self.zonk(&found));
            let (params, result) = match found {
                Ty::Fn(params, ret) => (params, *ret),
                Ty::Error => continue,
                Ty::Var(_) => {
                    self.error(
                        "E0349",
                        "the function given to calls.offer must be known here; annotate its parameters and result"
                            .into(),
                        span.clone(),
                        vec![(span, "the type of this function is not known".into())],
                    );
                    continue;
                }
                other => {
                    let text = self.show(&other);
                    self.error(
                        "E0349",
                        format!("calls.offer takes a function, not `{text}`"),
                        span.clone(),
                        vec![(span, "this argument is not a function".into())],
                    );
                    continue;
                }
            };
            let params: Vec<Ty> = params.iter().map(|p| unalias(&self.zonk(p))).collect();
            let result = unalias(&self.zonk(&result));
            let mut bad = false;
            for p in &params {
                if has_var(p) {
                    self.error(
                        "E0349",
                        "a parameter of the function given to calls.offer is not known here; annotate it".into(),
                        span.clone(),
                        vec![(span.clone(), "the type of this parameter is not known".into())],
                    );
                    bad = true;
                } else if !offer_param_ok(p) {
                    let text = self.show(p);
                    self.error(
                        "E0349",
                        format!("the parameter type `{text}` cannot be carried by a call"),
                        span.clone(),
                        vec![(span.clone(), "a parameter is `string`, `int`, `float` or `bool`".into())],
                    );
                    bad = true;
                }
            }
            let result_ok = match &result {
                Ty::Enum { id, args, .. } if Some(*id) == result_id && args.len() == 2 => {
                    offer_result_ok(&args[0]) && args[1] == Ty::Str
                }
                other => offer_result_ok(other),
            };
            if has_var(&result) {
                self.error(
                    "E0349",
                    "the result of the function given to calls.offer is not known here; annotate it".into(),
                    span.clone(),
                    vec![(span.clone(), "the type of this result is not known".into())],
                );
                bad = true;
            } else if !result_ok {
                let text = self.show(&result);
                self.error(
                    "E0349",
                    format!("the result type `{text}` cannot be carried by a call"),
                    span.clone(),
                    vec![(
                        span.clone(),
                        "a result is `()`, `string`, `int`, `float`, `bool` or `Result[r, string]` with such an `r`"
                            .into(),
                    )],
                );
                bad = true;
            }
            if bad {
                continue;
            }
            let mut enums = Vec::new();
            let mut memo = Vec::new();
            let shapes: Vec<JsonShape> = params.iter().map(|p| self.json_shape(p, &mut enums, &mut memo)).collect();
            let root = if shapes.len() == 1 { shapes[0].clone() } else { JsonShape::Tuple(shapes) };
            let param_texts = params.iter().map(|p| self.show(p)).collect();
            let result_text = self.show(&result);
            out.insert(
                call,
                OfferSchema { params, result, args: JsonSchema { root, enums }, param_texts, result_text },
            );
        }
        out
    }

    /// The type of each `state`, as the checker prints it (ADR 0034).
    fn state_types(&mut self) -> HashMap<NodeId, String> {
        let mut out = HashMap::new();
        for (id, ty, _) in self.states.clone() {
            let t = unalias(&self.zonk(&ty));
            out.insert(id, self.show(&t));
        }
        out
    }

    /// The JSON schema of the props record of each component of the package, by global id (ADR 0020 mapping, used by
    /// `kachel render --props`). A component with a prop that does not satisfy `serde` has none.
    /// The JSON schema of each `state` whose type has no variable and satisfies `serde` (ADR 0024): what `--state`
    /// decodes its value into. A state of another type has none.
    fn state_schemas(&mut self) -> HashMap<NodeId, JsonSchema> {
        let mut out = HashMap::new();
        for (id, ty, span) in self.states.clone() {
            let t = unalias(&self.zonk(&ty));
            if has_var(&t) {
                continue;
            }
            let need = Need {
                constraint: Constraint::Serde,
                from_scheme: false,
                op: "state",
                op_span: span.clone(),
                at: span,
                file: self.cur_file,
            };
            if self.constrain(&need, &t, &mut Vec::new()).is_err() {
                continue;
            }
            let mut enums = Vec::new();
            let mut memo = Vec::new();
            let root = self.json_shape(&t, &mut enums, &mut memo);
            out.insert(id, JsonSchema { root, enums });
        }
        out
    }

    fn component_schemas(&mut self) -> HashMap<usize, JsonSchema> {
        let mut out = HashMap::new();
        let items = self.items;
        for (i, item) in items.iter().enumerate() {
            let Item::Fn(f) = item else {
                continue;
            };
            if f.component.is_none() {
                continue;
            }
            let Ty::Fn(params, _) = self.item_tys[i].clone() else {
                continue;
            };
            let props = unalias(&self.zonk(&params[0]));
            if has_var(&props) || !matches!(props, Ty::Record(_, None)) {
                continue;
            }
            let need = Need {
                constraint: Constraint::Serde,
                from_scheme: false,
                op: "component",
                op_span: f.name.span.clone(),
                at: f.name.span.clone(),
                file: self.cur_file,
            };
            if self.constrain(&need, &props, &mut Vec::new()).is_err() {
                continue;
            }
            let mut enums = Vec::new();
            let mut memo = Vec::new();
            let root = self.json_shape(&props, &mut enums, &mut memo);
            out.insert(self.base + i, JsonSchema { root, enums });
        }
        out
    }

    /// The JSON shape of a type that has no variable and satisfies `serde`. An enum is entered once per
    /// instance (`memo`), so a recursive enum refers to itself by index.
    fn json_shape(&mut self, t: &Ty, enums: &mut Vec<JsonEnum>, memo: &mut Vec<(usize, Vec<Ty>, usize)>) -> JsonShape {
        match t {
            Ty::Int => JsonShape::Int,
            Ty::Float => JsonShape::Float,
            Ty::Length => JsonShape::Length,
            Ty::Duration => JsonShape::Duration,
            Ty::Time => JsonShape::Time,
            Ty::Color => JsonShape::Color,
            Ty::Vec(n) => JsonShape::Vec(*n),
            Ty::Bool => JsonShape::Bool,
            Ty::Str => JsonShape::Str,
            Ty::Unit => JsonShape::Unit,
            Ty::Tuple(items) => JsonShape::Tuple(items.iter().map(|i| self.json_shape(i, enums, memo)).collect()),
            Ty::Record(fields, _) => JsonShape::Record(
                fields.iter().map(|(label, ft)| (label.clone(), self.json_shape(ft, enums, memo))).collect(),
            ),
            Ty::Array(item) => JsonShape::Array(Box::new(self.json_shape(item, enums, memo))),
            Ty::Map(_, v) => JsonShape::Map(Box::new(self.json_shape(v, enums, memo))),
            Ty::Alias { ty, .. } => self.json_shape(ty, enums, memo),
            Ty::Enum { id, name, args } => {
                let option = self.prelude_enum("Option").map(|e| e.global);
                if option == Some(*id) {
                    return JsonShape::Option(Box::new(self.json_shape(&args[0], enums, memo)));
                }
                if let Some((_, _, index)) = memo.iter().find(|(mid, margs, _)| mid == id && margs == args) {
                    return JsonShape::Enum(*index);
                }
                let index = enums.len();
                enums.push(JsonEnum { id: *id, name: name.clone(), variants: Vec::new() });
                memo.push((*id, args.clone(), index));
                let Some(en) = self.enum_export(*id) else { unreachable!("an enum type has an export") };
                let params: Vec<u32> =
                    en.variants.first().map(|v| v.scheme.vars.iter().map(|(p, _)| *p).collect()).unwrap_or_default();
                let map: HashMap<u32, Ty> = params.into_iter().zip(args.iter().cloned()).collect();
                let mut variants = Vec::new();
                for v in en.variants.iter() {
                    let fields = match &v.scheme.ty {
                        Ty::Fn(fields, _) => fields.clone(),
                        _ => Vec::new(),
                    };
                    let mut shapes = Vec::new();
                    for field in &fields {
                        let ft = unalias(&substitute_exported(field, &map));
                        shapes.push(self.json_shape(&ft, enums, memo));
                    }
                    variants.push((v.name.clone(), shapes));
                }
                enums[index].variants = variants;
                JsonShape::Enum(index)
            }
            // Such a program does not run, so the shape is never used (ADR 0087).
            Ty::Error => JsonShape::Unit,
            Ty::Fn(..) | Ty::Range | Ty::Regex | Ty::Bytes | Ty::Element | Ty::Signal | Ty::Var(_) => {
                unreachable!("serde rejects functions, ranges, regexes, bytes, elements, signals and variables")
            }
        }
    }

    fn enum_payloads(&self, id: usize) -> Option<(Vec<u32>, Vec<Vec<Ty>>)> {
        let en = self.own_enums.iter().find(|e| e.global == id).or_else(|| {
            self.exports.iter().filter_map(OnceLock::get).flat_map(|x| x.enums.iter()).find(|e| e.global == id)
        })?;
        let params = en.variants.first().map(|v| v.scheme.vars.iter().map(|(p, _)| *p).collect()).unwrap_or_default();
        let payloads = en
            .variants
            .iter()
            .map(|v| match &v.scheme.ty {
                Ty::Fn(fields, _) => fields.clone(),
                _ => Vec::new(),
            })
            .collect();
        Some((params, payloads))
    }

    /// Reports a clash of `constrain` at `span`. `direct` is a comparison: its operator is labelled too.
    fn report_constraint(&mut self, clash: Clash, span: Range<usize>, direct: bool) {
        match clash {
            Clash::Unsatisfied(need, t) => self.report_unsatisfied(&need, &t, span, direct),
            Clash::Function(need, src) => self.report_function(&need, &src, span, direct),
            Clash::Undeclared(need, v) => self.report_undeclared(&need, v, span),
            _ => unreachable!("only constraint clashes come from constrain"),
        }
    }

    /// E0316: functions cannot be compared. The labels show the operator and where the function type came from.
    fn report_function(&mut self, need: &Need, src: &Ty, span: Range<usize>, direct: bool) {
        let mut labels = Vec::new();
        if direct || need.from_scheme {
            labels.extend(need.required_by());
        }
        labels.extend(self.chain(src));
        self.push_marks("E0316", "functions cannot be compared".into(), span, labels, vec![], vec![]);
    }

    /// E0317: after `main` is checked, a variable that still carries a constraint and is not quantified by a
    /// scheme has no type. `fallback` is where the error points when every constraint comes from a scheme.
    fn check_ambiguous(&mut self, start: usize, fallback: Range<usize>) {
        let before = self.diags.len();
        self.report_ambiguous(start, fallback);
        let found = self.diags.split_off(before);
        self.ambiguous.extend(found);
    }

    fn report_ambiguous(&mut self, start: usize, fallback: Range<usize>) {
        for v in start..self.subst.len() {
            if self.subst[v].is_some()
                || self.cons[v].is_empty()
                || self.is_rigid(v as u32)
                || self.quantified.contains(&(v as u32))
            {
                continue;
            }
            let needs = self.cons[v].clone();
            let shown = self.show(&Ty::Var(v as u32));
            let (span, labels) = match needs.iter().find(|n| !n.from_scheme) {
                Some(n) => (n.at.clone(), vec![(n.at.clone(), "no type is known for this expression".to_string())]),
                None => (fallback.clone(), vec![]),
            };
            let file = needs.iter().find(|n| !n.from_scheme).map_or(self.cur_file, |n| n.file);
            let saved = std::mem::replace(&mut self.cur_file, file);
            self.push(
                "E0317",
                format!("cannot infer the type here: {shown}"),
                span,
                labels,
                vec!["add an annotation".to_string()],
                vec![],
            );
            self.cur_file = saved;
        }
    }

    /// Unifies the expected type with the found one, reporting the failure at the reason's span.
    fn unify(&mut self, expected: &Ty, found: &Ty, reason: &Reason) {
        if let Err(clash) = self.try_unify(expected, found, reason) {
            self.report_clash(clash, expected, found, reason);
        }
    }

    fn report_clash(&mut self, clash: Clash, expected: &Ty, found: &Ty, reason: &Reason) {
        match clash {
            Clash::Unsatisfied(..) | Clash::Function(..) | Clash::Undeclared(..) => {
                self.report_constraint(clash, reason.span.clone(), false)
            }
            Clash::Rigid(v, t) => self.report_rigid(v, &t, reason),
            Clash::Infinite(v, t) => self.report_infinite(v, &t, reason),
            Clash::Mismatch(a, b) => self.report_mismatch(expected, found, &a, &b, reason),
            Clash::Missing(label, record) => self.report_missing(&label, &record, expected, found, reason),
        }
    }

    /// E0312: a closed record has no field `label`. The labels show where the records came from.
    fn report_missing(&mut self, label: &str, record: &Ty, expected: &Ty, found: &Ty, reason: &Reason) {
        let shown = self.show(record);
        let mut labels: Vec<Mark> = Vec::new();
        for list in [self.chain(expected), self.chain(found)] {
            for l in list {
                if labels.len() < 4 && !labels.iter().any(|x| x.is_at(&l)) {
                    labels.push(l);
                }
            }
        }
        self.push_marks(
            "E0312",
            format!("{shown} has no field `{label}`"),
            reason.span.clone(),
            labels,
            vec![],
            vec![],
        );
    }

    /// `T does not support OP` (E0310). For `string` with `+` the fix is `..`. `direct` is a comparison at
    /// `span`, whose operator is labelled.
    fn report_unsatisfied(&mut self, need: &Need, t: &Ty, span: Range<usize>, direct: bool) {
        let shown = self.show(t);
        let message = format!("{shown} does not support {}", need.op);
        let (notes, fixes) = match (t, need.op) {
            (Ty::Str, "+") => (
                vec!["use .. to concatenate strings".to_string()],
                match need.op_span.is_empty() {
                    true => vec![],
                    false => vec![FixEdit {
                        message: "replace + with ..".to_string(),
                        loc: Loc::Own(need.file),
                        span: need.op_span.clone(),
                        text: "..".to_string(),
                    }],
                },
            ),
            (Ty::Str, "+=") => (vec!["use `x = x .. y` to concatenate strings".to_string()], vec![]),
            _ if need.constraint == Constraint::Serde => (
                vec!["a JSON value cannot hold a function, a range, a regex or a map whose keys are not strings"
                    .to_string()],
                vec![],
            ),
            _ => (vec![], vec![]),
        };
        // A constraint of an intrinsic has no position in a file (its `op_span` is empty): no label for it.
        let labels = if need.from_scheme || direct { need.required_by().into_iter().collect() } else { vec![] };
        self.push_marks("E0310", message, span, labels, notes, fixes);
    }

    /// E0311: a variable would have to contain itself. The message names the variable and its type.
    fn report_infinite(&mut self, v: u32, t: &Ty, reason: &Reason) {
        let var = Ty::Var(v);
        let (names, wh) = self.render(&[&var, t]);
        let message = format!("cannot construct the infinite type {} = {}{wh}", names[0], names[1]);
        let labels = self.chain(&var);
        self.push_marks("E0311", message, reason.span.clone(), labels, vec![], vec![]);
    }

    fn report_mismatch(&mut self, expected: &Ty, found: &Ty, a: &Ty, b: &Ty, reason: &Reason) {
        let (names, wh) = self.render(&[expected, found]);
        let (e, f) = (&names[0], &names[1]);
        let mut labels = match &reason.origin {
            Some((span, desc)) => {
                let loc = Loc::Own(self.origin_file.unwrap_or(self.cur_file));
                vec![Mark { loc, span: span.clone(), msg: format!("{e} expected because of {desc}") }]
            }
            None => vec![],
        };
        // The origin chain of both sides, nearest first, at most four labels: where the conflicting
        // types came from. The direct labels above are kept as they are.
        let mut chained = 0;
        for list in [self.chain(expected), self.chain(found), self.chain(a), self.chain(b)] {
            for label in list {
                let known = labels.iter().any(|l| l.is_at(&label));
                if !known && chained < 4 {
                    labels.push(label);
                    chained += 1;
                }
            }
        }
        let mut notes = Vec::new();
        let mut fixes = Vec::new();
        let (ze, zf) = (unalias(&self.zonk(expected)), unalias(&self.zonk(found)));
        // A vector beside an int gets the same note and fix (`v * 2` is `v * 2.0`, ADR 0084).
        let vector_int = matches!((&ze, &zf), (Ty::Vec(_), Ty::Int) | (Ty::Int, Ty::Vec(_)));
        if matches!((&ze, &zf), (Ty::Int, Ty::Float) | (Ty::Float, Ty::Int)) || vector_int {
            notes.push("int and float are never converted implicitly".to_string());
            // The int side is the expected side when it is `e`, and the found side otherwise.
            let int_side = if ze == Ty::Int {
                reason.origin.as_ref().filter(|_| self.origin_file.is_none()).map(|(span, _)| span.clone())
            } else {
                Some(reason.span.clone())
            };
            match int_side.filter(|s| self.int_lits.contains(&(self.cur_file, s.clone()))) {
                Some(span) => {
                    let lit = &self.files[self.cur_file].text[span.clone()];
                    fixes.push((format!("write {lit}.0"), span, format!("{lit}.0")));
                }
                None if vector_int => notes.push("for an `int` variable, write `float(n)`".to_string()),
                None => {}
            }
        }
        // A number beside a vector is a `float` (ADR 0084): where a vector is meant, the parameter or variable
        // has its type.
        if matches!((&ze, &zf), (Ty::Float, Ty::Vec(_)) | (Ty::Vec(_), Ty::Float)) {
            notes.push(
                "a number beside a vector is a `float`; where a vector is meant, write the type, for example \
                 `tint: Vec4`"
                    .to_string(),
            );
        }
        // Vectors of two sizes never meet, and an open record of the letters `x y z w` is not a vector (ADR 0084).
        if let (Ty::Vec(_), Ty::Vec(_)) = (&ze, &zf) {
            notes.push("both sides must be the same vector type: `Vec2` and `Vec3` do not mix".to_string());
        }
        // A field that reads like a swizzle: one to four of the letters `x y z w`.
        let letters = |t: &Ty| {
            matches!(t, Ty::Record(fields, _) if !fields.is_empty() && fields.iter().all(|(label, _)| {
                (1..=4).contains(&label.len()) && label.chars().all(|c| "xyzw".contains(c))
            }))
        };
        if matches!((&ze, &zf), (Ty::Vec(_), t) | (t, Ty::Vec(_)) if letters(t)) {
            notes.push(
                "a record with the fields `x`, `y`, `z` or `w` is not a vector: a parameter that is a vector needs its type, \
                 `v: Vec2`"
                    .to_string(),
            );
        }
        let loc = Loc::Own(self.cur_file);
        let fixes = fixes.into_iter().map(|(message, span, text)| FixEdit { message, loc, span, text }).collect();
        self.push_marks("E0301", format!("expected {e}, found {f}{wh}"), reason.span.clone(), labels, notes, fixes);
    }

    /// The origin records along the bindings of a type: the variable's own binding first, then the
    /// variables it is bound to. At most 4 entries.
    fn chain(&self, t: &Ty) -> Vec<Mark> {
        let mut out = Vec::new();
        let mut t = t.clone();
        while let Ty::Var(v) = &t {
            let v = *v as usize;
            out.extend(self.origin[v].clone());
            match &self.subst[v] {
                Some(next) => t = next.clone(),
                None => break,
            }
        }
        out.truncate(4);
        out
    }

    /// Renders the types of one message with shared variable names (a, b, c, ...), in order of first
    /// appearance. Returns the rendered types, and the trailing `where` clause for the constraints of
    /// the named variables (empty if there are none).
    fn render(&self, tys: &[&Ty]) -> (Vec<String>, String) {
        let mut names = Namer::default();
        let texts = tys
            .iter()
            .map(|t| {
                let z = self.zonk(t);
                self.render_ty(&z, &mut names)
            })
            .collect();
        // One clause per kind of constraint, in the order num, eq, ord, hash; nothing is simplified.
        let mut clauses = Vec::new();
        for &(is_row, v) in &names.order {
            let name = if is_row {
                let index = names.rows.iter().position(|x| *x == v).unwrap_or(0);
                row_name(index)
            } else {
                let index = names.types.iter().position(|x| *x == v).unwrap_or(0);
                letter_name(index)
            };
            let mut kinds: Vec<Constraint> = self.cons[v as usize].iter().map(|n| n.constraint).collect();
            kinds.sort();
            kinds.dedup();
            for kind in kinds {
                clauses.push(format!("{} {name}", kind.text()));
            }
        }
        let wh = if clauses.is_empty() { String::new() } else { format!(" where {}", clauses.join(", ")) };
        (texts, wh)
    }

    /// The name of the `index`-th variable of a message that is not rigid: `a`, `b`, ... or `r`, `r2`, ...,
    /// skipping the names of rigid variables, so that a message never names two variables alike.
    fn free_name(&self, row: bool, index: usize) -> String {
        let rigid: Vec<&str> = self.rigid.values().map(|info| info.name.as_str()).collect();
        let mut free = 0;
        let mut k = 0;
        loop {
            let candidate = if row { row_name(k) } else { letter_name(k) };
            k += 1;
            if rigid.contains(&candidate.as_str()) {
                continue;
            }
            if free == index {
                return candidate;
            }
            free += 1;
        }
    }

    fn render_ty(&self, t: &Ty, names: &mut Namer) -> String {
        match t {
            Ty::Int => "int".into(),
            Ty::Float => "float".into(),
            Ty::Length => "Length".into(),
            Ty::Duration => "Duration".into(),
            Ty::Color => "Color".into(),
            Ty::Vec(n) => format!("Vec{n}"),
            Ty::Regex => "Regex".into(),
            Ty::Bytes => "Bytes".into(),
            Ty::Time => "Time".into(),
            Ty::Element => "Element".into(),
            Ty::Str => "string".into(),
            Ty::Bool => "bool".into(),
            Ty::Unit => "()".into(),
            Ty::Fn(params, ret) => {
                let ps: Vec<String> = params.iter().map(|p| self.render_ty(p, names)).collect();
                format!("fn({}) -> {}", ps.join(", "), self.render_ty(ret, names))
            }
            Ty::Enum { name, args, .. } => {
                if args.is_empty() {
                    return name.clone();
                }
                let parts: Vec<String> = args.iter().map(|a| self.render_ty(a, names)).collect();
                format!("{name}[{}]", parts.join(", "))
            }
            Ty::Alias { name, args, .. } => {
                if args.is_empty() {
                    return name.clone();
                }
                let parts: Vec<String> = args.iter().map(|a| self.render_ty(a, names)).collect();
                format!("{name}[{}]", parts.join(", "))
            }
            Ty::Array(item) => format!("[{}]", self.render_ty(item, names)),
            Ty::Map(k, v) => format!("Map[{}, {}]", self.render_ty(k, names), self.render_ty(v, names)),
            Ty::Range => "Range".into(),
            Ty::Signal => "signal".into(),
            Ty::Error => "?".into(),
            Ty::Tuple(items) => {
                let parts: Vec<String> = items.iter().map(|i| self.render_ty(i, names)).collect();
                format!("({})", parts.join(", "))
            }
            Ty::Record(fields, tail) => {
                let parts: Vec<String> =
                    fields.iter().map(|(label, t)| format!("{label}: {}", self.render_ty(t, names))).collect();
                let mut text = parts.join(", ");
                if let Some(v) = tail {
                    let name = match self.rigid.get(v) {
                        Some(info) => info.name.clone(),
                        None => {
                            let index = match names.rows.iter().position(|x| x == v) {
                                Some(i) => i,
                                None => {
                                    names.rows.push(*v);
                                    names.order.push((true, *v));
                                    names.rows.len() - 1
                                }
                            };
                            self.free_name(true, index)
                        }
                    };
                    text.push_str(if text.is_empty() { "| " } else { " | " });
                    text.push_str(&name);
                }
                format!("{{{text}}}")
            }
            Ty::Var(v) => {
                if let Some(info) = self.rigid.get(v) {
                    return info.name.clone();
                }
                let index = match names.types.iter().position(|x| x == v) {
                    Some(i) => i,
                    None => {
                        names.types.push(*v);
                        names.order.push((false, *v));
                        names.types.len() - 1
                    }
                };
                self.free_name(false, index)
            }
        }
    }

    /// One type rendered alone, with its `where` clause.
    fn show(&self, t: &Ty) -> String {
        let (mut texts, wh) = self.render(&[t]);
        format!("{}{wh}", texts.remove(0))
    }

    fn error(&mut self, code: &'static str, message: String, span: Range<usize>, labels: Vec<(Range<usize>, String)>) {
        self.push(code, message, span, labels, vec![], vec![]);
    }

    /// A label in the current file.
    fn mark(&self, span: Range<usize>, msg: String) -> Mark {
        Mark { loc: Loc::Own(self.cur_file), span, msg }
    }

    /// Records a diagnostic whose labels are in the current file. A fix is given as (message, span to
    /// replace, new text).
    fn push(
        &mut self,
        code: &'static str,
        message: String,
        span: Range<usize>,
        labels: Vec<(Range<usize>, String)>,
        notes: Vec<String>,
        fixes: Vec<(String, Range<usize>, String)>,
    ) {
        let loc = Loc::Own(self.cur_file);
        let marks = labels.into_iter().map(|(span, msg)| Mark { loc, span, msg }).collect();
        let fixes = fixes.into_iter().map(|(message, span, text)| FixEdit { message, loc, span, text }).collect();
        self.push_marks(code, message, span, marks, notes, fixes);
    }

    /// The display path and the text of a file of the package or of an imported package.
    fn source(&self, loc: Loc) -> (&'a str, &'a str) {
        let files: &'a [SourceFile] = self.files;
        match loc {
            Loc::Own(f) => (&files[f].display, &files[f].text),
            Loc::Other(p, f) => {
                let export: &'a Export = self.exports[p].get().expect("an imported package is exported");
                (&export.files[f].display, &export.files[f].text)
            }
        }
    }

    /// Records a diagnostic with labels and fixes anywhere in the package or its imports. The primary
    /// span is in the current file.
    fn push_marks(
        &mut self,
        code: &'static str,
        message: String,
        span: Range<usize>,
        marks: Vec<Mark>,
        notes: Vec<String>,
        fixes: Vec<FixEdit>,
    ) {
        let (file, text) = self.source(Loc::Own(self.cur_file));
        if matches!(code, "E0201" | "E0210" | "E0215" | "E0217") {
            let name = &text[span.clone()];
            // The name of an item of an import that has an item without a name.
            let qualified = name.contains('.') || text[..span.start].ends_with('.');
            if self.is_skipped(name) || qualified && self.import_skips("") {
                return;
            }
        }
        let mut d = Diagnostic {
            code: code.to_string(),
            severity: Severity::Error,
            message,
            file: file.to_string(),
            span: span_of(text, span),
            labels: Vec::new(),
            notes,
            fixes: Vec::new(),
        };
        for mark in marks {
            let (display, text) = self.source(mark.loc);
            d.labels.push(Label {
                file: (mark.loc != Loc::Own(self.cur_file)).then(|| display.to_string()),
                span: span_of(text, mark.span),
                message: mark.msg,
            });
        }
        for fix in fixes {
            let (display, text) = self.source(fix.loc);
            d.fixes.push(Fix {
                message: fix.message,
                edits: vec![Edit { file: display.to_string(), span: span_of(text, fix.span), text: fix.text }],
            });
        }
        self.diags.push(d);
    }

    /// Whether the declaration of the unknown name `path` (`name` or `package.name`) can be in text that the parser
    /// skipped after a syntax error, in this package or in one that the file imports (ADR 0087).
    fn is_skipped(&self, path: &str) -> bool {
        let name = path.rsplit('.').next().unwrap_or(path);
        self.scopes.iter().flatten().any(|local| local.name.is_empty())
            || self.skipped.contains("")
            || self.skipped.contains(name)
            || self.import_skips(name)
    }

    /// Whether the parser skipped `name` in a package that the current file imports.
    fn import_skips(&self, name: &str) -> bool {
        let mut exports = self.imports[self.cur_file].iter().filter_map(|i| self.exports[i.target?].get());
        exports.any(|export| export.skipped.contains(name))
    }

    /// The export of the package: its top-level names with their schemes. Items whose type was not
    /// generalised (top-level lets that are not values) get a scheme over their free variables.
    fn export(&mut self) -> Export {
        let items = self.items;
        let mut names = HashMap::new();
        for (j, item) in items.iter().enumerate() {
            let (name, vis, vis_span, item_start) = match item {
                // Its name is one of the skipped names.
                Item::Fn(f) if f.unfinished => continue,
                Item::Fn(f) => (f.name.clone(), f.vis, f.vis_span.clone(), f.span.start),
                Item::Let(l) => match &l.pattern {
                    Pattern::Bind { name, .. } => (name.clone(), l.vis, l.vis_span.clone(), l.span.start),
                    _ => continue,
                },
                // Enums are exported with their types and variants (`enums`), not as names.
                Item::Enum(_) | Item::Alias(_) => continue,
            };
            if names.contains_key(&name.name) {
                continue;
            }
            let (scheme, shared) = match self.item_schemes[j].clone() {
                Some(s) => (s, false),
                None => (self.export_scheme(&self.item_tys[j].clone()), true),
            };
            names.insert(
                name.name.clone(),
                Named {
                    global: self.base + j,
                    vis,
                    file: self.item_file[j],
                    name_span: name.span.clone(),
                    vis_span,
                    item_start,
                    scheme,
                    decode: false,
                    offer: false,
                    shared,
                    reactive: match item {
                        Item::Let(l) => l.reactive,
                        _ => None,
                    },
                },
            );
        }
        // Only the public intrinsics are exported; the others are helpers of their own package (M1 ticket #13).
        for (k, (intrinsic, _)) in self.intrinsics.iter().enumerate().filter(|(_, (i, _))| i.public) {
            names.entry(intrinsic.name.clone()).or_insert(Named {
                global: intrinsic.global,
                vis: Visibility::Pub,
                file: 0,
                name_span: 0..0,
                vis_span: None,
                item_start: 0,
                scheme: self.intrinsic_schemes[k].clone(),
                decode: intrinsic.decode,
                offer: intrinsic.offer,
                shared: false,
                reactive: None,
            });
        }
        let mut components = HashMap::new();
        for item in items.iter() {
            if let Item::Fn(f) = item {
                if let Some(spec) = &f.component {
                    let props = spec.props.iter().map(|p| (p.name.name.clone(), p.default.is_some())).collect();
                    components.insert(f.name.name.clone(), props);
                }
            }
        }
        Export {
            files: self.files.to_vec(),
            names,
            enums: self.own_enums.clone(),
            aliases: self.aliases.clone(),
            components,
            skipped: self.skipped.clone(),
        }
    }

    fn export_scheme(&self, t: &Ty) -> Scheme {
        let ty = self.zonk(t);
        let mut vars = Vec::new();
        self.free_vars(&ty, &mut vars);
        Scheme { vars: vars.into_iter().map(|v| (v, self.cons[v as usize].clone())).collect(), ty, decodes: Vec::new() }
    }
}

/// Whether an entry of an element is an error node (ADR 0087).
fn is_error_entry(entry: &ElementEntry) -> bool {
    matches!(entry, ElementEntry::Child(c) | ElementEntry::Bare(c) if matches!(c.kind, ExprKind::Error(_)))
}

/// Whether a literal `opacity` is a float outside 0.0 to 1.0: `1.5`, or `-0.5` (E0331).
fn is_float_outside_unit(value: &Expr) -> bool {
    match &value.kind {
        ExprKind::Float(v) => *v < 0.0 || *v > 1.0,
        ExprKind::Unary { op: UnOp::Neg, operand, .. } => matches!(operand.kind, ExprKind::Float(v) if v > 0.0),
        _ => false,
    }
}

/// Whether the prop `prop_name` of the built-in element `builtin` glides (M6, ADR 0077): a length, a float, a color or
/// a paint stack. Other props change at once.
fn prop_glides(builtin: ElementRef, prop_name: &str) -> bool {
    elements::element_props(builtin).iter().find(|s| s.name == prop_name).is_some_and(|s| {
        // An `effect` glides as a whole, as a paint stack does (#174): `effect = Shader(...) ~ Smooth`.
        matches!(
            s.ty,
            elements::PropTy::Length
                | elements::PropTy::Float
                | elements::PropTy::Color
                | elements::PropTy::Paints
                | elements::PropTy::Enum("Effect")
        )
    })
}

/// Whether a spacing value is a negative length literal: `-4px`, or a length written below zero.
fn is_negative_length(value: &Expr) -> bool {
    match &value.kind {
        ExprKind::Unary { op: UnOp::Neg, operand, .. } => matches!(operand.kind, ExprKind::Length(_)),
        ExprKind::Length(v) => *v < 0.0,
        _ => false,
    }
}
