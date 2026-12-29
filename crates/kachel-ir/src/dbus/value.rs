//! The values of `kachel/dbus` (ADR 0102, #262). `Value` is the Rust side of the enum `dbus.Value` of the package: the
//! words of a Kachel value are read into it (`read`) and built from it (`build`). `signature_of` gives the D-Bus
//! signature of a value and refuses what D-Bus cannot carry, and `check_call` gives the checks behind `InvalidArgs`:
//! nothing is sent when one fails.

use crate::EnumDef;
use kachel_rt::build;
use kachel_rt::{array_new, bytes_get, bytes_new, str_get, str_new, type_info, Owned, Part};
use kachel_sema::Ty;

/// A value of D-Bus, as the program makes it. Integers are Kachel's `int` (64 bits): an integer that does not fit its
/// D-Bus type is refused when it is checked, not when it is made. `Array` and `Dict` carry the signatures of their
/// elements, and `Bytes` is `ay` and never an `Array`. A received descriptor is `Fd(0)`: the number means nothing.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Value {
    Bool(bool),
    Byte(i64),
    Int16(i64),
    UInt16(i64),
    Int32(i64),
    UInt32(i64),
    Int64(i64),
    UInt64(i64),
    Double(f64),
    Str(String),
    Path(String),
    Signature(String),
    Array(String, Vec<Value>),
    Bytes(#[serde(with = "base64")] Vec<u8>),
    Dict(String, String, Vec<(Value, Value)>),
    Struct(Vec<Value>),
    Variant(Box<Value>),
    Fd(i64),
}

/// Calls `f` with the number of each `Fd` in `value`, nested or not, in order: the descriptors of an answer are named by it
/// (`Reply`, ADR 0116).
pub fn each_fd(value: &mut Value, f: &mut dyn FnMut(&mut i64)) {
    match value {
        Value::Fd(k) => f(k),
        Value::Array(_, items) | Value::Struct(items) => items.iter_mut().for_each(|item| each_fd(item, f)),
        Value::Dict(_, _, pairs) => pairs.iter_mut().for_each(|(key, item)| {
            each_fd(key, f);
            each_fd(item, f);
        }),
        Value::Variant(inner) => each_fd(inner, f),
        _ => {}
    }
}

/// The type `dbus.Value` of the enum `def`, which the words of the values have.
fn value_ty(def: &EnumDef) -> Ty {
    Ty::Enum { id: def.id, name: def.name.clone(), args: Vec::new() }
}

/// The part of a variant object of type `ty`: its type and its pointer words.
fn part(ty: &Ty) -> Part {
    (ty.clone(), type_info(ty).layout().ptrs().to_vec())
}

/// The message of a value that nests deeper than `MAX_CONTAINERS` containers (arrays, dicts, structs and variants).
const TOO_DEEP: &str = "the value nests deeper than 64 levels";

/// The value of the words `owned`, which have the type `dbus.Value` declared by `def`. The variant is read by its name
/// in the declaration, never by a fixed tag. A value nested deeper than 64 containers is refused: the read stops there,
/// so a program's deep value cannot overflow the stack (ADR 0102, point 4).
pub fn read(owned: &Owned, def: &EnumDef) -> Result<Value, String> {
    read_at(owned, def, 0)
}

/// `read` of a value with `depth` containers around it.
fn read_at(owned: &Owned, def: &EnumDef, depth: u32) -> Result<Value, String> {
    let name = def.variants[owned.tag() as usize].0.as_str();
    let payload = owned.payload();
    let word = |i: usize| payload[i].words()[0];
    let text = |i: usize| {
        // SAFETY: the word is a live string object that `payload[i]` keeps alive while this closure runs.
        unsafe { str_get(word(i)) }.to_string()
    };
    let container = matches!(name, "Array" | "Dict" | "Struct" | "Variant");
    if container && depth >= MAX_CONTAINERS {
        return Err(TOO_DEEP.to_string());
    }
    let inner = depth + 1;
    let items = |i: usize| -> Result<Vec<Value>, String> {
        payload[i].elements().iter().map(|v| read_at(v, def, inner)).collect()
    };
    Ok(match name {
        "Bool" => Value::Bool(word(0) != 0),
        "Byte" => Value::Byte(word(0) as i64),
        "Int16" => Value::Int16(word(0) as i64),
        "UInt16" => Value::UInt16(word(0) as i64),
        "Int32" => Value::Int32(word(0) as i64),
        "UInt32" => Value::UInt32(word(0) as i64),
        "Int64" => Value::Int64(word(0) as i64),
        "UInt64" => Value::UInt64(word(0) as i64),
        "Double" => Value::Double(f64::from_bits(word(0))),
        "Str" => Value::Str(text(0)),
        "Path" => Value::Path(text(0)),
        "Signature" => Value::Signature(text(0)),
        "Array" => Value::Array(text(0), items(1)?),
        "Bytes" => {
            // SAFETY: the word is a live bytes object that `payload[0]` keeps alive while the copy is made.
            Value::Bytes(unsafe { bytes_get(word(0)) }.to_vec())
        }
        "Dict" => {
            let mut entries = Vec::new();
            for entry in payload[2].elements() {
                entries.push((read_at(&entry.item(0), def, inner)?, read_at(&entry.item(1), def, inner)?));
            }
            Value::Dict(text(0), text(1), entries)
        }
        "Struct" => Value::Struct(items(0)?),
        "Variant" => Value::Variant(Box::new(read_at(&payload[0], def, inner)?)),
        "Fd" => Value::Fd(word(0) as i64),
        other => panic!("kachel-ir: dbus.Value has no variant `{other}`"),
    })
}

/// The words of `value` as a `dbus.Value` declared by `def` (an answer of a call, or a value the tests make).
pub fn build(value: &Value, def: &EnumDef) -> Owned {
    let ty = value_ty(def);
    let info = type_info(&ty);
    let variant = |name: &str, parts: Vec<Part>, words: Vec<u64>| {
        Owned::new(build::variant(info, build::tag_of(info, name), parts, &words), info)
    };
    let int = |name: &str, n: i64| variant(name, vec![part(&Ty::Int)], vec![n as u64]);
    let text = |name: &str, s: &str| variant(name, vec![part(&Ty::Str)], vec![str_new(s)]);
    let of_values = |items: &[Value]| {
        let words: Vec<Vec<u64>> = items.iter().map(|item| build(item, def).into_words()).collect();
        array_of(&ty, words)
    };
    match value {
        Value::Bool(b) => variant("Bool", vec![part(&Ty::Bool)], vec![*b as u64]),
        Value::Byte(n) => int("Byte", *n),
        Value::Int16(n) => int("Int16", *n),
        Value::UInt16(n) => int("UInt16", *n),
        Value::Int32(n) => int("Int32", *n),
        Value::UInt32(n) => int("UInt32", *n),
        Value::Int64(n) => int("Int64", *n),
        Value::UInt64(n) => int("UInt64", *n),
        Value::Double(d) => variant("Double", vec![part(&Ty::Float)], vec![d.to_bits()]),
        Value::Str(s) => text("Str", s),
        Value::Path(s) => text("Path", s),
        Value::Signature(s) => text("Signature", s),
        Value::Array(sig, items) => {
            let array = Ty::Array(Box::new(ty.clone()));
            variant("Array", vec![part(&Ty::Str), part(&array)], vec![str_new(sig), of_values(items)])
        }
        Value::Bytes(payload) => variant("Bytes", vec![part(&Ty::Bytes)], vec![bytes_new(payload)]),
        Value::Dict(key, val, entries) => {
            let pair = Ty::Tuple(vec![ty.clone(), ty.clone()]);
            let pair_info = type_info(&pair);
            let words: Vec<Vec<u64>> = entries
                .iter()
                .map(|(k, v)| build::tuple(pair_info, vec![build(k, def).into_words(), build(v, def).into_words()]))
                .collect();
            let array = Ty::Array(Box::new(pair.clone()));
            let parts = vec![part(&Ty::Str), part(&Ty::Str), part(&array)];
            variant("Dict", parts, vec![str_new(key), str_new(val), array_of(&pair, words)])
        }
        Value::Struct(items) => variant("Struct", vec![part(&Ty::Array(Box::new(ty.clone())))], vec![of_values(items)]),
        Value::Variant(inner) => variant("Variant", vec![part(&ty)], build(inner, def).into_words()),
        Value::Fd(n) => int("Fd", *n),
    }
}

/// The `[Value]` of `values`, as an array of `dbus.Value` declared by `def`.
pub fn array(values: &[Value], def: &EnumDef) -> Owned {
    let ty = value_ty(def);
    let words: Vec<Vec<u64>> = values.iter().map(|value| build(value, def).into_words()).collect();
    Owned::new(vec![array_of(&ty, words)], type_info(&Ty::Array(Box::new(ty))))
}

/// The `[string]` of `values`.
pub fn string_array(values: &[String]) -> Owned {
    let words: Vec<u64> = values.iter().map(|s| str_new(s)).collect();
    let mask = type_info(&Ty::Str).layout().ptrs().to_vec();
    let array = array_new(Ty::Str, mask, values.len(), words);
    Owned::new(vec![array], type_info(&Ty::Array(Box::new(Ty::Str))))
}

/// The `[Value]` `owned`, which has the array type of `def`'s enum. A value that cannot be read is the error of its
/// argument.
pub fn read_array(owned: &Owned, def: &EnumDef) -> Result<Vec<Value>, String> {
    owned
        .elements()
        .iter()
        .enumerate()
        .map(|(i, element)| read(element, def).map_err(|why| format!("argument {}: {why}", i + 1)))
        .collect()
}

/// An array of `elem` with the words of its elements.
fn array_of(elem: &Ty, items: Vec<Vec<u64>>) -> u64 {
    let mask = type_info(elem).layout().ptrs().to_vec();
    let len = items.len();
    array_new(elem.clone(), mask, len, items.into_iter().flatten().collect())
}

/// The longest signature a message may carry, and the deepest nesting of arrays, of structs and of all containers
/// together.
const MAX_SIGNATURE: usize = 255;
const MAX_ARRAYS: u32 = 32;
const MAX_STRUCTS: u32 = 32;
const MAX_CONTAINERS: u32 = 64;

/// The D-Bus signature of `value`, or why it cannot be sent: an integer that does not fit its type, a string with a NUL
/// byte, a broken object path or signature, an element that does not match its array's or dict's signature, an empty
/// struct, or a descriptor. The nesting is checked on the whole signature by `check_call`; a value nested deeper than
/// 64 containers is refused here, before its parts are looked at.
pub fn signature_of(value: &Value) -> Result<String, String> {
    sig_at(value, 0, false)
}

/// The signature of `value` with `depth` containers around it. `received` allows a descriptor (an answer carries one),
/// so that an answer is checked with `received` set; a call's arguments are checked without it.
fn sig_at(value: &Value, depth: u32, received: bool) -> Result<String, String> {
    let container = matches!(value, Value::Array(..) | Value::Dict(..) | Value::Struct(_) | Value::Variant(_));
    if container && depth >= MAX_CONTAINERS {
        return Err(TOO_DEEP.to_string());
    }
    let inner = depth + 1;
    Ok(match value {
        Value::Bool(_) => "b".to_string(),
        Value::Byte(n) => {
            fits(*n, 0, 255, "Byte")?;
            "y".to_string()
        }
        Value::Int16(n) => {
            fits(*n, -32768, 32767, "Int16")?;
            "n".to_string()
        }
        Value::UInt16(n) => {
            fits(*n, 0, 65535, "UInt16")?;
            "q".to_string()
        }
        Value::Int32(n) => {
            fits(*n, i32::MIN as i64, i32::MAX as i64, "Int32")?;
            "i".to_string()
        }
        Value::UInt32(n) => {
            fits(*n, 0, u32::MAX as i64, "UInt32")?;
            "u".to_string()
        }
        Value::Int64(_) => "x".to_string(),
        Value::UInt64(n) => {
            fits(*n, 0, i64::MAX, "UInt64")?;
            "t".to_string()
        }
        Value::Double(_) => "d".to_string(),
        Value::Str(s) => {
            no_nul(s)?;
            "s".to_string()
        }
        Value::Path(p) => {
            check_path(p)?;
            "o".to_string()
        }
        Value::Signature(s) => {
            check_signature(s)?;
            "g".to_string()
        }
        Value::Array(sig, items) => {
            if sig == "y" {
                return Err("an array of bytes is `Bytes`, not an `Array` of `y`".to_string());
            }
            check_element(sig)?;
            for (i, item) in items.iter().enumerate() {
                let found = sig_at(item, inner, received).map_err(|why| format!("element {}: {why}", i + 1))?;
                if found != *sig {
                    return Err(format!(
                        "element {} has the signature `{found}`, not `{sig}` as the array says",
                        i + 1
                    ));
                }
            }
            format!("a{sig}")
        }
        Value::Bytes(_) => "ay".to_string(),
        Value::Dict(key, val, entries) => {
            if key.len() != 1 || !is_basic(key.as_bytes()[0]) {
                return Err(format!("the key of a dict is a basic type, not `{key}`"));
            }
            check_element(val)?;
            for (i, (k, v)) in entries.iter().enumerate() {
                let found_key = sig_at(k, inner, received).map_err(|why| format!("entry {}: {why}", i + 1))?;
                let found_val = sig_at(v, inner, received).map_err(|why| format!("entry {}: {why}", i + 1))?;
                if found_key != *key || found_val != *val {
                    return Err(format!(
                        "entry {} has the signature `{found_key}{found_val}`, not `{key}{val}` as the dict says",
                        i + 1
                    ));
                }
            }
            format!("a{{{key}{val}}}")
        }
        Value::Struct(items) => {
            if items.is_empty() {
                return Err("a struct has at least one field".to_string());
            }
            let mut sig = String::from("(");
            for (i, item) in items.iter().enumerate() {
                sig += &sig_at(item, inner, received).map_err(|why| format!("field {}: {why}", i + 1))?;
            }
            sig.push(')');
            sig
        }
        Value::Variant(content) => {
            // The content is one complete type of its own: its length and nesting are checked as a signature.
            let sig = sig_at(content, inner, received)?;
            check_signature(&sig).map_err(|why| format!("the variant holds {why}"))?;
            "v".to_string()
        }
        Value::Fd(_) if received => "h".to_string(),
        Value::Fd(_) => return Err("a file descriptor cannot be sent".to_string()),
    })
}

/// The check of the values of an answer (ADR 0102, point 4): they make one well-formed signature within the nesting. A
/// service that answers otherwise is an error of the call, not a panic.
pub fn answer_check(values: &[Value]) -> Result<(), String> {
    let mut sig = String::new();
    for (i, value) in values.iter().enumerate() {
        sig += &sig_at(value, 0, true).map_err(|why| format!("value {}: {why}", i + 1))?;
    }
    check_signature(&sig).map_err(|why| format!("the values: {why}"))
}

/// The check of the whole call: the object's names, and every argument (the signature of all of them is one signature,
/// of at most 255 bytes and within the nesting). The error names the argument it is about.
pub fn check_call(service: &str, path: &str, interface: &str, method: &str, args: &[Value]) -> Result<(), String> {
    check_names(service, path, interface, method)?;
    let mut sig = String::new();
    for (i, arg) in args.iter().enumerate() {
        sig += &signature_of(arg).map_err(|why| format!("argument {}: {why}", i + 1))?;
    }
    check_signature(&sig).map_err(|why| format!("the arguments: {why}"))
}

/// Refuses a number outside `low..=high`, naming its type.
fn fits(n: i64, low: i64, high: i64, name: &str) -> Result<(), String> {
    if (low..=high).contains(&n) {
        Ok(())
    } else {
        Err(format!("{name} {n} does not fit: it is {low} to {high}"))
    }
}

/// Refuses a string with a NUL byte: D-Bus strings end at the first NUL.
fn no_nul(s: &str) -> Result<(), String> {
    if s.contains('\0') {
        Err(format!("a string holds a NUL byte: {:?}", s))
    } else {
        Ok(())
    }
}

/// Whether the byte `c` is a basic type of a signature (a dict key is one of these).
fn is_basic(c: u8) -> bool {
    matches!(c, b'y' | b'b' | b'n' | b'q' | b'i' | b'u' | b'x' | b't' | b'd' | b's' | b'o' | b'g' | b'h')
}

/// The nesting so far: arrays, structs, and all containers together.
#[derive(Clone, Copy, Default)]
struct Depth {
    arrays: u32,
    structs: u32,
    all: u32,
}

/// The end of the complete type that starts at `pos` in `b`, or why it is not one. A dict entry is only the element of
/// an array, so a `{` anywhere else is an error.
fn complete(b: &[u8], pos: usize, depth: Depth) -> Result<usize, String> {
    let Some(&c) = b.get(pos) else {
        return Err("a type is missing".to_string());
    };
    match c {
        b'y' | b'b' | b'n' | b'q' | b'i' | b'u' | b'x' | b't' | b'd' | b's' | b'o' | b'g' | b'h' | b'v' => Ok(pos + 1),
        b'a' => {
            if depth.arrays >= MAX_ARRAYS || depth.all >= MAX_CONTAINERS {
                return Err("the containers nest too deep (arrays at most 32, all containers at most 64)".to_string());
            }
            let inner = Depth { arrays: depth.arrays + 1, all: depth.all + 1, ..depth };
            if b.get(pos + 1) == Some(&b'{') {
                return entry(b, pos + 1, inner);
            }
            complete(b, pos + 1, inner)
        }
        b'(' => {
            if depth.structs >= MAX_STRUCTS || depth.all >= MAX_CONTAINERS {
                return Err("the containers nest too deep (structs at most 32, all containers at most 64)".to_string());
            }
            let inner = Depth { structs: depth.structs + 1, all: depth.all + 1, ..depth };
            if b.get(pos + 1) == Some(&b')') {
                return Err("a struct has at least one field".to_string());
            }
            let mut p = pos + 1;
            while b.get(p) != Some(&b')') {
                if p >= b.len() {
                    return Err("a struct is not closed by `)`".to_string());
                }
                p = complete(b, p, inner)?;
            }
            Ok(p + 1)
        }
        b'{' => Err("a dict entry `{` is only allowed as the element of an array `a{`".to_string()),
        other => Err(format!("`{}` is not a type", other as char)),
    }
}

/// The end of the dict entry `{key value}` that starts at `pos` (the `{`).
fn entry(b: &[u8], pos: usize, depth: Depth) -> Result<usize, String> {
    match b.get(pos + 1) {
        Some(&key) if is_basic(key) => {
            let end = complete(b, pos + 2, depth)?;
            if b.get(end) == Some(&b'}') {
                Ok(end + 1)
            } else {
                Err("a dict entry is not closed by `}`".to_string())
            }
        }
        _ => Err("the key of a dict entry is a basic type".to_string()),
    }
}

/// Checks that `sig` is a signature: complete types one after another, of at most 255 bytes, nested within the limits.
pub fn check_signature(sig: &str) -> Result<(), String> {
    if sig.len() > MAX_SIGNATURE {
        return Err(format!("the signature is longer than 255 bytes: {} bytes", sig.len()));
    }
    let b = sig.as_bytes();
    let mut pos = 0;
    while pos < b.len() {
        pos = complete(b, pos, Depth::default()).map_err(|why| format!("the signature `{sig}`: {why}"))?;
    }
    Ok(())
}

/// Checks the element signature of an array or a dict value: one complete type, not a dict entry.
fn check_element(sig: &str) -> Result<(), String> {
    if sig.is_empty() {
        return Err("an array has no element type".to_string());
    }
    if sig.starts_with('{') {
        return Err(format!("the element `{sig}` is a dict entry, which only a `Dict` holds"));
    }
    let b = sig.as_bytes();
    match complete(b, 0, Depth::default()) {
        Ok(end) if end == b.len() => Ok(()),
        _ => Err(format!("the element type `{sig}` is not one complete type")),
    }
}

/// Checks an object path: `/`, or `/` and names of letters, digits and `_`, with no empty name and no `/` at the end.
pub fn check_path(path: &str) -> Result<(), String> {
    let ok = path == "/"
        || (path.starts_with('/')
            && !path.ends_with('/')
            && path[1..]
                .split('/')
                .all(|c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')));
    if ok {
        Ok(())
    } else {
        Err(format!("`{path}` is not an object path"))
    }
}

/// Checks the names of a call: the service (a bus name), the object path, the interface and the method. A broken one is
/// refused before anything is sent.
pub fn check_names(service: &str, path: &str, interface: &str, method: &str) -> Result<(), String> {
    if !is_bus_name(service) {
        return Err(format!("`{service}` is not a bus name"));
    }
    check_path(path)?;
    if !is_dotted(interface, false) {
        return Err(format!("`{interface}` is not an interface name"));
    }
    check_member(method, "method")
}

/// The check of the names of a match (`on_signal`, ADR 0102): each name that is not empty is checked, and an empty one
/// matches anything.
pub fn check_match(service: &str, path: &str, interface: &str, name: &str) -> Result<(), String> {
    if !service.is_empty() && !is_bus_name(service) {
        return Err(format!("`{service}` is not a bus name"));
    }
    if !path.is_empty() {
        check_path(path)?;
    }
    if !interface.is_empty() && !is_dotted(interface, false) {
        return Err(format!("`{interface}` is not an interface name"));
    }
    if !name.is_empty() {
        check_member(name, "member")?;
    }
    Ok(())
}

/// The check of the name of a property: a member name, as a method's is.
pub fn check_property_name(name: &str) -> Result<(), String> {
    check_member(name, "property")
}

/// The check of a member name of a served object: `what` names its kind (`method`, `signal` or `property`).
pub fn check_member_name(name: &str, what: &str) -> Result<(), String> {
    check_member(name, what)
}

/// The check of a well-known name that `own` asks for: a dotted name whose elements are not empty and do not start with
/// a digit, and that is not a unique name (`:1.5`).
pub fn check_bus_name(name: &str) -> Result<(), String> {
    if is_dotted(name, true) && !name.starts_with(':') {
        Ok(())
    } else {
        Err(format!("`{name}` is not a well-known name"))
    }
}

/// The check of the name of an interface: a dotted name, as the interface of a call is checked.
pub fn check_interface_name(name: &str) -> Result<(), String> {
    if is_dotted(name, false) {
        Ok(())
    } else {
        Err(format!("`{name}` is not an interface name"))
    }
}

/// The check of the type of one argument or answer: exactly one complete type, not a dict entry.
pub fn check_type(sig: &str) -> Result<(), String> {
    if sig.is_empty() {
        return Err("an argument has no type".to_string());
    }
    check_element(sig).map_err(|_| format!("`{sig}` is not one complete type"))
}

/// The check of a member name: of a method, a signal or a property (`what` names the kind in the message).
fn check_member(name: &str, what: &str) -> Result<(), String> {
    let member_ok = !name.is_empty()
        && name.len() <= 255
        && name.bytes().enumerate().all(|(i, b)| b.is_ascii_alphabetic() || b == b'_' || (i > 0 && b.is_ascii_digit()));
    if member_ok {
        Ok(())
    } else {
        Err(format!("`{name}` is not a {what} name"))
    }
}

/// A bus name: a unique name (`:` and its elements, digits allowed) or a well-known name of at least two elements.
fn is_bus_name(name: &str) -> bool {
    if name.len() > 255 {
        return false;
    }
    if let Some(unique) = name.strip_prefix(':') {
        return !unique.is_empty() && unique.split('.').all(|e| !e.is_empty() && e.bytes().all(is_name_byte));
    }
    is_dotted(name, true)
}

/// Whether `name` is a dotted name of at least two elements of letters, digits and `_` (and `-` for a bus name). An
/// element does not start with a digit.
fn is_dotted(name: &str, bus: bool) -> bool {
    if name.len() > 255 {
        return false;
    }
    let elements: Vec<&str> = name.split('.').collect();
    elements.len() >= 2
        && elements.iter().all(|e| {
            let first_digit = e.as_bytes().first().is_some_and(|b| b.is_ascii_digit());
            !e.is_empty() && !first_digit && e.bytes().all(|b| is_name_byte(b) && (bus || b != b'-'))
        })
}

fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

/// The bytes of a `Bytes` value in JSON: standard base64 with padding, as the fake file and `--fake-log` write them.
mod base64 {
    use serde::{Deserialize, Deserializer, Serializer};

    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(deserializer)?;
        decode(&text).map_err(serde::de::Error::custom)
    }

    /// The base64 text of `bytes`.
    pub fn encode(bytes: &[u8]) -> String {
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let at = |i: usize| chunk.get(i).copied().unwrap_or(0) as u32;
            let n = at(0) << 16 | at(1) << 8 | at(2);
            for i in 0..4 {
                if i <= chunk.len() {
                    out.push(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize] as char);
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    /// The bytes of the base64 `text`; padding only ends the text.
    pub fn decode(text: &str) -> Result<Vec<u8>, String> {
        let not_base64 = || format!("the bytes are not base64: `{text}`");
        let bytes = text.as_bytes();
        if bytes.len() % 4 != 0 {
            return Err(not_base64());
        }
        let mut out = Vec::new();
        for (i, quad) in bytes.chunks(4).enumerate() {
            let last = (i + 1) * 4 == bytes.len();
            let mut n = 0u32;
            let mut pad = 0;
            for (j, &c) in quad.iter().enumerate() {
                let v = if c == b'=' {
                    if !last || j < 2 {
                        return Err(not_base64());
                    }
                    pad += 1;
                    0
                } else {
                    value_of(c).ok_or_else(not_base64)?
                };
                n = n << 6 | v;
            }
            if quad[4 - pad..].iter().any(|&c| c != b'=') {
                return Err(not_base64());
            }
            out.extend_from_slice(&n.to_be_bytes()[1..1 + 3 - pad]);
        }
        Ok(out)
    }

    fn value_of(c: u8) -> Option<u32> {
        ALPHABET.iter().position(|&a| a == c).map(|p| p as u32)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::words;

    /// The enum `dbus.Value` as the checker declares it: the variants in order, with their payload types.
    const ID: usize = 7070;

    fn value_def() -> EnumDef {
        let me = Ty::Enum { id: ID, name: "Value".to_string(), args: Vec::new() };
        let array = Ty::Array(Box::new(me.clone()));
        let pair = Ty::Tuple(vec![me.clone(), me.clone()]);
        let variants = vec![
            ("Bool".to_string(), vec![Ty::Bool]),
            ("Byte".to_string(), vec![Ty::Int]),
            ("Int16".to_string(), vec![Ty::Int]),
            ("UInt16".to_string(), vec![Ty::Int]),
            ("Int32".to_string(), vec![Ty::Int]),
            ("UInt32".to_string(), vec![Ty::Int]),
            ("Int64".to_string(), vec![Ty::Int]),
            ("UInt64".to_string(), vec![Ty::Int]),
            ("Double".to_string(), vec![Ty::Float]),
            ("Str".to_string(), vec![Ty::Str]),
            ("Path".to_string(), vec![Ty::Str]),
            ("Signature".to_string(), vec![Ty::Str]),
            ("Array".to_string(), vec![Ty::Str, array.clone()]),
            ("Bytes".to_string(), vec![Ty::Bytes]),
            ("Dict".to_string(), vec![Ty::Str, Ty::Str, Ty::Array(Box::new(pair))]),
            ("Struct".to_string(), vec![array]),
            ("Variant".to_string(), vec![me]),
            ("Fd".to_string(), vec![Ty::Int]),
        ];
        EnumDef {
            name: "Value".to_string(),
            id: ID,
            prelude: false,
            package: "kachel/dbus".to_string(),
            params: Vec::new(),
            variants,
        }
    }

    /// Installs the enum for this thread, as the runtime does for a program, and returns its declaration.
    pub(crate) fn installed() -> EnumDef {
        let def = value_def();
        words::install_enum_defs(std::slice::from_ref(&def));
        def
    }

    fn sig(value: Value) -> String {
        signature_of(&value).expect("the value is accepted")
    }

    fn refused(value: Value) -> String {
        signature_of(&value).expect_err("the value is refused")
    }

    fn s(text: &str) -> String {
        text.to_string()
    }

    #[test]
    fn every_kind_has_its_d_bus_signature() {
        assert_eq!(sig(Value::Bool(true)), "b");
        assert_eq!(sig(Value::Byte(255)), "y");
        assert_eq!(sig(Value::Int16(-32768)), "n");
        assert_eq!(sig(Value::UInt16(65535)), "q");
        assert_eq!(sig(Value::Int32(-1)), "i");
        assert_eq!(sig(Value::UInt32(4294967295)), "u");
        assert_eq!(sig(Value::Int64(i64::MIN)), "x");
        assert_eq!(sig(Value::UInt64(i64::MAX)), "t");
        assert_eq!(sig(Value::Double(0.5)), "d");
        assert_eq!(sig(Value::Str(s("x"))), "s");
        assert_eq!(sig(Value::Path(s("/org/example"))), "o");
        assert_eq!(sig(Value::Signature(s("a{sv}"))), "g");
        assert_eq!(sig(Value::Array(s("s"), vec![Value::Str(s("a"))])), "as");
        assert_eq!(sig(Value::Array(s("s"), Vec::new())), "as");
        assert_eq!(sig(Value::Bytes(vec![1, 2, 255])), "ay");
        assert_eq!(
            sig(Value::Dict(s("s"), s("v"), vec![(Value::Str(s("k")), Value::Variant(Box::new(Value::Int32(1))))])),
            "a{sv}"
        );
        assert_eq!(sig(Value::Struct(vec![Value::Int32(1), Value::Str(s("x"))])), "(is)");
        assert_eq!(sig(Value::Variant(Box::new(Value::Bool(false)))), "v");
    }

    #[test]
    fn integers_refuse_what_their_d_bus_type_does_not_hold() {
        assert!(refused(Value::Byte(256)).contains("Byte 256 does not fit"));
        assert!(refused(Value::Byte(-1)).contains("Byte -1 does not fit"));
        assert!(refused(Value::Int16(32768)).contains("Int16 32768 does not fit"));
        assert!(refused(Value::Int16(-32769)).contains("Int16"));
        assert!(refused(Value::UInt16(65536)).contains("UInt16 65536 does not fit"));
        assert!(refused(Value::UInt16(-1)).contains("UInt16"));
        assert!(refused(Value::Int32(2147483648)).contains("Int32 2147483648 does not fit"));
        assert!(refused(Value::Int32(-2147483649)).contains("Int32"));
        assert!(refused(Value::UInt32(4294967296)).contains("UInt32 4294967296 does not fit"));
        assert!(refused(Value::UInt32(-1)).contains("UInt32"));
        assert!(refused(Value::UInt64(-1)).contains("UInt64 -1 does not fit"));
        assert_eq!(sig(Value::Int64(-1)), "x");
        assert_eq!(sig(Value::Int32(i32::MAX as i64)), "i");
        assert_eq!(sig(Value::UInt32(0)), "u");
    }

    #[test]
    fn strings_refuse_a_nul_byte_and_paths_and_signatures_must_be_well_formed() {
        assert!(refused(Value::Str(s("a\0b"))).contains("NUL"));
        assert!(refused(Value::Path(s("a\0b"))).contains("not an object path"));
        assert!(refused(Value::Signature(s("a"))).contains("signature `a`"));
        assert_eq!(sig(Value::Signature(s(""))), "g");
        assert_eq!(sig(Value::Signature(s("(ii)a{sv}"))), "g");
    }

    #[test]
    fn object_paths_are_slash_and_names_of_letters_digits_and_underscores() {
        for ok in ["/", "/org", "/org/example/A_1"] {
            assert!(check_path(ok).is_ok(), "{ok} is a path");
        }
        for bad in ["", "org", "/org/", "//org", "/org-x", "/org.x", "/org x", "/ä"] {
            assert!(check_path(bad).is_err(), "{bad} is not a path");
        }
    }

    #[test]
    fn signatures_are_checked_as_complete_types() {
        for ok in ["", "b", "a{sv}", "(ii)", "aa(sv)", "a{sa{ss}}", "v"] {
            assert!(check_signature(ok).is_ok(), "{ok} is a signature");
        }
        for bad in ["a", "(", "()", "(i", "{ss}", "a{vs}", "a{s}", "z", "ai)", "a{ss"] {
            assert!(check_signature(bad).is_err(), "{bad} is not a signature");
        }
    }

    #[test]
    fn a_signature_longer_than_255_bytes_is_refused() {
        let long = "y".repeat(256);
        assert!(check_signature(&long).unwrap_err().contains("255"));
        assert!(check_signature(&"y".repeat(255)).is_ok());
    }

    #[test]
    fn nesting_deeper_than_d_bus_allows_is_refused() {
        let arrays = |n: usize| format!("{}i", "a".repeat(n));
        assert!(check_signature(&arrays(32)).is_ok());
        assert!(check_signature(&arrays(33)).unwrap_err().contains("nest too deep"));
        let structs = |n: usize| format!("{}i{}", "(".repeat(n), ")".repeat(n));
        assert!(check_signature(&structs(32)).is_ok());
        assert!(check_signature(&structs(33)).unwrap_err().contains("nest too deep"));
        // 32 arrays and 32 structs are 64 containers in all, which is allowed; one more array is too deep.
        let mixed = format!("{}i{}", "a(".repeat(32), ")".repeat(32));
        assert!(check_signature(&mixed).is_ok());
        let deep = format!("{}i", "a(".repeat(33));
        assert!(check_signature(&deep).unwrap_err().contains("nest too deep"));
    }

    #[test]
    fn an_array_element_must_match_its_signature() {
        assert!(refused(Value::Array(s("i"), vec![Value::Str(s("x"))])).contains("element 1"));
        assert!(refused(Value::Array(s("s"), vec![Value::Str(s("a")), Value::Int32(1)])).contains("element 2"));
        assert!(refused(Value::Array(s("y"), vec![Value::Byte(1)])).contains("Bytes"));
        assert!(refused(Value::Array(s(""), Vec::new())).contains("no element type"));
        assert!(refused(Value::Array(s("{sv}"), Vec::new())).contains("dict entry"));
        assert!(refused(Value::Array(s("ii"), Vec::new())).contains("not one complete type"));
    }

    #[test]
    fn a_dict_entry_must_match_the_signatures_of_the_dict() {
        let key_must_be_basic = Value::Dict(s("v"), s("s"), Vec::new());
        assert!(refused(key_must_be_basic).contains("basic type"));
        let wrong_key = Value::Dict(s("s"), s("i"), vec![(Value::Int32(1), Value::Int32(2))]);
        assert!(refused(wrong_key).contains("entry 1"));
        let wrong_value = Value::Dict(s("s"), s("i"), vec![(Value::Str(s("k")), Value::Str(s("v")))]);
        assert!(refused(wrong_value).contains("entry 1"));
        assert_eq!(sig(Value::Dict(s("s"), s("i"), Vec::new())), "a{si}");
    }

    #[test]
    fn a_struct_has_a_field_and_a_descriptor_is_never_sent() {
        assert!(refused(Value::Struct(Vec::new())).contains("at least one field"));
        assert!(refused(Value::Fd(3)).contains("file descriptor"));
        assert!(refused(Value::Variant(Box::new(Value::Fd(3)))).contains("file descriptor"));
        assert!(refused(Value::Struct(vec![Value::Int32(1), Value::Byte(999)])).contains("field 2"));
    }

    #[test]
    fn names_of_a_call_are_checked() {
        assert!(check_names("org.example.A", "/a", "org.example.Iface", "Echo").is_ok());
        assert!(check_names(":1.42", "/a", "org.example.Iface", "Echo").is_ok());
        assert!(check_names("example", "/a", "org.example.Iface", "Echo").unwrap_err().contains("bus name"));
        assert!(check_names("org.1example", "/a", "org.example.Iface", "Echo").unwrap_err().contains("bus name"));
        assert!(check_names("org.example.A", "a", "org.example.Iface", "Echo").unwrap_err().contains("object path"));
        assert!(check_names("org.example.A", "/a", "Iface", "Echo").unwrap_err().contains("interface name"));
        assert!(check_names("org.example.A", "/a", "org.example.Iface", "").unwrap_err().contains("method name"));
        assert!(check_names("org.example.A", "/a", "org.example.Iface", "1Echo").unwrap_err().contains("method name"));
        assert!(check_names("org.example.A", "/a", "org.example.Iface", "Ec-ho").unwrap_err().contains("method name"));
    }

    #[test]
    fn a_call_names_the_argument_it_refuses() {
        let args = vec![Value::Str(s("x")), Value::UInt32(-1)];
        let why = check_call("org.example.A", "/a", "org.example.Iface", "Echo", &args).unwrap_err();
        assert!(why.starts_with("argument 2:"), "{why}");
        assert!(check_call("org.example.A", "/a", "org.example.Iface", "Echo", &[Value::Str(s("x"))]).is_ok());
    }

    /// Every kind of value, with nesting, as the words of the enum and back.
    fn samples() -> Vec<Value> {
        let deep = Value::Variant(Box::new(Value::Struct(vec![Value::Bytes(vec![0, 255, 7]), Value::Fd(0)])));
        vec![
            Value::Bool(true),
            Value::Byte(255),
            Value::Int16(-7),
            Value::UInt16(65535),
            Value::Int32(-2147483648),
            Value::UInt32(4294967295),
            Value::Int64(i64::MIN),
            Value::UInt64(i64::MAX),
            Value::Double(-1.5),
            Value::Str(s("héllo")),
            Value::Path(s("/org/example")),
            Value::Signature(s("a{sv}")),
            Value::Array(s("s"), vec![Value::Str(s("a")), Value::Str(s("b"))]),
            Value::Array(s("s"), Vec::new()),
            Value::Bytes(vec![1, 2, 3]),
            Value::Bytes(Vec::new()),
            Value::Dict(s("s"), s("v"), vec![(Value::Str(s("title")), Value::Variant(Box::new(Value::Str(s("x")))))]),
            Value::Dict(s("s"), s("i"), Vec::new()),
            Value::Struct(vec![Value::Int32(1), Value::Str(s("x")), Value::Bool(false)]),
            Value::Variant(Box::new(Value::Int64(9))),
            Value::Fd(4),
            deep,
        ]
    }

    #[test]
    fn every_kind_goes_to_the_words_and_back() {
        let def = installed();
        for value in samples() {
            let owned = build(&value, &def);
            assert_eq!(read(&owned, &def).expect("it reads"), value, "the value {value:?} comes back as it went");
        }
    }

    #[test]
    fn an_empty_array_keeps_its_element_type_in_the_words() {
        let def = installed();
        let owned = build(&Value::Array(s("s"), Vec::new()), &def);
        assert_eq!(read(&owned, &def).expect("it reads"), Value::Array(s("s"), Vec::new()));
        let dict = build(&Value::Dict(s("s"), s("i"), Vec::new()), &def);
        assert_eq!(read(&dict, &def).expect("it reads"), Value::Dict(s("s"), s("i"), Vec::new()));
    }

    #[test]
    fn a_received_uint64_above_the_largest_int_is_the_largest_int() {
        // The saturating rule is in the backend's answers; a program's `UInt64` is an `int` and round-trips as it is.
        let def = installed();
        assert_eq!(read(&build(&Value::UInt64(i64::MAX), &def), &def).expect("it reads"), Value::UInt64(i64::MAX));
    }

    /// A `Variant` nested `n` times around an `Int32`: `n` containers in all.
    fn variants(n: usize) -> Value {
        let mut value = Value::Int32(1);
        for _ in 0..n {
            value = Value::Variant(Box::new(value));
        }
        value
    }

    #[test]
    fn a_value_reads_at_most_64_containers_deep() {
        let def = installed();
        let ok = build(&variants(64), &def);
        assert_eq!(read(&ok, &def).expect("64 containers are read"), variants(64));
        let deep = build(&variants(65), &def);
        assert_eq!(read(&deep, &def).expect_err("65 containers are refused"), "the value nests deeper than 64 levels");
    }

    #[test]
    fn a_value_is_refused_as_a_signature_at_65_containers() {
        assert!(signature_of(&variants(64)).is_ok());
        assert!(signature_of(&variants(65)).unwrap_err().contains("64 levels"));
    }

    #[test]
    fn the_content_of_a_variant_is_checked_as_a_signature() {
        // 33 structs in a variant: the content's signature nests 33 structs, which D-Bus does not allow.
        let mut content = Value::Int32(1);
        for _ in 0..33 {
            content = Value::Struct(vec![content]);
        }
        let why = signature_of(&Value::Variant(Box::new(content))).unwrap_err();
        assert!(why.contains("nest too deep"), "{why}");
    }

    #[test]
    fn bytes_are_base64_with_padding_in_json() {
        for (plain, text) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64::encode(plain.as_bytes()), text);
            assert_eq!(base64::decode(text).expect("valid base64"), plain.as_bytes());
        }
        assert!(base64::decode("Zg=").is_err());
        assert!(base64::decode("Z===").is_err());
        assert!(base64::decode("Zm=v").is_err());
        assert!(base64::decode("Zm9!").is_err());
    }

    #[test]
    fn a_value_reads_from_json_as_the_fake_file_writes_it() {
        let text = r#"{"Dict": ["s", "v", [[{"Str": "k"}, {"Variant": {"Int32": 1}}]]]}"#;
        let value: Value = serde_json::from_str(text).expect("the value is read");
        let entry = (Value::Str(s("k")), Value::Variant(Box::new(Value::Int32(1))));
        assert_eq!(value, Value::Dict(s("s"), s("v"), vec![entry]));
        assert_eq!(serde_json::to_string(&value).expect("it is written"), text.replace(' ', ""));
        let bytes: Value = serde_json::from_str(r#"{"Bytes": "AP8H"}"#).expect("the bytes are read");
        assert_eq!(bytes, Value::Bytes(vec![0, 255, 7]));
    }

    #[test]
    fn an_answer_is_checked_as_a_whole_and_may_carry_a_descriptor() {
        assert!(answer_check(&[Value::Int32(1), Value::Fd(0)]).is_ok());
        assert!(answer_check(&[Value::Array(s("i"), vec![Value::Str(s("x"))])]).unwrap_err().contains("element 1"));
        assert!(answer_check(&[variants(65)]).unwrap_err().contains("64 levels"));
    }
}
