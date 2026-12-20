//! Type information for the natives (ADR 0036, "Natives (M3-05)"): a concrete type with its layout, interned per type.
//!
//! The enums of the program are installed per thread before anything runs (`install_enums`): a layout needs to know
//! whether an enum has a payload, and `show` needs the names of the variants. Installing clears the interned types.

use std::cell::RefCell;
use std::collections::HashMap;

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

#[derive(Default)]
struct Table {
    enums: HashMap<usize, Vec<(String, usize)>>,
    /// The id of the prelude's `Option`, which JSON encodes as `null` or its item (ADR 0020).
    option: Option<usize>,
    /// Keyed by the `Debug` text of the type, which is unique for a type.
    types: HashMap<String, &'static TypeInfo>,
}

thread_local! {
    static TABLE: RefCell<Table> = RefCell::new(Table::default());
}

/// Installs the enums of the program for this thread and forgets the types interned so far.
pub fn install_enums(enums: &[EnumDecl]) {
    TABLE.with(|t| {
        let mut t = t.borrow_mut();
        t.enums = enums.iter().map(|e| (e.id, e.variants.clone())).collect();
        t.option = None;
        t.types.clear();
    });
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
            t.borrow()
                .enums
                .get(&enum_id)
                .is_some_and(|variants| variants.iter().any(|(_, arity)| *arity > 0))
        })
    }
}

/// The interned information of the concrete type `ty`, with the enums of the installed program. Panics when `ty` has no
/// layout (a type variable, an open row).
pub fn type_info(ty: &Ty) -> &'static TypeInfo {
    type_info_with(ty, &Installed)
}

/// The interned information of the concrete type `ty`, whose layout takes its enum facts from `decls`. The enum facts of
/// one program do not change within a run, so every caller gives the same answer for one type.
pub fn type_info_with(ty: &Ty, decls: &dyn Decls) -> &'static TypeInfo {
    let key = format!("{ty:?}");
    if let Some(found) = TABLE.with(|t| t.borrow().types.get(&key).copied()) {
        return found;
    }
    let info: &'static TypeInfo = Box::leak(Box::new(TypeInfo { ty: ty.clone(), layout: Layout::of(ty, decls) }));
    TABLE.with(|t| t.borrow_mut().types.insert(key, info));
    info
}
