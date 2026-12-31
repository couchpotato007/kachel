//! Closure pins (ADR 0053, point 7): a token tied to a closure object, which is dropped when the object is released, and the
//! walker that finds the closure objects reachable from a value.
//!
//! A carried state keeps closures of the previous generation's code alive: the state's closure objects are pinned to the
//! code unit that owns their code (the JIT's `CodeUnit`). The registry is global, not per thread: a closure can be released
//! on another thread than the one that made it (the run and the session both run program code on a thread of their own).

use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use crate::heap::{
    array_words, boxed_words, closure_env, descriptor_of, kind_of, map_entries, variant_payload, ObjKind,
};
use crate::owned::Owned;
use crate::typeinfo::{reach, TypeInfo};

/// What a pin holds: any value that must live as long as the closure object (the JIT holds its code unit).
pub type Token = Box<dyn Any + Send>;

/// The pins by closure object. `None` until the first pin.
static PINS: Mutex<Option<HashMap<u64, Vec<Token>>>> = Mutex::new(None);
/// Whether any pin was ever made: a release of an object reads only this flag when no closure is pinned, which keeps the
/// release of every object cheap.
static ANY_PINS: AtomicBool = AtomicBool::new(false);

/// Ties `token` to the closure object `p`: the token is dropped when `p` is freed (ADR 0053, point 7). `p` is the address of
/// a live closure object; a pin on any other address is never dropped.
pub fn closure_pin(p: u64, token: Token) {
    let mut pins = PINS.lock().unwrap_or_else(|e| e.into_inner());
    pins.get_or_insert_with(HashMap::new).entry(p).or_default().push(token);
    ANY_PINS.store(true, Ordering::SeqCst);
}

/// Whether the closure object `p` has a pin.
pub fn closure_pinned(p: u64) -> bool {
    if !ANY_PINS.load(Ordering::SeqCst) {
        return false;
    }
    let pins = PINS.lock().unwrap_or_else(|e| e.into_inner());
    pins.as_ref().is_some_and(|pins| pins.contains_key(&p))
}

/// Drops the tokens of the closure object `p`, which is being freed. The tokens are dropped after the registry is unlocked,
/// as a token's drop may release other pins.
pub(crate) fn unpin(p: u64) {
    if !ANY_PINS.load(Ordering::SeqCst) {
        return;
    }
    let tokens = {
        let mut pins = PINS.lock().unwrap_or_else(|e| e.into_inner());
        pins.as_mut().and_then(|pins| pins.remove(&p))
    };
    drop(tokens);
}

/// Calls `f` with each closure object reachable from `words`, a value of the type `info`: through records, tuples,
/// arrays, maps, variants, boxed aggregates and the environments of closures. Each object is visited once.
///
/// # Safety
/// `words` must be the words of a live value of the type `info` of this runtime, and every closure object reached from
/// them must be live.
pub unsafe fn for_each_closure(words: &[u64], info: &TypeInfo, mut f: impl FnMut(u64)) {
    let mut seen: HashSet<u64> = HashSet::new();
    let mut todo: Vec<u64> = Vec::new();
    push_pointers(words, info.layout().ptrs(), &mut todo);
    while let Some(p) = todo.pop() {
        if !seen.insert(p) {
            continue;
        }
        // SAFETY: `p` is a pointer word of a live value (the masks say so), so it is a live object of this runtime.
        match kind_of(p) {
            ObjKind::Str | ObjKind::Opaque => {}
            ObjKind::Closure => {
                f(p);
                push_pointers(closure_env(p), descriptor_of(p).flat(), &mut todo);
            }
            ObjKind::Variant => push_pointers(variant_payload(p), descriptor_of(p).flat(), &mut todo),
            ObjKind::Boxed => push_pointers(boxed_words(p), descriptor_of(p).flat(), &mut todo),
            ObjKind::Array => {
                // The array's descriptor has one part, the element, so its flat mask is the element's mask.
                let elem = descriptor_of(p).flat();
                if !elem.is_empty() {
                    for chunk in array_words(p).chunks(elem.len()) {
                        push_pointers(chunk, elem, &mut todo);
                    }
                }
            }
            ObjKind::Map => {
                let masks = descriptor_of(p).masks();
                for (key, value) in map_entries(p) {
                    push_pointers(key, &masks[0], &mut todo);
                    push_pointers(value, &masks[1], &mut todo);
                }
            }
        }
    }
}

/// Whether `value` reaches a closure now (ADR 0053, point 8): the value decides, not its type, so an `Option` of a function
/// that is `None` and an empty array of functions reach none.
pub fn holds_closure(value: &Owned) -> bool {
    if !reach(value.info().ty()).closure {
        return false;
    }
    let mut found = false;
    // SAFETY: an `Owned` holds the live words of a value of its type, so every closure it reaches is live.
    unsafe { for_each_closure(value.words(), value.info(), |_| found = true) };
    found
}

/// Pushes the pointer words among `words` (as `mask` marks them, zero words left out).
fn push_pointers(words: &[u64], mask: &[bool], out: &mut Vec<u64>) {
    for (w, is_ptr) in words.iter().zip(mask) {
        if *is_ptr && *w != 0 {
            out.push(*w);
        }
    }
}
