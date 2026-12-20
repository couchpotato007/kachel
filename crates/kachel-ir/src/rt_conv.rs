//! Conversions between the interpreter's `Value` and the runtime layout of `kachel-rt` (ADR 0036, "Layout details
//! (M3-04)"). Nothing calls them yet: the interpreter and the natives move to the layout in later tickets.
//!
//! A variant payload and a closure environment carry no static type in the program, so their parts are typed from
//! the values: `infer` gives the type of a value. An empty array or map has no element to infer from, so it gets the
//! unit type, which has no words and holds nothing. The types of the parts are stored in the object's descriptor, so
//! `from_rt` reads them back.

use std::rc::Rc;

use indexmap::IndexMap;
use kachel_rt::subst::{self, Subst};
use kachel_rt::{self as rt, Decls, Layout, Owned, Part, TypeInfo};
use kachel_sema::Ty;

use crate::interp::{Closure, ElementValue, Key, Region, Value};
use crate::signal::NodeId;
use kachel_rt::natives::re::Compiled;
use crate::{Builtin, EnumDef, Program};

/// A built-in used as a value is a closure whose function id is this base plus the built-in's index in `Builtin::ALL`:
/// function ids of the program are far below it.
const BUILTIN_BASE: u64 = 1 << 40;

/// A value that the layout of `kachel-rt` does not cover yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unsupported(pub String);

impl std::fmt::Display for Unsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "not yet supported in kachel-rt: {}", self.0)
    }
}

/// The words of a value of type `ty`, owned.
pub fn to_rt(value: &Value, ty: &Ty, program: &Program) -> Result<Owned, Unsupported> {
    if let Value::Rt(owned) = value {
        return Ok(owned.clone());
    }
    let mut out = Out::default();
    write(value, ty, program, &mut out)?;
    let (words, ptrs) = out.take();
    let info = rt::type_info_with(ty, &ProgramDecls(program));
    debug_assert_eq!(info.layout().ptrs(), ptrs.as_slice(), "the words of a value follow the layout of its type");
    Ok(Owned::new(words, info))
}

/// The value whose words are `owned`, of type `ty`.
pub fn from_rt(owned: &Owned, ty: &Ty, program: &Program) -> Result<Value, Unsupported> {
    let mut pos = 0;
    let value = read(ty, owned.words(), &mut pos, program)?;
    debug_assert_eq!(pos, owned.words().len(), "every word of a value is read");
    Ok(value)
}

/// The enums of the program, for the layout: an enum has payload when one of its variants does.
struct ProgramDecls<'a>(&'a Program);

impl Decls for ProgramDecls<'_> {
    fn has_payload(&self, enum_id: usize) -> bool {
        enum_def(self.0, enum_id).is_some_and(has_payload)
    }
}

fn enum_def(program: &Program, id: usize) -> Option<&EnumDef> {
    program.enums.iter().find(|e| e.id == id)
}

fn has_payload(def: &EnumDef) -> bool {
    def.variants.iter().any(|(_, payload)| !payload.is_empty())
}

/// Words being written, with the pointer mask of each. Dropping an `Out` releases its pointer words, so an error part
/// way leaves no object behind.
#[derive(Default)]
struct Out {
    words: Vec<u64>,
    ptrs: Vec<bool>,
}

impl Out {
    fn word(&mut self, word: u64) {
        self.words.push(word);
        self.ptrs.push(false);
    }

    fn ptr(&mut self, ptr: u64) {
        self.words.push(ptr);
        self.ptrs.push(true);
    }

    fn append(&mut self, words: &[u64], ptrs: &[bool]) {
        self.words.extend_from_slice(words);
        self.ptrs.extend_from_slice(ptrs);
    }

    fn take(&mut self) -> (Vec<u64>, Vec<bool>) {
        (std::mem::take(&mut self.words), std::mem::take(&mut self.ptrs))
    }
}

impl Drop for Out {
    fn drop(&mut self) {
        let (words, ptrs) = self.take();
        rt::release_pointers(&words, &ptrs);
    }
}

fn resolve(ty: &Ty) -> &Ty {
    match ty {
        Ty::Alias { ty, .. } => resolve(ty),
        _ => ty,
    }
}

fn unsupported<T>(what: impl Into<String>) -> Result<T, Unsupported> {
    Err(Unsupported(what.into()))
}

fn mismatch<T>(value: &Value, ty: &Ty) -> Result<T, Unsupported> {
    unsupported(format!("the value {value:?} at type {ty}"))
}

fn write(value: &Value, ty: &Ty, program: &Program, out: &mut Out) -> Result<(), Unsupported> {
    let ty = resolve(ty);
    match value {
        Value::Int(n) | Value::Duration(n) | Value::Time(n) => out.word(*n as u64),
        Value::Float(f) | Value::Length(f) => out.word(f.to_bits()),
        Value::Bool(b) => out.word(u64::from(*b)),
        Value::Color([r, g, b, a]) => out.word(u64::from(u32::from_le_bytes([*r, *g, *b, *a]))),
        Value::Unit => {}
        // An owned value inside a compound one: its words are copied, and each pointer word takes its own reference.
        Value::Rt(owned) => {
            for (word, is_ptr) in owned.words().iter().zip(owned.layout().ptrs()) {
                if *is_ptr {
                    // SAFETY: a pointer word of a live value is one reference that the value holds; the copy takes another.
                    unsafe { rt::retain(*word) };
                    out.ptr(*word);
                } else {
                    out.word(*word);
                }
            }
        }
        Value::Range(start, end) => {
            out.word(*start as u64);
            out.word(*end as u64);
        }
        Value::Str(s) => out.ptr(rt::str_new(s)),
        Value::Regex(re) => {
            out.ptr(rt::opaque_new(Box::new((**re).clone())));
        }
        Value::Tuple(items) => {
            let Ty::Tuple(tys) = ty else { return mismatch(value, ty) };
            if tys.len() != items.len() {
                return mismatch(value, ty);
            }
            let pairs: Vec<(&Value, &Ty)> = items.iter().zip(tys.iter()).collect();
            write_aggregate(&pairs, ty, program, out)?;
        }
        Value::Record(fields) => {
            let Ty::Record(tys, None) = ty else { return mismatch(value, ty) };
            if tys.len() != fields.len() || fields.iter().zip(tys).any(|((l, _), (tl, _))| &**l != tl.as_str()) {
                return mismatch(value, ty);
            }
            let pairs: Vec<(&Value, &Ty)> = fields.iter().zip(tys.iter()).map(|((_, v), (_, t))| (v, t)).collect();
            write_aggregate(&pairs, ty, program, out)?;
        }
        Value::Variant { enum_id, tag, payload } => {
            let def = &program.enums[*enum_id];
            if has_payload(def) {
                let tys = payload.iter().map(|v| infer(v, program)).collect::<Result<Vec<Ty>, _>>()?;
                let pairs: Vec<(&Value, &Ty)> = payload.iter().zip(tys.iter()).collect();
                let mut body = Out::default();
                let parts = write_parts(&pairs, program, &mut body)?;
                let (words, _) = body.take();
                out.ptr(rt::variant_new(parts, *tag as u64, &words));
            } else {
                out.word(*tag as u64);
            }
        }
        Value::Array(items) => {
            let Ty::Array(elem) = ty else { return mismatch(value, ty) };
            let mask = Layout::of(elem, &ProgramDecls(program)).ptrs().to_vec();
            let mut words = Vec::new();
            for item in items.iter() {
                words.extend(words_of(item, elem, program)?);
            }
            out.ptr(rt::array_new((**elem).clone(), mask, items.len(), words));
        }
        Value::Map(entries) => {
            let Ty::Map(key_ty, value_ty) = ty else { return mismatch(value, ty) };
            let key_mask = Layout::of(key_ty, &ProgramDecls(program)).ptrs().to_vec();
            let value_mask = Layout::of(value_ty, &ProgramDecls(program)).ptrs().to_vec();
            let mut words = Vec::with_capacity(entries.len());
            for (key, val) in entries.iter() {
                words.push((words_of(&key.0, key_ty, program)?, words_of(val, value_ty, program)?));
            }
            out.ptr(rt::map_new(((**key_ty).clone(), key_mask), ((**value_ty).clone(), value_mask), words));
        }
        Value::Closure(closure) => {
            let instance = subst::instance(closure.func, &closure.subst);
            write_closure(closure.func, instance, &closure.env, program, out)?
        }
        Value::Function(id) => write_closure(*id, subst::instance(*id, &Subst::new()), &[], program, out)?,
        Value::Builtin(b) => out.ptr(builtin_object(*b)),
        Value::Element(element) => out.ptr(rt::opaque_new(Box::new((**element).clone()))),
        Value::Signal(id) => out.word(id.to_word()),
        Value::Region(region) => out.ptr(rt::opaque_new(Box::new((**region).clone()))),
    }
    Ok(())
}

/// Writes a tuple or record: its items unboxed in order when they fit, else one boxed object holding them.
fn write_aggregate(items: &[(&Value, &Ty)], ty: &Ty, program: &Program, out: &mut Out) -> Result<(), Unsupported> {
    if Layout::is_boxed_aggregate(ty, &ProgramDecls(program)) {
        let mut body = Out::default();
        let parts = write_parts(items, program, &mut body)?;
        let (words, _) = body.take();
        out.ptr(rt::boxed_new(parts, &words));
    } else {
        write_parts(items, program, out)?;
    }
    Ok(())
}

/// Writes each part in order into `out` and returns the parts with their pointer masks.
fn write_parts(items: &[(&Value, &Ty)], program: &Program, out: &mut Out) -> Result<Vec<Part>, Unsupported> {
    let mut parts = Vec::with_capacity(items.len());
    for (value, ty) in items {
        let mut sub = Out::default();
        write(value, ty, program, &mut sub)?;
        let (words, ptrs) = sub.take();
        out.append(&words, &ptrs);
        parts.push(((**ty).clone(), ptrs));
    }
    Ok(parts)
}

/// The words of one value of type `ty`, owned by the caller.
fn words_of(value: &Value, ty: &Ty, program: &Program) -> Result<Vec<u64>, Unsupported> {
    let mut sub = Out::default();
    write(value, ty, program, &mut sub)?;
    let (words, _) = sub.take();
    Ok(words)
}

fn write_closure(func: usize, instance: u32, env: &[Value], program: &Program, out: &mut Out) -> Result<(), Unsupported> {
    let tys = env.iter().map(|v| infer(v, program)).collect::<Result<Vec<Ty>, _>>()?;
    let pairs: Vec<(&Value, &Ty)> = env.iter().zip(tys.iter()).collect();
    let mut body = Out::default();
    let parts = write_parts(&pairs, program, &mut body)?;
    let (words, _) = body.take();
    out.ptr(rt::closure_with_instance(func as u64, u64::from(instance), parts, &words));
    Ok(())
}

/// The closure object of a built-in used as a value: its function word is `BUILTIN_BASE` plus its index, and it has no
/// instance (`rt::NO_INSTANCE`): its types come from the call.
fn builtin_object(b: Builtin) -> u64 {
    let index = Builtin::ALL.iter().position(|x| *x == b).expect("every built-in is in Builtin::ALL");
    rt::closure_with_instance(BUILTIN_BASE + index as u64, rt::NO_INSTANCE, Vec::new(), &[])
}

/// A function value of the type `info` (ADR 0036, "Interpreter (M3-08)", G5): the closure object of `func` with the
/// instance `instance` (see `kachel_rt::subst::instance`) and the captured values `env`, each owning its words.
pub fn function_value(info: &'static TypeInfo, func: u64, instance: u64, env: Vec<Owned>) -> Owned {
    let mut parts: Vec<Part> = Vec::with_capacity(env.len());
    let mut words = Vec::new();
    for value in env {
        parts.push((value.info().ty().clone(), value.info().layout().ptrs().to_vec()));
        words.extend(value.into_words());
    }
    Owned::new(vec![rt::closure_with_instance(func, instance, parts, &words)], info)
}

/// The function value of a built-in, of the type `info` (see `builtin_object`).
pub fn builtin_value(info: &'static TypeInfo, b: Builtin) -> Owned {
    Owned::new(vec![builtin_object(b)], info)
}

/// What a function value names when it is called: a built-in, or a function with the substitution of its instance and
/// the values it captured.
pub enum Named {
    Builtin(Builtin),
    Closure { func: usize, subst: Subst, env: Vec<Owned> },
}

/// What the function value `owned` names (see `Named`). Its captures own their references.
pub fn named_of(owned: &Owned) -> Named {
    let p = owned.words()[0];
    // SAFETY: a function word is a live closure object that `owned` keeps alive.
    let (func, instance) = unsafe { (rt::closure_func(p), rt::closure_instance(p)) };
    if func >= BUILTIN_BASE {
        return Named::Builtin(Builtin::ALL[(func - BUILTIN_BASE) as usize]);
    }
    let Ok(instance) = u32::try_from(instance) else {
        panic!("internal error: a closure of a program function has no instance")
    };
    let (func, subst) = subst::instance_of(instance);
    Named::Closure { func, subst, env: owned.captures() }
}

/// The type variable that marks a part of a value's type which the value does not show: the element of an empty array,
/// for example. It is never a type of a signature.
pub const HOLE: u32 = u32::MAX;

/// Whether a type has a hole (see `HOLE`) in it.
pub fn has_hole(ty: &Ty) -> bool {
    match ty {
        Ty::Var(v) => *v == HOLE,
        Ty::Alias { ty, .. } => has_hole(ty),
        Ty::Array(item) => has_hole(item),
        Ty::Map(k, v) => has_hole(k) || has_hole(v),
        Ty::Tuple(items) => items.iter().any(has_hole),
        Ty::Record(fields, _) => fields.iter().any(|(_, t)| has_hole(t)),
        Ty::Fn(params, ret) => params.iter().any(has_hole) || has_hole(ret),
        Ty::Enum { args, .. } => args.iter().any(has_hole),
        _ => false,
    }
}

/// The type of a value, from the value alone, for the parts that have no static type (see the module comment). An
/// empty array's element is the unit type, which has no words and holds nothing.
pub fn infer(value: &Value, program: &Program) -> Result<Ty, Unsupported> {
    Ok(fill_holes(&infer_holes(value, program)?))
}

/// The type of a value with holes (`HOLE`) for the parts that the value does not show. Where the items of an array or
/// the entries of a map differ, the first item whose type has no hole is taken: an item shows more than an empty one.
pub fn infer_holes(value: &Value, program: &Program) -> Result<Ty, Unsupported> {
    Ok(match value {
        Value::Int(_) => Ty::Int,
        Value::Float(_) => Ty::Float,
        Value::Length(_) => Ty::Length,
        Value::Duration(_) => Ty::Duration,
        Value::Time(_) => Ty::Time,
        Value::Color(_) => Ty::Color,
        Value::Str(_) => Ty::Str,
        Value::Bool(_) => Ty::Bool,
        Value::Unit => Ty::Unit,
        Value::Range(..) => Ty::Range,
        Value::Regex(_) => Ty::Regex,
        // The parameters of a function value are not needed for its layout: one pointer word.
        Value::Function(_) | Value::Closure(_) => Ty::Fn(Vec::new(), Box::new(Ty::Unit)),
        Value::Tuple(items) => Ty::Tuple(items.iter().map(|v| infer_holes(v, program)).collect::<Result<_, _>>()?),
        Value::Record(fields) => Ty::Record(
            fields
                .iter()
                .map(|(label, v)| Ok((label.to_string(), infer_holes(v, program)?)))
                .collect::<Result<_, Unsupported>>()?,
            None,
        ),
        Value::Variant { enum_id, .. } => {
            let def = &program.enums[*enum_id];
            Ty::Enum { id: def.id, name: def.name.clone(), args: Vec::new() }
        }
        Value::Array(items) => {
            let item_tys = items.iter().map(|v| infer_holes(v, program)).collect::<Result<Vec<Ty>, _>>()?;
            Ty::Array(Box::new(best(item_tys)))
        }
        Value::Map(entries) => {
            let mut keys = Vec::with_capacity(entries.len());
            let mut vals = Vec::with_capacity(entries.len());
            for (key, val) in entries.iter() {
                keys.push(infer_holes(&key.0, program)?);
                vals.push(infer_holes(val, program)?);
            }
            Ty::Map(Box::new(best(keys)), Box::new(best(vals)))
        }
        Value::Builtin(_) => Ty::Fn(Vec::new(), Box::new(Ty::Unit)),
        Value::Element(_) | Value::Region(_) => Ty::Element,
        Value::Signal(_) => Ty::Signal,
        Value::Rt(owned) => owned.info().ty().clone(),
    })
}

/// The type of the items of an array or the entries of a map from the types of each one: the first without a hole, else
/// the first, else a hole (for an empty array).
fn best(tys: Vec<Ty>) -> Ty {
    let first = tys.first().cloned();
    tys.into_iter().find(|t| !has_hole(t)).or(first).unwrap_or(Ty::Var(HOLE))
}

/// The type with each hole made the unit type, which has no words (see `infer`).
pub fn fill_holes(ty: &Ty) -> Ty {
    match ty {
        Ty::Var(v) if *v == HOLE => Ty::Unit,
        Ty::Alias { name, args, ty } => Ty::Alias { name: name.clone(), args: args.iter().map(fill_holes).collect(), ty: Box::new(fill_holes(ty)) },
        Ty::Array(item) => Ty::Array(Box::new(fill_holes(item))),
        Ty::Map(k, v) => Ty::Map(Box::new(fill_holes(k)), Box::new(fill_holes(v))),
        Ty::Tuple(items) => Ty::Tuple(items.iter().map(fill_holes).collect()),
        Ty::Record(fields, tail) => Ty::Record(fields.iter().map(|(l, t)| (l.clone(), fill_holes(t))).collect(), *tail),
        Ty::Fn(params, ret) => Ty::Fn(params.iter().map(fill_holes).collect(), Box::new(fill_holes(ret))),
        Ty::Enum { id, name, args } => Ty::Enum { id: *id, name: name.clone(), args: args.iter().map(fill_holes).collect() },
        other => other.clone(),
    }
}

/// The interpreter's value of owned words, read with their own type (`Owned::info`).
pub fn value_from(owned: &Owned, program: &Program) -> Result<Value, Unsupported> {
    from_rt(owned, owned.info().ty(), program)
}

/// The owned words of a value, of the type the value has (see `infer`). The signal graph holds these, so a value that
/// enters it is converted here; a value whose type the layout does not cover panics as an internal error.
pub fn owned_of(value: &Value, program: &Program) -> Result<Owned, Unsupported> {
    let ty = infer(value, program)?;
    to_rt(value, &ty, program)
}

/// Installs the enums of `program` for the runtime of this thread: the layouts and `show` of `kachel-rt` need them.
pub fn install(program: &Program) {
    let enums: Vec<rt::EnumDecl> = program
        .enums
        .iter()
        .map(|e| rt::EnumDecl {
            id: e.id,
            variants: e.variants.iter().map(|(name, payload)| (name.clone(), payload.len())).collect(),
        })
        .collect();
    rt::install_enums(&enums);
    let types: Vec<rt::EnumTypes> = program
        .enums
        .iter()
        .map(|e| rt::EnumTypes {
            id: e.id,
            params: e.params.clone(),
            variants: e.variants.iter().map(|(_, payload)| payload.clone()).collect(),
        })
        .collect();
    rt::install_enum_types(&types);
    if let Some(option) = program.enums.iter().find(|d| d.prelude && d.name == "Option") {
        rt::install_option(option.id);
    }
}

/// The values whose words are `words`, of the types `tys` in order, read without taking ownership of the objects: the
/// words stay with the caller.
pub fn values_of_words(tys: &[&Ty], words: &[u64], program: &Program) -> Result<Vec<Value>, Unsupported> {
    let mut pos = 0;
    let mut values = Vec::with_capacity(tys.len());
    for ty in tys {
        values.push(read(ty, words, &mut pos, program)?);
    }
    Ok(values)
}

/// The next word of `words`, advancing `pos`.
fn next(words: &[u64], pos: &mut usize) -> u64 {
    let word = words[*pos];
    *pos += 1;
    word
}

/// Reads the values of `tys` in order from `words`, starting at `pos`.
fn read_seq(tys: &[Ty], words: &[u64], pos: &mut usize, program: &Program) -> Result<Vec<Value>, Unsupported> {
    let mut values = Vec::with_capacity(tys.len());
    for ty in tys {
        values.push(read(ty, words, pos, program)?);
    }
    Ok(values)
}

/// Reads one value of type `ty` from `words`, starting at `pos` and advancing it.
fn read(ty: &Ty, words: &[u64], pos: &mut usize, program: &Program) -> Result<Value, Unsupported> {
    let ty = resolve(ty);
    let decls = ProgramDecls(program);
    Ok(match ty {
        Ty::Int => Value::Int(next(words, pos) as i64),
        Ty::Duration => Value::Duration(next(words, pos) as i64),
        Ty::Time => Value::Time(next(words, pos) as i64),
        Ty::Float => Value::Float(f64::from_bits(next(words, pos))),
        Ty::Length => Value::Length(f64::from_bits(next(words, pos))),
        Ty::Bool => Value::Bool(next(words, pos) != 0),
        Ty::Color => Value::Color((next(words, pos) as u32).to_le_bytes()),
        Ty::Unit => Value::Unit,
        Ty::Range => {
            let start = next(words, pos) as i64;
            let end = next(words, pos) as i64;
            Value::Range(start, end)
        }
        Ty::Str => {
            let p = next(words, pos);
            // SAFETY: a pointer word of a value we read holds a live string object (`from_rt` reads owned words only).
            Value::Str(Rc::from(unsafe { rt::str_get(p) }))
        }
        Ty::Regex => {
            let p = next(words, pos);
            // SAFETY: as for `Str`: the opaque object is live while the owned value is.
            let any = unsafe { rt::opaque_get(p) };
            match any.downcast_ref::<Compiled>() {
                Some(re) => Value::Regex(Rc::new(re.clone())),
                None => return unsupported("an opaque object that is not a regular expression"),
            }
        }
        Ty::Fn(..) => {
            let p = next(words, pos);
            // SAFETY: as for `Str`: the closure object is live while the owned value is.
            let (func, instance, env_words, parts) = unsafe {
                (rt::closure_func(p), rt::closure_instance(p), rt::closure_env(p), rt::descriptor_of(p).parts())
            };
            if func >= BUILTIN_BASE {
                return Ok(Value::Builtin(Builtin::ALL[(func - BUILTIN_BASE) as usize]));
            }
            let Ok(instance) = u32::try_from(instance) else {
                return unsupported("a closure of a program function without an instance");
            };
            let (func, subst) = subst::instance_of(instance);
            let env = read_seq(parts, env_words, &mut 0, program)?;
            Value::Closure(Rc::new(Closure { func, env, subst }))
        }
        Ty::Array(elem) => {
            let p = next(words, pos);
            // SAFETY: as for `Str`: the array object and its element buffer are live while the owned value is.
            let (len, buf) = unsafe { (rt::array_len(p), rt::array_words(p)) };
            let mut items = Vec::with_capacity(len);
            let mut q = 0;
            for _ in 0..len {
                items.push(read(elem, buf, &mut q, program)?);
            }
            Value::Array(Rc::new(items))
        }
        Ty::Map(key_ty, value_ty) => {
            let p = next(words, pos);
            // SAFETY: as for `Str`: the map object and its entries are live while the owned value is.
            let entries = unsafe { rt::map_entries(p) };
            let mut map = IndexMap::new();
            for (key_words, value_words) in entries {
                let key = read(key_ty, key_words, &mut 0, program)?;
                let value = read(value_ty, value_words, &mut 0, program)?;
                map.insert(Key(key), value);
            }
            Value::Map(Rc::new(map))
        }
        Ty::Tuple(items) => {
            let values = if Layout::is_boxed_aggregate(ty, &decls) {
                let p = next(words, pos);
                // SAFETY: as for `Str`: the boxed object is live while the owned value is.
                let body = unsafe { rt::boxed_words(p) };
                read_seq(items, body, &mut 0, program)?
            } else {
                read_seq(items, words, pos, program)?
            };
            Value::Tuple(Rc::from(values))
        }
        Ty::Record(fields, None) => {
            let values = if Layout::is_boxed_aggregate(ty, &decls) {
                let p = next(words, pos);
                // SAFETY: as for `Str`: the boxed object is live while the owned value is.
                let body = unsafe { rt::boxed_words(p) };
                let tys: Vec<Ty> = fields.iter().map(|(_, t)| t.clone()).collect();
                read_seq(&tys, body, &mut 0, program)?
            } else {
                let tys: Vec<Ty> = fields.iter().map(|(_, t)| t.clone()).collect();
                read_seq(&tys, words, pos, program)?
            };
            let labelled = fields.iter().zip(values).map(|((label, _), v)| (Rc::from(label.as_str()), v)).collect();
            Value::Record(Rc::new(labelled))
        }
        Ty::Enum { id, .. } => {
            let Some(index) = program.enums.iter().position(|e| e.id == *id) else {
                return unsupported(format!("an enum that is not in the program ({ty})"));
            };
            if has_payload(&program.enums[index]) {
                let p = next(words, pos);
                // SAFETY: as for `Str`: the variant object is live while the owned value is.
                let (tag, payload_words, parts) =
                    unsafe { (rt::variant_tag(p), rt::variant_payload(p), rt::descriptor_of(p).parts()) };
                let payload = read_seq(parts, payload_words, &mut 0, program)?;
                Value::Variant { enum_id: index, tag: tag as usize, payload: Rc::from(payload) }
            } else {
                let tag = next(words, pos) as usize;
                Value::Variant { enum_id: index, tag, payload: Rc::from(Vec::new()) }
            }
        }
        Ty::Signal => Value::Signal(NodeId::from_word(next(words, pos))),
        Ty::Var(_) => return unsupported("a type variable"),
        Ty::Element => {
            let p = next(words, pos);
            // SAFETY: as for `Str`: the opaque object is live while the owned value is.
            let any = unsafe { rt::opaque_get(p) };
            if let Some(element) = any.downcast_ref::<ElementValue>() {
                Value::Element(Rc::new(element.clone()))
            } else if let Some(region) = any.downcast_ref::<Region>() {
                Value::Region(Rc::new(region.clone()))
            } else {
                return unsupported("an opaque object that is neither an element nor a region");
            }
        }
        Ty::Record(_, Some(_)) => return unsupported("a record with an open row"),
        Ty::Alias { .. } => unreachable!("resolve removes aliases"),
    })
}

/// What a word of type `Element` holds: an element description, or a control-flow region (ADR 0036, "Signals and UI").
pub enum ElementOrRegion<'a> {
    Element(&'a ElementValue),
    Region(&'a Region),
}

/// The element or region that `owned` holds (of type `Element`). Panics for any other type.
pub fn element_or_region(owned: &Owned) -> ElementOrRegion<'_> {
    assert!(matches!(owned.info().ty(), Ty::Element), "kachel-ir: a value of {} is not an element", owned.info().ty());
    // SAFETY: the object is live while `owned` holds its reference, and the borrow does not outlive `owned`.
    let any = unsafe { rt::opaque_get(owned.words()[0]) };
    if let Some(element) = any.downcast_ref::<ElementValue>() {
        ElementOrRegion::Element(element)
    } else if let Some(region) = any.downcast_ref::<Region>() {
        ElementOrRegion::Region(region)
    } else {
        panic!("kachel-ir: an opaque object of type Element is neither an element nor a region")
    }
}

/// The signal that the word of `owned` (of type `Signal`) names.
pub fn signal_of(owned: &Owned) -> NodeId {
    assert!(matches!(owned.info().ty(), Ty::Signal), "kachel-ir: a value of {} is not a signal", owned.info().ty());
    NodeId::from_word(owned.words()[0])
}

/// The unit value.
pub fn owned_unit() -> Owned {
    Owned::new(Vec::new(), rt::type_info(&Ty::Unit))
}

/// The int `n`.
pub fn owned_int(n: i64) -> Owned {
    Owned::new(vec![n as u64], rt::type_info(&Ty::Int))
}

/// The signal handle of `id`, a word of type `Signal`.
pub fn owned_signal(id: NodeId) -> Owned {
    Owned::new(vec![id.to_word()], rt::type_info(&Ty::Signal))
}

/// A record of the given fields, in any order: its labels are sorted, as the checker sorts a record type's fields.
pub fn owned_record(mut fields: Vec<(Rc<str>, Owned)>) -> Owned {
    fields.sort_by(|a, b| a.0.cmp(&b.0));
    let ty = Ty::Record(fields.iter().map(|(label, value)| (label.to_string(), value.info().ty().clone())).collect(), None);
    let info = rt::type_info(&ty);
    let parts: Vec<(String, Vec<u64>)> = fields.into_iter().map(|(label, value)| (label.to_string(), value.into_words())).collect();
    let words = rt::build::record(info, parts.iter().map(|(label, words)| (label.as_str(), words.clone())).collect());
    Owned::new(words, info)
}

/// The text of a string value.
pub fn text_of(owned: &Owned) -> Option<&str> {
    match owned.info().ty() {
        // SAFETY: a string word is a live string object that `owned` keeps alive, and the borrow lasts as long as `owned`.
        Ty::Str => Some(unsafe { rt::str_get(owned.words()[0]) }),
        _ => None,
    }
}

/// The function of a function value (a closure or a function of the program), if `owned` is one. A built-in has none.
pub fn function_of(owned: &Owned) -> Option<usize> {
    if !matches!(owned.info().ty(), Ty::Fn(..)) {
        return None;
    }
    // SAFETY: a function word is a live closure object that `owned` keeps alive.
    let func = unsafe { rt::closure_func(owned.words()[0]) };
    (func < BUILTIN_BASE).then_some(func as usize)
}

#[cfg(test)]
#[path = "rt_conv_tests.rs"]
mod tests;
