//! Unit tests of the word-level operators of the interpreter (ADR 0036, "Interpreter (M3-08)", G1): the operands are
//! `Owned` values and the results are `Owned` values of the same type.

use super::{arith_words, ArithError};
use crate::{rt_conv, BinOp, Ty};
use kachel_rt::{self as rt, Owned};

fn int(n: i64) -> Owned {
    rt_conv::owned_int(n)
}

fn float(x: f64) -> Owned {
    Owned::new(vec![x.to_bits()], rt::type_info(&Ty::Float))
}

fn length(x: f64) -> Owned {
    Owned::new(vec![x.to_bits()], rt::type_info(&Ty::Length))
}

fn duration(n: i64) -> Owned {
    Owned::new(vec![n as u64], rt::type_info(&Ty::Duration))
}

fn string(s: &str) -> Owned {
    Owned::new(vec![rt::str_new(s)], rt::type_info(&Ty::Str))
}

fn int_of(owned: &Owned) -> i64 {
    assert_eq!(owned.info().ty(), &Ty::Int);
    owned.words()[0] as i64
}

#[test]
fn int_arithmetic_gives_an_int() {
    let sum = arith_words(BinOp::Add, &int(2), &int(3)).expect("2 + 3 does not overflow");
    assert_eq!(int_of(&sum), 5);
    let quotient = arith_words(BinOp::Div, &int(7), &int(2)).expect("7 / 2 is defined");
    assert_eq!(int_of(&quotient), 3);
}

#[test]
fn int_overflow_is_an_error() {
    assert!(matches!(arith_words(BinOp::Add, &int(i64::MAX), &int(1)), Err(ArithError::Overflow)));
    assert!(matches!(arith_words(BinOp::Mul, &int(i64::MIN), &int(-1)), Err(ArithError::Overflow)));
}

#[test]
fn division_by_zero_is_an_error() {
    assert!(matches!(arith_words(BinOp::Div, &int(1), &int(0)), Err(ArithError::DivZero)));
    assert!(matches!(arith_words(BinOp::Rem, &int(1), &int(0)), Err(ArithError::DivZero)));
}

#[test]
fn remainder_of_the_minimum_by_minus_one_is_zero() {
    let rem = arith_words(BinOp::Rem, &int(i64::MIN), &int(-1)).expect("MIN % -1 is 0, not an overflow");
    assert_eq!(int_of(&rem), 0);
}

#[test]
fn float_and_length_compute_like_floats() {
    let product = arith_words(BinOp::Mul, &float(1.5), &float(2.0)).expect("floats do not fail");
    assert_eq!(product.info().ty(), &Ty::Float);
    assert_eq!(f64::from_bits(product.words()[0]), 3.0);
    let half = arith_words(BinOp::Div, &length(1.0), &length(2.0)).expect("lengths do not fail");
    assert_eq!(half.info().ty(), &Ty::Length);
    assert_eq!(f64::from_bits(half.words()[0]), 0.5);
}

#[test]
fn duration_computes_like_an_int_in_milliseconds() {
    let sum = arith_words(BinOp::Sub, &duration(1500), &duration(500)).expect("durations do not overflow");
    assert_eq!(sum.info().ty(), &Ty::Duration);
    assert_eq!(sum.words()[0] as i64, 1000);
}

#[test]
fn concatenation_gives_a_new_string() {
    let joined = arith_words(BinOp::Concat, &string("ab"), &string("c")).expect("strings do not fail");
    assert_eq!(rt_conv::text_of(&joined), Some("abc"));
}

#[test]
fn a_literal_pattern_compares_the_words_of_an_int_bool_or_string() {
    use super::literal_words_match;
    use crate::Literal;
    use std::rc::Rc;
    let bool_of = |b: bool| Owned::new(vec![u64::from(b)], rt::type_info(&Ty::Bool));
    assert!(literal_words_match(&Literal::Int(4), &int(4)));
    assert!(!literal_words_match(&Literal::Int(4), &int(5)));
    assert!(literal_words_match(&Literal::Int(-1), &int(-1)));
    assert!(literal_words_match(&Literal::Bool(true), &bool_of(true)));
    assert!(!literal_words_match(&Literal::Bool(true), &bool_of(false)));
    assert!(literal_words_match(&Literal::Str(Rc::from("a")), &string("a")));
    assert!(!literal_words_match(&Literal::Str(Rc::from("a")), &string("b")));
}
