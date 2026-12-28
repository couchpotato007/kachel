//! Helpers of the runtime words (ADR 0036, "Interpreter (M3-08)" and M3-09): the enums installed for the runtime, the
//! function, built-in and signal words, the text of a string, the element or region of an element word, and the
//! records and ints the interpreter builds. A word holds no type: each helper takes the type from the `Owned` it reads.

use std::sync::Arc;

use kachel_rt::subst::{self, Subst};
use kachel_rt::{self as rt, Owned, Part, TypeInfo};
use kachel_sema::Ty;

use crate::interp::{ElementValue, Region};
use crate::signal::NodeId;
use crate::{Builtin, EnumDef, Program};

/// A built-in used as a value is a closure whose function id is this base plus the built-in's index in `Builtin::ALL`:
/// function ids of the program are far below it.
const BUILTIN_BASE: u64 = 1 << 40;

/// The built-in of a function word that is `BUILTIN_BASE` plus its index, if the word is one.
pub fn builtin_of_word(func: u64) -> Option<Builtin> {
    (func >= BUILTIN_BASE).then(|| Builtin::ALL.get((func - BUILTIN_BASE) as usize).copied()).flatten()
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
    let object = builtin_object(b);
    // A change matches the built-in with its compiled counterpart by its type, so the type is noted (#277).
    kachel_rt::closures::note_type(object, info);
    Owned::new(vec![object], info)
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

/// Installs the enums of `program` for the runtime of this thread: the layouts and `show` of `kachel-rt` need them.
pub fn install(program: &Program) {
    install_enum_defs(&program.enums);
}

/// Installs the enum declarations `enums` for the runtime of this thread (see `install`). The JIT installs the enums of
/// its mono program this way, on the thread that compiles and on the one that runs the code.
pub fn install_enum_defs(enums: &[EnumDef]) {
    let decls: Vec<rt::EnumDecl> = enums
        .iter()
        .map(|e| rt::EnumDecl {
            id: e.id,
            variants: e.variants.iter().map(|(name, payload)| (name.clone(), payload.len())).collect(),
        })
        .collect();
    rt::install_enums(&decls);
    let types: Vec<rt::EnumTypes> = enums
        .iter()
        .map(|e| rt::EnumTypes {
            id: e.id,
            name: e.name.clone(),
            params: e.params.clone(),
            variants: e.variants.iter().map(|(_, payload)| payload.clone()).collect(),
        })
        .collect();
    rt::install_enum_types(&types);
    if let Some(option) = enums.iter().find(|d| d.prelude && d.name == "Option") {
        rt::install_option(option.id);
    }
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

/// The string `s`.
pub fn owned_str(s: &str) -> Owned {
    Owned::new(vec![rt::str_new(s)], rt::type_info(&Ty::Str))
}

/// The bool `b`.
pub fn owned_bool(b: bool) -> Owned {
    Owned::new(vec![b as u64], rt::type_info(&Ty::Bool))
}

/// The signal handle of `id`, a word of type `Signal`.
pub fn owned_signal(id: NodeId) -> Owned {
    Owned::new(vec![id.to_word()], rt::type_info(&Ty::Signal))
}

/// A record of the given fields, in any order: its labels are sorted, as the checker sorts a record type's fields.
pub fn owned_record(mut fields: Vec<(Arc<str>, Owned)>) -> Owned {
    fields.sort_by(|a, b| a.0.cmp(&b.0));
    let ty =
        Ty::Record(fields.iter().map(|(label, value)| (label.to_string(), value.info().ty().clone())).collect(), None);
    let info = rt::type_info(&ty);
    let parts: Vec<(String, Vec<u64>)> =
        fields.into_iter().map(|(label, value)| (label.to_string(), value.into_words())).collect();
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

/// The bytes of a `Bytes` value, if `owned` is one: the payload of the object the value holds.
pub fn bytes_of(owned: &Owned) -> Option<&[u8]> {
    match owned.info().ty() {
        // SAFETY: a `Bytes` word is a live bytes object that `owned` keeps alive, and the borrow lasts as long as `owned`.
        Ty::Bytes => Some(unsafe { rt::bytes_get(owned.words()[0]) }),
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

/// The argument of the handler `on_drag` (ADR 0096): the variant `phase` of the prelude enum `Drag`, the way since the press and
/// the position in the element at the press, in logical pixels.
pub fn drag_argument(handler: &Owned, phase: &str, way: (f32, f32), at: (f32, f32)) -> Owned {
    let Ty::Fn(params, _) = handler.info().ty() else { unreachable!("sema checks that `on_drag` is a function") };
    let Ty::Record(fields, _) = &params[0] else { unreachable!("sema checks that `on_drag` takes a record") };
    let (_, ty) = fields.iter().find(|(label, _)| label == "phase").expect("the record of a drag has a phase");
    let info = rt::type_info(ty);
    let phase = Owned::new(rt::build::variant(info, rt::build::tag_of(info, phase), Vec::new(), &[]), info);
    let length = |px: f32| Owned::new(vec![f64::from(px).to_bits()], rt::type_info(&Ty::Length));
    owned_record(vec![
        (Arc::from("dx"), length(way.0)),
        (Arc::from("dy"), length(way.1)),
        (Arc::from("phase"), phase),
        (Arc::from("x"), length(at.0)),
        (Arc::from("y"), length(at.1)),
    ])
}

/// The argument of the handler `on_wheel` (ADR 0109): the way of the wheel in logical pixels, `dx` and `dy`.
pub fn wheel_argument(way: (f32, f32)) -> Owned {
    let length = |px: f32| Owned::new(vec![f64::from(px).to_bits()], rt::type_info(&Ty::Length));
    owned_record(vec![(Arc::from("dx"), length(way.0)), (Arc::from("dy"), length(way.1))])
}

/// The argument of the handler `on_load` (ADR 0091): the outcome as the `Result[(), string]` that it takes.
pub fn load_argument(handler: &Owned, outcome: Result<(), String>) -> Owned {
    let Ty::Fn(params, _) = handler.info().ty() else { unreachable!("sema checks that `on_load` is a function") };
    let info = rt::type_info(&params[0]);
    let words = match outcome {
        Ok(()) => rt::build::variant(info, rt::build::tag_of(info, "Ok"), vec![(Ty::Unit, Vec::new())], &[]),
        Err(why) => {
            let words = [rt::str_new(&why)];
            rt::build::variant(info, rt::build::tag_of(info, "Err"), vec![(Ty::Str, vec![true])], &words)
        }
    };
    Owned::new(words, info)
}
