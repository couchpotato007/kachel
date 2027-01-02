//! Operations on the words of a value of a concrete type (ADR 0036, "Natives (M3-05)"): `show`, `eq` and `order`. Each
//! takes the type and the words of the value, borrowed. The text, the equality and the order are the interpreter's
//! (ADR 0015 for floats, SPEC 6.5 for the order).

use std::cmp::Ordering;

use kachel_sema::Ty;

use crate::heap::{
    array_len, array_words, boxed_words, descriptor_of, map_entries, opaque_get, str_get, variant_payload, variant_tag,
};
use crate::layout::{Decls, Layout};
use crate::natives::re::Compiled;
use crate::time;
use crate::typeinfo::{enum_variants, type_info, Installed};

/// A child of a value: its type and its words, borrowed from the value.
type Child<'a> = (Ty, &'a [u64]);

fn resolve(ty: &Ty) -> &Ty {
    match ty {
        Ty::Alias { ty, .. } => resolve(ty),
        _ => ty,
    }
}

fn words_of(ty: &Ty) -> usize {
    type_info(ty).layout().words()
}

fn has_payload(enum_id: usize) -> bool {
    Installed.has_payload(enum_id)
}

/// The items of a tuple or record of type `ty` (`items` are their types) in the words `words` of the value.
fn aggregate<'a>(ty: &Ty, items: Vec<Ty>, words: &'a [u64]) -> Vec<Child<'a>> {
    let body: &'a [u64] = if Layout::is_boxed_aggregate(ty, &Installed) {
        // SAFETY: a boxed aggregate's one word is a live boxed object, which the borrowed words keep alive.
        unsafe { boxed_words(words[0]) }
    } else {
        words
    };
    split(items, body)
}

/// Cuts `words` into the words of each of `items`, in order.
fn split<'a>(items: Vec<Ty>, words: &'a [u64]) -> Vec<Child<'a>> {
    let mut at = 0;
    let mut out = Vec::with_capacity(items.len());
    for ty in items {
        let n = words_of(&ty);
        out.push((ty, &words[at..at + n]));
        at += n;
    }
    out
}

/// The payload of the variant object `p`: each part's type (from its descriptor) and its words.
fn payload<'a>(p: u64) -> Vec<Child<'a>> {
    // SAFETY: `p` is a live variant object of the value whose words are borrowed, so its descriptor and payload are.
    unsafe {
        let desc = descriptor_of(p);
        let mut rest: &'a [u64] = variant_payload(p);
        let mut out = Vec::with_capacity(desc.parts().len());
        for (ty, mask) in desc.parts().iter().zip(desc.masks()) {
            let (head, tail) = rest.split_at(mask.len());
            out.push((ty.clone(), head));
            rest = tail;
        }
        out
    }
}

/// The elements of the array object `p` with element type `elem`.
fn elements<'a>(elem: &Ty, p: u64) -> Vec<&'a [u64]> {
    // SAFETY: `p` is a live array object of the value whose words are borrowed.
    unsafe {
        let len = array_len(p);
        let all: &'a [u64] = array_words(p);
        let w = words_of(elem);
        (0..len).map(|i| &all[i * w..(i + 1) * w]).collect()
    }
}

/// The entries of the map object `p`, as the words of each key and each value.
fn entries<'a>(p: u64) -> Vec<(&'a [u64], &'a [u64])> {
    // SAFETY: `p` is a live map object of the value whose words are borrowed.
    unsafe { map_entries(p).iter().map(|(k, v)| (k.as_slice(), v.as_slice())).collect() }
}

/// The pattern of the regular expression object `p`.
fn regex_pattern(p: u64) -> String {
    // SAFETY: `p` is a live opaque object of the value whose words are borrowed.
    let any = unsafe { opaque_get(p) };
    any.downcast_ref::<Compiled>().expect("kachel-rt: a regex object holds a Compiled").pattern.clone()
}

/// A string quoted for a compound value: `\n`, `\t`, `\\` and `\"` escaped.
pub fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The text of a value, as `show` and `print` give it: a string at the top is written as it is, every other string
/// is quoted (SPEC 7 and `docs/LANGUAGE.md`).
pub fn show(ty: &Ty, words: &[u64]) -> String {
    let mut out = String::new();
    write_show(&mut out, ty, words, true);
    out
}

/// The text of a value inside a compound value: every string is quoted (what the interpreter shows of the arguments
/// of a source or a process).
pub fn show_nested(ty: &Ty, words: &[u64]) -> String {
    let mut out = String::new();
    write_show(&mut out, ty, words, false);
    out
}

fn write_show(out: &mut String, ty: &Ty, words: &[u64], top: bool) {
    match resolve(ty) {
        Ty::Int => out.push_str(&(words[0] as i64).to_string()),
        Ty::Float => out.push_str(&format!("{:?}", f64::from_bits(words[0]))),
        // Like a float, without the `.0` of a whole number of pixels.
        Ty::Length => {
            let text = format!("{:?}", f64::from_bits(words[0]));
            out.push_str(&format!("{}px", text.trim_end_matches(".0")));
        }
        // Whole seconds are shown in `s`, everything else in `ms`; zero is `0ms`.
        Ty::Duration => {
            let n = words[0] as i64;
            if n != 0 && n % 1000 == 0 {
                out.push_str(&format!("{}s", n / 1000));
            } else {
                out.push_str(&format!("{n}ms"));
            }
        }
        Ty::Time => out.push_str(&time::show(words[0] as i64)),
        Ty::Color => {
            let [r, g, b, a] = (words[0] as u32).to_le_bytes();
            if a == 0xff {
                out.push_str(&format!("#{r:02x}{g:02x}{b:02x}"));
            } else {
                out.push_str(&format!("#{r:02x}{g:02x}{b:02x}{a:02x}"));
            }
        }
        Ty::Bool => out.push_str(if words[0] != 0 { "true" } else { "false" }),
        // `vec2(1.0, 2.0)`: the components as floats (ADR 0084).
        Ty::Vec(n) => {
            let parts: Vec<String> =
                words[..usize::from(*n)].iter().map(|w| format!("{:?}", f64::from_bits(*w))).collect();
            out.push_str(&format!("vec{n}({})", parts.join(", ")));
        }
        Ty::Unit => out.push_str("()"),
        Ty::Range => out.push_str(&format!("range({}, {})", words[0] as i64, words[1] as i64)),
        Ty::Str => {
            // SAFETY: a string word is a live string object of the value whose words are borrowed.
            let s = unsafe { str_get(words[0]) };
            if top {
                out.push_str(s);
            } else {
                out.push_str(&quote(s));
            }
        }
        Ty::Regex => out.push_str(&format!("re({})", quote(&regex_pattern(words[0])))),
        // The payload is never shown as text (it is not UTF-8 in general): its length only (#262, part A).
        // SAFETY: a bytes word is a live bytes object of the value whose words are borrowed.
        Ty::Bytes => out.push_str(&format!("bytes({})", unsafe { crate::bytes_get(words[0]) }.len())),
        Ty::Fn(..) => out.push_str("<fn>"),
        Ty::Array(elem) => {
            let items: Vec<Child> = elements(elem, words[0]).into_iter().map(|w| ((**elem).clone(), w)).collect();
            write_list(out, &items, "[", "]");
        }
        Ty::Map(key, value) => {
            let items = entries(words[0]);
            if items.is_empty() {
                out.push_str("map{}");
                return;
            }
            out.push_str("map{");
            for (i, (k, v)) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_show(out, key, k, false);
                out.push_str(": ");
                write_show(out, value, v, false);
            }
            out.push('}');
        }
        Ty::Tuple(items) => {
            let children = aggregate(resolve(ty), items.clone(), words);
            write_list(out, &children, "(", ")");
        }
        Ty::Record(fields, None) => {
            let children = aggregate(resolve(ty), fields.iter().map(|(_, t)| t.clone()).collect(), words);
            out.push('{');
            for (i, ((label, _), (ty, w))) in fields.iter().zip(&children).enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(label);
                out.push_str(" = ");
                write_show(out, ty, w, false);
            }
            out.push('}');
        }
        Ty::Enum { id, .. } => {
            let variants = enum_variants(*id).unwrap_or_else(|| panic!("kachel-rt: enum {id} is not installed"));
            let (tag, children) = if has_payload(*id) {
                let p = words[0];
                // SAFETY: a variant word of an enum with payload is a live variant object of the borrowed value.
                (unsafe { variant_tag(p) } as usize, payload(p))
            } else {
                (words[0] as usize, Vec::new())
            };
            out.push_str(&variants[tag].0);
            if !children.is_empty() {
                write_list(out, &children, "(", ")");
            }
        }
        other => panic!("kachel-rt: `show` of {other} has no runtime layout yet"),
    }
}

/// Writes the children separated by commas between `open` and `close`.
fn write_list(out: &mut String, items: &[Child], open: &str, close: &str) {
    out.push_str(open);
    for (i, (ty, w)) in items.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        write_show(out, ty, w, false);
    }
    out.push_str(close);
}

/// Whether two values of one type are equal, as the interpreter's `==` says: floats by IEEE equality, so NaN is not
/// equal to itself; maps whatever the order of their entries.
pub fn eq(ty: &Ty, a: &[u64], b: &[u64]) -> bool {
    match resolve(ty) {
        Ty::Float | Ty::Length => f64::from_bits(a[0]) == f64::from_bits(b[0]),
        // Per component, as floats: a NaN component is not equal to itself (ADR 0084).
        Ty::Vec(n) => (0..usize::from(*n)).all(|i| f64::from_bits(a[i]) == f64::from_bits(b[i])),
        Ty::Str => {
            // SAFETY: both are string words of live string objects.
            unsafe { str_get(a[0]) == str_get(b[0]) }
        }
        Ty::Regex => regex_pattern(a[0]) == regex_pattern(b[0]),
        // SAFETY: both are bytes words of live bytes objects.
        Ty::Bytes => unsafe { crate::bytes_get(a[0]) == crate::bytes_get(b[0]) },
        // SAFETY: both are closure words, live while the borrowed values are.
        Ty::Fn(..) => unsafe { crate::heap::same_closure(a[0], b[0]) },
        Ty::Array(elem) => {
            let (xs, ys) = (elements(elem, a[0]), elements(elem, b[0]));
            xs.len() == ys.len() && xs.iter().zip(&ys).all(|(x, y)| eq(elem, x, y))
        }
        Ty::Map(key, value) => {
            let (xs, ys) = (entries(a[0]), entries(b[0]));
            xs.len() == ys.len()
                && xs.iter().all(|(kx, vx)| ys.iter().any(|(ky, vy)| eq(key, kx, ky) && eq(value, vx, vy)))
        }
        Ty::Enum { id, .. } if has_payload(*id) => {
            // SAFETY: both are variant words of the enum, live while the borrowed values are.
            let (ta, tb) = unsafe { (variant_tag(a[0]), variant_tag(b[0])) };
            ta == tb && children_eq(&payload(a[0]), &payload(b[0]))
        }
        Ty::Enum { .. } => a[0] == b[0],
        Ty::Tuple(items) => {
            children_eq(&aggregate(resolve(ty), items.clone(), a), &aggregate(resolve(ty), items.clone(), b))
        }
        Ty::Record(fields, None) => {
            let tys: Vec<Ty> = fields.iter().map(|(_, t)| t.clone()).collect();
            children_eq(&aggregate(resolve(ty), tys.clone(), a), &aggregate(resolve(ty), tys, b))
        }
        // Words that compare by their bits: ints, durations, times, bools, colors, ranges and unit.
        _ => a == b,
    }
}

fn children_eq(xs: &[Child], ys: &[Child]) -> bool {
    xs.len() == ys.len() && xs.iter().zip(ys).all(|((tx, wx), (_, wy))| eq(tx, wx, wy))
}

/// The order of two values of one type (SPEC 6.5): ints numerically, floats by ADR 0015, `false < true`, strings by
/// their scalar values, tuples and arrays lexicographically, enum variants by tag and then by payload. Sema has
/// checked that the type is ordered.
pub fn order(ty: &Ty, a: &[u64], b: &[u64]) -> Ordering {
    match resolve(ty) {
        Ty::Int | Ty::Duration | Ty::Time => (a[0] as i64).cmp(&(b[0] as i64)),
        Ty::Float | Ty::Length => float_order(f64::from_bits(a[0]), f64::from_bits(b[0])),
        Ty::Bool => a[0].cmp(&b[0]),
        Ty::Str => {
            // SAFETY: both are string words of live string objects.
            unsafe { str_get(a[0]).cmp(str_get(b[0])) }
        }
        Ty::Array(elem) => {
            let xs: Vec<Child> = elements(elem, a[0]).into_iter().map(|w| ((**elem).clone(), w)).collect();
            let ys: Vec<Child> = elements(elem, b[0]).into_iter().map(|w| ((**elem).clone(), w)).collect();
            lexicographic(&xs, &ys)
        }
        Ty::Tuple(items) => {
            lexicographic(&aggregate(resolve(ty), items.clone(), a), &aggregate(resolve(ty), items.clone(), b))
        }
        Ty::Enum { id, .. } if has_payload(*id) => {
            // SAFETY: both are variant words of the enum, live while the borrowed values are.
            let (ta, tb) = unsafe { (variant_tag(a[0]), variant_tag(b[0])) };
            ta.cmp(&tb).then_with(|| lexicographic(&payload(a[0]), &payload(b[0])))
        }
        Ty::Enum { .. } => a[0].cmp(&b[0]),
        // Sema allows no other ordered type.
        _ => Ordering::Equal,
    }
}

fn lexicographic(xs: &[Child], ys: &[Child]) -> Ordering {
    for ((tx, wx), (_, wy)) in xs.iter().zip(ys) {
        match order(tx, wx, wy) {
            Ordering::Equal => {}
            other => return other,
        }
    }
    xs.len().cmp(&ys.len())
}

/// The order of two floats (ADR 0015): every NaN is equal to every other NaN and greater than every other float,
/// `+inf` included; other floats follow `f64::total_cmp`, so `-0.0 < 0.0`.
pub fn float_order(a: f64, b: f64) -> Ordering {
    if a.is_nan() || b.is_nan() {
        a.is_nan().cmp(&b.is_nan())
    } else {
        a.total_cmp(&b)
    }
}

/// A colour as the premultiplied components `vec4(color)` gives (ADR 0084, as the shader parameters of ADR 0079): each
/// colour channel is multiplied by the alpha, and every component runs from 0 to 1.
pub fn premultiplied(rgba: [u8; 4]) -> [f64; 4] {
    let a = f64::from(rgba[3]) / 255.0;
    [f64::from(rgba[0]) / 255.0 * a, f64::from(rgba[1]) / 255.0 * a, f64::from(rgba[2]) / 255.0 * a, a]
}

#[cfg(test)]
#[path = "value_ops_tests.rs"]
mod tests;
