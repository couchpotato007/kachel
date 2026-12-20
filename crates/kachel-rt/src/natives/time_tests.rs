//! The `std/time` native `format` on the runtime layout (ADR 0036, "Services (M3-06)"). It formats in the zone installed for
//! the thread (`time::install_zone`), UTC when none is installed.

use kachel_sema::Ty;
use kachel_std::TimeOp;

use super::time::time_fn;
use crate::heap::str_get;
use crate::time::{install_zone, parse_zone};
use crate::typeinfo::{type_info, Installed};
use crate::{str_new, Layout, Owned, RtCtx, OK};

/// `format(t, fmt)` of the time `ms` with the format `fmt`, as the native gives it.
fn format_at(ms: i64, fmt: &str) -> String {
    let native = time_fn(TimeOp::Format).expect("format is a native");
    let subject = Owned::new(vec![str_new(fmt)], Layout::of(&Ty::Str, &Installed));
    let tys = [type_info(&Ty::Str), type_info(&Ty::Time), type_info(&Ty::Str)];
    let args = [ms as u64, subject.words()[0]];
    let mut ret = vec![0u64];
    let mut ctx = RtCtx::default();
    // SAFETY: the context is fresh; `tys` has the result and the parameter types; `args` has the two parameter words.
    let code = unsafe { native(&mut ctx, tys.as_ptr(), args.as_ptr(), ret.as_mut_ptr()) };
    assert_eq!(code, OK);
    let text = Owned::new(ret, Layout::of(&Ty::Str, &Installed));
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
