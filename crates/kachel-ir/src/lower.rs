//! Lowering from the checked AST and model to the IR. Every top-level item gets one function: a
//! function item, or the initializer of a top-level `let`.

use crate::{Expr, ExprKind, FnId, Function, Program, Stmt};
use kachel_diag::{span_of, Span};
use kachel_sema::{CheckedFile, Res, Ty};
use kachel_syntax::ast::{AssignOp, Block, Expr as AExpr, ExprKind as AKind, FnItem, Item, LetItem, NodeId, Pattern, Stmt as AStmt, StrPart, UnOp};
use std::collections::HashMap;
use std::ops::Range;

/// Lowers all checked files into one program.
pub fn lower(files: &[CheckedFile]) -> Program {
    let mut program = Program {
        functions: Vec::new(),
        global_count: 0,
        inits: Vec::new(),
        main: None,
    };
    for file in files {
        lower_file(file, &mut program);
    }
    program
}

fn lower_file(file: &CheckedFile, program: &mut Program) {
    let base = program.functions.len();
    let items = &file.file.items;
    for _ in items {
        program.functions.push(Function {
            name: String::new(),
            file: file.path.clone(),
            params: 0,
            slots: 0,
            body: Expr {
                ty: Ty::Unit,
                span: Span {
                    start: kachel_diag::Pos { line: 1, col: 1 },
                    end: kachel_diag::Pos { line: 1, col: 1 },
                },
                kind: ExprKind::Unit,
            },
        });
    }

    let mut global_of: Vec<Option<usize>> = vec![None; items.len()];
    for (i, item) in items.iter().enumerate() {
        if let Item::Let(_) = item {
            global_of[i] = Some(program.global_count);
            program.global_count += 1;
        }
        if let Item::Fn(f) = item {
            if f.public && f.name.name == "main" && f.params.is_empty() && program.main.is_none() {
                program.main = Some(base + i);
            }
        }
    }

    // Initialisers run in the order sema computed, so that every global is set before it is read.
    for &i in &file.model.init_order {
        let global = global_of[i].expect("the init order holds lets only");
        program.inits.push((global, base + i));
    }

    for (i, item) in items.iter().enumerate() {
        let lowerer = Lowerer {
            file,
            base,
            global_of: &global_of,
            slots: HashMap::new(),
            next_slot: 0,
        };
        let function = match item {
            Item::Fn(f) => lowerer.function_item(f),
            Item::Let(l) => lowerer.initializer(l),
        };
        program.functions[base + i] = function;
    }
}

struct Lowerer<'a> {
    file: &'a CheckedFile,
    /// The function id of item 0; item `i` is function `base + i`.
    base: FnId,
    global_of: &'a [Option<usize>],
    /// Slot of each local binding, by the binding's node id.
    slots: HashMap<NodeId, usize>,
    next_slot: usize,
}

impl<'a> Lowerer<'a> {
    fn function_item(mut self, f: &FnItem) -> Function {
        for p in &f.params {
            self.bind(p.id);
        }
        let body = self.block(&f.body);
        Function {
            name: f.name.name.clone(),
            file: self.file.path.clone(),
            params: f.params.len(),
            slots: self.next_slot,
            body,
        }
    }

    fn initializer(mut self, l: &LetItem) -> Function {
        let body = self.expr(&l.value);
        let name = match &l.pattern {
            Pattern::Bind { name, .. } => name.name.clone(),
            Pattern::Wild { .. } => "_".to_string(),
        };
        Function {
            name,
            file: self.file.path.clone(),
            params: 0,
            slots: self.next_slot,
            body,
        }
    }

    fn bind(&mut self, id: NodeId) -> usize {
        let slot = self.next_slot;
        self.slots.insert(id, slot);
        self.next_slot += 1;
        slot
    }

    fn span(&self, range: &Range<usize>) -> Span {
        span_of(&self.file.text, range.clone())
    }

    fn ty(&self, id: NodeId) -> Ty {
        self.file.model.types[id.0 as usize].clone()
    }

    fn block(&mut self, b: &Block) -> Expr {
        let ty = self.ty(b.id);
        let span = self.span(&b.span);
        let mut stmts = Vec::new();
        let mut tail = None;
        let n = b.stmts.len();
        for (i, s) in b.stmts.iter().enumerate() {
            match s {
                AStmt::Let { pattern, value, .. } => {
                    let v = self.expr(value);
                    match pattern {
                        Pattern::Bind { id, .. } => {
                            let slot = self.bind(*id);
                            stmts.push(Stmt::Let { slot, value: v });
                        }
                        Pattern::Wild { .. } => stmts.push(Stmt::Expr(v)),
                    }
                }
                AStmt::Var { id, value, .. } => {
                    let v = self.expr(value);
                    let slot = self.bind(*id);
                    stmts.push(Stmt::Let { slot, value: v });
                }
                AStmt::Assign {
                    name,
                    id,
                    op,
                    value,
                    ..
                } => {
                    let Some(Res::Local(binding)) = self.file.model.res[id.0 as usize].clone() else {
                        unreachable!("sema resolves an assignment target to a local")
                    };
                    let slot = self.slots[&binding];
                    let rhs = self.expr(value);
                    let value = match op {
                        AssignOp::Set => rhs,
                        AssignOp::Compound(bin) => {
                            let target = Expr {
                                ty: self.ty(*id),
                                span: self.span(&name.span),
                                kind: ExprKind::Local(slot),
                            };
                            Expr {
                                ty: target.ty.clone(),
                                span: self.span(&value.span),
                                kind: ExprKind::Binary {
                                    op: *bin,
                                    lhs: Box::new(target),
                                    rhs: Box::new(rhs),
                                },
                            }
                        }
                    };
                    stmts.push(Stmt::Assign { slot, value });
                }
                AStmt::Break { .. } => stmts.push(Stmt::Break),
                AStmt::Continue { .. } => stmts.push(Stmt::Continue),
                AStmt::Return { value, span } => {
                    let v = match value {
                        Some(x) => self.expr(x),
                        None => Expr {
                            ty: Ty::Unit,
                            span: self.span(span),
                            kind: ExprKind::Unit,
                        },
                    };
                    stmts.push(Stmt::Return(v));
                }
                AStmt::Expr(x) => {
                    let v = self.expr(x);
                    if i + 1 == n {
                        tail = Some(Box::new(v));
                    } else {
                        stmts.push(Stmt::Expr(v));
                    }
                }
            }
        }
        Expr {
            ty,
            span,
            kind: ExprKind::Block { stmts, tail },
        }
    }

    fn expr(&mut self, e: &AExpr) -> Expr {
        let ty = self.ty(e.id);
        let span = self.span(&e.span);
        let kind = match &e.kind {
            AKind::Int(n) => ExprKind::Int(*n),
            AKind::Float(x) => ExprKind::Float(*x),
            AKind::Str(parts) => ExprKind::Str(
                parts
                    .iter()
                    .map(|part| match part {
                        StrPart::Text(text) => crate::StrPart::Text(text.as_str().into()),
                        StrPart::Expr(x) => crate::StrPart::Value(self.expr(x)),
                    })
                    .collect(),
            ),
            AKind::Bool(b) => ExprKind::Bool(*b),
            AKind::Unit => ExprKind::Unit,
            AKind::Name(_) => match self.file.model.res[e.id.0 as usize].clone() {
                Some(Res::Local(id)) => ExprKind::Local(self.slots[&id]),
                Some(Res::Item(i)) => match self.global_of[i] {
                    Some(g) => ExprKind::Global(g),
                    None => ExprKind::Function(self.base + i),
                },
                Some(Res::Builtin(b)) => ExprKind::Builtin(b),
                None => unreachable!("sema resolves every name it accepts"),
            },
            AKind::Call { callee, args } => ExprKind::Call {
                callee: Box::new(self.expr(callee)),
                args: args.iter().map(|a| self.expr(a)).collect(),
            },
            AKind::Unary { op, operand, .. } => {
                let operand = Box::new(self.expr(operand));
                match op {
                    UnOp::Neg => ExprKind::Neg(operand),
                    UnOp::Not => ExprKind::Not(operand),
                }
            }
            AKind::Binary { op, lhs, rhs, .. } => ExprKind::Binary {
                op: *op,
                lhs: Box::new(self.expr(lhs)),
                rhs: Box::new(self.expr(rhs)),
            },
            AKind::If { cond, then, els, .. } => {
                let cond = Box::new(self.expr(cond));
                let then = Box::new(self.block(then));
                let els = match els {
                    Some(e) => Box::new(self.expr(e)),
                    None => Box::new(Expr {
                        ty: Ty::Unit,
                        span: span.clone(),
                        kind: ExprKind::Unit,
                    }),
                };
                ExprKind::If { cond, then, els }
            }
            AKind::While { cond, body } => ExprKind::While {
                cond: Box::new(self.expr(cond)),
                body: Box::new(self.block(body)),
            },
            AKind::Block(b) => return self.block(b),
        };
        Expr { ty, span, kind }
    }
}
