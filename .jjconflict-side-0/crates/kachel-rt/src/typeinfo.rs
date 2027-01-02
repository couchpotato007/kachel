//! Type information for the natives (ADR 0036, "Natives (M3-05)"): a concrete type with its layout, interned per type.
//!
//! The enums of the program are installed per thread before anything runs (`install_enums`): a layout needs to know
//! whether an enum has a payload, and `show` needs the names of the variants. Installing clears the types this thread found;
//! the entries themselves are kept for the whole process (`KEPT`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};

use kachel_sema::Ty;

use crate::layout::{Decls, Layout};

/// A concrete type and its layout. Interned and leaked: a `&'static TypeInfo` lives for the whole run.
#[derive(Debug)]
pub struct TypeInfo {
    ty: Ty,
    layout: Layout,
}

impl TypeInfo {
    pub fn ty(&self) -> &Ty {
        &self.ty
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }
}

/// An enum of the program: its id (the global item id) and its variants by tag, with the payload count of each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumDecl {
    pub id: usize,
    pub variants: Vec<(String, usize)>,
}

/// The payload types of an enum of the program (M3-08 G6): its name, its type parameters, and the types of each variant's
/// payload (by tag) in those parameters. Installed with `install_enum_types`; the runtime retypes an enum value with them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumTypes {
    pub id: usize,
    pub name: String,
    pub params: Vec<u32>,
    pub variants: Vec<Vec<Ty>>,
}

#[derive(Default)]
struct Table {
    enums: HashMap<usize, Vec<(String, usize)>>,
    /// The payload types of the enums that have them (see `install_enum_types`), by enum id.
    enum_types: HashMap<usize, (Vec<u32>, Vec<Vec<Ty>>)>,
    /// The names of the enums whose types are installed, by enum id (for `fingerprint`).
    enum_names: HashMap<usize, String>,
    /// The id of the prelude's `Option`, which JSON encodes as `null` or its item (ADR 0020).
    option: Option<usize>,
    /// Keyed by the type itself (M3-08): hashing a type is cheap, formatting it is not.
    types: HashMap<Ty, &'static TypeInfo>,
}

thread_local! {
    static TABLE: RefCell<Table> = RefCell::new(Table::default());
}

/// Every entry made so far, of all threads and programs, by type; a type has one entry per layout, as an enum of the same
/// id can gain or lose its payload in the next program. A reload and each compile thread install the enums again and
/// would leak every type once more without it (ADR 0110, "Reloads (#282)").
static KEPT: LazyLock<Mutex<HashMap<Ty, Vec<&'static TypeInfo>>>> = LazyLock::new(Mutex::default);

/// The entry of `ty` with `layout`: the one kept, or a new one.
fn keep(ty: &Ty, layout: Layout) -> &'static TypeInfo {
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(found) = kept.get(ty).and_then(|all| all.iter().find(|info| info.layout == layout)) {
        return found;
    }
    let info: &'static TypeInfo = Box::leak(Box::new(TypeInfo { ty: ty.clone(), layout }));
    kept.entry(ty.clone()).or_default().push(info);
    info
}

/// Installs the enums of the program for this thread and forgets the types interned so far.
pub fn install_enums(enums: &[EnumDecl]) {
    TABLE.with(|t| {
        let mut t = t.borrow_mut();
        t.enums = enums.iter().map(|e| (e.id, e.variants.clone())).collect();
        t.enum_types.clear();
        t.enum_names.clear();
        t.option = None;
        t.types.clear();
    });
}

/// Installs the payload types of the enums of the program for this thread (after `install_enums`). An enum without them
/// keeps its words when it is retyped (see `Owned::retype`).
pub fn install_enum_types(enums: &[EnumTypes]) {
    TABLE.with(|t| {
        let mut t = t.borrow_mut();
        t.enum_types = enums.iter().map(|e| (e.id, (e.params.clone(), e.variants.clone()))).collect();
        t.enum_names = enums.iter().map(|e| (e.id, e.name.clone())).collect();
    });
}

/// The name of the installed enum `id`, if its types are installed (see `install_enum_types`).
pub fn enum_name(id: usize) -> Option<String> {
    TABLE.with(|t| t.borrow().enum_names.get(&id).cloned())
}

/// The type parameters and the payload types of the installed enum `id`, if they are installed (see `install_enum_types`).
pub fn enum_types(id: usize) -> Option<(Vec<u32>, Vec<Vec<Ty>>)> {
    TABLE.with(|t| t.borrow().enum_types.get(&id).cloned())
}

/// Marks the installed enum `id` as the prelude's `Option`. A user enum of the same name is not it.
pub fn install_option(id: usize) {
    TABLE.with(|t| t.borrow_mut().option = Some(id));
}

/// Whether `id` is the prelude's `Option` (see `install_option`).
pub fn is_option(id: usize) -> bool {
    TABLE.with(|t| t.borrow().option == Some(id))
}

/// The variants of the installed enum `id`, by tag, if it is installed.
pub fn enum_variants(id: usize) -> Option<Vec<(String, usize)>> {
    TABLE.with(|t| t.borrow().enums.get(&id).cloned())
}

/// The layout facts of the installed enums. An enum that is not installed has no payload.
pub struct Installed;

impl Decls for Installed {
    fn has_payload(&self, enum_id: usize) -> bool {
        TABLE.with(|t| {
            t.borrow().enums.get(&enum_id).is_some_and(|variants| variants.iter().any(|(_, arity)| *arity > 0))
        })
    }
}

/// What a type reaches (ADR 0053, points 3 and 4): the ids of the enums it names, through its arguments and through the
/// payloads of those enums, and whether it reaches a closure, an element or a signal, or an opaque object (a regex or
/// bytes). Uses the installed enums.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Reach {
    pub enums: Vec<usize>,
    pub closure: bool,
    /// An `Element` or a `Signal`: a handle to the runtime, which a reload never keeps.
    pub element: bool,
    /// A `Regex`: an opaque object holding a Rust value, which has no JSON form. A `Bytes` is not one: the scene shows its
    /// length (ADR 0106).
    pub opaque: bool,
}

/// What `ty` reaches (see `Reach`).
pub fn reach(ty: &Ty) -> Reach {
    let mut out = Reach::default();
    visit(ty, &mut out);
    out
}

fn visit(ty: &Ty, out: &mut Reach) {
    match ty {
        Ty::Fn(..) => out.closure = true,
        Ty::Element | Ty::Signal => out.element = true,
        Ty::Regex => out.opaque = true,
        Ty::Tuple(items) => items.iter().for_each(|t| visit(t, out)),
        Ty::Record(fields, _) => fields.iter().for_each(|(_, t)| visit(t, out)),
        Ty::Array(item) => visit(item, out),
        Ty::Map(k, v) => {
            visit(k, out);
            visit(v, out);
        }
        Ty::Alias { ty, .. } => visit(ty, out),
        Ty::Enum { id, args, .. } => {
            args.iter().for_each(|t| visit(t, out));
            if !out.enums.contains(id) {
                out.enums.push(*id);
                if let Some((_, variants)) = enum_types(*id) {
                    variants.iter().flatten().for_each(|t| visit(t, out));
                }
            }
        }
        _ => {}
    }
}

/// The fingerprint of a state's type (ADR 0053, point 3): the printed type, then one line per enum the type reaches, with
/// its name, its variants and the payload types of each (the lines sorted). A state is kept only if its fingerprint is
/// unchanged, so an enum whose variants changed does not keep its values.
pub fn fingerprint(printed: &str, ty: &Ty) -> String {
    let mut lines: Vec<String> = reach(ty).enums.iter().map(|id| enum_line(*id)).collect();
    lines.sort();
    let mut out = printed.to_string();
    for line in lines {
        out.push('\n');
        out.push_str(&line);
    }
    out
}

fn enum_line(id: usize) -> String {
    let name = enum_name(id).unwrap_or_else(|| format!("enum #{id}"));
    let Some((_, payloads)) = enum_types(id) else {
        return name;
    };
    let variants: Vec<String> = payloads
        .iter()
        .enumerate()
        .map(|(tag, payload)| {
            let variant = enum_variants(id).and_then(|v| v.get(tag).map(|(n, _)| n.clone())).unwrap_or_default();
            let types: Vec<String> = payload.iter().map(|t| t.to_string()).collect();
            format!("{variant}({})", types.join(", "))
        })
        .collect();
    format!("{name} = {}", variants.join(" | "))
}

/// The interned information of the concrete type `ty`, with the enums of the installed program. Panics when `ty` has no
/// layout (a type variable, an open row).
pub fn type_info(ty: &Ty) -> &'static TypeInfo {
    type_info_with(ty, &Installed)
}

/// The interned information of the concrete type `ty`, whose layout takes its enum facts from `decls`. The enum facts of
/// one program do not change within a run, so every caller gives the same answer for one type.
pub fn type_info_with(ty: &Ty, decls: &dyn Decls) -> &'static TypeInfo {
    if let Some(found) = TABLE.with(|t| t.borrow().types.get(ty).copied()) {
        return found;
    }
    let info = keep(ty, Layout::of(ty, decls));
    TABLE.with(|t| t.borrow_mut().types.insert(ty.clone(), info));
    info
}
