//! Unit tests of `show`, `eq` and `order` on the words of each layout kind (ADR 0036, "Natives (M3-05)"). The expected
//! texts and orders are written out by hand; each test checks that the objects it built are released.

use std::cmp::Ordering::{Equal, Greater, Less};

use kachel_sema::Ty;

use super::*;
use crate::{array_new, boxed_new, install_enums, live_objects, map_new, str_new, variant_new, EnumDecl, Owned};

const OPTION: usize = 1;
const COLOR: usize = 2;

/// The enums of these tests: `Option` (with a payload) and a fieldless `Color`.
fn install() {
    install_enums(&[
        EnumDecl { id: OPTION, variants: vec![("None".into(), 0), ("Some".into(), 1)] },
        EnumDecl { id: COLOR, variants: vec![("Red".into(), 0), ("Green".into(), 0), ("Blue".into(), 0)] },
    ]);
}

fn option() -> Ty {
    Ty::Enum { id: OPTION, name: "Option".into(), args: vec![] }
}

fn color() -> Ty {
    Ty::Enum { id: COLOR, name: "Color".into(), args: vec![] }
}

fn some(payload: u64) -> u64 {
    variant_new(vec![(Ty::Int, vec![false])], 1, &[payload])
}

fn none() -> u64 {
    variant_new(vec![], 0, &[])
}

/// The words of a value of `ty`, owned: dropping it releases its objects.
fn owned(ty: &Ty, words: Vec<u64>) -> Owned {
    Owned::new(words, type_info(ty))
}

fn float(x: f64) -> u64 {
    x.to_bits()
}

#[test]
fn shows_scalars_as_the_interpreter_does() {
    install();
    let start = live_objects();
    {
        let cases: Vec<(Ty, u64, &str)> = vec![
            (Ty::Int, (-3i64) as u64, "-3"),
            (Ty::Float, float(1.5), "1.5"),
            (Ty::Float, float(2.0), "2.0"),
            (Ty::Length, float(3.0), "3px"),
            (Ty::Length, float(2.5), "2.5px"),
            (Ty::Duration, 2000, "2s"),
            (Ty::Duration, 1500, "1500ms"),
            (Ty::Duration, 0, "0ms"),
            (Ty::Bool, 1, "true"),
            (Ty::Bool, 0, "false"),
            (Ty::Color, u64::from(u32::from_le_bytes([255, 0, 0, 255])), "#ff0000"),
            (Ty::Color, u64::from(u32::from_le_bytes([1, 2, 3, 4])), "#01020304"),
            (Ty::Time, 1500, "1970-01-01T00:00:01.500Z"),
        ];
        for (ty, word, text) in cases {
            let value = owned(&ty, vec![word]);
            assert_eq!(show(&ty, value.words()), text, "{ty}");
        }
        let unit = owned(&Ty::Unit, vec![]);
        assert_eq!(show(&Ty::Unit, unit.words()), "()");
        let range = owned(&Ty::Range, vec![1, 4]);
        assert_eq!(show(&Ty::Range, range.words()), "range(1, 4)");
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn a_top_level_string_is_raw_and_a_nested_one_is_quoted() {
    install();
    let start = live_objects();
    {
        let value = owned(&Ty::Str, vec![str_new("a\"b\n")]);
        assert_eq!(show(&Ty::Str, value.words()), "a\"b\n");
        let nested = owned(&Ty::Tuple(vec![Ty::Str]), vec![str_new("a\"b\n")]);
        assert_eq!(show(&Ty::Tuple(vec![Ty::Str]), nested.words()), "(\"a\\\"b\\n\")");
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn shows_tuples_records_arrays_and_maps() {
    install();
    let start = live_objects();
    {
        let pair = Ty::Tuple(vec![Ty::Int, Ty::Bool]);
        let value = owned(&pair, vec![1, 1]);
        assert_eq!(show(&pair, value.words()), "(1, true)");

        // Record fields are shown in label order; the type lists them sorted.
        let record = Ty::Record(vec![("a".into(), Ty::Str), ("b".into(), Ty::Int)], None);
        let value = owned(&record, vec![str_new("x"), 2]);
        assert_eq!(show(&record, value.words()), "{a = \"x\", b = 2}");

        // Five words do not fit unboxed: the tuple is one boxed pointer.
        let five = Ty::Tuple(vec![Ty::Int; 5]);
        let parts = vec![(Ty::Int, vec![false]); 5];
        let value = owned(&five, vec![boxed_new(parts, &[1, 2, 3, 4, 5])]);
        assert_eq!(show(&five, value.words()), "(1, 2, 3, 4, 5)");

        let ints = Ty::Array(Box::new(Ty::Int));
        let value = owned(&ints, vec![array_new(Ty::Int, vec![false], 3, vec![1, 2, 3])]);
        assert_eq!(show(&ints, value.words()), "[1, 2, 3]");
        let empty = owned(&ints, vec![array_new(Ty::Int, vec![false], 0, vec![])]);
        assert_eq!(show(&ints, empty.words()), "[]");
        let units = Ty::Array(Box::new(Ty::Unit));
        let value = owned(&units, vec![array_new(Ty::Unit, vec![], 2, vec![])]);
        assert_eq!(show(&units, value.words()), "[(), ()]");

        let map = Ty::Map(Box::new(Ty::Str), Box::new(Ty::Int));
        let entry = (vec![str_new("a")], vec![7]);
        let value = owned(&map, vec![map_new((Ty::Str, vec![true]), (Ty::Int, vec![false]), vec![entry])]);
        assert_eq!(show(&map, value.words()), "map{\"a\": 7}");
        let empty_map = owned(&map, vec![map_new((Ty::Str, vec![true]), (Ty::Int, vec![false]), vec![])]);
        assert_eq!(show(&map, empty_map.words()), "map{}");
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn shows_variants_by_name_and_payload() {
    install();
    let start = live_objects();
    {
        let ty = option();
        let value = owned(&ty, vec![some(7)]);
        assert_eq!(show(&ty, value.words()), "Some(7)");
        let value = owned(&ty, vec![none()]);
        assert_eq!(show(&ty, value.words()), "None");

        // A fieldless enum is one tag word.
        let value = owned(&color(), vec![1]);
        assert_eq!(show(&color(), value.words()), "Green");
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn equality_follows_the_interpreter() {
    install();
    let start = live_objects();
    {
        let s = Ty::Str;
        let (a, b) = (owned(&s, vec![str_new("ab")]), owned(&s, vec![str_new("ab")]));
        assert!(eq(&s, a.words(), b.words()));

        let f = Ty::Float;
        let nan = owned(&f, vec![float(f64::NAN)]);
        assert!(!eq(&f, nan.words(), nan.words()), "NaN is not equal to itself");
        let (zero, neg_zero) = (owned(&f, vec![float(0.0)]), owned(&f, vec![float(-0.0)]));
        assert!(eq(&f, zero.words(), neg_zero.words()));

        let ints = Ty::Array(Box::new(Ty::Int));
        let one_two = |a: i64, b: i64| owned(&ints, vec![array_new(Ty::Int, vec![false], 2, vec![a as u64, b as u64])]);
        let (x, y, z) = (one_two(1, 2), one_two(1, 2), one_two(2, 1));
        assert!(eq(&ints, x.words(), y.words()));
        assert!(!eq(&ints, x.words(), z.words()));
        let short = owned(&ints, vec![array_new(Ty::Int, vec![false], 1, vec![1])]);
        assert!(!eq(&ints, x.words(), short.words()));

        // Maps are equal whatever the order of their entries.
        let map = Ty::Map(Box::new(Ty::Int), Box::new(Ty::Str));
        let entries = |pairs: &[(i64, &str)]| {
            let list = pairs.iter().map(|(k, v)| (vec![*k as u64], vec![str_new(v)])).collect();
            owned(&map, vec![map_new((Ty::Int, vec![false]), (Ty::Str, vec![true]), list)])
        };
        let m1 = entries(&[(1, "a"), (2, "b")]);
        let m2 = entries(&[(2, "b"), (1, "a")]);
        let m3 = entries(&[(1, "a")]);
        assert!(eq(&map, m1.words(), m2.words()));
        assert!(!eq(&map, m1.words(), m3.words()));

        let (s1, s2, n) =
            (owned(&option(), vec![some(1)]), owned(&option(), vec![some(1)]), owned(&option(), vec![some(2)]));
        assert!(eq(&option(), s1.words(), s2.words()));
        assert!(!eq(&option(), s1.words(), n.words()));
        let nothing = owned(&option(), vec![none()]);
        assert!(!eq(&option(), nothing.words(), s1.words()));
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn closures_are_equal_by_their_function_and_the_words_of_their_environment() {
    install();
    let start = live_objects();
    {
        let f = Ty::Fn(Vec::new(), Box::new(Ty::Int));
        let of = |func: u64, n: u64| owned(&f, vec![crate::closure_new(func, vec![(Ty::Int, vec![false])], &[n])]);
        let (a, b, other_value, other_function) = (of(7, 1), of(7, 1), of(7, 2), of(8, 1));
        assert!(eq(&f, a.words(), a.words()));
        assert!(eq(&f, a.words(), b.words()));
        assert!(!eq(&f, a.words(), other_value.words()));
        assert!(!eq(&f, a.words(), other_function.words()));
        let empty = owned(&f, vec![crate::closure_new(7, Vec::new(), &[])]);
        assert!(!eq(&f, a.words(), empty.words()), "another environment");
        // A captured string is the same only as one object.
        let text = |s: &str| owned(&f, vec![crate::closure_new(7, vec![(Ty::Str, vec![true])], &[str_new(s)])]);
        assert!(!eq(&f, text("x").words(), text("x").words()));
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn order_follows_the_interpreter() {
    install();
    let start = live_objects();
    {
        let i = Ty::Int;
        let (a, b) = (owned(&i, vec![(-1i64) as u64]), owned(&i, vec![2]));
        assert_eq!(order(&i, a.words(), b.words()), Less);

        // Floats: NaN is greater than +inf and equal to every NaN; -0.0 < 0.0 (ADR 0015).
        let f = Ty::Float;
        let nan = owned(&f, vec![float(f64::NAN)]);
        let inf = owned(&f, vec![float(f64::INFINITY)]);
        assert_eq!(order(&f, nan.words(), inf.words()), Greater);
        assert_eq!(order(&f, nan.words(), nan.words()), Equal);
        let (neg, pos) = (owned(&f, vec![float(-0.0)]), owned(&f, vec![float(0.0)]));
        assert_eq!(order(&f, neg.words(), pos.words()), Less);

        let b_false = owned(&Ty::Bool, vec![0]);
        let b_true = owned(&Ty::Bool, vec![1]);
        assert_eq!(order(&Ty::Bool, b_false.words(), b_true.words()), Less);

        let (ab, b) = (owned(&Ty::Str, vec![str_new("ab")]), owned(&Ty::Str, vec![str_new("b")]));
        assert_eq!(order(&Ty::Str, ab.words(), b.words()), Less);
        let (empty, a) = (owned(&Ty::Str, vec![str_new("")]), owned(&Ty::Str, vec![str_new("a")]));
        assert_eq!(order(&Ty::Str, empty.words(), a.words()), Less);

        let pair = Ty::Tuple(vec![Ty::Int, Ty::Str]);
        let (p1, p2) = (owned(&pair, vec![1, str_new("z")]), owned(&pair, vec![2, str_new("a")]));
        assert_eq!(order(&pair, p1.words(), p2.words()), Less);
        let (p3, p4) = (owned(&pair, vec![1, str_new("a")]), owned(&pair, vec![1, str_new("b")]));
        assert_eq!(order(&pair, p3.words(), p4.words()), Less);

        // Variants: by tag, then by payload.
        let opt = option();
        let (nothing, zero) = (owned(&opt, vec![none()]), owned(&opt, vec![some(0)]));
        assert_eq!(order(&opt, nothing.words(), zero.words()), Less);
        let (one, two) = (owned(&opt, vec![some(1)]), owned(&opt, vec![some(2)]));
        assert_eq!(order(&opt, one.words(), two.words()), Less);

        let ints = Ty::Array(Box::new(Ty::Int));
        let arr = |items: Vec<u64>| owned(&ints, vec![array_new(Ty::Int, vec![false], items.len(), items)]);
        let (x, y, prefix) = (arr(vec![1, 2]), arr(vec![1, 3]), arr(vec![1]));
        assert_eq!(order(&ints, x.words(), y.words()), Less);
        assert_eq!(order(&ints, prefix.words(), x.words()), Less);
    }
    assert_eq!(live_objects(), start);
}
