//! A walk over the nodes of the items and tests of a file: every statement, every expression, every pattern, every parameter and
//! every `var` name, parents before children. Top-level `let` patterns are not visited: the item names are
//! handled by the callers, since they are items and not local bindings.

use kachel_syntax::ast::{Arm, Block, ElementEntry, Expr, ExprKind, Item, Param, Pattern, Stmt, StrPart, TestItem};
use kachel_syntax::ast::{Ident, NodeId};

/// One node of a walk.
pub(crate) enum Node<'a> {
    Stmt(&'a Stmt),
    Expr(&'a Expr),
    Pattern(&'a Pattern),
    Param(&'a Param),
    /// The name of a `var` statement and the id of its binding.
    VarName(&'a Ident, NodeId),
}

pub(crate) type NodeVisitor<'v, 'a> = dyn FnMut(Node<'a>) + 'v;

/// Visits the nodes of one item (a function body, parameters, or the value of a top-level `let`).
pub(crate) fn visit_item<'a>(item: &'a Item, f: &mut NodeVisitor<'_, 'a>) {
    match item {
        Item::Fn(func) => {
            for p in &func.params {
                visit_param(p, f);
            }
            visit_block(&func.body, f);
            for prop in func.component.iter().flat_map(|c| &c.props) {
                if let Some(default) = &prop.default {
                    visit_expr(default, f);
                }
            }
        }
        Item::Let(l) => visit_expr(&l.value, f),
        Item::Enum(_) | Item::Alias(_) => {}
    }
}

/// Visits the body of a `test` block.
pub(crate) fn visit_test<'a>(test: &'a TestItem, f: &mut NodeVisitor<'_, 'a>) {
    visit_block(&test.body, f);
}

fn visit_param<'a>(p: &'a Param, f: &mut NodeVisitor<'_, 'a>) {
    f(Node::Param(p));
}

fn visit_block<'a>(b: &'a Block, f: &mut NodeVisitor<'_, 'a>) {
    for s in &b.stmts {
        visit_stmt(s, f);
    }
}

fn visit_stmt<'a>(s: &'a Stmt, f: &mut NodeVisitor<'_, 'a>) {
    f(Node::Stmt(s));
    match s {
        Stmt::Let { pattern, value, .. } => {
            visit_pattern(pattern, f);
            visit_expr(value, f);
        }
        Stmt::Var { name, id, value, .. } | Stmt::Reactive { name, id, value, .. } => {
            f(Node::VarName(name, *id));
            visit_expr(value, f);
        }
        Stmt::Assign { target, value, .. } => {
            visit_expr(target, f);
            visit_expr(value, f);
        }
        Stmt::Return { value, .. } => {
            if let Some(v) = value {
                visit_expr(v, f);
            }
        }
        Stmt::Break { .. } | Stmt::Continue { .. } => {}
        Stmt::Expr(e) => visit_expr(e, f),
    }
}

fn visit_pattern<'a>(p: &'a Pattern, f: &mut NodeVisitor<'_, 'a>) {
    f(Node::Pattern(p));
    match p {
        Pattern::Tuple { items, .. } => {
            for i in items {
                visit_pattern(i, f);
            }
        }
        Pattern::Record { fields, .. } => {
            for field in fields {
                visit_pattern(&field.pattern, f);
            }
        }
        Pattern::Variant { args, .. } => {
            for a in args {
                visit_pattern(a, f);
            }
        }
        Pattern::Error { .. } | Pattern::Wild { .. } | Pattern::Bind { .. } | Pattern::Lit { .. } => {}
    }
}

fn visit_arm<'a>(arm: &'a Arm, f: &mut NodeVisitor<'_, 'a>) {
    visit_pattern(&arm.pattern, f);
    if let Some(g) = &arm.guard {
        visit_expr(g, f);
    }
    visit_expr(&arm.body, f);
}

fn visit_expr<'a>(e: &'a Expr, f: &mut NodeVisitor<'_, 'a>) {
    f(Node::Expr(e));
    match &e.kind {
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Length(_)
        | ExprKind::Duration(_)
        | ExprKind::Color(_)
        | ExprKind::Bool(_)
        | ExprKind::Unit
        | ExprKind::Name(_) => {}
        ExprKind::Str(parts) => {
            for part in parts {
                if let StrPart::Expr(inner) = part {
                    visit_expr(inner, f);
                }
            }
        }
        ExprKind::Error(items) | ExprKind::Tuple(items) | ExprKind::Array(items) => {
            for i in items {
                visit_expr(i, f);
            }
        }
        ExprKind::Record(fields) => {
            for field in fields {
                visit_expr(&field.value, f);
            }
        }
        ExprKind::RecordUpdate { base, fields } => {
            visit_expr(base, f);
            for field in fields {
                visit_expr(&field.value, f);
            }
        }
        ExprKind::Index { base, index } => {
            visit_expr(base, f);
            visit_expr(index, f);
        }
        ExprKind::Member { base, .. } => visit_expr(base, f),
        ExprKind::Call { callee, args } => {
            visit_expr(callee, f);
            for a in args {
                visit_expr(a, f);
            }
        }
        ExprKind::Try { operand, .. } | ExprKind::Unary { operand, .. } => visit_expr(operand, f),
        ExprKind::Binary { lhs, rhs, .. } | ExprKind::Motion { value: lhs, motion: rhs } => {
            visit_expr(lhs, f);
            visit_expr(rhs, f);
        }
        ExprKind::If { cond, then, els, .. } => {
            visit_expr(cond, f);
            visit_block(then, f);
            if let Some(e) = els {
                visit_expr(e, f);
            }
        }
        ExprKind::While { cond, body } => {
            visit_expr(cond, f);
            visit_block(body, f);
        }
        ExprKind::For { pattern, iter, body } => {
            visit_pattern(pattern, f);
            visit_expr(iter, f);
            visit_block(body, f);
        }
        ExprKind::Block(b) => visit_block(b, f),
        ExprKind::Match { scrutinee, arms } => {
            visit_expr(scrutinee, f);
            for arm in arms {
                visit_arm(arm, f);
            }
        }
        ExprKind::Lambda { params, body, .. } => {
            for p in params {
                visit_param(p, f);
            }
            visit_block(body, f);
        }
        ExprKind::Element { entries, .. } => {
            for entry in entries {
                visit_entry(entry, f);
            }
        }
    }
}

/// An entry of an element and, for control flow, the entries and patterns it holds.
fn visit_entry<'a>(entry: &'a ElementEntry, f: &mut NodeVisitor<'_, 'a>) {
    match entry {
        ElementEntry::Prop(field) => visit_expr(&field.value, f),
        ElementEntry::Bare(expr) | ElementEntry::Child(expr) => visit_expr(expr, f),
        ElementEntry::If { branches, otherwise } => {
            for (cond, body) in branches {
                visit_expr(cond, f);
                for entry in body {
                    visit_entry(entry, f);
                }
            }
            for entry in otherwise.iter().flatten() {
                visit_entry(entry, f);
            }
        }
        ElementEntry::For { pattern, iter, key, body } => {
            visit_pattern(pattern, f);
            visit_expr(iter, f);
            visit_expr(key, f);
            for entry in body {
                visit_entry(entry, f);
            }
        }
        ElementEntry::Match { scrutinee, arms } => {
            visit_expr(scrutinee, f);
            for arm in arms {
                visit_pattern(&arm.pattern, f);
                if let Some(guard) = &arm.guard {
                    visit_expr(guard, f);
                }
                visit_entry(&arm.body, f);
            }
        }
    }
}
