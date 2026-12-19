//! The tree-walking interpreter. Panics carry a stack: frame 0 is the function where the failing
//! operation is, each following frame is a caller at the call expression, ending with `main`.

use crate::{BinOp, Builtin, Expr, ExprKind, FnId, MatchPat, Native, Program, Stmt, StrPart};
use kachel_diag::Span;
use serde::Serialize;
use std::cmp::Ordering;
use std::io::Write;
use std::rc::Rc;

/// A runtime value. Top-level functions and builtins are referred to by id; a lambda is a closure.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Int(i64),
    Float(f64),
    Str(Rc<str>),
    Bool(bool),
    Unit,
    Function(FnId),
    Closure(Rc<Closure>),
    Builtin(Builtin),
    /// A tuple: its items in order.
    Tuple(Rc<[Value]>),
    /// A record: its fields sorted by label.
    Record(Rc<[(Rc<str>, Value)]>),
    /// A variant of an enum: the enum's index in `Program::enums`, the tag, and the payload in order.
    Variant {
        enum_id: usize,
        tag: usize,
        payload: Rc<[Value]>,
    },
}

/// A lambda value: its function and its environment, the values it captured when it was created.
/// Captures are copies and cannot be assigned (sema E0206), so a call starts from the same values.
#[derive(Debug)]
pub struct Closure {
    pub func: FnId,
    pub env: Vec<Value>,
}

impl PartialEq for Closure {
    /// Closures are equal only to themselves (`==` on functions is not allowed by sema anyway).
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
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
    /// `break` and `continue` unwind to the innermost loop. Sema keeps them inside a loop body.
    Break,
    Continue,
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

/// Whether `value` matches `pat`; the bindings it makes are stored in `locals`. Sema has checked the types, so a
/// pattern and a value of another shape simply do not match.
fn match_pattern(pat: &MatchPat, value: &Value, locals: &mut [Value]) -> bool {
    match (pat, value) {
        (MatchPat::Wild, _) => true,
        (MatchPat::Bind(slot), v) => {
            locals[*slot] = v.clone();
            true
        }
        (MatchPat::Lit(lit), v) => lit == v,
        (
            MatchPat::Variant { enum_id, tag, args },
            Value::Variant {
                enum_id: e,
                tag: t,
                payload,
            },
        ) => {
            enum_id == e
                && tag == t
                && args.iter().zip(payload.iter()).all(|(p, x)| match_pattern(p, x, locals))
        }
        (MatchPat::Tuple(pats), Value::Tuple(items)) => {
            pats.iter().zip(items.iter()).all(|(p, x)| match_pattern(p, x, locals))
        }
        (MatchPat::Record(fields), Value::Record(values)) => fields.iter().all(|(label, p)| {
            match values.iter().find(|(l, _)| l == label) {
                Some((_, x)) => match_pattern(p, x, locals),
                None => false,
            }
        }),
        _ => false,
    }
}

fn into_panic(flow: Flow) -> Panic {
    match flow {
        Flow::Panic(p) => p,
        Flow::Return(_) | Flow::Break | Flow::Continue => {
            unreachable!("a return or a jump cannot leave its function")
        }
    }
}

impl<'a> Machine<'a> {
    /// Calls a function. `call_span` is the call expression in the caller, or `None` when the
    /// runtime itself calls (the entry point and the initializers).
    fn call(&mut self, id: FnId, args: Vec<Value>, call_span: Option<Span>) -> Result<Value, Flow> {
        self.invoke(id, args, None, call_span)
    }

    /// Calls function `id`; `closure` is its environment when it is a lambda.
    fn invoke(
        &mut self,
        id: FnId,
        args: Vec<Value>,
        closure: Option<&Closure>,
        call_span: Option<Span>,
    ) -> Result<Value, Flow> {
        let program = self.program;
        let function = &program.functions[id];
        let mut locals = args;
        locals.resize(function.slots, Value::Unit);
        if let Some(c) = closure {
            for (value, &slot) in c.env.iter().zip(&function.captures) {
                locals[slot] = value.clone();
            }
        }
        self.stack.push(id);
        let result = self.eval(&function.body, &mut locals);
        self.stack.pop();
        match result {
            Ok(v) | Err(Flow::Return(v)) => Ok(v),
            Err(Flow::Break | Flow::Continue) => unreachable!("sema keeps jumps inside a loop"),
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

    fn bool(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<bool, Flow> {
        match self.eval(e, locals)? {
            Value::Bool(b) => Ok(b),
            other => unreachable!("sema checks that a bool is expected, found {other:?}"),
        }
    }

    fn eval(&mut self, e: &Expr, locals: &mut Vec<Value>) -> Result<Value, Flow> {
        Ok(match &e.kind {
            ExprKind::Int(n) => Value::Int(*n),
            ExprKind::Float(x) => Value::Float(*x),
            ExprKind::Str(parts) => {
                let mut text = String::new();
                for part in parts {
                    match part {
                        StrPart::Text(t) => text.push_str(t),
                        StrPart::Value(x) => {
                            let v = self.eval(x, locals)?;
                            text.push_str(&self.show(&v));
                        }
                    }
                }
                Value::Str(text.into())
            }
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
            ExprKind::Lambda { func, captures } => {
                let env = captures.iter().map(|&slot| locals[slot].clone()).collect();
                Value::Closure(Rc::new(Closure {
                    func: *func,
                    env,
                }))
            }
            ExprKind::Builtin(b) => Value::Builtin(*b),
            ExprKind::Tuple(items) => {
                let mut values = Vec::with_capacity(items.len());
                for x in items {
                    values.push(self.eval(x, locals)?);
                }
                Value::Tuple(Rc::from(values))
            }
            ExprKind::Record(fields) => {
                let mut values = Vec::with_capacity(fields.len());
                for (label, x) in fields {
                    values.push((label.clone(), self.eval(x, locals)?));
                }
                values.sort_by(|a, b| a.0.cmp(&b.0));
                Value::Record(Rc::from(values))
            }
            ExprKind::RecordUpdate { base, fields } => {
                let Value::Record(old) = self.eval(base, locals)? else {
                    unreachable!("sema checks that a record update changes a record");
                };
                let mut values: Vec<(Rc<str>, Value)> = old.to_vec();
                for (label, x) in fields {
                    let v = self.eval(x, locals)?;
                    let i = values
                        .iter()
                        .position(|(l, _)| **l == **label)
                        .expect("sema checks that the updated field exists");
                    values[i].1 = v;
                }
                Value::Record(Rc::from(values))
            }
            ExprKind::Field { base, label } => {
                let Value::Record(fields) = self.eval(base, locals)? else {
                    unreachable!("sema checks that a field is read from a record");
                };
                match fields.iter().find(|(l, _)| **l == **label) {
                    Some((_, v)) => v.clone(),
                    None => unreachable!("sema checks that the field exists"),
                }
            }
            ExprKind::TupleItem { base, index } => {
                let Value::Tuple(items) = self.eval(base, locals)? else {
                    unreachable!("sema checks that a tuple pattern matches a tuple");
                };
                items[*index].clone()
            }
            ExprKind::Native { native, args } => {
                let mut values = Vec::with_capacity(args.len());
                for a in args {
                    match self.eval(a, locals)? {
                        Value::Float(x) => values.push(x),
                        other => unreachable!("lowering checks that {native:?} takes floats, found {other:?}"),
                    }
                }
                match native {
                    Native::Float(f) => Value::Float(f(&values)),
                }
            }
            ExprKind::Call { callee, args } => {
                let f = self.eval(callee, locals)?;
                let mut values = Vec::with_capacity(args.len());
                for a in args {
                    values.push(self.eval(a, locals)?);
                }
                match f {
                    Value::Function(id) => return self.call(id, values, Some(e.span.clone())),
                    Value::Closure(c) => {
                        return self.invoke(c.func, values, Some(&*c), Some(e.span.clone()));
                    }
                    Value::Builtin(b) => self.builtin(b, values, &e.span)?,
                    other => unreachable!("sema checks that callees are functions, found {other:?}"),
                }
            }
            ExprKind::Neg(x) => match self.eval(x, locals)? {
                Value::Int(n) => match n.checked_neg() {
                    Some(v) => Value::Int(v),
                    None => return Err(self.fail("E0501", "integer overflow", e.span.clone())),
                },
                Value::Float(f) => Value::Float(-f),
                other => unreachable!("sema checks that a number is negated, found {other:?}"),
            },
            ExprKind::Not(x) => Value::Bool(!self.bool(x, locals)?),
            ExprKind::Binary { op, lhs, rhs } => match op {
                BinOp::And => Value::Bool(self.bool(lhs, locals)? && self.bool(rhs, locals)?),
                BinOp::Or => Value::Bool(self.bool(lhs, locals)? || self.bool(rhs, locals)?),
                BinOp::Eq | BinOp::Ne => {
                    // Structural equality: the derived `PartialEq` compares floats as IEEE 754 does (NaN is
                    // not equal to itself, -0.0 equals 0.0), inside tuples, records and enums too.
                    let l = self.eval(lhs, locals)?;
                    let r = self.eval(rhs, locals)?;
                    let same = l == r;
                    Value::Bool(if *op == BinOp::Eq { same } else { !same })
                }
                BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                    let l = self.eval(lhs, locals)?;
                    let r = self.eval(rhs, locals)?;
                    let o = order(&l, &r);
                    Value::Bool(match op {
                        BinOp::Lt => o.is_lt(),
                        BinOp::Le => o.is_le(),
                        BinOp::Gt => o.is_gt(),
                        _ => o.is_ge(),
                    })
                }
                _ => {
                    let l = self.eval(lhs, locals)?;
                    let r = self.eval(rhs, locals)?;
                    self.arith(*op, l, r, &e.span)?
                }
            },
            ExprKind::While { cond, body } => {
                while self.bool(cond, locals)? {
                    match self.eval(body, locals) {
                        Ok(_) | Err(Flow::Continue) => {}
                        Err(Flow::Break) => break,
                        Err(other) => return Err(other),
                    }
                }
                Value::Unit
            }
            ExprKind::If { cond, then, els } => {
                if self.bool(cond, locals)? {
                    self.eval(then, locals)?
                } else {
                    self.eval(els, locals)?
                }
            }
            ExprKind::Variant { enum_id, tag, args } => {
                let mut payload = Vec::with_capacity(args.len());
                for a in args {
                    payload.push(self.eval(a, locals)?);
                }
                Value::Variant {
                    enum_id: *enum_id,
                    tag: *tag,
                    payload: Rc::from(payload),
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                let value = self.eval(scrutinee, locals)?;
                let mut chosen = None;
                for arm in arms {
                    if !match_pattern(&arm.pat, &value, locals) {
                        continue;
                    }
                    if let Some(guard) = &arm.guard {
                        if !self.bool(guard, locals)? {
                            continue;
                        }
                    }
                    chosen = Some(&arm.body);
                    break;
                }
                match chosen {
                    Some(body) => self.eval(body, locals)?,
                    None => unreachable!("sema checks that a match is exhaustive"),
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
                        Stmt::Assign { slot, value } => {
                            let v = self.eval(value, locals)?;
                            locals[*slot] = v;
                        }
                        Stmt::Break => return Err(Flow::Break),
                        Stmt::Continue => return Err(Flow::Continue),
                    }
                }
                match tail {
                    Some(t) => self.eval(t, locals)?,
                    None => Value::Unit,
                }
            }
        })
    }

    /// A built-in call. Sema has checked the arity and the argument type.
    fn builtin(&mut self, b: Builtin, mut args: Vec<Value>, span: &Span) -> Result<Value, Flow> {
        let arg = args.pop().unwrap_or_else(|| unreachable!("sema checks the arity of built-ins"));
        Ok(match (b, arg) {
            (Builtin::Print, v) => {
                let text = self.show(&v);
                let _ = writeln!(self.out, "{text}");
                Value::Unit
            }
            (Builtin::Show, v) => Value::Str(self.show(&v).into()),
            (Builtin::Float, Value::Int(n)) => Value::Float(n as f64),
            (Builtin::Int, Value::Float(x)) => {
                if x.is_nan() {
                    return Err(self.fail("E0507", "cannot convert NaN to int", span.clone()));
                }
                // The bounds are the powers of two that i64 cannot reach: values in [-2^63, 2^63) fit.
                if !(-9.223_372_036_854_776e18..9.223_372_036_854_776e18).contains(&x) {
                    return Err(self.fail("E0507", "float out of int range", span.clone()));
                }
                Value::Int(x as i64)
            }
            (b, v) => unreachable!("sema checks the argument of {}, found {v:?}", b.name()),
        })
    }
    /// An arithmetic operator or `..`. Sema has checked the operand types, so the values are of one kind:
    /// two ints, two floats, or two strings (for `..`). Comparisons are `order`, equality is `PartialEq`.
    fn arith(&self, op: BinOp, lv: Value, rv: Value, span: &Span) -> Result<Value, Flow> {
        match (&lv, &rv) {
            (Value::Float(l), Value::Float(r)) => {
                let (l, r) = (*l, *r);
                return Ok(Value::Float(match op {
                    BinOp::Add => l + r,
                    BinOp::Sub => l - r,
                    BinOp::Mul => l * r,
                    BinOp::Div => l / r,
                    BinOp::Rem => l % r,
                    _ => unreachable!("sema rejects this operator on float"),
                }));
            }
            (Value::Str(l), Value::Str(r)) => {
                return match op {
                    BinOp::Concat => Ok(Value::Str(format!("{l}{r}").into())),
                    _ => unreachable!("sema rejects this operator on string"),
                };
            }
            _ => {}
        }
        let (Value::Int(l), Value::Int(r)) = (lv, rv) else {
            unreachable!("sema checks the operand types of {op:?}")
        };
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
            _ => unreachable!("sema checks the operator {op:?} on int"),
        }
    }

    /// The text of a value for `print` and interpolation: a string is written as it is.
    fn show(&self, v: &Value) -> String {
        match v {
            Value::Str(s) => s.to_string(),
            other => self.show_nested(other),
        }
    }

    /// The text of a value inside a tuple, record or variant (SPEC 7 and `docs/LANGUAGE.md`): a string is
    /// quoted with `\n`, `\t`, `\\` and `\"` escaped; a record shows its fields in label order.
    fn show_nested(&self, v: &Value) -> String {
        match v {
            Value::Int(n) => n.to_string(),
            Value::Float(x) => format!("{x:?}"),
            Value::Str(s) => quote(s),
            Value::Bool(b) => b.to_string(),
            Value::Unit => "()".to_string(),
            Value::Function(_) | Value::Closure(_) | Value::Builtin(_) => "<fn>".to_string(),
            Value::Tuple(items) => {
                let parts: Vec<String> = items.iter().map(|x| self.show_nested(x)).collect();
                format!("({})", parts.join(", "))
            }
            Value::Variant { enum_id, tag, payload } => {
                let name = &self.program.enums[*enum_id].variants[*tag].0;
                if payload.is_empty() {
                    return name.clone();
                }
                let parts: Vec<String> = payload.iter().map(|x| self.show_nested(x)).collect();
                format!("{name}({})", parts.join(", "))
            }
            Value::Record(fields) => {
                let parts: Vec<String> = fields
                    .iter()
                    .map(|(label, x)| format!("{label} = {}", self.show_nested(x)))
                    .collect();
                format!("{{{}}}", parts.join(", "))
            }
        }
    }
}

/// A string shown inside a compound value: in double quotes, with `\n`, `\t`, `\\` and `\"` escaped.
fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The order of two values of one ordered type (SPEC 6.5): ints numerically, floats by `float_order`,
/// `false < true`, strings by their Unicode scalar values, tuples and arrays
/// lexicographically, and enum variants by declaration order and then their payload. Sema has checked that
/// the type is `ord`.
fn order(l: &Value, r: &Value) -> Ordering {
    match (l, r) {
        (Value::Int(a), Value::Int(b)) => a.cmp(b),
        (Value::Float(a), Value::Float(b)) => float_order(*a, *b),
        (Value::Str(a), Value::Str(b)) => a.cmp(b),
        (Value::Bool(a), Value::Bool(b)) => a.cmp(b),
        (Value::Tuple(a), Value::Tuple(b)) => lexicographic(a, b),
        (Value::Variant { tag: t, payload: p, .. }, Value::Variant { tag: u, payload: q, .. }) => {
            t.cmp(u).then_with(|| lexicographic(p, q))
        }
        _ => unreachable!("sema checks that only ordered types are compared"),
    }
}

/// The order of two floats (SPEC 6.5, refined in ADR 0015): every NaN is equal to every other NaN and greater
/// than every other float, `+inf` included, whatever its sign bit; other floats follow `f64::total_cmp`, so
/// `-0.0 < 0.0`.
fn float_order(a: f64, b: f64) -> Ordering {
    if a.is_nan() || b.is_nan() {
        a.is_nan().cmp(&b.is_nan())
    } else {
        a.total_cmp(&b)
    }
}

fn lexicographic(a: &[Value], b: &[Value]) -> Ordering {
    for (x, y) in a.iter().zip(b) {
        match order(x, y) {
            Ordering::Equal => {}
            other => return other,
        }
    }
    a.len().cmp(&b.len())
}
