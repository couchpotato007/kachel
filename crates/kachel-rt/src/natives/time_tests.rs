//! The `std/time` native `format` on the runtime layout (ADR 0036, "Services (M3-06)"). It formats in the zone installed for
//! the thread (`time::install_zone`), UTC when none is installed.

use kachel_sema::Ty;
use kachel_std::TimeOp;

use super::time::time_fn;
use crate::heap::str_get;
use crate::time::{install_zone, parse_zone};
use crate::typeinfo::type_info;
use crate::{str_new, Owned, RtCtx, OK};

/// `format(t, fmt)` of the time `ms` with the format `fmt`, as the native gives it.
fn format_at(ms: i64, fmt: &str) -> String {
    let native = time_fn(TimeOp::Format).expect("format is a native");
    let subject = Owned::new(vec![str_new(fmt)], type_info(&Ty::Str));
    let tys = [type_info(&Ty::Str), type_info(&Ty::Time), type_info(&Ty::Str)];
    let args = [ms as u64, subject.words()[0]];
    let mut ret = vec![0u64];
    let mut ctx = RtCtx::default();
    // SAFETY: the context is fresh; `tys` has the result and the parameter types; `args` has the two parameter words.
    let code = unsafe { native(&mut ctx, tys.as_ptr(), args.as_ptr(), ret.as_mut_ptr()) };
    assert_eq!(code, OK);
    let text = Owned::new(ret, type_info(&Ty::Str));
    // SAFETY: the result is a live string object while `text` lives.
    unsafe { str_get(text.words()[0]) }.to_string()
}

#[test]
fn format_is_strftime_in_utc_without_a_zone() {
    install_zone(None);
    assert_eq!(format_at(0, "%Y-%m-%d %H:%M"), "1970-01-01 00:00");
}

#[test]
fn format_uses_the_installed_zone() {
    install_zone(parse_zone("Europe/Berlin"));
    assert_eq!(format_at(0, "%H:%M"), "01:00");
    install_zone(None);
}

#[test]
fn format_of_a_time_out_of_range_says_so() {
    install_zone(None);
    assert_eq!(format_at(i64::MAX, "%Y"), "<time out of range>");
}

/// Calls the native `op` of `std/time` with two words, which are an int or a `Time` or a `Duration` each. It gives the
/// code, the result word and the code of the panic that the context holds, if any.
fn call_two(op: TimeOp, a: u64, b: u64) -> (u32, u64, Option<&'static str>) {
    let native = time_fn(op).expect("the operation is a native");
    let mut ctx = crate::RtCtx::default();
    let mut ret = [0u64; 1];
    let args = [a, b];
    // SAFETY: a fresh context, two words of arguments and room for one word of result; no object is passed.
    let code = unsafe { native(&mut ctx, std::ptr::null(), args.as_ptr(), ret.as_mut_ptr()) };
    (code, ret[0], ctx.panic.map(|panic| panic.code))
}

#[test]
fn between_is_the_end_minus_the_start_and_negative_when_the_end_is_earlier() {
    assert_eq!(call_two(TimeOp::Between, 1_000, 3_500), (OK, 2_500u64, None));
    assert_eq!(call_two(TimeOp::Between, 3_500, 1_000), (OK, (-2_500i64) as u64, None));
    assert_eq!(call_two(TimeOp::Between, 7, 7), (OK, 0, None));
}

#[test]
fn plus_is_the_time_moved_by_a_duration_in_ms() {
    assert_eq!(call_two(TimeOp::Plus, 1_000, 250), (OK, 1_250, None));
    assert_eq!(call_two(TimeOp::Plus, 1_000, (-250i64) as u64), (OK, 750, None));
}

#[test]
fn between_and_plus_panic_as_an_int_does_when_the_result_does_not_fit() {
    assert_eq!(call_two(TimeOp::Between, i64::MIN as u64, i64::MAX as u64), (crate::PANIC, 0, Some("E0501")));
    assert_eq!(call_two(TimeOp::Plus, i64::MAX as u64, 1), (crate::PANIC, 0, Some("E0501")));
}

#[test]
fn current_is_a_service_and_not_a_native() {
    assert!(time_fn(TimeOp::Current).is_none());
}
