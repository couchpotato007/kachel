//! The `std/map` natives on the runtime layout (ADR 0036, "Natives (M3-05)"). A map is its entries in insertion order; a
//! key is found by `value_ops::eq` on its words (a linear search for now: the hash index comes with M3-07). The natives
//! take the key type and the value type in `tys`, in that order. Operations that return a map build a new one: the
//! arguments are borrowed.

use kachel_sema::Ty;
use kachel_std::MapOp;

use crate::heap::{array_len, array_new, array_words, boxed_words, map_entries, map_new, release, MapEntry};
use crate::natives::{copy_retained, put_words};
use crate::typeinfo::{type_info, Installed, TypeInfo};
use crate::value_ops::eq;
use crate::{Layout, NativeFn, RtCtx, OK};

/// The native of a `std/map` operation.
pub fn map_fn(op: MapOp) -> NativeFn {
    match op {
        MapOp::New => new,
        MapOp::From => from,
        MapOp::Has => has,
        MapOp::Fetch => fetch,
        MapOp::Insert => insert,
        MapOp::Remove => remove,
        MapOp::Len => len,
        MapOp::Keys => keys,
        MapOp::Values => values,
    }
}

/// A type and its pointer mask, as a part of a map object.
fn part(info: &TypeInfo) -> (Ty, Vec<bool>) {
    (info.ty().clone(), info.layout().ptrs().to_vec())
}

/// Releases the pointer words of `words`, one value of a layout whose pointer words are `mask`.
///
/// # Safety
/// The caller gives up the references that `words` holds.
unsafe fn release_words(words: &[u64], mask: &[bool]) {
    for (i, word) in words.iter().enumerate() {
        if mask[i % mask.len()] {
            release(*word);
        }
    }
}

/// The words of the argument at word `from`, `n` of them.
///
/// # Safety
/// `args` has at least `from + n` words.
unsafe fn words_at<'a>(args: *const u64, from: usize, n: usize) -> &'a [u64] {
    std::slice::from_raw_parts(args.add(from), n)
}

/// The position of the entry whose key has the words `key`, if the map `map` has one.
///
/// # Safety
/// `map` is a live map object of the runtime.
unsafe fn position(map: u64, key_ty: &Ty, key: &[u64]) -> Option<usize> {
    map_entries(map).iter().position(|(stored, _)| eq(key_ty, stored, key))
}

/// The entries of `map` as new entries, each key and value retained.
///
/// # Safety
/// `map` is a live map object of the runtime, and the masks are those of its key and value types.
unsafe fn copied_entries(map: u64, key_mask: &[bool], value_mask: &[bool]) -> Vec<MapEntry> {
    map_entries(map)
        .iter()
        .map(|(key, value)| (copy_retained(key, key_mask), copy_retained(value, value_mask)))
        .collect()
}

/// `forall k, v. fn() -> Map[k, v]`: the empty map.
unsafe extern "C" fn new(_ctx: *mut RtCtx, tys: *const &'static TypeInfo, _args: *const u64, ret: *mut u64) -> u32 {
    put_words(ret, &[map_new(part(*tys), part(*tys.add(1)), Vec::new())]);
    OK
}

/// `forall k, v. fn([(k, v)]) -> Map[k, v]`: the map of the pairs; a later pair replaces the value of an earlier key,
/// which keeps its place.
unsafe extern "C" fn from(_ctx: *mut RtCtx, tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    let (k, v) = (*tys, *tys.add(1));
    let (key_mask, value_mask) = (k.layout().ptrs(), v.layout().ptrs());
    let pair = type_info(&Ty::Tuple(vec![k.ty().clone(), v.ty().clone()]));
    let boxed = Layout::is_boxed_aggregate(pair.ty(), &Installed);
    let (key_words, pair_words) = (k.layout().words(), pair.layout().words());
    let array = *args;
    let all = array_words(array);
    let mut entries: Vec<MapEntry> = Vec::new();
    for i in 0..array_len(array) {
        let element = &all[i * pair_words..(i + 1) * pair_words];
        // A pair of more than four words is one boxed object; a small pair is its two parts in order.
        let body: &[u64] = if boxed { boxed_words(element[0]) } else { element };
        let (key, value) = (&body[..key_words], &body[key_words..]);
        match entries.iter().position(|(stored, _)| eq(k.ty(), stored, key)) {
            Some(at) => {
                let old = std::mem::replace(&mut entries[at].1, copy_retained(value, value_mask));
                release_words(&old, value_mask);
            }
            None => entries.push((copy_retained(key, key_mask), copy_retained(value, value_mask))),
        }
    }
    put_words(ret, &[map_new(part(k), part(v), entries)]);
    OK
}

/// `forall k, v. fn(Map[k, v], k) -> bool`: whether the map has the key.
unsafe extern "C" fn has(_ctx: *mut RtCtx, tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    let key = words_at(args, 1, (*tys).layout().words());
    *ret = u64::from(position(*args, (*tys).ty(), key).is_some());
    OK
}

/// `forall k, v. fn(Map[k, v], k) -> v`: the value of a key the map has (the caller checks with `has` first).
unsafe extern "C" fn fetch(_ctx: *mut RtCtx, tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    let (k, v) = (*tys, *tys.add(1));
    let key = words_at(args, 1, k.layout().words());
    let Some(at) = position(*args, k.ty(), key) else {
        panic!("kachel-rt: fetch is called for a key that is present")
    };
    let value = map_entries(*args)[at].1.as_slice();
    put_words(ret, &copy_retained(value, v.layout().ptrs()));
    OK
}

/// `forall k, v. fn(Map[k, v], k, v) -> Map[k, v]`: the map with the key set to the value; an existing key keeps its
/// place.
unsafe extern "C" fn insert(_ctx: *mut RtCtx, tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    let (k, v) = (*tys, *tys.add(1));
    let (key_mask, value_mask) = (k.layout().ptrs(), v.layout().ptrs());
    let key = words_at(args, 1, k.layout().words());
    let value = words_at(args, 1 + k.layout().words(), v.layout().words());
    let mut entries = copied_entries(*args, key_mask, value_mask);
    match entries.iter().position(|(stored, _)| eq(k.ty(), stored, key)) {
        Some(at) => {
            let old = std::mem::replace(&mut entries[at].1, copy_retained(value, value_mask));
            release_words(&old, value_mask);
        }
        None => entries.push((copy_retained(key, key_mask), copy_retained(value, value_mask))),
    }
    put_words(ret, &[map_new(part(k), part(v), entries)]);
    OK
}

/// `forall k, v. fn(Map[k, v], k) -> Map[k, v]`: the map without the key; the other entries keep their order.
unsafe extern "C" fn remove(_ctx: *mut RtCtx, tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    let (k, v) = (*tys, *tys.add(1));
    let (key_mask, value_mask) = (k.layout().ptrs(), v.layout().ptrs());
    let key = words_at(args, 1, k.layout().words());
    let entries: Vec<MapEntry> = map_entries(*args)
        .iter()
        .filter(|(stored, _)| !eq(k.ty(), stored, key))
        .map(|(stored, value)| (copy_retained(stored, key_mask), copy_retained(value, value_mask)))
        .collect();
    put_words(ret, &[map_new(part(k), part(v), entries)]);
    OK
}

/// `forall k, v. fn(Map[k, v]) -> int`: the number of entries.
unsafe extern "C" fn len(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    *ret = map_entries(*args).len() as u64;
    OK
}

/// `forall k, v. fn(Map[k, v]) -> [k]`: the keys in insertion order.
unsafe extern "C" fn keys(_ctx: *mut RtCtx, tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    let (k, mask) = (*tys, (*tys).layout().ptrs());
    let entries = map_entries(*args);
    let mut items = Vec::new();
    for (key, _) in entries {
        items.extend(copy_retained(key, mask));
    }
    put_words(ret, &[array_new(k.ty().clone(), mask.to_vec(), entries.len(), items)]);
    OK
}

/// `forall k, v. fn(Map[k, v]) -> [v]`: the values in insertion order.
unsafe extern "C" fn values(_ctx: *mut RtCtx, tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    let (v, mask) = (*tys.add(1), (*tys.add(1)).layout().ptrs());
    let entries = map_entries(*args);
    let mut items = Vec::new();
    for (_, value) in entries {
        items.extend(copy_retained(value, mask));
    }
    put_words(ret, &[array_new(v.ty().clone(), mask.to_vec(), entries.len(), items)]);
    OK
}
