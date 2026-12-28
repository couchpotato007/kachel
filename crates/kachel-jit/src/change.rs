//! The change of a running shell to compiled code (ADR 0110, #277): `plan_change` matches the values of the interpreter with
//! the compiled program, and `JitEvaluator::from_parts` takes the session over. The matching is checked first, on borrowed
//! data; the take-over cannot fail.
//!
//! Instance numbers: the interpreter names a component instance by its interned id (`kachel_rt::subst`), below
//! `MONO_COMPONENT_BASE`. The compiled code names its instances by mono index plus that base (`mono.rs`), because its
//! element trees are built by the runtime with the kinds of `ExprKind::Element`. After a change, `JitEvaluator::call_instance`
//! translates the interpreter's ids with `ChangePlan::instances` to mono indices, and reads the base-offset ids directly.

use crate::{Compiled, EntryKey, JitEvaluator};
use kachel_ir::{builtin_of_word, closed_type_args, ChangeError, FnId, Owned, Parts, Program, Session};
use kachel_rt::subst;
use std::collections::HashMap;

/// A value of the interpreter that has no counterpart in the compiled program: the first one found. `function` and
/// `file`/`line` are those of the function it belongs to (empty and 0 for a built-in).
#[derive(Debug, Clone, PartialEq)]
pub struct Unmatched {
    pub what: String,
    pub function: String,
    pub file: String,
    pub line: usize,
}

/// The change of `session` to `compiled` (ADR 0110, #277): the check is `plan_change` on the session's values, the build is
/// `JitEvaluator::from_parts`, which cannot fail. The compiled program waits in a slot that both closures reach, so that the
/// build can move it after the check has borrowed it.
pub fn change_session(session: &mut Session<'_>, compiled: Compiled) -> Result<(), ChangeError<Unmatched>> {
    let slot = std::cell::RefCell::new(Some(compiled));
    session.change(
        |program, globals| match slot.borrow().as_ref() {
            Some(compiled) => plan_change(compiled, program, globals),
            None => Err(Unmatched {
                what: "the compiled program is gone".to_string(),
                function: String::new(),
                file: String::new(),
                line: 0,
            }),
        },
        |parts: Parts<'_>, plan| {
            // The slot is taken once, here: `change` calls the build only after the check accepted.
            let compiled = slot.borrow_mut().take().expect("the build takes the compiled program once");
            Box::new(JitEvaluator::from_parts(compiled, parts, plan))
        },
    )
}

/// What `plan_change` found: the closure objects to rewrite, and the translation of the interpreter's component instances.
pub struct ChangePlan {
    rewrites: Vec<Rewrite>,
    instances: HashMap<usize, usize>,
}

/// The words one live closure object takes from the compiled table.
struct Rewrite {
    closure: u64,
    code: u64,
    func: u64,
    instance: u64,
}

/// Matches the values of an interpreter session with `compiled`: its live closures, its globals (word counts against the
/// layout) and its component instances. Changes nothing.
pub fn plan_change(compiled: &Compiled, program: &Program, globals: &[Option<Owned>]) -> Result<ChangePlan, Unmatched> {
    let rewrites = match_closures(compiled, program)?;
    check_globals(compiled, program, globals)?;
    let instances = match_components(compiled, program)?;
    Ok(ChangePlan { rewrites, instances })
}

fn unmatched(program: &Program, function: Option<FnId>, what: String) -> Unmatched {
    match function.and_then(|f| program.functions.get(f)) {
        Some(f) => Unmatched { what, function: f.name.clone(), file: f.file.clone(), line: f.body.span.start.line },
        None => Unmatched { what, function: String::new(), file: String::new(), line: 0 },
    }
}

fn match_closures(compiled: &Compiled, program: &Program) -> Result<Vec<Rewrite>, Unmatched> {
    let mut rewrites = Vec::new();
    for (p, registered) in kachel_rt::closures::live() {
        // SAFETY: the registry lists the live closure objects of this thread.
        let (func, inst) = unsafe { (kachel_rt::closure_func(p), kachel_rt::closure_instance(p)) };
        if let Some(builtin) = builtin_of_word(func) {
            let text = registered.map(|info| format!("{builtin:?} {}", info.ty())).unwrap_or_default();
            let entry = compiled
                .closure_table()
                .iter()
                .find(|e| matches!(&e.key, EntryKey::Builtin(t) if !text.is_empty() && *t == text));
            let Some(entry) = entry else {
                return Err(Unmatched {
                    what: format!("the built-in `{builtin:?}` used as `{text}`"),
                    function: format!("{builtin:?}"),
                    file: String::new(),
                    line: 0,
                });
            };
            rewrites.push(rewrite_of(p, entry));
            continue;
        }
        let Ok(inst) = u32::try_from(inst) else {
            return Err(unmatched(program, None, format!("a closure of function word {func} without an instance")));
        };
        let (function, s) = subst::instance_of(inst);
        let type_args = closed_type_args(program, function, &s);
        let entry = [true, false].into_iter().find_map(|lambda| {
            compiled.closure_table().iter().find(|e| {
                matches!(&e.key, EntryKey::Instance { function: f, type_args: t, lambda: l }
                    if *f == function && *t == type_args && *l == lambda)
            })
        });
        let Some(entry) = entry else {
            return Err(unmatched(program, Some(function), "a closure with no compiled entry".to_string()));
        };
        // SAFETY: the registry lists the live closure objects of this thread.
        let desc = unsafe { kachel_rt::descriptor_of(p) };
        let same = desc.parts().len() == entry.env.len()
            && desc.parts().iter().zip(&entry.env).all(|(t, (et, _))| t == et)
            && desc.masks().iter().zip(&entry.env).all(|(m, (_, em))| m == em);
        if !same {
            return Err(unmatched(
                program,
                Some(function),
                "a closure whose environment differs from the compiled one".to_string(),
            ));
        }
        rewrites.push(rewrite_of(p, entry));
    }
    Ok(rewrites)
}

fn rewrite_of(closure: u64, entry: &crate::ClosureEntry) -> Rewrite {
    Rewrite { closure, code: entry.code as u64, func: entry.function_word, instance: entry.adapter as u64 }
}

/// A global without words has no word in the layout: it is released when the change takes the value over.
fn global_words(compiled: &Compiled, global: usize) -> (usize, usize) {
    let base = compiled.global_base.get(global).copied().unwrap_or(compiled.global_words);
    let next = compiled.global_base.get(global + 1).copied().unwrap_or(compiled.global_words);
    (base, next)
}

fn check_globals(compiled: &Compiled, program: &Program, globals: &[Option<Owned>]) -> Result<(), Unmatched> {
    for (g, value) in globals.iter().enumerate() {
        let Some(owned) = value else { continue };
        let (base, next) = global_words(compiled, g);
        if next == base {
            continue;
        }
        if owned.words().len() != next - base {
            let init = program.inits.iter().find(|(global, _)| *global == g).map(|(_, f)| *f);
            return Err(unmatched(
                program,
                init,
                format!("global {g} holds {} words, the compiled layout has {}", owned.words().len(), next - base),
            ));
        }
    }
    Ok(())
}

fn match_components(compiled: &Compiled, program: &Program) -> Result<HashMap<usize, usize>, Unmatched> {
    let mut map = HashMap::new();
    // Only the instances that an element names can reach `call_instance`: a component called directly is interned too.
    for id in subst::element_instances() {
        let (function, s) = subst::instance_of(id);
        if !program.components.iter().any(|c| c.function == function) {
            continue;
        }
        let type_args = closed_type_args(program, function, &s);
        match compiled.component_keys.iter().find(|(f, t, _)| *f == function && *t == type_args) {
            Some((_, _, mono)) => {
                map.insert(id as usize, *mono);
            }
            None => {
                return Err(unmatched(
                    program,
                    Some(function),
                    "a component instance with no compiled instance".to_string(),
                ));
            }
        }
    }
    Ok(map)
}

impl<'a> JitEvaluator<'a> {
    /// The evaluator that takes over the session of `parts` (ADR 0110, #277): the state, the output and the globals go on,
    /// the closure objects of `plan` are rewritten to the compiled code, and the component instances are translated. It
    /// cannot fail: `plan_change` checked the values, on the same thread, with nothing changed since.
    pub fn from_parts(compiled: Compiled, parts: Parts<'a>, plan: ChangePlan) -> JitEvaluator<'a> {
        let Parts { program, out, state, globals } = parts;
        let mut ev = JitEvaluator::new(compiled, program, out, state);
        // The closures are rewritten first. A global without words is released below, and a closure that only such a
        // global holds must still be rewritten while it is alive: released before, its memory would be written to.
        for r in &plan.rewrites {
            // SAFETY: `plan_change` matched this closure object with the entry of these words, so its environment has the
            // layout the new words expect.
            unsafe { kachel_rt::closure_rewrite(r.closure, r.code, r.func, r.instance) };
        }
        // The released values are kept until the words are moved: dropping them is the last step, after the closures.
        let mut released = Vec::new();
        for (g, value) in globals.into_iter().enumerate() {
            let Some(owned) = value else { continue };
            let (base, next) = global_words(&ev.compiled, g);
            if next == base {
                released.push(owned);
                continue;
            }
            // The words now belong to the globals, which release them when the session ends: no count is released here,
            // and the words' vector is given up, not leaked.
            let words = owned.into_words();
            for (i, w) in words.iter().enumerate().take(next - base) {
                if let Some(slot) = ev.globals.get_mut(base + i) {
                    *slot = *w as i64;
                }
            }
        }
        drop(released);
        ev.instances = Some(plan.instances);
        kachel_rt::closures::track(false);
        ev
    }
}
