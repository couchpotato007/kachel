//! Arrays, ranges, maps and `for` loops on the JIT (ADR 0047): array literals, indexing with the E0503 check, the
//! places of `Stmt::Update`, `xs = append(xs, v)`, and `for` over a range, an array or a map.
//!
//! An array is one counted pointer to its object (ADR 0036): its length is at word `ARRAY_LEN`, its element buffer at
//! `ARRAY_BUF`. A range is its two words. A map is one counted pointer, read through the runtime's entries.

use super::*;
use crate::runtime::{UpdateSite, UpdateStep};
use cranelift_codegen::ir::StackSlot;
use kachel_rt::{ARRAY_BUF, ARRAY_LEN, REF_COUNT_OFFSET};

/// The element type of an array type, behind any aliases.
fn element_of(ty: &Ty) -> Ty {
    match unaliased(ty) {
        Ty::Array(elem) => (**elem).clone(),
        other => unreachable!("sema checks that an element is taken of an array, found {other}"),
    }
}

impl<M: Module> FnCompiler<'_, '_, '_, M> {
    /// Calls the helper `name` with `args`; its result, if it has one.
    fn call_helper(
        &mut self,
        name: &'static str,
        params: &[types::Type],
        ret: Option<types::Type>,
        args: &[Value],
    ) -> Option<Value> {
        let id = self.unit.helper(name, params, ret);
        let func = self.unit.module.declare_func_in_func(id, self.b.func);
        let inst = self.b.ins().call(func, args);
        self.b.inst_results(inst).first().copied()
    }

    /// A stack slot of `n` words and its address, for a call that reads or writes words through it.
    fn out_slot(&mut self, n: usize) -> (StackSlot, Value) {
        let ptr = self.unit.ptr;
        let slot =
            self.b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, (8 * n.max(1)) as u32, 3));
        let addr = self.b.ins().stack_addr(ptr, slot, 0);
        (slot, addr)
    }

    /// A stack slot holding `values` as words, and its address.
    fn scratch(&mut self, values: &[Value]) -> Value {
        let ptr = self.unit.ptr;
        let (slot, addr) = self.out_slot(values.len());
        for (i, value) in values.iter().enumerate() {
            let word = self.as_word(*value);
            self.b.ins().stack_store(ptr, word, slot, (8 * i) as i32);
        }
        addr
    }

    /// An array literal: its elements are evaluated in order and held; the runtime makes the array, which takes their
    /// references.
    pub(super) fn array(&mut self, e: &Expr, items: &[Expr]) -> Result<Out, JitError> {
        let elem = element_of(&e.ty);
        let mark = self.pending.len();
        let mut words: Vec<Value> = Vec::new();
        for item in items {
            match self.expr(item)? {
                Out::Value(values) => {
                    self.hold(&item.ty, &values);
                    words.extend(values);
                }
                Out::Unit => {}
                Out::Diverged => {
                    self.pending.truncate(mark);
                    return Ok(Out::Diverged);
                }
            }
        }
        self.pending.truncate(mark);
        let ptr = self.unit.ptr;
        let addr = self.scratch(&words);
        let info = self.info_of(&elem);
        let count = self.b.ins().iconst(types::I64, items.len() as i64);
        let array = self
            .call_helper("kachel_jit_array_new", &[ptr, types::I64, ptr], Some(types::I64), &[info, count, addr])
            .expect("the array helper returns the array");
        Ok(Out::Value(vec![array]))
    }

    /// The bounds check of an index (E0503, as the interpreter reports it): `i` must be below `len`, read as unsigned, so
    /// a negative index is out of bounds too. The panic is raised by the runtime with the interpreter's message.
    fn index_check(&mut self, i: Value, len: Value, span: &Span) {
        let out_of_bounds = self.b.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, i, len);
        let fail = self.b.create_block();
        self.b.set_cold_block(fail);
        let cont = self.b.create_block();
        self.b.ins().brif(out_of_bounds, fail, &[], cont, &[]);

        self.b.switch_to_block(fail);
        let ptr = self.unit.ptr;
        let ctx = self.ctx;
        self.call_helper("kachel_jit_index_panic", &[ptr, types::I64, types::I64], Some(types::I32), &[ctx, i, len]);
        self.native_panic_site(span);

        self.b.switch_to_block(cont);
    }

    /// `xs[i]`: the base and the index are evaluated in order; the base is held while the index is checked. The element's
    /// words are loaded and retained, and the base is released.
    pub(super) fn index(&mut self, e: &Expr, base: &Expr, index: &Expr) -> Result<Out, JitError> {
        let mark = self.pending.len();
        let Some((base_words, release)) = self.borrowed(base)? else {
            return Ok(Out::Diverged);
        };
        if release {
            self.hold(&base.ty, &base_words);
        }
        let Some(i) = self.value(index)? else {
            self.pending.truncate(mark);
            return Ok(Out::Diverged);
        };
        let array = base_words[0];
        let len = self.b.ins().load(types::I64, MemFlagsData::trusted(), array, (8 * ARRAY_LEN) as i32);
        self.index_check(i, len, &e.span);
        self.pending.truncate(mark);

        let elem = element_of(&base.ty);
        let ls = leaves(&elem, &self.file, &e.span)?;
        let buf = self.b.ins().load(types::I64, MemFlagsData::trusted(), array, (8 * ARRAY_BUF) as i32);
        let stride = self.b.ins().iconst(types::I64, (8 * ls.len()) as i64);
        let offset = self.b.ins().imul(i, stride);
        let at = self.b.ins().iadd(buf, offset);
        let mut values = Vec::with_capacity(ls.len());
        for (k, leaf) in ls.iter().enumerate() {
            let raw = self.b.ins().load(types::I64, MemFlagsData::trusted(), at, (8 * k) as i32);
            values.push(from_word(&mut self.b, raw, leaf.t));
        }
        self.retain_values(&elem, &values);
        if release {
            self.release_values(&base.ty, &base_words);
        }
        Ok(out_of(&e.ty, values))
    }

    /// `place = value` (`Stmt::Update`, ADR 0047). The value is evaluated first, then the indexes of the path are read.
    /// One index into an array variable is written inline (`update_element`); any other place goes to the runtime, which
    /// checks the bounds and then replaces the part, copying each shared object on the path first (`kachel_jit_update`).
    /// The variable holds the words that come back.
    pub(super) fn update_place(
        &mut self,
        slot: usize,
        root: &Ty,
        path: &[PathStep],
        value: &Expr,
        span: &Span,
    ) -> Result<Out, JitError> {
        let Some(words) = self.values(value)? else {
            return Ok(Out::Diverged);
        };
        if let [PathStep::Index(index_slot)] = path {
            if matches!(unaliased(root), Ty::Array(_)) {
                return self.update_element(slot, root, *index_slot, value, &words, span);
            }
        }
        let int = Leaf { t: types::I64, counted: false };
        let mut steps = Vec::with_capacity(path.len());
        let mut indexes = Vec::new();
        for step in path {
            match step {
                PathStep::Field(label) => steps.push(UpdateStep::Field(label.to_string())),
                PathStep::Index(index_slot) => {
                    let i = self.use_slot(*index_slot, std::slice::from_ref(&int))[0];
                    indexes.push(i);
                    steps.push(UpdateStep::Index);
                }
            }
        }
        self.call_update(slot, root, &value.ty, steps, &indexes, &words, span)?;
        Ok(Out::Unit)
    }

    /// `xs[i] = value` on the array variable `slot`, the only step of the path (73-A). The value is held while the index is
    /// checked, so a panic releases it; the check is the one of `index`. An unshared array is written in place: the old
    /// element's references are released and the new words are stored at `buf + i * elem_words * 8` (ADR 0054, point 5).
    /// A shared array is copied by the runtime (`call_update`), as before.
    fn update_element(
        &mut self,
        slot: usize,
        root: &Ty,
        index_slot: usize,
        value: &Expr,
        words: &[Value],
        span: &Span,
    ) -> Result<Out, JitError> {
        let int = Leaf { t: types::I64, counted: false };
        let elem = element_of(root);
        let elem_leaves = leaves(&elem, &self.file, span)?;
        debug_assert_eq!(elem_leaves.len(), words.len(), "the value has the words of the element");
        let mark = self.pending.len();
        self.hold(&value.ty, words);
        let i = self.use_slot(index_slot, std::slice::from_ref(&int))[0];
        let array = self.use_slot(slot, &[Leaf { t: types::I64, counted: true }])[0];
        let len = self.b.ins().load(types::I64, MemFlagsData::trusted(), array, (8 * ARRAY_LEN) as i32);
        self.index_check(i, len, span);
        self.pending.truncate(mark);

        // The count of the array is read at run time: one reference means the variable's alone.
        let rc = self.b.ins().load(types::I32, MemFlagsData::trusted(), array, REF_COUNT_OFFSET as i32);
        let one = self.b.ins().iconst(types::I32, 1);
        let unique = self.b.ins().icmp(IntCC::Equal, rc, one);
        let in_place = self.b.create_block();
        let shared = self.b.create_block();
        let done = self.b.create_block();
        self.b.ins().brif(unique, in_place, &[], shared, &[]);

        self.b.switch_to_block(in_place);
        self.b.seal_block(in_place);
        let buf = self.b.ins().load(types::I64, MemFlagsData::trusted(), array, (8 * ARRAY_BUF) as i32);
        let stride = self.b.ins().iconst(types::I64, (8 * elem_leaves.len()) as i64);
        let offset = self.b.ins().imul(i, stride);
        let at = self.b.ins().iadd(buf, offset);
        let mut old = Vec::with_capacity(elem_leaves.len());
        for (k, leaf) in elem_leaves.iter().enumerate() {
            let raw = self.b.ins().load(types::I64, MemFlagsData::trusted(), at, (8 * k) as i32);
            old.push(from_word(&mut self.b, raw, leaf.t));
        }
        self.release_values(&elem, &old);
        for (k, word) in words.iter().enumerate() {
            let raw = self.as_word(*word);
            self.b.ins().store(MemFlagsData::trusted(), raw, at, (8 * k) as i32);
        }
        self.b.ins().jump(done, &[]);

        // The shared array is copied by the runtime: the helper path is cold (73-B, point 2), the unique one is hot.
        self.b.set_cold_block(shared);
        self.b.switch_to_block(shared);
        self.b.seal_block(shared);
        self.call_update(slot, root, &value.ty, vec![UpdateStep::Index], &[i], words, span)?;
        self.b.ins().jump(done, &[]);

        self.b.switch_to_block(done);
        self.b.seal_block(done);
        Ok(Out::Unit)
    }

    /// The runtime's update of the place `slot` (`kachel_jit_update`): the root's words, the path's indexes and the value's
    /// words are given in stack slots. The variable holds the root's words that come back.
    #[allow(clippy::too_many_arguments)]
    fn call_update(
        &mut self,
        slot: usize,
        root: &Ty,
        value_ty: &Ty,
        steps: Vec<UpdateStep>,
        indexes: &[Value],
        words: &[Value],
        span: &Span,
    ) -> Result<(), JitError> {
        let root_leaves = leaves(root, &self.file, span)?;
        let root_values = self.use_slot(slot, &root_leaves);
        let root_addr = self.scratch(&root_values);
        let index_addr = self.scratch(indexes);
        let value_addr = self.scratch(words);

        let site = self.unit.tables.updates.len() as u32;
        self.unit.tables.updates.push(UpdateSite {
            root: kachel_rt::type_info(root),
            value: kachel_rt::type_info(value_ty),
            steps,
        });
        let ptr = self.unit.ptr;
        let site_id = self.b.ins().iconst(types::I32, i64::from(site));
        let ctx = self.ctx;
        let code = self
            .call_helper(
                "kachel_jit_update",
                &[ptr, types::I32, ptr, ptr, ptr],
                Some(types::I32),
                &[ctx, site_id, root_addr, index_addr, value_addr],
            )
            .expect("the update helper returns its code");
        self.native_panic_if(code, span);

        // The root's words came back from the helper: the slot owns them.
        let fresh = self.read_back(root_addr, &root_leaves);
        self.def_slot(slot, root, &fresh)
    }

    /// The words at `addr` (a stack slot made by `out_slot` or `scratch`), typed as `leaves` says.
    fn read_back(&mut self, addr: Value, leaves: &[Leaf]) -> Vec<Value> {
        let mut values = Vec::with_capacity(leaves.len());
        for (i, leaf) in leaves.iter().enumerate() {
            let raw = self.b.ins().load(types::I64, MemFlagsData::trusted(), addr, (8 * i) as i32);
            values.push(from_word(&mut self.b, raw, leaf.t));
        }
        values
    }

    /// `xs = append(xs, item)` on the variable `slot` (ADR 0047): the array is given to the runtime, which grows it in
    /// place when nothing else holds it, so the variable's reference moves and the loop stays linear.
    pub(super) fn append_assign(&mut self, slot: usize, array_ty: &Ty, item: &Expr) -> Result<Out, JitError> {
        let Some(words) = self.values(item)? else {
            return Ok(Out::Diverged);
        };
        let elem = element_of(array_ty);
        let array = self.use_slot(slot, &[Leaf { t: types::I64, counted: true }])[0];
        let item_addr = self.scratch(&words);
        let info = self.info_of(&elem);
        let ptr = self.unit.ptr;
        let grown = self
            .call_helper("kachel_jit_push", &[ptr, types::I64, ptr], Some(types::I64), &[info, array, item_addr])
            .expect("the push helper returns the array");
        self.def_slot(slot, array_ty, &[grown])?;
        Ok(Out::Unit)
    }

    /// `for pat in iter do body end` (ADR 0047). The iterated value is held for the whole loop and released at its exit,
    /// on the normal path and on `break`. A range is counted inline; an array is read by index, its length taken once; a
    /// map is read entry by entry in insertion order (`kachel_jit_map_item`). Each item is matched against `pat`, which is
    /// irrefutable (sema checks it), then released. `continue` goes to the increment, `break` to the exit.
    pub(super) fn for_loop(&mut self, pat: &MatchPat, iter: &Expr, body: &Expr) -> Result<Out, JitError> {
        let Some(source) = self.values(iter)? else {
            return Ok(Out::Diverged);
        };
        let mark = self.pending.len();
        self.hold(&iter.ty, &source);
        let ptr = self.unit.ptr;
        let span = self.span;
        let ty = unaliased(&iter.ty).clone();

        // The count of items, and what each item is made of.
        let (count, buf, item_ty) = match &ty {
            Ty::Range => {
                let (first, last) = (source[0], source[1]);
                let greater = self.b.ins().icmp(IntCC::SignedGreaterThan, last, first);
                let distance = self.b.ins().isub(last, first);
                let zero = self.b.ins().iconst(types::I64, 0);
                let count = self.b.ins().select(greater, distance, zero);
                (count, Some(first), Ty::Int)
            }
            Ty::Array(elem) => {
                let array = source[0];
                let count = self.b.ins().load(types::I64, MemFlagsData::trusted(), array, (8 * ARRAY_LEN) as i32);
                let buf = self.b.ins().load(types::I64, MemFlagsData::trusted(), array, (8 * ARRAY_BUF) as i32);
                (count, Some(buf), (**elem).clone())
            }
            Ty::Map(key, value) => {
                let count =
                    self.call_helper("kachel_jit_map_len", &[ptr], Some(types::I64), &[source[0]]).expect("a count");
                (count, None, Ty::Tuple(vec![(**key).clone(), (**value).clone()]))
            }
            other => unreachable!("sema checks that a for loop iterates, found {other}"),
        };

        let header = self.b.create_block();
        let body_block = self.b.create_block();
        let next = self.b.create_block();
        let exit = self.b.create_block();
        let counter = self.b.declare_var(types::I64);
        let zero = self.b.ins().iconst(types::I64, 0);
        self.b.def_var(counter, zero);
        self.b.ins().jump(header, &[]);

        self.b.switch_to_block(header);
        let k = self.b.use_var(counter);
        let more = self.b.ins().icmp(IntCC::UnsignedLessThan, k, count);
        self.b.ins().brif(more, body_block, &[], exit, &[]);

        self.b.switch_to_block(body_block);
        self.b.seal_block(body_block);
        let item = match &ty {
            Ty::Range => {
                let first = buf.expect("a range has its first integer");
                vec![self.b.ins().iadd(first, k)]
            }
            Ty::Array(elem) => {
                let elem_leaves = leaves(elem, &self.file, &span)?;
                let stride = self.b.ins().iconst(types::I64, (8 * elem_leaves.len()) as i64);
                let offset = self.b.ins().imul(k, stride);
                let at = self.b.ins().iadd(buf.expect("an array has its buffer"), offset);
                let mut values = Vec::with_capacity(elem_leaves.len());
                for (j, leaf) in elem_leaves.iter().enumerate() {
                    let raw = self.b.ins().load(types::I64, MemFlagsData::trusted(), at, (8 * j) as i32);
                    values.push(from_word(&mut self.b, raw, leaf.t));
                }
                self.retain_values(elem, &values);
                values
            }
            Ty::Map(key, value) => {
                let (key_leaves, value_leaves) = (leaves(key, &self.file, &span)?, leaves(value, &self.file, &span)?);
                let key_info = self.info_of(key);
                let value_info = self.info_of(value);
                let (_, addr) = self.out_slot(key_leaves.len() + value_leaves.len());
                let map = source[0];
                self.call_helper(
                    "kachel_jit_map_item",
                    &[ptr, ptr, ptr, types::I64, ptr],
                    None,
                    &[key_info, value_info, map, k, addr],
                );
                let all: Vec<Leaf> = key_leaves.iter().chain(value_leaves.iter()).copied().collect();
                let words = self.read_back(addr, &all);
                let (key_words, value_words) = words.split_at(key_leaves.len());
                let parts = vec![key_words.to_vec(), value_words.to_vec()];
                self.aggregate(&span, &item_ty, parts)?
            }
            other => unreachable!("sema checks that a for loop iterates, found {other}"),
        };

        // The pattern binds what it names (retaining it); the item's own references are then released.
        let fail = self.b.create_block();
        self.pattern(pat, &item_ty, &item, fail)?;
        // The block the pattern matched in is ended first, so that the trap of the failure can be filled.
        let matched = self.b.create_block();
        self.b.ins().jump(matched, &[]);
        self.b.switch_to_block(fail);
        self.b.ins().trap(TrapCode::unwrap_user(1));
        self.b.seal_block(fail);
        self.b.switch_to_block(matched);
        self.b.seal_block(matched);
        self.release_values(&item_ty, &item);

        self.loops.push(Loop { cont: next, exit, mark: self.pending.len() });
        let out = self.expr(body)?;
        self.loops.pop();
        match out {
            Out::Value(values) => {
                self.release_values(&body.ty, &values);
                self.b.ins().jump(next, &[]);
            }
            Out::Unit => {
                self.b.ins().jump(next, &[]);
            }
            Out::Diverged => {}
        }

        self.b.switch_to_block(next);
        self.b.seal_block(next);
        let current = self.b.use_var(counter);
        let one = self.b.ins().iconst(types::I64, 1);
        let advanced = self.b.ins().iadd(current, one);
        self.b.def_var(counter, advanced);
        self.b.ins().jump(header, &[]);
        self.b.seal_block(header);

        self.b.switch_to_block(exit);
        self.b.seal_block(exit);
        self.release_values(&iter.ty, &source);
        self.pending.truncate(mark);
        Ok(Out::Unit)
    }
}
