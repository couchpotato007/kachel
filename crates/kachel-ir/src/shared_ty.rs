//! The type of an expression, shared between the expressions that have it (#337). A program has many expressions and few
//! types: the sample bar has 73,000 of the one and 2,800 of the other, and a copy of its type at each expression was the
//! largest part of a program in memory. It reads as a `Ty`.

use crate::Ty;
use std::cell::RefCell;
use std::collections::HashSet;
use std::ops::Deref;
use std::sync::Arc;

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct SharedTy(Arc<Ty>);

thread_local! {
    /// The types made on this thread while a `Sharing` is alive.
    static TYPES: RefCell<Option<HashSet<Arc<Ty>>>> = const { RefCell::new(None) };
}

/// While it is alive, equal types made on this thread are one: for the lowering and the monomorphization, which make the
/// expressions of a whole program. Without it a type made from a `Ty` is its own.
pub(crate) struct Sharing {
    /// The types of the sharing around this one.
    outer: Option<HashSet<Arc<Ty>>>,
}

impl Sharing {
    pub(crate) fn start() -> Sharing {
        Sharing { outer: TYPES.with(|types| types.borrow_mut().replace(HashSet::new())) }
    }
}

impl Drop for Sharing {
    fn drop(&mut self) {
        TYPES.with(|types| *types.borrow_mut() = self.outer.take());
    }
}

impl SharedTy {
    /// The type as one of its own.
    pub fn to_ty(&self) -> Ty {
        (*self.0).clone()
    }
}

impl From<Ty> for SharedTy {
    fn from(ty: Ty) -> SharedTy {
        TYPES.with(|types| {
            let mut types = types.borrow_mut();
            let Some(types) = types.as_mut() else { return SharedTy(Arc::new(ty)) };
            if let Some(known) = types.get(&ty) {
                return SharedTy(Arc::clone(known));
            }
            let made = Arc::new(ty);
            types.insert(Arc::clone(&made));
            SharedTy(made)
        })
    }
}

impl From<&Ty> for SharedTy {
    fn from(ty: &Ty) -> SharedTy {
        let known = TYPES.with(|types| types.borrow().as_ref().and_then(|types| types.get(ty).cloned()));
        known.map(SharedTy).unwrap_or_else(|| ty.clone().into())
    }
}

impl Deref for SharedTy {
    type Target = Ty;

    fn deref(&self) -> &Ty {
        &self.0
    }
}

impl PartialEq<Ty> for SharedTy {
    fn eq(&self, other: &Ty) -> bool {
        *self.0 == *other
    }
}

impl std::fmt::Display for SharedTy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, f)
    }
}

impl std::fmt::Debug for SharedTy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&self.0, f)
    }
}

#[cfg(test)]
mod tests {
    use super::{SharedTy, Sharing};
    use crate::Ty;
    use std::sync::Arc;

    #[test]
    fn equal_types_are_one_while_they_are_shared() {
        let list = || Ty::Array(Box::new(Ty::Int));
        let alone = [SharedTy::from(list()), SharedTy::from(list())];
        assert_eq!(alone[0], alone[1]);
        assert!(!Arc::ptr_eq(&alone[0].0, &alone[1].0));
        let sharing = Sharing::start();
        let shared = [SharedTy::from(list()), SharedTy::from(&list())];
        assert!(Arc::ptr_eq(&shared[0].0, &shared[1].0));
        {
            let _inner = Sharing::start();
            assert!(!Arc::ptr_eq(&shared[0].0, &SharedTy::from(list()).0), "a sharing of its own");
        }
        assert!(Arc::ptr_eq(&shared[0].0, &SharedTy::from(list()).0), "the outer one goes on");
        drop(sharing);
        assert!(!Arc::ptr_eq(&shared[0].0, &SharedTy::from(list()).0));
    }
}
