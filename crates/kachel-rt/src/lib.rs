//! The runtime value layout of Kachel (ADR 0036): one C-ABI memory layout shared by all backends.
//!
//! A value is a sequence of 8-byte words. Heap objects start with a two-word header. This crate does not depend on the
//! IR: the caller installs the enums it needs (`install_enums`), and an `Owned` pairs the words with their `TypeInfo`.

pub mod build;
mod ctx;
mod heap;
mod layout;
mod owned;
pub mod pin;
pub mod natives;
pub mod subst;
pub mod time;
pub mod typeinfo;
pub mod uniform;
pub mod value_ops;

pub use ctx::{call_closure, CallHook, NativeFn, RtCtx, RtPanic, OK, PANIC};
pub use heap::{
    array_copy, array_len, array_new, array_push, array_words, boxed_new, boxed_set, boxed_words, closure_code, closure_env,
    closure_func, closure_instance, closure_new, closure_set_code, closure_with_instance, descriptor_of, is_unique, kind_of,
    allocations, live_objects, live_objects_total, map_entries, retains, map_new, opaque_get, opaque_new, release, retain, str_get, str_new, variant_new,
    variant_payload, variant_tag, Descriptor, ARRAY_BUF, ARRAY_LEN, boxed_new_at, drop_reuse, free_token, variant_new_at,
    MapEntry, ObjKind, Part, BOXED_BODY, CLOSURE_CODE, CLOSURE_ENV, CLOSURE_FUNC, NO_INSTANCE, REF_COUNT_OFFSET, VARIANT_BODY,
    VARIANT_TAG,
};
pub use pin::{closure_pin, closure_pinned, for_each_closure};
pub use layout::{Decls, Layout, UNBOXED_WORDS};
pub use owned::{release_pointers, share_words, OutOfBounds, Owned, Step};
pub use typeinfo::{
    enum_name, fingerprint, install_enum_types, install_enums, install_option, is_option, reach, type_info, type_info_with,
    EnumDecl, EnumTypes, Reach, TypeInfo,
};

#[cfg(test)]
mod layout_tests;
#[cfg(test)]
mod build_tests;
#[cfg(test)]
mod heap_tests;
#[cfg(test)]
mod owned_tests;
#[cfg(test)]
mod pin_tests;
#[cfg(test)]
mod subst_tests;
#[cfg(test)]
mod uniform_tests;
