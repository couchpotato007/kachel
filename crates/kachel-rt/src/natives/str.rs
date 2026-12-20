//! The `std/str` natives on the runtime layout (ADR 0036, "Natives (M3-05)"). Indexes and lengths count Unicode scalar
//! values. Only `slice` (E0503) and `repeat` (E0501) panic.

use kachel_sema::Ty;
use kachel_std::StrOp;

use crate::heap::{array_len, array_new, array_words, str_get, str_new};
use crate::natives::put_words;
use crate::typeinfo::TypeInfo;
use crate::{NativeFn, RtCtx, OK};

/// The native of a `std/str` operation.
pub fn str_fn(op: StrOp) -> NativeFn {
    match op {
        StrOp::Len => len,
        StrOp::Contains => contains,
        StrOp::StartsWith => starts_with,
        StrOp::EndsWith => ends_with,
        StrOp::FindAt => find_at,
        StrOp::Slice => slice,
        StrOp::Split => split,
        StrOp::Lines => lines,
        StrOp::Join => join,
        StrOp::Trim => trim,
        StrOp::TrimStart => trim_start,
        StrOp::TrimEnd => trim_end,
        StrOp::Upper => upper,
        StrOp::Lower => lower,
        StrOp::Replace => replace,
        StrOp::Repeat => repeat,
        StrOp::Chars => chars,
        StrOp::ParseInt => parse_int,
        StrOp::ParseFloat => parse_float,
    }
}

/// The text of the string object `p`.
///
/// # Safety
/// `p` is a live string object of the arguments, which the native borrows.
unsafe fn text<'a>(p: u64) -> &'a str {
    str_get(p)
}

/// The byte offset of the scalar value at index `i` of `s`, or the length of `s` when `i` is that length or more.
fn byte_offset(s: &str, i: usize) -> usize {
    s.char_indices().nth(i).map_or(s.len(), |(offset, _)| offset)
}

/// Whether `start..end` is a range of scalar indexes of a sequence of `len` elements.
fn in_slice_range(start: i64, end: i64, len: usize) -> bool {
    start >= 0 && start <= end && (end as u64) <= len as u64
}

/// Writes the string `s` as a new string object to `ret`.
///
/// # Safety
/// `ret` has room for one word.
unsafe fn put_str(ret: *mut u64, s: &str) {
    *ret = str_new(s);
}

/// Writes the strings `parts` as a new array of strings to `ret`.
///
/// # Safety
/// `ret` has room for one word.
unsafe fn put_strs<I: Iterator<Item = String>>(ret: *mut u64, parts: I) {
    let parts: Vec<String> = parts.collect();
    let words: Vec<u64> = parts.iter().map(|p| str_new(p)).collect();
    *ret = array_new(Ty::Str, vec![true], parts.len(), words);
}

/// `fn(string) -> int`: the number of scalar values.
unsafe extern "C" fn len(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    *ret = text(*args).chars().count() as u64;
    OK
}

/// `fn(string, string) -> bool`: whether the first contains the second.
unsafe extern "C" fn contains(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    *ret = u64::from(text(*args).contains(text(*args.add(1))));
    OK
}

/// `fn(string, string) -> bool`: whether the first starts with the second.
unsafe extern "C" fn starts_with(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    *ret = u64::from(text(*args).starts_with(text(*args.add(1))));
    OK
}

/// `fn(string, string) -> bool`: whether the first ends with the second.
unsafe extern "C" fn ends_with(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    *ret = u64::from(text(*args).ends_with(text(*args.add(1))));
    OK
}

/// `fn(string, string) -> int`: the scalar index of the first occurrence, or -1.
unsafe extern "C" fn find_at(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    let (s, sub) = (text(*args), text(*args.add(1)));
    let index = match s.find(sub) {
        Some(offset) => s[..offset].chars().count() as i64,
        None => -1,
    };
    *ret = index as u64;
    OK
}

/// `fn(string, int, int) -> string`: the scalar values from `start` up to `end`; panics (E0503) out of range.
unsafe extern "C" fn slice(ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    let s = text(*args);
    let (start, end) = (*args.add(1) as i64, *args.add(2) as i64);
    let len = s.chars().count();
    if !in_slice_range(start, end, len) {
        return (*ctx).raise("E0503", format!("slice {start}..{end} out of bounds for length {len}"));
    }
    put_str(ret, &s[byte_offset(s, start as usize)..byte_offset(s, end as usize)]);
    OK
}

/// `fn(string, string) -> [string]`: the parts between occurrences of the separator; an empty separator splits into
/// the scalar values.
unsafe extern "C" fn split(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    let (s, sep) = (text(*args), text(*args.add(1)));
    if sep.is_empty() {
        put_strs(ret, s.chars().map(String::from));
    } else {
        put_strs(ret, s.split(sep).map(String::from));
    }
    OK
}

/// `fn(string) -> [string]`: the lines.
unsafe extern "C" fn lines(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    put_strs(ret, text(*args).lines().map(String::from));
    OK
}

/// `fn([string], string) -> string`: the strings of the array joined with the separator.
unsafe extern "C" fn join(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    let array = *args;
    let parts: Vec<&str> = (0..array_len(array)).map(|i| text(array_words(array)[i])).collect();
    put_str(ret, &parts.join(text(*args.add(1))));
    OK
}

/// `fn(string) -> string`: without white space at either end.
unsafe extern "C" fn trim(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    put_str(ret, text(*args).trim());
    OK
}

/// `fn(string) -> string`: without white space at the start.
unsafe extern "C" fn trim_start(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    put_str(ret, text(*args).trim_start());
    OK
}

/// `fn(string) -> string`: without white space at the end.
unsafe extern "C" fn trim_end(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    put_str(ret, text(*args).trim_end());
    OK
}

/// `fn(string) -> string`: in upper case.
unsafe extern "C" fn upper(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    put_str(ret, &text(*args).to_uppercase());
    OK
}

/// `fn(string) -> string`: in lower case.
unsafe extern "C" fn lower(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    put_str(ret, &text(*args).to_lowercase());
    OK
}

/// `fn(string, string, string) -> string`: every occurrence of the second replaced with the third.
unsafe extern "C" fn replace(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    put_str(ret, &text(*args).replace(text(*args.add(1)), text(*args.add(2))));
    OK
}

/// `fn(string, int) -> string`: the string repeated; panics (E0501) when the result would be too large.
unsafe extern "C" fn repeat(ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    let s = text(*args);
    let n = (*args.add(1) as i64).max(0) as usize;
    // The result must be a valid allocation: its byte length must not overflow or exceed isize::MAX.
    match s.len().checked_mul(n) {
        Some(len) if len <= isize::MAX as usize => {
            put_str(ret, &s.repeat(n));
            OK
        }
        _ => (*ctx).raise("E0501", "str.repeat: result too large"),
    }
}

/// `fn(string) -> [string]`: the scalar values.
unsafe extern "C" fn chars(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    put_strs(ret, text(*args).chars().map(String::from));
    OK
}

/// `fn(string) -> (bool, int)`: whether the text is an int, and the int (0 if not).
unsafe extern "C" fn parse_int(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    let parsed = text(*args).parse::<i64>().ok();
    put_words(ret, &[u64::from(parsed.is_some()), parsed.unwrap_or(0) as u64]);
    OK
}

/// `fn(string) -> (bool, float)`: whether the text is a float, and the float (0.0 if not).
unsafe extern "C" fn parse_float(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    let parsed = text(*args).parse::<f64>().ok();
    put_words(ret, &[u64::from(parsed.is_some()), parsed.unwrap_or(0.0).to_bits()]);
    OK
}
