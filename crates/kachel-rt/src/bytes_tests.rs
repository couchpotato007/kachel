//! `Bytes` objects: a payload of any bytes, one counted opaque object (ADR 0021's `Regex` pattern, part A of #262).

use crate::heap::{release, retain};
use crate::typeinfo::type_info;
use crate::{bytes_get, bytes_new, live_objects, Owned};
use kachel_sema::Ty;

/// Bytes that are not UTF-8: a lone continuation byte, an invalid lead byte, and a NUL.
const PAYLOAD: &[u8] = &[0xff, 0x00, 0xc3, 0x28, b'a'];

#[test]
fn a_payload_that_is_not_utf8_comes_back_as_it_went_in() {
    let start = live_objects();
    let p = bytes_new(PAYLOAD);
    assert_eq!(live_objects(), start + 1);
    // SAFETY: `p` is a bytes object we own (one reference from `bytes_new`), released once below.
    unsafe {
        assert_eq!(bytes_get(p), PAYLOAD);
        release(p);
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn an_empty_payload_is_an_object_too() {
    let start = live_objects();
    let p = bytes_new(&[]);
    assert_eq!(live_objects(), start + 1);
    // SAFETY: `p` is owned by us and released once.
    unsafe {
        assert_eq!(bytes_get(p), &[] as &[u8]);
        release(p);
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn a_second_reference_keeps_the_payload_until_the_last_release() {
    let start = live_objects();
    let p = bytes_new(PAYLOAD);
    // SAFETY: `p` is owned by us; the extra reference is released before the last one.
    unsafe {
        retain(p);
        release(p);
        assert_eq!(live_objects(), start + 1, "one reference is still held");
        assert_eq!(bytes_get(p), PAYLOAD);
        release(p);
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn an_owned_bytes_value_frees_its_object_when_dropped() {
    let start = live_objects();
    let owned = Owned::new(vec![bytes_new(PAYLOAD)], type_info(&Ty::Bytes));
    assert_eq!(live_objects(), start + 1);
    drop(owned);
    assert_eq!(live_objects(), start);
}
