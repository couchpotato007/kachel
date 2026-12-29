//! The `std/re` natives on the runtime layout (ADR 0036, "Services (M3-06)"). A regular expression is an opaque object
//! holding a `Compiled`: its pattern (what `show` writes) and the matcher. The results are built with the layout
//! builders. The natives have no type variables, so `tys` holds the result type first, then the parameter types
//! (`natives::call` in `kachel-ir`).

use kachel_sema::Ty;
use kachel_std::ReOp;

use crate::build::{tag_of, variant};
use crate::heap::{array_new, map_new, opaque_get, opaque_new, str_get, str_new, MapEntry, Part};
use crate::natives::put_words;
use crate::typeinfo::{type_info, TypeInfo};
use crate::{NativeFn, RtCtx, OK};

/// The size limit of a compiled pattern in bytes (ADR 0021). A larger pattern is an `Err`, not a panic.
const SIZE_LIMIT: usize = 1 << 20;

/// A compiled pattern: its source text (shown, and compared for equality) and the matcher.
#[derive(Debug, Clone)]
pub struct Compiled {
    pub pattern: String,
    pub regex: regex::Regex,
}

impl PartialEq for Compiled {
    fn eq(&self, other: &Self) -> bool {
        self.pattern == other.pattern
    }
}

/// The native of a `std/re` operation.
pub fn re_fn(op: ReOp) -> NativeFn {
    match op {
        ReOp::Compile => compile,
        ReOp::IsMatch => is_match,
        ReOp::Find => find,
        ReOp::FindAll => find_all,
        ReOp::Captures => captures,
        ReOp::Named => named,
        ReOp::Replace => replace,
        ReOp::Split => split,
    }
}

fn str_part() -> Part {
    (Ty::Str, vec![true])
}

/// The unaliased type `ty`, without its alias wrapper.
pub(crate) fn unalias(ty: &Ty) -> &Ty {
    match ty {
        Ty::Alias { ty, .. } => unalias(ty),
        other => other,
    }
}

/// The type inside an option, an array or a map type: the first argument of an enum, the element of an array, the
/// key of a map.
pub(crate) fn inside(ty: &Ty) -> &Ty {
    match unalias(ty) {
        Ty::Enum { args, .. } => &args[0],
        Ty::Array(item) | Ty::Map(item, _) => item,
        other => panic!("kachel-rt: {other:?} has no item type"),
    }
}

/// `Some(item)` of the option type `info`; the item's words are owned by the result.
fn some(info: &TypeInfo, item: Part, words: &[u64]) -> Vec<u64> {
    variant(info, tag_of(info, "Some"), vec![item], words)
}

/// `None` of the option type `info`.
fn none(info: &TypeInfo) -> Vec<u64> {
    variant(info, tag_of(info, "None"), Vec::new(), &[])
}

/// The string argument at word `i` of `args`.
///
/// # Safety
/// The argument at word `i` is a live string object.
unsafe fn text<'a>(args: *const u64, i: usize) -> &'a str {
    str_get(*args.add(i))
}

/// The compiled pattern of the regex object `p`.
///
/// # Safety
/// `p` is a live opaque object holding a `Compiled`.
unsafe fn regex<'a>(p: u64) -> &'a Compiled {
    opaque_get(p).downcast_ref::<Compiled>().expect("kachel-rt: a regex object holds a Compiled")
}

/// The message of the regex parser on one line. A parse error spans several lines (pattern, caret, `error: ...`);
/// only its `error:` line is kept, as `invalid pattern: ...`. Other messages are trimmed and joined with a space.
fn one_line(message: &str) -> String {
    if let Some(reason) = message.lines().find_map(|l| l.trim().strip_prefix("error:")) {
        return format!("invalid pattern: {}", reason.trim());
    }
    message.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ")
}

/// `compile(pattern: string): Result[Regex, string]`.
unsafe extern "C" fn compile(_ctx: *mut RtCtx, tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    let result: &TypeInfo = *tys;
    let pattern = text(args, 0);
    let words = match regex::RegexBuilder::new(pattern).size_limit(SIZE_LIMIT).build() {
        Ok(regex) => {
            let obj = opaque_new(Box::new(Compiled { pattern: pattern.to_string(), regex }));
            variant(result, tag_of(result, "Ok"), vec![(Ty::Regex, vec![true])], &[obj])
        }
        Err(e) => {
            let message = str_new(&one_line(&e.to_string()));
            variant(result, tag_of(result, "Err"), vec![str_part()], &[message])
        }
    };
    put_words(ret, &words);
    OK
}

/// `is_match(r: Regex, s: string): bool`.
unsafe extern "C" fn is_match(
    _ctx: *mut RtCtx,
    _tys: *const &'static TypeInfo,
    args: *const u64,
    ret: *mut u64,
) -> u32 {
    put_words(ret, &[u64::from(regex(*args).regex.is_match(text(args, 1)))]);
    OK
}

/// `find(r: Regex, s: string): Option[string]`: the first match.
unsafe extern "C" fn find(_ctx: *mut RtCtx, tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    let option: &TypeInfo = *tys;
    let words = match regex(*args).regex.find(text(args, 1)) {
        Some(m) => some(option, str_part(), &[str_new(m.as_str())]),
        None => none(option),
    };
    put_words(ret, &words);
    OK
}

/// `find_all(r: Regex, s: string): [string]`: every match, in order.
unsafe extern "C" fn find_all(
    _ctx: *mut RtCtx,
    _tys: *const &'static TypeInfo,
    args: *const u64,
    ret: *mut u64,
) -> u32 {
    let items: Vec<u64> = regex(*args).regex.find_iter(text(args, 1)).map(|m| str_new(m.as_str())).collect();
    put_words(ret, &[array_new(Ty::Str, vec![true], items.len(), items)]);
    OK
}

/// `captures(r: Regex, s: string): Option[[Option[string]]]`: the groups of the first match, the whole match first.
unsafe extern "C" fn captures(_ctx: *mut RtCtx, tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    let option: &TypeInfo = *tys;
    let array_ty = inside(option.ty());
    let group_ty = inside(array_ty);
    let group = type_info(group_ty);
    let words = match regex(*args).regex.captures(text(args, 1)) {
        Some(caps) => {
            let groups: Vec<u64> = caps
                .iter()
                .flat_map(|g| match g {
                    Some(m) => some(group, str_part(), &[str_new(m.as_str())]),
                    None => none(group),
                })
                .collect();
            let len = caps.len();
            let array = array_new(group_ty.clone(), group.layout().ptrs().to_vec(), len, groups);
            some(option, (array_ty.clone(), vec![true]), &[array])
        }
        None => none(option),
    };
    put_words(ret, &words);
    OK
}

/// `named(r: Regex, s: string): Option[Map[string, string]]`: the named groups of the first match, in the order of the
/// pattern. A group that did not take part in the match is left out.
unsafe extern "C" fn named(_ctx: *mut RtCtx, tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    let option: &TypeInfo = *tys;
    let map_ty = inside(option.ty());
    let words = match regex(*args).regex.captures(text(args, 1)) {
        Some(caps) => {
            let re = &regex(*args).regex;
            let entries: Vec<MapEntry> = re
                .capture_names()
                .flatten()
                .filter_map(|name| caps.name(name).map(|m| (vec![str_new(name)], vec![str_new(m.as_str())])))
                .collect();
            let map = map_new(str_part(), str_part(), entries);
            some(option, (map_ty.clone(), vec![true]), &[map])
        }
        None => none(option),
    };
    put_words(ret, &words);
    OK
}

/// `replace(r: Regex, s: string, with: string): string`: every match replaced; `$name` in `with` expands as in the
/// `regex` crate.
unsafe extern "C" fn replace(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    let replaced = regex(*args).regex.replace_all(text(args, 1), text(args, 2));
    put_words(ret, &[str_new(&replaced)]);
    OK
}

/// `split(r: Regex, s: string): [string]`.
unsafe extern "C" fn split(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    let items: Vec<u64> = regex(*args).regex.split(text(args, 1)).map(str_new).collect();
    put_words(ret, &[array_new(Ty::Str, vec![true], items.len(), items)]);
    OK
}
