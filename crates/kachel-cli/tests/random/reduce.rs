//! The reducer of ADR 0055, point 5: a greedy search for a smaller program that still fails. A candidate is one step
//! smaller than the current program: a function removed, a statement removed (in any block), or the value of a
//! statement replaced by a literal. The first candidate that still fails is taken, and the search starts again from
//! it, until no candidate fails. The caller's predicate decides what "still fails" means (the same diagnostic or exit).

use crate::gen::{render, Expr, Module, Stmt};

/// The smallest program, reached from `module` by candidate steps, for which `still_fails` holds.
pub fn reduce(module: &Module, still_fails: &mut dyn FnMut(&Module) -> bool) -> Module {
    let mut current = module.clone();
    let mut current_source = render(&current);
    loop {
        let mut progressed = false;
        for candidate in candidates(&current) {
            let source = render(&candidate);
            // A step that changes nothing (a literal for a literal) would repeat forever.
            if source == current_source {
                continue;
            }
            if still_fails(&candidate) {
                current = candidate;
                current_source = source;
                progressed = true;
                break;
            }
        }
        if !progressed {
            return current;
        }
    }
}

/// The literals a value is replaced by. The checker rejects the ones of the wrong type.
fn literals() -> [Expr; 4] {
    [Expr::Int(0), Expr::Bool(false), Expr::Str(Vec::new()), Expr::Float(0, 0)]
}

/// Every one-step reduction of `module`: enums and functions first, then statements, then values. A removal the
/// checker rejects (a name still used) is not kept by the caller's predicate.
fn candidates(module: &Module) -> Vec<Module> {
    let mut out = Vec::new();
    for i in 0..module.enums.len() {
        let mut candidate = module.clone();
        candidate.enums.remove(i);
        out.push(candidate);
    }
    for i in 0..module.fns.len() {
        let mut candidate = module.clone();
        candidate.fns.remove(i);
        out.push(candidate);
    }
    let total = count_statements(&mut module.clone());
    for index in 0..total {
        let mut candidate = module.clone();
        remove_statement(&mut candidate, index);
        out.push(candidate);
    }
    for index in 0..total {
        for literal in literals() {
            let mut candidate = module.clone();
            replace_value(&mut candidate, index, &literal);
            out.push(candidate);
        }
    }
    out
}

/// Visits the statement lists of the module: `main`, then each function body, each list before the lists nested in
/// its statements. Stops and returns true as soon as `visit` returns true.
fn each_block_of_module(module: &mut Module, visit: &mut dyn FnMut(&mut Vec<Stmt>) -> bool) -> bool {
    if each_block(&mut module.main, visit) {
        return true;
    }
    for f in &mut module.fns {
        if each_block(&mut f.body, visit) {
            return true;
        }
    }
    false
}

fn each_block(stmts: &mut Vec<Stmt>, visit: &mut dyn FnMut(&mut Vec<Stmt>) -> bool) -> bool {
    if visit(stmts) {
        return true;
    }
    for stmt in stmts.iter_mut() {
        let body = match stmt {
            Stmt::If(_, body) | Stmt::While(_, _, body) | Stmt::For(_, _, body) => body,
            _ => continue,
        };
        if each_block(body, visit) {
            return true;
        }
    }
    false
}

/// The number of statements of the module, in all blocks.
fn count_statements(module: &mut Module) -> usize {
    let mut total = 0;
    each_block_of_module(module, &mut |block: &mut Vec<Stmt>| {
        total += block.len();
        false
    });
    total
}

/// Removes the statement with the given index, counting the statements of the blocks in visiting order.
fn remove_statement(module: &mut Module, index: usize) {
    let mut left = index;
    each_block_of_module(module, &mut |block: &mut Vec<Stmt>| {
        if left < block.len() {
            block.remove(left);
            return true;
        }
        left -= block.len();
        false
    });
}

/// The value of a statement (its initializer, printed value, assigned value or `if` condition), if it has one.
fn value_mut(stmt: &mut Stmt) -> Option<&mut Expr> {
    match stmt {
        Stmt::Let(_, _, e) | Stmt::Var(_, _, e) | Stmt::Print(e) | Stmt::If(e, _) => Some(e),
        Stmt::AssignIndex(_, _, e) => Some(e),
        _ => None,
    }
}

/// Replaces the value of the statement with the given index (counted as in `remove_statement`) by `literal`.
fn replace_value(module: &mut Module, index: usize, literal: &Expr) {
    let mut left = index;
    each_block_of_module(module, &mut |block: &mut Vec<Stmt>| {
        for stmt in block.iter_mut() {
            if left == 0 {
                if let Some(value) = value_mut(stmt) {
                    *value = literal.clone();
                }
                return true;
            }
            left -= 1;
        }
        false
    });
}
