//! The runtime value layout of Kachel (ADR 0036): one C-ABI memory layout shared by all backends.
//!
//! A value is a sequence of 8-byte words. Heap objects start with a two-word header. This crate does not depend on the
//! IR: the caller installs the enums it needs (`install_enums`), and an `Owned` pairs the words with their `TypeInfo`.

pub mod build;
mod bytes;
mod ctx;
mod fuzzy;
mod heap;
mod layout;
pub mod natives;
mod owned;
pub mod pin;
pub mod subst;
pub mod time;
pub mod typeinfo;
pub mod uniform;
pub mod value_ops;

pub use bytes::{bytes_get, bytes_new};
pub use ctx::{call_closure, CallHook, NativeFn, RtCtx, RtPanic, OK, PANIC};
pub use heap::closures;
pub use heap::{
    allocations, array_copy, array_len, array_new, array_push, array_words, boxed_new, boxed_new_at, boxed_set,
    boxed_words, closure_code, closure_env, closure_func, closure_instance, closure_new, closure_rewrite,
    closure_set_code, closure_with_instance, descriptor_of, drop_reuse, free_token, give_up_live, is_unique, kind_of,
    live_objects, live_objects_total, map_entries, map_new, opaque_get, opaque_new, release, retain, retains, str_get,
    str_new, take_over_live, variant_new, variant_new_at, variant_payload, variant_tag, Descriptor, MapEntry, ObjKind,
    Part, ARRAY_BUF, ARRAY_LEN, BOXED_BODY, CLOSURE_CODE, CLOSURE_ENV, CLOSURE_FUNC, NO_INSTANCE, REF_COUNT_OFFSET,
    VARIANT_BODY, VARIANT_TAG,
};
pub use layout::{Decls, Layout, UNBOXED_WORDS};
pub use owned::{release_pointers, share_words, OutOfBounds, Owned, Step};
pub use pin::{closure_pin, closure_pinned, for_each_closure, holds_closure};
pub use typeinfo::{
    enum_name, fingerprint, install_enum_types, install_enums, install_option, is_option, reach, type_info,
    type_info_with, EnumDecl, EnumTypes, Reach, TypeInfo,
};

#[cfg(test)]
mod build_tests;
#[cfg(test)]
mod bytes_tests;
#[cfg(test)]
mod closure_list_tests;
#[cfg(test)]
mod heap_tests;
#[cfg(test)]
mod layout_tests;
#[cfg(test)]
mod owned_tests;
#[cfg(test)]
mod pin_tests;
#[cfg(test)]
mod subst_tests;
#[cfg(test)]
mod typeinfo_tests;
#[cfg(test)]
mod uniform_tests;
