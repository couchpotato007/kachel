//! The tree-walking interpreter. Panics carry a stack: frame 0 is the function where the failing
//! operation is, each following frame is a caller at the call expression, ending with `main`.

use crate::{BinOp, Builtin, Expr, ExprKind, FnId, Program, Stmt};
use kachel_diag::Span;
use serde::Serialize;
use std::io::Write;

/// A runtime value. Functions and builtins are referred to by id, so nothing here is heap-allocated yet.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Int(i64),
    Bool(bool),
    Unit,
    Function(FnId),
    Builtin(Builtin),
}

/// A runtime panic: a stable code, a message, the location and the stack (see the module comment).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Panic {
    pub code: &'static str,
    pub message: String,
    pub file: String,
    pub span: Span,
    pub stack: Vec<Frame>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Frame {
    pub function: String,
    pub file: String,
    pub span: Span,
}

/// Non-local exits while evaluating: a `return` unwinding to its function, or a panic.
enum Flow {
    Return(Value),
    Panic(Panic),
}

struct Machine<'a> {
    program: &'a Program,
    out: &'a mut dyn Write,
    globals: Vec<Option<Value>>,
    /// The functions being run, innermost last.
    stack: Vec<FnId>,
}

/// Runs `entry` after the initializers of the top-level lets. Program output goes to `out`.
pub fn run(program: &Program, entry: FnId, out: &mut dyn Write) -> Result<(), Panic> {
    let mut machine = Machine {
        program,
        out,
        globals: vec![None; program.global_count],
        stack: Vec::new(),
    };
    for &(global, init) in &program.inits {
        let value = machine.call(init, Vec::new(), None).map_err(into_panic)?;
        machine.globals[global] = Some(value);
    }
    machine
        .call(entry, Vec::new(), None)
        .map(|_| ())
        .map_err(into_panic)
}

fn into_panic(flow: Flow) -> Panic {
    match flow {
        Flow::Panic(p) => p,
        Flow::Return(_) => unreachable!("a return cannot leave its function"),
    }
}

impl<'a> Machine<'a> {
    /// Calls a function. `call_span` is the call expression in the caller, or `None` when the
    /// runtime itself calls (the entry point and the initializers).
    fn call(&mut self, id: FnId, args: Vec<Value>, call_span: Option<Span>) -> Result<Value, Flow> {
        let program = self.program;
        let function = &program.functions[id];
        let mut locals = args;
        locals.resize(function.slots, Value::Unit);
        self.stack.push(id);
        let result = self.eval(&function.body, &mut locals);
        self.stack.pop();
        match result {
            Ok(v) | Err(Flow::Return(v)) => Ok(v),
            Err(Flow::Panic(mut panic)) => {
                if let (Some(&caller), Some(span)) = (self.stack.last(), call_span) {
                    let caller = &program.functions[caller];
                    panic.stack.push(Frame {
                        function: caller.name.clone(),
                        file: caller.file.clone(),
                        span,
                    });
                }
                Err(Flow::Panic(panic))
            }
        }
    }

    /// A panic in the current function, at `span`. Frame 0 of the stack.
    fn fail(&self, code: &'static str, message: &str, span: Span) -> Flow {
        let id = *self.stack.last().expect("code runs inside a function");
        let function = &self.program.functions[id];
        Flow::Panic(Panic {
            code,
            message: message.to_string(),
            file: function.file.clone(),
            span: span.clone(),
            stack: vec![Frame {
                function: function.name.clone(),
                file: function.file.clone(),
                span,
            }],
        })
    }

    fn int(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<i64, Flow> {
        match self.eval(e, locals)? {
            Value::Int(n) => Ok(n),
            other => unreachable!("sema checks that an int is expected, found {other:?}"),
        }
    }

    fn bool(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<bool, Flow> {
        match self.eval(e, locals)? {
            Value::Bool(b) => Ok(b),
            other => unreachable!("sema checks that a bool is expected, found {other:?}"),
        }
    }

    fn eval(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        Ok(match &e.kind {
            ExprKind::Int(n) => Value::Int(*n),
            ExprKind::Bool(b) => Value::Bool(*b),
            ExprKind::Unit => Value::Unit,
            ExprKind::Local(slot) => locals[*slot].clone(),
            ExprKind::Global(g) => match &self.globals[*g] {
                Some(v) => v.clone(),
                // Sema rejects direct uses of a later top-level `let`; a use through a function
                // called by an earlier initializer is not checked yet (see the M1 tracer notes).
                None => unreachable!("global {g} is read before its initializer ran"),
            },
            ExprKind::Function(id) => Value::Function(*id),
            ExprKind::Builtin(b) => Value::Builtin(*b),
            ExprKind::Call { callee, args } => {
                let f = self.eval(callee, locals)?;
                let mut values = Vec::with_capacity(args.len());
                for a in args {
                    values.push(self.eval(a, locals)?);
                }
                match f {
                    Value::Function(id) => return self.call(id, values, Some(e.span.clone())),
                    Value::Builtin(Builtin::Print) => {
                        let text = self.show(&values[0]);
                        let _ = writeln!(self.out, "{text}");
                        Value::Unit
                    }
                    other => unreachable!("sema checks that callees are functions, found {other:?}"),
                }
            }
            ExprKind::Neg(x) => {
                let n = self.int(x, locals)?;
                match n.checked_neg() {
                    Some(v) => Value::Int(v),
                    None => return Err(self.fail("E0501", "integer overflow", e.span.clone())),
                }
            }
            ExprKind::Not(x) => Value::Bool(!self.bool(x, locals)?),
            ExprKind::Binary { op, lhs, rhs } => match op {
                BinOp::And => Value::Bool(self.bool(lhs, locals)? && self.bool(rhs, locals)?),
                BinOp::Or => Value::Bool(self.bool(lhs, locals)? || self.bool(rhs, locals)?),
                BinOp::Eq | BinOp::Ne => {
                    let l = self.eval(lhs, locals)?;
                    let r = self.eval(rhs, locals)?;
                    let same = l == r;
                    Value::Bool(if *op == BinOp::Eq { same } else { !same })
                }
                _ => {
                    let l = self.int(lhs, locals)?;
                    let r = self.int(rhs, locals)?;
                    self.arith(*op, l, r, &e.span)?
                }
            },
            ExprKind::If { cond, then, els } => {
                if self.bool(cond, locals)? {
                    self.eval(then, locals)?
                } else {
                    self.eval(els, locals)?
                }
            }
            ExprKind::Block { stmts, tail } => {
                for s in stmts {
                    match s {
                        Stmt::Let { slot, value } => {
                            let v = self.eval(value, locals)?;
                            locals[*slot] = v;
                        }
                        Stmt::Expr(x) => {
                            self.eval(x, locals)?;
                        }
                        Stmt::Return(x) => {
                            let v = self.eval(x, locals)?;
                            return Err(Flow::Return(v));
                        }
                    }
                }
                match tail {
                    Some(t) => self.eval(t, locals)?,
                    None => Value::Unit,
                }
            }
        })
    }

    /// Integer operators other than the comparisons' operands being checked by sema.
    fn arith(&self, op: BinOp, l: i64, r: i64, span: &Span) -> Result<Value, Flow> {
        let checked = |v: Option<i64>| match v {
            Some(n) => Ok(Value::Int(n)),
            None => Err(self.fail("E0501", "integer overflow", span.clone())),
        };
        match op {
            BinOp::Add => checked(l.checked_add(r)),
            BinOp::Sub => checked(l.checked_sub(r)),
            BinOp::Mul => checked(l.checked_mul(r)),
            BinOp::Div => {
                if r == 0 {
                    return Err(self.fail("E0502", "division by zero", span.clone()));
                }
                checked(l.checked_div(r))
            }
            BinOp::Rem => {
                if r == 0 {
                    return Err(self.fail("E0502", "division by zero", span.clone()));
                }
                // `i64::MIN % -1` is mathematically 0; `checked_rem` reports it as an overflow.
                Ok(Value::Int(l.checked_rem(r).unwrap_or(0)))
            }
            BinOp::Lt => Ok(Value::Bool(l < r)),
            BinOp::Le => Ok(Value::Bool(l <= r)),
            BinOp::Gt => Ok(Value::Bool(l > r)),
            BinOp::Ge => Ok(Value::Bool(l >= r)),
            BinOp::Eq | BinOp::Ne | BinOp::And | BinOp::Or => {
                unreachable!("handled by the caller")
            }
        }
    }

    fn show(&self, v: &Value) -> String {
        match v {
            Value::Int(n) => n.to_string(),
            Value::Bool(b) => b.to_string(),
            Value::Unit => "()".to_string(),
            Value::Function(id) => format!("<fn {}>", self.program.functions[*id].name),
            Value::Builtin(Builtin::Print) => "<builtin print>".to_string(),
        }
    }
}
