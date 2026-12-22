//! The sites of `spring` and `tween` (SPEC 13, ADR 0068). A call animates only where the UI can animate it: the whole
//! value of a `Length` prop of a built-in element, or a direct argument of a `kachel/style` utility in the `style` list of
//! a built-in element. Anywhere else the call is E0327, and so is a value that is not a `Length`, a `float` or a `Color`.

use crate::check::unalias;
use crate::elements::{element_props, PropTy};
use crate::nodes::{visit_item, visit_test, Node};
use crate::types::Ty;
use crate::{ElementRef, Res};
use kachel_syntax::ast::{ElementEntry, Expr, ExprKind, File, NodeId};
use std::collections::HashSet;
use std::ops::Range;

/// The global ids of the functions the site rule is about: `spring` and `tween` of `kachel/motion`, and every item of
/// `kachel/style` (the utilities whose arguments animate).
pub(crate) struct Globals {
    pub spring: usize,
    pub tween: usize,
    pub style: HashSet<usize>,
    /// The item `shadow_color` of `kachel/style`: no driver names the shadow (ADR 0070), so a call in its argument is refused.
    pub shadow_color: Option<usize>,
}

/// One E0327 diagnostic in the file it was found in: the span of the call, its message, its label and its notes.
pub(crate) struct Finding {
    pub file: usize,
    pub span: Range<usize>,
    pub message: String,
    pub label: String,
    pub notes: Vec<String>,
}

/// A call of `spring` or `tween` found in a file, with its target (the first argument).
struct MotionCall {
    id: NodeId,
    span: Range<usize>,
    target: NodeId,
}

/// Checks the motion calls of every file of a package. `types` holds the zonked type of every node, by node id.
pub(crate) fn check(files: &[File], res: &[Option<Res>], types: &[Option<Ty>], globals: &Globals) -> Vec<Finding> {
    let mut findings = Vec::new();
    for (file, ast) in files.iter().enumerate() {
        let mut calls: Vec<MotionCall> = Vec::new();
        let mut allowed: HashSet<NodeId> = HashSet::new();
        let mut shadow: HashSet<NodeId> = HashSet::new();
        {
            let mut visit = |node: Node<'_>| {
                let Node::Expr(e) = node else { return };
                match &e.kind {
                    ExprKind::Call { callee, args } => {
                        if is_motion(res, callee, globals) {
                            if let Some(target) = args.first() {
                                calls.push(MotionCall { id: e.id, span: e.span.clone(), target: target.id });
                            }
                        }
                        if is_shadow_color(res, callee, globals) {
                            shadow
                                .extend(args.iter().filter(|arg| is_motion_call(res, arg, globals)).map(|arg| arg.id));
                        }
                    }
                    ExprKind::Element { entries, .. } => {
                        if let Some(Res::Element(element)) = res[e.id.0 as usize] {
                            allow_entries(entries, element, res, globals, &mut allowed);
                        }
                    }
                    _ => {}
                }
            };
            for item in &ast.items {
                visit_item(item, &mut visit);
            }
            for test in &ast.tests {
                visit_test(test, &mut visit);
            }
        }
        for call in calls {
            if shadow.contains(&call.id) {
                findings.push(Finding {
                    file,
                    span: call.span.clone(),
                    message: "`spring` and `tween` cannot animate a shadow".into(),
                    label: "the shadow color is not animated by a call".into(),
                    notes: vec![
                        "write `s.transition_shadow` and a duration in the list: a change of the shadow then fades"
                            .into(),
                    ],
                });
                continue;
            }
            if !allowed.contains(&call.id) {
                findings.push(Finding {
                    file,
                    span: call.span.clone(),
                    message: "`spring` and `tween` animate an element prop or a style utility argument only".into(),
                    label: "not an allowed site".into(),
                    notes: vec![
                        "allowed: the whole value of a `Length` prop (`width`, `height`) of a built-in element \
                         (Text, Row, Column, Box, Button, Popup, Panel)"
                            .into(),
                        "allowed: a direct argument of a `kachel/style` utility in the `style` list of a built-in element"
                            .into(),
                    ],
                });
                continue;
            }
            let target = types.get(call.target.0 as usize).and_then(|t| t.as_ref());
            if let Some(t) = target {
                if !matches!(t, Ty::Length | Ty::Float | Ty::Color | Ty::Var(_)) {
                    findings.push(Finding {
                        file,
                        span: call.span.clone(),
                        message: format!(
                            "`spring` and `tween` animate a Length, a float or a Color, not {}",
                            unalias(t)
                        ),
                        label: format!("this value is {}", unalias(t)),
                        notes: Vec::new(),
                    });
                }
            }
        }
    }
    findings
}

/// Whether `callee` is `spring` or `tween` of `kachel/motion`: a member access that resolves to the global id.
fn is_motion(res: &[Option<Res>], callee: &Expr, globals: &Globals) -> bool {
    matches!(callee.kind, ExprKind::Member { .. })
        && matches!(res[callee.id.0 as usize], Some(Res::Item(id)) if id == globals.spring || id == globals.tween)
}

/// Whether `callee` is `shadow_color` of `kachel/style`.
fn is_shadow_color(res: &[Option<Res>], callee: &Expr, globals: &Globals) -> bool {
    matches!(callee.kind, ExprKind::Member { .. })
        && matches!(res[callee.id.0 as usize], Some(Res::Item(id)) if Some(id) == globals.shadow_color)
}

/// Whether `callee` is an item of `kachel/style`.
fn is_style(res: &[Option<Res>], callee: &Expr, globals: &Globals) -> bool {
    matches!(callee.kind, ExprKind::Member { .. })
        && matches!(res[callee.id.0 as usize], Some(Res::Item(id)) if globals.style.contains(&id))
}

/// Marks the allowed motion calls among the entries of a built-in element: the whole value of a `Length` prop, and the
/// direct arguments of the utilities of a `style` list. A component has no built-in props, so it marks nothing.
fn allow_entries(
    entries: &[ElementEntry],
    element: ElementRef,
    res: &[Option<Res>],
    globals: &Globals,
    allowed: &mut HashSet<NodeId>,
) {
    let props = element_props(element);
    for entry in entries {
        match entry {
            ElementEntry::Prop(field) => {
                let Some(spec) = props.iter().find(|p| p.name == field.name.name) else { continue };
                if spec.ty == PropTy::Length && is_motion_call(res, &field.value, globals) {
                    allowed.insert(field.value.id);
                }
                if spec.ty == PropTy::Styles {
                    if let ExprKind::Array(items) = &field.value.kind {
                        for item in items {
                            if let ExprKind::Call { callee, args } = &item.kind {
                                if is_style(res, callee, globals) {
                                    for arg in args {
                                        if is_motion_call(res, arg, globals) {
                                            allowed.insert(arg.id);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            ElementEntry::Bare(_) | ElementEntry::Child(_) => {}
            ElementEntry::If { branches, otherwise } => {
                for (_, body) in branches {
                    allow_entries(body, element, res, globals, allowed);
                }
                if let Some(body) = otherwise {
                    allow_entries(body, element, res, globals, allowed);
                }
            }
            ElementEntry::For { body, .. } => allow_entries(body, element, res, globals, allowed),
            ElementEntry::Match { arms, .. } => {
                for arm in arms {
                    allow_entries(std::slice::from_ref(&arm.body), element, res, globals, allowed);
                }
            }
        }
    }
}

/// Whether `e` is a call of `spring` or `tween`.
fn is_motion_call(res: &[Option<Res>], e: &Expr, globals: &Globals) -> bool {
    matches!(&e.kind, ExprKind::Call { callee, .. } if is_motion(res, callee, globals))
}
