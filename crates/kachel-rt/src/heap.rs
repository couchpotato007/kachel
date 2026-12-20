//! Heap objects (ADR 0036, "Layout details (M3-04)"): the header, the interned descriptors, allocation, reference
//! counts and release.
//!
//! Every object is a run of 8-byte words. Words 0 and 1 are the header. The body follows, and its shape by kind:
//!
//! - `Str`: word 2 is the length, the UTF-8 bytes start at word 3.
//! - `Array`: word 2 the length, word 3 the capacity (= length), word 4 a pointer to the element buffer.
//! - `Map`: word 2 a pointer to a `Vec` of entries (key words, value words).
//! - `Closure`: word 2 the code pointer (the JIT's closure entry; 0 for the interpreter's), word 3 the function id, word 4
//!   the instance word (the JIT's adapter, or the interpreter's instance id), the environment from word 5.
//! - `Variant`: word 2 the tag, the payload from word 3.
//! - `Boxed`: the tuple or record words from word 2.
//! - `Opaque`: word 2 a pointer to a `Box<dyn Any>`.
//!
//! The descriptor says which body words are pointers, and the types of the parts, so that `release` frees an object
//! without knowing its type. Descriptors are interned: one leaked `Descriptor` per distinct shape.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicUsize, Ordering};

use kachel_sema::Ty;

/// The kind of a heap object (word 0 of the header, next to the reference count).
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjKind {
    Str,
    Array,
    Map,
    Closure,
    Variant,
    Boxed,
    Opaque,
}

/// What `release` and equality need to know about the body of an object of one shape.
///
/// `parts` are the types of the body's parts: the payload fields of a variant, the fields of a boxed tuple or
/// record, the environment of a closure, `[element]` for an array, `[key, value]` for a map. `masks[i]` gives the
/// pointer words of part `i`. `flat` is the concatenation of the masks (the words of the body, in order).
#[derive(Debug, PartialEq, Eq)]
pub struct Descriptor {
    kind: ObjKind,
    parts: Vec<Ty>,
    masks: Vec<Vec<bool>>,
    flat: Vec<bool>,
}

impl Descriptor {
    pub fn kind(&self) -> ObjKind {
        self.kind
    }

    pub fn parts(&self) -> &[Ty] {
        &self.parts
    }

    pub fn masks(&self) -> &[Vec<bool>] {
        &self.masks
    }

    pub fn flat(&self) -> &[bool] {
        &self.flat
    }
}

/// The header of every object: the reference count (non-atomic: the runtime is single-threaded), the kind, the flags
/// (0 for now) and the descriptor.
#[repr(C)]
struct Header {
    rc: u32,
    kind: ObjKind,
    flags: u16,
    desc: &'static Descriptor,
}

const _: () = assert!(std::mem::size_of::<Header>() == 16);

const HEADER_WORDS: usize = 2;
const STR_LEN: usize = 2;
const STR_BYTES: usize = 3;
pub const ARRAY_LEN: usize = 2;
const ARRAY_CAP: usize = 3;
pub const ARRAY_BUF: usize = 4;
const ARRAY_WORDS: usize = 5;
const MAP_DATA: usize = 2;
const MAP_WORDS: usize = 3;
/// The word of a closure's code pointer, and the first word of its environment (the JIT reads both by these offsets).
pub const CLOSURE_CODE: usize = 2;
pub const CLOSURE_FUNC: usize = 3;
const CLOSURE_INSTANCE: usize = 4;
pub const CLOSURE_ENV: usize = 5;
/// The word of a variant object's tag, and the first word of its payload (the JIT reads both by these offsets).
pub const VARIANT_TAG: usize = 2;
pub const VARIANT_BODY: usize = 3;
pub const BOXED_BODY: usize = 2;
const OPAQUE_BOX: usize = 2;
const OPAQUE_WORDS: usize = 3;

/// A part of a body: its type and its pointer mask.
pub type Part = (Ty, Vec<bool>);

/// An entry of a map: its key words and its value words.
pub type MapEntry = (Vec<u64>, Vec<u64>);

thread_local! {
    static LIVE: Cell<usize> = const { Cell::new(0) };
    static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
    static RETAINS: Cell<u64> = const { Cell::new(0) };
    static DESCRIPTORS: RefCell<Vec<&'static Descriptor>> = const { RefCell::new(Vec::new()) };
}

/// The live objects of all threads: every allocation adds one, every free takes one away.
static LIVE_TOTAL: AtomicUsize = AtomicUsize::new(0);

/// The number of heap objects allocated and not yet freed on this thread.
pub fn live_objects() -> usize {
    LIVE.with(|c| c.get())
}

/// The number of heap objects allocated on this thread so far (monotonic; frees do not count).
pub fn allocations() -> u64 {
    ALLOCATIONS.with(|c| c.get())
}

/// The number of references added to heap objects on this thread so far (monotonic; releases do not count). Used by the
/// JIT tests of the borrowed reads (ADR 0054, 67-C).
pub fn retains() -> u64 {
    RETAINS.with(|c| c.get())
}

/// The number of heap objects allocated and not yet freed, over all threads.
pub fn live_objects_total() -> usize {
    LIVE_TOTAL.load(Ordering::SeqCst)
}

fn intern(kind: ObjKind, parts: Vec<Ty>, masks: Vec<Vec<bool>>) -> &'static Descriptor {
    let flat = masks.concat();
    let wanted = Descriptor { kind, parts, masks, flat };
    DESCRIPTORS.with(|all| {
        let mut all = all.borrow_mut();
        if let Some(found) = all.iter().find(|d| ***d == wanted) {
            return *found;
        }
        let leaked: &'static Descriptor = Box::leak(Box::new(wanted));
        all.push(leaked);
        leaked
    })
}

fn split(parts: Vec<Part>) -> (Vec<Ty>, Vec<Vec<bool>>) {
    parts.into_iter().unzip()
}

/// Allocates an object of `words` words (header included) with its header written and reference count 1.
fn alloc(kind: ObjKind, desc: &'static Descriptor, words: usize) -> u64 {
    debug_assert!(words >= HEADER_WORDS);
    let mem: &mut [u64] = Box::leak(vec![0u64; words].into_boxed_slice());
    let p = mem.as_mut_ptr() as u64;
    // SAFETY: `p` is the start of `words >= 2` zeroed, 8-aligned words that nothing else refers to, and a `Header` is
    // two words long and 8-aligned.
    unsafe { (p as *mut Header).write(Header { rc: 1, kind, flags: 0, desc }) };
    LIVE.with(|c| c.set(c.get() + 1));
    ALLOCATIONS.with(|c| c.set(c.get() + 1));
    LIVE_TOTAL.fetch_add(1, Ordering::SeqCst);
    p
}

/// Copies `words` into the body of `p` starting at word `at`.
fn fill(p: u64, at: usize, words: &[u64]) {
    for (i, w) in words.iter().enumerate() {
        // SAFETY: `p` is an object of ours that has room for the body words, as `alloc` sized it for `words`.
        unsafe { set_word(p, at + i, *w) };
    }
}

/// Reads word `i` of the object `p`.
///
/// # Safety
/// `p` must be a live object of this runtime and `i` a word inside it.
unsafe fn word(p: u64, i: usize) -> u64 {
    *(p as *const u64).add(i)
}

/// Writes word `i` of the object `p`.
///
/// # Safety
/// `p` must be a live object of this runtime and `i` a word inside it.
unsafe fn set_word(p: u64, i: usize, value: u64) {
    *(p as *mut u64).add(i) = value;
}

/// The descriptor of the object `p`.
///
/// # Safety
/// `p` must be a live object of this runtime.
pub unsafe fn descriptor_of(p: u64) -> &'static Descriptor {
    (*(p as *const Header)).desc
}

/// The kind of the object `p`.
///
/// # Safety
/// `p` must be a live object of this runtime.
pub unsafe fn kind_of(p: u64) -> ObjKind {
    (*(p as *const Header)).kind
}

/// The words of the body of `p` from word `from`, as many as its descriptor's flat mask.
///
/// # Safety
/// `p` must be a live object of this runtime whose body starts at `from`.
unsafe fn body<'a>(p: u64, from: usize) -> &'a [u64] {
    let n = descriptor_of(p).flat().len();
    std::slice::from_raw_parts((p as *const u64).add(from), n)
}

/// Adds one reference to the object `p`.
///
/// # Safety
/// `p` must be a live object of this runtime, and the caller takes the new reference.
pub unsafe fn retain(p: u64) {
    let h = p as *mut Header;
    (*h).rc += 1;
    RETAINS.with(|c| c.set(c.get() + 1));
}

/// Drops one reference to the object `p`, freeing it and releasing what it holds when none is left.
///
/// # Safety
/// `p` must be a live object of this runtime and the caller gives up one reference it owns.
pub unsafe fn release(p: u64) {
    let h = p as *mut Header;
    debug_assert!((*h).rc > 0, "kachel-rt: release of an object with no references");
    (*h).rc -= 1;
    if (*h).rc == 0 {
        free_object(p);
    }
}

/// Releases the pointer words among `words`, as marked by `mask`.
///
/// # Safety
/// Each marked word must be a reference the caller gives up.
unsafe fn release_words(words: &[u64], mask: &[bool]) {
    for (w, is_ptr) in words.iter().zip(mask) {
        if *is_ptr {
            release(*w);
        }
    }
}

/// Frees an object whose count reached 0: releases its contents, then its memory.
///
/// # Safety
/// `p` must be a live object of this runtime with no references left.
unsafe fn free_object(p: u64) {
    let desc = descriptor_of(p);
    let total = object_words(p);
    let kind = kind_of(p);
    if kind == ObjKind::Closure {
        // The tokens of the pins (ADR 0053, point 7) go with the closure.
        crate::pin::unpin(p);
    }
    match kind {
        ObjKind::Str => {}
        ObjKind::Array => {
            let len = word(p, ARRAY_LEN) as usize;
            let elem = desc.masks()[0].as_slice();
            let w = elem.len();
            let buf = word(p, ARRAY_BUF) as *mut u64;
            let elems = std::slice::from_raw_parts(buf, len * w);
            for i in 0..len {
                release_words(&elems[i * w..(i + 1) * w], elem);
            }
            // The buffer was allocated for `cap` elements, so it is freed with that size.
            let cap = word(p, ARRAY_CAP) as usize;
            drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(buf, cap * w)));
        }
        ObjKind::Map => {
            let entries = Box::from_raw(word(p, MAP_DATA) as *mut Vec<MapEntry>);
            for (key, value) in entries.iter() {
                release_words(key, &desc.masks()[0]);
                release_words(value, &desc.masks()[1]);
            }
        }
        ObjKind::Closure => release_words(body(p, CLOSURE_ENV), desc.flat()),
        ObjKind::Variant => release_words(body(p, VARIANT_BODY), desc.flat()),
        ObjKind::Boxed => release_words(body(p, BOXED_BODY), desc.flat()),
        ObjKind::Opaque => drop(Box::from_raw(word(p, OPAQUE_BOX) as *mut Box<dyn Any>)),
    }
    LIVE.with(|c| c.set(c.get() - 1));
    LIVE_TOTAL.fetch_sub(1, Ordering::SeqCst);
    drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(p as *mut u64, total)));
}

/// The number of words of the object `p`, header included.
///
/// # Safety
/// `p` must be a live object of this runtime.
unsafe fn object_words(p: u64) -> usize {
    match kind_of(p) {
        ObjKind::Str => STR_BYTES + (word(p, STR_LEN) as usize).div_ceil(8),
        ObjKind::Array => ARRAY_WORDS,
        ObjKind::Map => MAP_WORDS,
        ObjKind::Closure => CLOSURE_ENV + descriptor_of(p).flat().len(),
        ObjKind::Variant => VARIANT_BODY + descriptor_of(p).flat().len(),
        ObjKind::Boxed => BOXED_BODY + descriptor_of(p).flat().len(),
        ObjKind::Opaque => OPAQUE_WORDS,
    }
}

/// A new string object with the bytes of `s`.
pub fn str_new(s: &str) -> u64 {
    let len = s.len();
    let p = alloc(ObjKind::Str, intern(ObjKind::Str, Vec::new(), Vec::new()), STR_BYTES + len.div_ceil(8));
    // SAFETY: the object has room for `len` bytes from word 3 (its size is `3 + ceil(len / 8)` words), and the source
    // is a valid string of `len` bytes that does not overlap the new object.
    unsafe {
        set_word(p, STR_LEN, len as u64);
        std::ptr::copy_nonoverlapping(s.as_ptr(), (p as *mut u8).add(STR_BYTES * 8), len);
    }
    p
}

/// The text of the string object `p`.
///
/// # Safety
/// `p` must be a live string object of this runtime, and the text must not be used after it is released.
pub unsafe fn str_get<'a>(p: u64) -> &'a str {
    let len = word(p, STR_LEN) as usize;
    let bytes = std::slice::from_raw_parts((p as *const u8).add(STR_BYTES * 8), len);
    std::str::from_utf8(bytes).expect("kachel-rt: a string object holds valid UTF-8")
}

/// A new array object of `len` elements. `elem` and `elem_mask` describe one element; `words` are the elements'
/// words in order, each element `elem_mask.len()` words long. The array takes the references in `words`.
pub fn array_new(elem: Ty, elem_mask: Vec<bool>, len: usize, words: Vec<u64>) -> u64 {
    assert_eq!(words.len(), len * elem_mask.len(), "kachel-rt: array words do not match the element layout");
    let desc = intern(ObjKind::Array, vec![elem], vec![elem_mask]);
    let buf = Box::leak(words.into_boxed_slice()).as_mut_ptr() as u64;
    let p = alloc(ObjKind::Array, desc, ARRAY_WORDS);
    // SAFETY: `p` is the object just allocated with `ARRAY_WORDS` words.
    unsafe {
        set_word(p, ARRAY_LEN, len as u64);
        set_word(p, ARRAY_CAP, len as u64);
        set_word(p, ARRAY_BUF, buf);
    }
    p
}

/// The number of elements of the array `p`.
///
/// # Safety
/// `p` must be a live array object of this runtime.
pub unsafe fn array_len(p: u64) -> usize {
    word(p, ARRAY_LEN) as usize
}

/// The words of the elements of the array `p`, in order.
///
/// # Safety
/// `p` must be a live array object of this runtime, and the words must not be used after it is released.
pub unsafe fn array_words<'a>(p: u64) -> &'a [u64] {
    let len = array_len(p);
    let w = descriptor_of(p).flat().len();
    std::slice::from_raw_parts(word(p, ARRAY_BUF) as *const u64, len * w)
}

/// A new array object with the elements of the array `p`, each element sharing its references: the copy takes a new
/// reference to each heap pointer word.
///
/// # Safety
/// `p` must be a live array object of this runtime.
pub unsafe fn array_copy(p: u64) -> u64 {
    let desc = descriptor_of(p);
    let (elem, mask) = (desc.parts()[0].clone(), desc.masks()[0].clone());
    let words = array_words(p).to_vec();
    if !mask.is_empty() {
        for (i, word) in words.iter().enumerate() {
            if mask[i % mask.len()] {
                retain(*word);
            }
        }
    }
    array_new(elem, mask, array_len(p), words)
}

/// Appends one element, whose words are `words`, to the array `p`. A full buffer is replaced by one of twice the
/// capacity (at least 4), and the old buffer is freed with its capacity. The array takes the references in `words`.
///
/// # Safety
/// `p` must be a live array object of this runtime, and the caller owns the references the element's words hold.
pub unsafe fn array_push(p: u64, words: &[u64]) {
    let w = descriptor_of(p).flat().len();
    assert_eq!(words.len(), w, "kachel-rt: an element has the wrong words");
    let len = word(p, ARRAY_LEN) as usize;
    let cap = word(p, ARRAY_CAP) as usize;
    if len == cap {
        let new_cap = (cap * 2).max(4);
        let old = word(p, ARRAY_BUF) as *mut u64;
        let mut grown = vec![0u64; new_cap * w];
        grown[..len * w].copy_from_slice(std::slice::from_raw_parts(old, len * w));
        // The elements moved to the new buffer; the old one is freed without releasing them.
        drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(old, cap * w)));
        let buf = Box::leak(grown.into_boxed_slice()).as_mut_ptr() as u64;
        set_word(p, ARRAY_BUF, buf);
        set_word(p, ARRAY_CAP, new_cap as u64);
    }
    let buf = word(p, ARRAY_BUF) as *mut u64;
    std::ptr::copy_nonoverlapping(words.as_ptr(), buf.add(len * w), w);
    set_word(p, ARRAY_LEN, (len + 1) as u64);
}

/// Overwrites element `i` of the array `p` with the words `words`.
///
/// # Safety
/// `p` must be a live array object of this runtime with more than `i` elements. The caller has released the references
/// the replaced element held, and owns those the new words hold.
pub unsafe fn array_set(p: u64, i: usize, words: &[u64]) {
    let w = descriptor_of(p).flat().len();
    assert!(i < array_len(p), "kachel-rt: element {i} is out of the array");
    assert_eq!(words.len(), w, "kachel-rt: an element has the wrong words");
    let buf = word(p, ARRAY_BUF) as *mut u64;
    std::ptr::copy_nonoverlapping(words.as_ptr(), buf.add(i * w), w);
}

/// A new map object with the given entries in insertion order. The map takes the references in the entries.
pub fn map_new(key: Part, value: Part, entries: Vec<MapEntry>) -> u64 {
    let desc = intern(ObjKind::Map, vec![key.0, value.0], vec![key.1, value.1]);
    let data = Box::into_raw(Box::new(entries)) as u64;
    let p = alloc(ObjKind::Map, desc, MAP_WORDS);
    // SAFETY: `p` is the object just allocated with `MAP_WORDS` words.
    unsafe { set_word(p, MAP_DATA, data) };
    p
}

/// The entries of the map `p`, in insertion order.
///
/// # Safety
/// `p` must be a live map object of this runtime, and the entries must not be used after it is released.
pub unsafe fn map_entries<'a>(p: u64) -> &'a [MapEntry] {
    let data = word(p, MAP_DATA) as *const Vec<MapEntry>;
    (*data).as_slice()
}

/// A new variant object: its tag and its payload parts, whose words are `words` in order.
pub fn variant_new(payload: Vec<Part>, tag: u64, words: &[u64]) -> u64 {
    let (parts, masks) = split(payload);
    let desc = intern(ObjKind::Variant, parts, masks);
    assert_eq!(words.len(), desc.flat().len(), "kachel-rt: payload words do not match the payload layout");
    let p = alloc(ObjKind::Variant, desc, VARIANT_BODY + words.len());
    // SAFETY: the tag word is inside the object.
    unsafe { set_word(p, VARIANT_TAG, tag) };
    fill(p, VARIANT_BODY, words);
    p
}

/// The tag of the variant object `p`.
///
/// # Safety
/// `p` must be a live variant object of this runtime.
pub unsafe fn variant_tag(p: u64) -> u64 {
    word(p, VARIANT_TAG)
}

/// The payload words of the variant object `p`.
///
/// # Safety
/// `p` must be a live variant object of this runtime, and the words must not be used after it is released.
pub unsafe fn variant_payload<'a>(p: u64) -> &'a [u64] {
    body(p, VARIANT_BODY)
}

/// A new boxed tuple or record object: its parts (the items or fields in order), whose words are `words` in order.
pub fn boxed_new(parts: Vec<Part>, words: &[u64]) -> u64 {
    let (tys, masks) = split(parts);
    let desc = intern(ObjKind::Boxed, tys, masks);
    assert_eq!(words.len(), desc.flat().len(), "kachel-rt: boxed words do not match the layout");
    let p = alloc(ObjKind::Boxed, desc, BOXED_BODY + words.len());
    fill(p, BOXED_BODY, words);
    p
}

/// The words of the boxed object `p`.
///
/// # Safety
/// `p` must be a live boxed object of this runtime, and the words must not be used after it is released.
pub unsafe fn boxed_words<'a>(p: u64) -> &'a [u64] {
    body(p, BOXED_BODY)
}

/// Whether the object `p` has one reference, the caller's: then the caller may change it in place.
///
/// # Safety
/// `p` must be a live object of this runtime.
pub unsafe fn is_unique(p: u64) -> bool {
    (*(p as *const Header)).rc == 1
}

/// Overwrites the words of the boxed object `p` from word `at` of its body with `words`.
///
/// # Safety
/// `p` must be a live boxed object of this runtime whose body holds `at + words.len()` words. The caller owns the
/// references the new words hold, and has released those the replaced words held.
pub unsafe fn boxed_set(p: u64, at: usize, words: &[u64]) {
    fill(p, BOXED_BODY + at, words);
}

/// The instance word of a built-in used as a value: a built-in has no substitution, its types come from the call (see
/// `closure_with_instance`).
pub const NO_INSTANCE: u64 = u64::MAX;

/// A new closure object for function `func` with the environment `env` (parts in order, words `words`), and no instance
/// (`NO_INSTANCE`). The interpreter makes its closures with `closure_with_instance`.
pub fn closure_new(func: u64, env: Vec<Part>, words: &[u64]) -> u64 {
    closure_with_instance(func, NO_INSTANCE, env, words)
}

/// A new closure object for function `func`, whose instance id is `instance` (ADR 0036, "Interpreter (M3-08)", G5): the
/// instance names the function and the substitution it runs with. The environment is `env` (parts in order, words
/// `words`). A top-level function used as a value is a closure with an empty environment.
pub fn closure_with_instance(func: u64, instance: u64, env: Vec<Part>, words: &[u64]) -> u64 {
    let (tys, masks) = split(env);
    let desc = intern(ObjKind::Closure, tys, masks);
    assert_eq!(words.len(), desc.flat().len(), "kachel-rt: environment words do not match the layout");
    let p = alloc(ObjKind::Closure, desc, CLOSURE_ENV + words.len());
    // SAFETY: the function and instance words are inside the object.
    unsafe {
        set_word(p, CLOSURE_FUNC, func);
        set_word(p, CLOSURE_INSTANCE, instance);
    }
    fill(p, CLOSURE_ENV, words);
    p
}

/// The instance id of the closure `p`, or `NO_INSTANCE` for a built-in.
///
/// # Safety
/// `p` must be a live closure object of this runtime.
pub unsafe fn closure_instance(p: u64) -> u64 {
    word(p, CLOSURE_INSTANCE)
}

/// The function id of the closure `p`.
///
/// # Safety
/// `p` must be a live closure object of this runtime.
pub unsafe fn closure_func(p: u64) -> u64 {
    word(p, CLOSURE_FUNC)
}

/// The environment words of the closure `p`.
///
/// # Safety
/// `p` must be a live closure object of this runtime, and the words must not be used after it is released.
pub unsafe fn closure_env<'a>(p: u64) -> &'a [u64] {
    body(p, CLOSURE_ENV)
}

/// The code word of the closure `p`: the address of its entry in the JIT, 0 for an interpreter closure.
///
/// # Safety
/// `p` must be a live closure object of this runtime.
pub unsafe fn closure_code(p: u64) -> u64 {
    word(p, CLOSURE_CODE)
}

/// Sets the code word of the closure `p` (the JIT sets it when it makes the object).
///
/// # Safety
/// `p` must be a live closure object of this runtime.
pub unsafe fn closure_set_code(p: u64, code: u64) {
    set_word(p, CLOSURE_CODE, code);
}

/// A new opaque object holding a Rust value (a compiled regular expression, for now).
pub fn opaque_new(value: Box<dyn Any>) -> u64 {
    let data = Box::into_raw(Box::new(value)) as u64;
    let p = alloc(ObjKind::Opaque, intern(ObjKind::Opaque, Vec::new(), Vec::new()), OPAQUE_WORDS);
    // SAFETY: the box word is inside the object.
    unsafe { set_word(p, OPAQUE_BOX, data) };
    p
}

/// The Rust value held by the opaque object `p`.
///
/// # Safety
/// `p` must be a live opaque object of this runtime, and the reference must not be used after it is released.
pub unsafe fn opaque_get<'a>(p: u64) -> &'a dyn Any {
    let data = word(p, OPAQUE_BOX) as *const Box<dyn Any>;
    &**data
}

