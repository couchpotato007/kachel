//! The `std/re` natives on the runtime layout, called with runtime words (ADR 0036, "Services (M3-06)"). The result types
//! are installed as enums of the test program, as `Session::new` does for the prelude.

use kachel_sema::Ty;
use kachel_std::ReOp;

use super::re::re_fn;
use crate::heap::{array_len, array_words, str_get, variant_payload, variant_tag};
use crate::typeinfo::{install_enums, type_info, EnumDecl, TypeInfo};
use crate::{live_objects, str_new, Layout, NativeFn, Owned, RtCtx, OK};

const RESULT: usize = 301;
const OPTION: usize = 302;
const OK_TAG: u64 = 0;
const ERR_TAG: u64 = 1;
const NONE_TAG: u64 = 0;
const SOME_TAG: u64 = 1;

fn install() {
    install_enums(&[
        EnumDecl { id: RESULT, variants: vec![("Ok".to_string(), 1), ("Err".to_string(), 1)] },
        EnumDecl { id: OPTION, variants: vec![("None".to_string(), 0), ("Some".to_string(), 1)] },
    ]);
}

fn result_ty() -> Ty {
    Ty::Enum { id: RESULT, name: "Result".to_string(), args: vec![Ty::Regex, Ty::Str] }
}

fn option_of(item: Ty) -> Ty {
    Ty::Enum { id: OPTION, name: "Option".to_string(), args: vec![item] }
}

/// A string object owned by the returned value, as an argument of a native.
fn string(s: &str) -> Owned {
    Owned::new(vec![str_new(s)], Layout::of(&Ty::Str, &crate::typeinfo::Installed))
}

/// Calls the `std/re` native `op` with the type arguments `tys` (the result, then the parameters) and the argument words.
/// Returns the return code and the result words.
fn call(op: ReOp, tys: &[&'static TypeInfo], args: &[u64], ret_words: usize) -> (u32, Vec<u64>) {
    let native: NativeFn = re_fn(op);
    let mut ctx = RtCtx::default();
    let mut ret = vec![0u64; ret_words];
    // SAFETY: the context is fresh; `tys` has the result and the parameter types; `args` and `ret` have the words of the
    // signature (each test builds them so).
    let code = unsafe { native(&mut ctx, tys.as_ptr(), args.as_ptr(), ret.as_mut_ptr()) };
    (code, ret)
}

/// Compiles `pattern` and returns the result object (owned) and its tag.
fn compile(pattern: &str) -> (Owned, u64) {
    let info = type_info(&result_ty());
    let subject = string(pattern);
    let (code, ret) = call(ReOp::Compile, &[info, type_info(&Ty::Str)], subject.words(), 1);
    assert_eq!(code, OK);
    let owned = Owned::new(ret, info.layout().clone());
    // SAFETY: the result is a live variant object while `owned` lives.
    let tag = unsafe { variant_tag(owned.words()[0]) };
    (owned, tag)
}

#[test]
fn compile_returns_a_regex_that_matches() {
    install();
    let start = live_objects();
    {
        let (result, tag) = compile("a+");
        assert_eq!(tag, OK_TAG);
        // SAFETY: the payload of `Ok` is the regex object, live while `result` lives.
        let regex = unsafe { variant_payload(result.words()[0])[0] };
        let subject = string("baab");
        let tys = [type_info(&Ty::Bool), type_info(&Ty::Regex), type_info(&Ty::Str)];
        let (code, ret) = call(ReOp::IsMatch, &tys, &[regex, subject.words()[0]], 1);
        assert_eq!(code, OK);
        assert_eq!(ret, vec![1]);
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn compile_error_is_the_first_error_line_of_the_parser() {
    install();
    let start = live_objects();
    {
        let (result, tag) = compile("(");
        assert_eq!(tag, ERR_TAG);
        // SAFETY: the payload of `Err` is the message string, live while `result` lives.
        let message = unsafe { str_get(variant_payload(result.words()[0])[0]) };
        assert_eq!(message, "invalid pattern: unclosed group");
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn captures_give_an_option_of_the_groups_in_order() {
    install();
    let start = live_objects();
    {
        let (result, _) = compile(r"(\d+)-(x)?");
        // SAFETY: the payload of `Ok` is the regex object, live while `result` lives.
        let regex = unsafe { variant_payload(result.words()[0])[0] };
        let groups = Ty::Array(Box::new(option_of(Ty::Str)));
        let info = type_info(&option_of(groups));
        let subject = string("12-");
        let tys = [info, type_info(&Ty::Regex), type_info(&Ty::Str)];
        let (code, ret) = call(ReOp::Captures, &tys, &[regex, subject.words()[0]], 1);
        assert_eq!(code, OK);
        let found = Owned::new(ret, info.layout().clone());
        // SAFETY: the result object and its array are live while `found` lives.
        unsafe {
            assert_eq!(variant_tag(found.words()[0]), SOME_TAG);
            let array = variant_payload(found.words()[0])[0];
            assert_eq!(array_len(array), 3);
            let groups: Vec<Option<&str>> = array_words(array)
                .iter()
                .map(|&p| if variant_tag(p) == NONE_TAG { None } else { Some(str_get(variant_payload(p)[0])) })
                .collect();
            assert_eq!(groups, vec![Some("12-"), Some("12"), None]);
        }
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn find_returns_none_without_a_match() {
    install();
    let start = live_objects();
    {
        let (result, _) = compile("z");
        // SAFETY: the payload of `Ok` is the regex object, live while `result` lives.
        let regex = unsafe { variant_payload(result.words()[0])[0] };
        let info = type_info(&option_of(Ty::Str));
        let subject = string("abc");
        let tys = [info, type_info(&Ty::Regex), type_info(&Ty::Str)];
        let (code, ret) = call(ReOp::Find, &tys, &[regex, subject.words()[0]], 1);
        assert_eq!(code, OK);
        let found = Owned::new(ret, info.layout().clone());
        // SAFETY: the result object is live while `found` lives.
        assert_eq!(unsafe { variant_tag(found.words()[0]) }, NONE_TAG);
    }
    assert_eq!(live_objects(), start);
}
