//! Native code for small JSONata expressions over one *element* (the context item): field reads,
//! constants, captured variables, arithmetic, comparisons, `and` / `or` and unary minus.
//!
//! The semantics are those of `compile/ops.rs`. Every sub-expression is a dynamic value, a tag
//! (`TAG_*`) plus a payload word (the bits of an `f64`, a pointer, `0/1` for a boolean). Wherever
//! the closure code would raise an error, flatten an array, or go through a slow generic routine
//! (string ordering, deep equality of containers, non-finite numbers, a field holding an array, a
//! non-object context item, ...) the kernel **deopts** instead, and the caller reruns the Rust
//! code, so errors and results are exactly the closure path's.

use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::{
    types, AbiParam, Block, InstBuilder, MemFlagsData, SigRef, StackSlot, StackSlotData, StackSlotKind, UserFuncName,
    Value as C,
};
use cranelift_frontend::{FunctionBuilder, Variable};
use cranelift_module::{Linkage, Module};

use super::layout::*;
use super::{field_slow, Entry, FieldSlow, Jit};
use crate::ast::BinaryOp;
use crate::ir::{self, Cst, Kind, Loc};
use crate::runtime::shape::Symbol;
use crate::runtime::value::{flags, StrBox, Value};

/// Expressions the kernels can compile.
pub enum E {
    Num(f64),
    Bool(bool),
    Str(Box<[u8]>),
    /// field of the context item
    Field(Box<FieldSlow>),
    /// the context item itself
    Ctx,
    /// captured variable `vars[i]`
    Var(usize),
    /// field of an object held by captured variable `vars[i]` (`$i.price`)
    VarField(usize, Box<FieldSlow>),
    Neg(Box<E>),
    Bin(BinaryOp, Box<E>, Box<E>),
}

/// The variables an expression captures (frame hops and slot), in `E::Var` index order.
pub type VarList = Vec<(u32, u32)>;

/// Maps a variable reference (frame hops, slot) to its index in the kernel's variable array, or
/// `None` when the kernel cannot take it.
pub type VarMap<'m> = &'m mut dyn FnMut(u32, u32) -> Option<usize>;

/// A `VarMap` that collects distinct variables into `list` (at most [`MAX_VARS`]).
pub fn collect_vars(list: &mut VarList) -> impl FnMut(u32, u32) -> Option<usize> + '_ {
    move |hops, slot| {
        let key = (hops, slot);
        match list.iter().position(|v| *v == key) {
            Some(i) => Some(i),
            None if list.len() < MAX_VARS => {
                list.push(key);
                Some(list.len() - 1)
            }
            None => None,
        }
    }
}

pub const MAX_VARS: usize = 6;

impl E {
    /// Convert an IR node, or `None` when it uses anything outside the supported subset.
    pub fn from_node(n: &ir::Node, vars: VarMap<'_>, intern: &dyn Fn(&str) -> Symbol) -> Option<E> {
        if !n.preds.is_empty() || n.group.is_some() || n.keep_array || n.preds_tuple {
            return None;
        }
        Some(match &n.kind {
            Kind::Const(Cst::Num(x)) => E::Num(*x),
            Kind::Const(Cst::Bool(b)) => E::Bool(*b),
            Kind::Const(Cst::Str(s)) => E::Str(s.as_bytes().into()),
            Kind::Name(name) => E::Field(FieldSlow::new(intern(name), name)),
            Kind::Context => E::Ctx,
            // `$var.name`: a variable followed by a plain field name
            Kind::Path(p)
                if p.steps.len() == 2
                    && !p.keep_singleton
                    && !p.tuple_result
                    && p.group.is_none()
                    && p.first_tuple.is_none() =>
            {
                let plain = |st: &ir::Step| {
                    !st.tuple
                        && !st.consarray
                        && st.focus.is_none()
                        && st.index.is_none()
                        && st.ancestor.is_none()
                        && st.stages.is_empty()
                        && !st.in_tuple_scope
                };
                let (ir::StepNode::Expr(a), ir::StepNode::Expr(b)) = (&p.steps[0].node, &p.steps[1].node) else {
                    return None;
                };
                if !plain(&p.steps[0]) || !plain(&p.steps[1]) {
                    return None;
                }
                let plain_node =
                    |x: &ir::Node| x.preds.is_empty() && x.group.is_none() && !x.keep_array && !x.preds_tuple;
                match (&a.kind, &b.kind) {
                    (Kind::Var(Loc::Slot { hops, slot }), Kind::Name(name)) if plain_node(a) && plain_node(b) => {
                        E::VarField(vars(*hops, *slot)?, FieldSlow::new(intern(name), name))
                    }
                    _ => return None,
                }
            }
            // a one-step path of a plain name (`n` inside a predicate often arrives like this)
            Kind::Path(p)
                if p.steps.len() == 1
                    && !p.keep_singleton
                    && !p.tuple_result
                    && !p.first_is_var
                    && p.group.is_none()
                    && p.first_tuple.is_none() =>
            {
                let st = &p.steps[0];
                let plain = !st.tuple
                    && !st.consarray
                    && st.focus.is_none()
                    && st.index.is_none()
                    && st.ancestor.is_none()
                    && st.stages.is_empty()
                    && !st.in_tuple_scope;
                match &st.node {
                    ir::StepNode::Expr(e) if plain => {
                        return E::from_node(e, &mut *vars, intern).filter(|x| matches!(x, E::Field(_)))
                    }
                    _ => return None,
                }
            }
            Kind::Var(Loc::Slot { hops, slot }) => E::Var(vars(*hops, *slot)?),
            Kind::Block { frame_slots: None, exprs } if exprs.len() == 1 => {
                return E::from_node(&exprs[0], vars, intern)
            }
            Kind::Negate(x) => E::Neg(Box::new(E::from_node(x, &mut *vars, intern)?)),
            Kind::Binary { op, lhs, rhs } => {
                use BinaryOp::*;
                if !matches!(op, Add | Sub | Mul | Div | Mod | Eq | Ne | Lt | Le | Gt | Ge | And | Or) {
                    return None;
                }
                let l = E::from_node(lhs, &mut *vars, intern)?;
                let r = E::from_node(rhs, &mut *vars, intern)?;
                E::Bin(*op, Box::new(l), Box::new(r))
            }
            _ => return None,
        })
    }

    pub(crate) fn has_field(&self) -> bool {
        match self {
            E::Field(_) => true,
            E::Neg(x) => x.has_field(),
            E::Bin(_, l, r) => l.has_field() || r.has_field(),
            _ => false,
        }
    }

    /// Reads the context item (`Name` / `$`): not allowed in a lambda body, which has no element.
    pub fn uses_ctx(&self) -> bool {
        match self {
            E::Field(_) | E::Ctx => true,
            E::Neg(x) => x.uses_ctx(),
            E::Bin(_, l, r) => l.uses_ctx() || r.uses_ctx(),
            _ => false,
        }
    }

    /// Number of operations (used to decide whether a site is worth compiling).
    pub fn size(&self) -> usize {
        match self {
            E::Neg(x) => 1 + x.size(),
            E::Bin(_, l, r) => 1 + l.size() + r.size(),
            _ => 1,
        }
    }

    /// Text for `Expression::explain`; captured variables appear by kernel index (`v0`, `v1`, ...),
    /// not by name.
    pub fn describe(&self) -> String {
        match self {
            E::Num(x) => format!("{x}"),
            E::Bool(b) => format!("{b}"),
            E::Str(s) => format!("{:?}", String::from_utf8_lossy(s)),
            E::Field(f) => f.name.to_string(),
            E::Ctx => "$".into(),
            E::Var(i) => format!("v{i}"),
            E::VarField(i, f) => format!("v{i}.{}", f.name),
            E::Neg(x) => format!("-{}", x.describe()),
            E::Bin(op, l, r) => format!("({} {} {})", l.describe(), op.as_str(), r.describe()),
        }
    }
}

/// `t == TAG_ARRAY || t > TAG_OBJECT` as an `I8` boolean: a value the kernels never look into (an
/// array needs flattening; functions, regexes and foreign `serde_json` nodes have no native layout).
pub(crate) fn not_plain(b: &mut FunctionBuilder<'_>, t: C) -> C {
    let a = b.ins().icmp_imm_s(IntCC::Equal, t, TAG_ARRAY);
    let other = b.ins().icmp_imm_s(IntCC::UnsignedGreaterThan, t, TAG_OBJECT);
    b.ins().bor(a, other)
}

/// String equality of two `StrBox` values, for the case where neither side is a constant.
pub(crate) extern "C" fn str_eq(a: *const StrBox<'static>, b: *const StrBox<'static>) -> u64 {
    // SAFETY: both come from `Value::String` payloads read by generated code.
    unsafe { ((*a).as_str() == (*b).as_str()) as u64 }
}

/// Dynamic value in the generated code: tag (`I8`), payload (`I64`; booleans normalised to 0/1) and,
/// for string constants, their bytes.
#[derive(Clone, Copy)]
pub(crate) struct V<'e> {
    pub t: C,
    pub p: C,
    pub s: Option<&'e [u8]>,
}

/// What the expression is evaluated against.
#[derive(Clone, Copy)]
pub(crate) struct Elem {
    pub t: C,
    pub p: C,
    /// the `ObjectData` pointer when the element is an object (only valid if the expression reads fields)
    pub obj: C,
}

pub(crate) struct Em<'a, 'f> {
    pub b: &'a mut FunctionBuilder<'f>,
    pub mf: MemFlagsData,
    pub deopt: Block,
    pub vars: C,
    pub tmp: StackSlot,
    pub field_sig: SigRef,
    pub field_fn: C,
    pub streq_sig: SigRef,
    pub streq_fn: C,
}

impl<'a, 'f> Em<'a, 'f> {
    fn iconst(&mut self, ty: types::Type, v: i64) -> C {
        self.b.ins().iconst(ty, v)
    }

    fn tag_is(&mut self, t: C, tag: i64) -> C {
        self.b.ins().icmp_imm_s(IntCC::Equal, t, tag)
    }

    fn var(&mut self, ty: types::Type) -> Variable {
        self.b.declare_var(ty)
    }

    fn new_block(&mut self) -> Block {
        self.b.create_block()
    }

    /// `brif cond then else` where `cond` is an `I8` boolean.
    fn br(&mut self, cond: C, then: Block, els: Block) {
        self.b.ins().brif(cond, then, &[], els, &[]);
    }

    /// Tag and normalised payload of the `Value` stored at `addr`.
    pub fn load_val(&mut self, addr: C) -> (C, C) {
        let t = self.b.ins().load(types::I8, self.mf, addr, 0);
        let p8 = self.b.ins().load(types::I64, self.mf, addr, PAYLOAD);
        let bb = self.b.ins().load(types::I8, self.mf, addr, BOOL_PAYLOAD);
        let bb = self.b.ins().uextend(types::I64, bb);
        let isb = self.tag_is(t, TAG_BOOL);
        let p = self.b.ins().select(isb, bb, p8);
        (t, p)
    }

    /// Deopt if `t` is an array (a field or element holding one needs the generic flattening code)
    /// or any tag past `TAG_OBJECT` (functions, regexes, foreign `serde_json` nodes).
    fn deopt_if_array(&mut self, t: C) {
        let either = not_plain(self.b, t);
        let ok = self.new_block();
        self.br(either, self.deopt, ok);
        self.b.switch_to_block(ok);
    }

    fn field(&mut self, o: C, fs: &FieldSlow) -> V<'static> {
        let shape = self.b.ins().load(types::I64, self.mf, o, OBJ_SHAPE);
        let sid = self.b.ins().load(types::I32, self.mf, shape, shape_id_offset());
        let cache_addr = self.iconst(types::I64, fs.cache.word_ptr() as usize as i64);
        let cw = self.b.ins().load(types::I64, self.mf, cache_addr, 0);
        let hi = self.b.ins().ushr_imm_u(cw, 32);
        let hi32 = self.b.ins().ireduce(types::I32, hi);
        let slot = self.b.ins().band_imm_u(cw, 0xffff_ffff);
        let vlen = self.b.ins().load(types::I64, self.mf, o, OBJ_VALUES_LEN);
        let vptr = self.b.ins().load(types::I64, self.mf, o, OBJ_VALUES_PTR);
        let same = self.b.ins().icmp(IntCC::Equal, hi32, sid);
        let inb = self.b.ins().icmp(IntCC::UnsignedLessThan, slot, vlen);
        let hit = self.b.ins().band(same, inb);
        let (fast, slow, got) = (self.new_block(), self.new_block(), self.new_block());
        let (tv, pv) = (self.var(types::I8), self.var(types::I64));
        self.br(hit, fast, slow);

        self.b.switch_to_block(fast);
        let off = self.b.ins().ishl_imm_u(slot, 4);
        let addr = self.b.ins().iadd(vptr, off);
        let (t, p) = self.load_val(addr);
        self.b.def_var(tv, t);
        self.b.def_var(pv, p);
        self.b.ins().jump(got, &[]);

        self.b.switch_to_block(slow);
        let tmp = self.b.ins().stack_addr(types::I64, self.tmp, 0);
        let fsp = self.iconst(types::I64, fs as *const FieldSlow as usize as i64);
        self.b.ins().call_indirect(self.field_sig, self.field_fn, &[o, fsp, tmp]);
        let (t, p) = self.load_val(tmp);
        self.b.def_var(tv, t);
        self.b.def_var(pv, p);
        self.b.ins().jump(got, &[]);

        self.b.switch_to_block(got);
        let t = self.b.use_var(tv);
        let p = self.b.use_var(pv);
        self.deopt_if_array(t);
        V { t, p, s: None }
    }

    fn f64_of(&mut self, p: C) -> C {
        self.b.ins().bitcast(types::F64, MemFlagsData::new(), p)
    }

    fn bits_of(&mut self, x: C) -> C {
        self.b.ins().bitcast(types::I64, MemFlagsData::new(), x)
    }

    /// Deopt unless the `f64` is finite.
    fn require_finite(&mut self, x: C) {
        let ax = self.b.ins().fabs(x);
        let inf = self.b.ins().f64const(f64::INFINITY);
        let fin = self.b.ins().fcmp(FloatCC::LessThan, ax, inf);
        let ok = self.new_block();
        self.br(fin, ok, self.deopt);
        self.b.switch_to_block(ok);
    }

    /// Result of the expression as a dynamic value.
    pub fn eval<'e>(&mut self, e: &'e E, el: Elem) -> V<'e> {
        match e {
            E::Num(x) => {
                let t = self.iconst(types::I8, TAG_NUMBER);
                let p = self.iconst(types::I64, x.to_bits() as i64);
                V { t, p, s: None }
            }
            E::Bool(x) => {
                let t = self.iconst(types::I8, TAG_BOOL);
                let p = self.iconst(types::I64, *x as i64);
                V { t, p, s: None }
            }
            E::Str(s) => {
                let t = self.iconst(types::I8, TAG_STRING);
                let p = self.iconst(types::I64, 0);
                V { t, p, s: Some(s) }
            }
            E::Ctx => {
                self.deopt_if_array(el.t);
                V { t: el.t, p: el.p, s: None }
            }
            E::Field(fs) => {
                let v = self.field(el.obj, fs);
                V { t: v.t, p: v.p, s: None }
            }
            E::Var(i) => {
                let base = self.b.ins().iadd_imm_s(self.vars, (*i as i64) * VALUE_SIZE as i64);
                let (t, p) = self.load_val(base);
                self.deopt_if_array(t);
                V { t, p, s: None }
            }
            E::VarField(i, fs) => {
                let base = self.b.ins().iadd_imm_s(self.vars, (*i as i64) * VALUE_SIZE as i64);
                let t = self.b.ins().load(types::I8, self.mf, base, 0);
                let o = self.b.ins().load(types::I64, self.mf, base, PAYLOAD);
                let is_obj = self.tag_is(t, TAG_OBJECT);
                let go = self.new_block();
                self.br(is_obj, go, self.deopt);
                self.b.switch_to_block(go);
                let v = self.field(o, fs);
                V { t: v.t, p: v.p, s: None }
            }
            E::Neg(x) => {
                let v = self.eval(x, el);
                let (rt, rp) = (self.var(types::I8), self.var(types::I64));
                let (num, other, done) = (self.new_block(), self.new_block(), self.new_block());
                let isn = self.tag_is(v.t, TAG_NUMBER);
                self.br(isn, num, other);
                self.b.switch_to_block(num);
                let x = self.f64_of(v.p);
                self.require_finite(x);
                let nx = self.b.ins().fneg(x);
                let nb = self.bits_of(nx);
                let tn = self.iconst(types::I8, TAG_NUMBER);
                self.b.def_var(rt, tn);
                self.b.def_var(rp, nb);
                self.b.ins().jump(done, &[]);
                self.b.switch_to_block(other);
                let isu = self.tag_is(v.t, TAG_UNDEFINED);
                let und = self.new_block();
                self.br(isu, und, self.deopt);
                self.b.switch_to_block(und);
                let tu = self.iconst(types::I8, TAG_UNDEFINED);
                let z = self.iconst(types::I64, 0);
                self.b.def_var(rt, tu);
                self.b.def_var(rp, z);
                self.b.ins().jump(done, &[]);
                self.b.switch_to_block(done);
                V { t: self.b.use_var(rt), p: self.b.use_var(rp), s: None }
            }
            E::Bin(op, l, r) => self.binary(*op, l, r, el),
        }
    }

    fn binary<'e>(&mut self, op: BinaryOp, l: &'e E, r: &'e E, el: Elem) -> V<'e> {
        use BinaryOp::*;
        match op {
            And | Or => self.logic(op == And, l, r, el),
            Add | Sub | Mul | Div | Mod => {
                let lv = self.eval(l, el);
                let rv = self.eval(r, el);
                self.arith(op, lv, rv)
            }
            Eq | Ne => {
                let lv = self.eval(l, el);
                let rv = self.eval(r, el);
                self.equality(op == Ne, lv, rv)
            }
            _ => {
                let lv = self.eval(l, el);
                let rv = self.eval(r, el);
                self.ordering(op, lv, rv)
            }
        }
    }

    /// JSONata truthiness of a value as an `I8` boolean; deopts on containers.
    pub(crate) fn truthy(&mut self, v: V<'_>) -> C {
        let res = self.var(types::I8);
        let done = self.new_block();
        let (is_b, not_b, is_n, not_n, is_s, not_s, is_u, deopt_blk) = (
            self.new_block(),
            self.new_block(),
            self.new_block(),
            self.new_block(),
            self.new_block(),
            self.new_block(),
            self.new_block(),
            self.deopt,
        );
        let c = self.tag_is(v.t, TAG_BOOL);
        self.br(c, is_b, not_b);
        self.b.switch_to_block(is_b);
        let x = self.b.ins().icmp_imm_s(IntCC::NotEqual, v.p, 0);
        self.b.def_var(res, x);
        self.b.ins().jump(done, &[]);

        self.b.switch_to_block(not_b);
        let c = self.tag_is(v.t, TAG_NUMBER);
        self.br(c, is_n, not_n);
        self.b.switch_to_block(is_n);
        let f = self.f64_of(v.p);
        let z = self.b.ins().f64const(0.0);
        let x = self.b.ins().fcmp(FloatCC::OrderedNotEqual, f, z);
        self.b.def_var(res, x);
        self.b.ins().jump(done, &[]);

        self.b.switch_to_block(not_n);
        let c = self.tag_is(v.t, TAG_STRING);
        self.br(c, is_s, not_s);
        self.b.switch_to_block(is_s);
        let x = match v.s {
            Some(s) => self.iconst(types::I8, !s.is_empty() as i64),
            None => {
                let len = self.b.ins().load(types::I64, self.mf, v.p, STR_LEN);
                self.b.ins().icmp_imm_s(IntCC::NotEqual, len, 0)
            }
        };
        self.b.def_var(res, x);
        self.b.ins().jump(done, &[]);

        self.b.switch_to_block(not_s);
        let cu = self.tag_is(v.t, TAG_UNDEFINED);
        let cn = self.tag_is(v.t, TAG_NULL);
        let either = self.b.ins().bor(cu, cn);
        self.br(either, is_u, deopt_blk);
        self.b.switch_to_block(is_u);
        let f = self.iconst(types::I8, 0);
        self.b.def_var(res, f);
        self.b.ins().jump(done, &[]);

        self.b.switch_to_block(done);
        self.b.use_var(res)
    }

    fn logic<'e>(&mut self, is_and: bool, l: &'e E, r: &'e E, el: Elem) -> V<'e> {
        let res = self.var(types::I64);
        let done = self.new_block();
        let lv = self.eval(l, el);
        let lb = self.truthy(lv);
        let (short, rhs) = (self.new_block(), self.new_block());
        // `and` stops on false, `or` on true
        if is_and {
            self.br(lb, rhs, short);
        } else {
            self.br(lb, short, rhs);
        }
        self.b.switch_to_block(short);
        let v = self.iconst(types::I64, if is_and { 0 } else { 1 });
        self.b.def_var(res, v);
        self.b.ins().jump(done, &[]);
        self.b.switch_to_block(rhs);
        let rv = self.eval(r, el);
        let rb = self.truthy(rv);
        let x = self.b.ins().uextend(types::I64, rb);
        self.b.def_var(res, x);
        self.b.ins().jump(done, &[]);
        self.b.switch_to_block(done);
        let t = self.iconst(types::I8, TAG_BOOL);
        V { t, p: self.b.use_var(res), s: None }
    }

    fn arith<'e>(&mut self, op: BinaryOp, l: V<'e>, r: V<'e>) -> V<'e> {
        use BinaryOp::*;
        let (rt, rp) = (self.var(types::I8), self.var(types::I64));
        let (both, other, done) = (self.new_block(), self.new_block(), self.new_block());
        let ln = self.tag_is(l.t, TAG_NUMBER);
        let rn = self.tag_is(r.t, TAG_NUMBER);
        let bn = self.b.ins().band(ln, rn);
        self.br(bn, both, other);

        self.b.switch_to_block(both);
        let x = self.f64_of(l.p);
        let y = self.f64_of(r.p);
        self.require_finite(x);
        self.require_finite(y);
        let z = match op {
            Add => self.b.ins().fadd(x, y),
            Sub => self.b.ins().fsub(x, y),
            Mul => self.b.ins().fmul(x, y),
            Div => self.b.ins().fdiv(x, y),
            _ => self.js_rem(x, y, l.p),
        };
        let zb = self.bits_of(z);
        let tn = self.iconst(types::I8, TAG_NUMBER);
        self.b.def_var(rt, tn);
        self.b.def_var(rp, zb);
        self.b.ins().jump(done, &[]);

        // an undefined operand (the other being a number or undefined too) gives undefined
        self.b.switch_to_block(other);
        let lu = self.tag_is(l.t, TAG_UNDEFINED);
        let ru = self.tag_is(r.t, TAG_UNDEFINED);
        let l_ok = self.b.ins().bor(ln, lu);
        let r_ok = self.b.ins().bor(rn, ru);
        let any_u = self.b.ins().bor(lu, ru);
        let both_ok = self.b.ins().band(l_ok, r_ok);
        let ok = self.b.ins().band(any_u, both_ok);
        let und = self.new_block();
        self.br(ok, und, self.deopt);
        self.b.switch_to_block(und);
        let tu = self.iconst(types::I8, TAG_UNDEFINED);
        let z = self.iconst(types::I64, 0);
        self.b.def_var(rt, tu);
        self.b.def_var(rp, z);
        self.b.ins().jump(done, &[]);

        self.b.switch_to_block(done);
        V { t: self.b.use_var(rt), p: self.b.use_var(rp), s: None }
    }

    /// JS `%` for integer operands below 2^53 (the sign follows the dividend, `-0` for a negative
    /// dividend with no remainder); anything else deopts.
    fn js_rem(&mut self, x: C, y: C, xbits: C) -> C {
        let lim = self.b.ins().f64const(9007199254740992.0);
        let ax = self.b.ins().fabs(x);
        let ay = self.b.ins().fabs(y);
        let c1 = self.b.ins().fcmp(FloatCC::LessThan, ax, lim);
        let c2 = self.b.ins().fcmp(FloatCC::LessThan, ay, lim);
        let zero = self.b.ins().f64const(0.0);
        let c3 = self.b.ins().fcmp(FloatCC::NotEqual, y, zero);
        let xi = self.b.ins().fcvt_to_sint_sat(types::I64, x);
        let yi = self.b.ins().fcvt_to_sint_sat(types::I64, y);
        let xr = self.b.ins().fcvt_from_sint(types::F64, xi);
        let yr = self.b.ins().fcvt_from_sint(types::F64, yi);
        let c4 = self.b.ins().fcmp(FloatCC::Equal, xr, x);
        let c5 = self.b.ins().fcmp(FloatCC::Equal, yr, y);
        let mut ok = self.b.ins().band(c1, c2);
        for c in [c3, c4, c5] {
            ok = self.b.ins().band(ok, c);
        }
        let go = self.new_block();
        self.br(ok, go, self.deopt);
        self.b.switch_to_block(go);
        let ri = self.b.ins().srem(xi, yi);
        let rf = self.b.ins().fcvt_from_sint(types::F64, ri);
        // a zero remainder of a negative dividend is -0
        let rz = self.b.ins().icmp_imm_s(IntCC::Equal, ri, 0);
        let neg = self.b.ins().icmp_imm_s(IntCC::SignedLessThan, xbits, 0);
        let negz = self.b.ins().band(rz, neg);
        let mz = self.b.ins().f64const(-0.0);
        self.b.ins().select(negz, mz, rf)
    }

    /// `=` / `!=`: defined as in `ops::binary` (undefined on either side gives `false` for both).
    fn equality<'e>(&mut self, ne: bool, l: V<'e>, r: V<'e>) -> V<'e> {
        let res = self.var(types::I64);
        let done = self.new_block();
        let flip = |em: &mut Self, c: C| -> C {
            // c is an I8 boolean: result word is c (Eq) or !c (Ne)
            let w = em.b.ins().uextend(types::I64, c);
            if ne {
                em.b.ins().bxor_imm_u(w, 1)
            } else {
                w
            }
        };
        let (undef, chk_num, num, chk_str, strb, chk_bool, boolb, chk_sc, sc) = (
            self.new_block(),
            self.new_block(),
            self.new_block(),
            self.new_block(),
            self.new_block(),
            self.new_block(),
            self.new_block(),
            self.new_block(),
            self.new_block(),
        );
        let lu = self.tag_is(l.t, TAG_UNDEFINED);
        let ru = self.tag_is(r.t, TAG_UNDEFINED);
        let anyu = self.b.ins().bor(lu, ru);
        self.br(anyu, undef, chk_num);
        self.b.switch_to_block(undef);
        let z = self.iconst(types::I64, 0);
        self.b.def_var(res, z);
        self.b.ins().jump(done, &[]);

        self.b.switch_to_block(chk_num);
        let ln = self.tag_is(l.t, TAG_NUMBER);
        let rn = self.tag_is(r.t, TAG_NUMBER);
        let bn = self.b.ins().band(ln, rn);
        self.br(bn, num, chk_str);
        self.b.switch_to_block(num);
        let x = self.f64_of(l.p);
        let y = self.f64_of(r.p);
        let c = self.b.ins().fcmp(FloatCC::Equal, x, y);
        let w = flip(self, c);
        self.b.def_var(res, w);
        self.b.ins().jump(done, &[]);

        self.b.switch_to_block(chk_str);
        let ls = self.tag_is(l.t, TAG_STRING);
        let rs = self.tag_is(r.t, TAG_STRING);
        let bs = self.b.ins().band(ls, rs);
        self.br(bs, strb, chk_bool);
        self.b.switch_to_block(strb);
        let c = self.string_eq(l, r);
        let w = flip(self, c);
        self.b.def_var(res, w);
        self.b.ins().jump(done, &[]);

        self.b.switch_to_block(chk_bool);
        let lb = self.tag_is(l.t, TAG_BOOL);
        let rb = self.tag_is(r.t, TAG_BOOL);
        let bb = self.b.ins().band(lb, rb);
        self.br(bb, boolb, chk_sc);
        self.b.switch_to_block(boolb);
        let c = self.b.ins().icmp(IntCC::Equal, l.p, r.p);
        let w = flip(self, c);
        self.b.def_var(res, w);
        self.b.ins().jump(done, &[]);

        // two scalars of different kinds are never equal; null equals null; containers deopt
        self.b.switch_to_block(chk_sc);
        let l_sc = self.b.ins().icmp_imm_s(IntCC::UnsignedLessThanOrEqual, l.t, TAG_STRING);
        let r_sc = self.b.ins().icmp_imm_s(IntCC::UnsignedLessThanOrEqual, r.t, TAG_STRING);
        let both_sc = self.b.ins().band(l_sc, r_sc);
        self.br(both_sc, sc, self.deopt);
        self.b.switch_to_block(sc);
        let same = self.b.ins().icmp(IntCC::Equal, l.t, r.t);
        let w = flip(self, same);
        self.b.def_var(res, w);
        self.b.ins().jump(done, &[]);

        self.b.switch_to_block(done);
        let t = self.iconst(types::I8, TAG_BOOL);
        V { t, p: self.b.use_var(res), s: None }
    }

    /// Equality of two strings (tags already checked), as an `I8` boolean.
    fn string_eq(&mut self, l: V<'_>, r: V<'_>) -> C {
        match (l.s, r.s) {
            (Some(a), Some(b)) => self.iconst(types::I8, (a == b) as i64),
            (None, Some(k)) | (Some(k), None) => {
                let dynv = if l.s.is_some() { r } else { l };
                self.str_eq_const(dynv.p, k)
            }
            (None, None) => {
                let call = self.b.ins().call_indirect(self.streq_sig, self.streq_fn, &[l.p, r.p]);
                let w = self.b.inst_results(call)[0];
                self.b.ins().icmp_imm_s(IntCC::NotEqual, w, 0)
            }
        }
    }

    /// The `StrBox` at `p` equals the constant bytes `k`.
    fn str_eq_const(&mut self, p: C, k: &[u8]) -> C {
        let res = self.var(types::I8);
        let (cmp, nope, done) = (self.new_block(), self.new_block(), self.new_block());
        let len = self.b.ins().load(types::I64, self.mf, p, STR_LEN);
        let same_len = self.b.ins().icmp_imm_s(IntCC::Equal, len, k.len() as i64);
        self.br(same_len, cmp, nope);
        self.b.switch_to_block(nope);
        let f = self.iconst(types::I8, 0);
        self.b.def_var(res, f);
        self.b.ins().jump(done, &[]);
        self.b.switch_to_block(cmp);
        let eq = if k.is_empty() {
            self.iconst(types::I8, 1)
        } else {
            let ptr = self.b.ins().load(types::I64, self.mf, p, STR_PTR);
            let un = MemFlagsData::new().with_notrap();
            let mut diff = self.iconst(types::I64, 0);
            if k.len() >= 8 {
                let mut off = 0;
                while off + 8 <= k.len() {
                    // native byte order: the word is compared with a native-order load
                    let w = u64::from_ne_bytes(k[off..off + 8].try_into().unwrap());
                    let got = self.b.ins().load(types::I64, un, ptr, off as i32);
                    let x = self.b.ins().bxor_imm_u(got, w as i64);
                    diff = self.b.ins().bor(diff, x);
                    off += 8;
                }
                if off < k.len() {
                    // overlapping final word (the string is known to be long enough)
                    let o = k.len() - 8;
                    let w = u64::from_ne_bytes(k[o..o + 8].try_into().unwrap());
                    let got = self.b.ins().load(types::I64, un, ptr, o as i32);
                    let x = self.b.ins().bxor_imm_u(got, w as i64);
                    diff = self.b.ins().bor(diff, x);
                }
            } else {
                for (i, byte) in k.iter().enumerate() {
                    let got = self.b.ins().load(types::I8, un, ptr, i as i32);
                    let got = self.b.ins().uextend(types::I64, got);
                    let x = self.b.ins().bxor_imm_u(got, *byte as i64);
                    diff = self.b.ins().bor(diff, x);
                }
            }
            self.b.ins().icmp_imm_s(IntCC::Equal, diff, 0)
        };
        self.b.def_var(res, eq);
        self.b.ins().jump(done, &[]);
        self.b.switch_to_block(done);
        self.b.use_var(res)
    }

    /// `<` `<=` `>` `>=`: numbers compare natively; an undefined side gives undefined; string
    /// ordering and every error case deopt.
    fn ordering<'e>(&mut self, op: BinaryOp, l: V<'e>, r: V<'e>) -> V<'e> {
        use BinaryOp::*;
        let (rt, rp) = (self.var(types::I8), self.var(types::I64));
        let (nums, other, done) = (self.new_block(), self.new_block(), self.new_block());
        let ln = self.tag_is(l.t, TAG_NUMBER);
        let rn = self.tag_is(r.t, TAG_NUMBER);
        let bn = self.b.ins().band(ln, rn);
        self.br(bn, nums, other);

        self.b.switch_to_block(nums);
        let x = self.f64_of(l.p);
        let y = self.f64_of(r.p);
        let cc = match op {
            Lt => FloatCC::LessThan,
            Le => FloatCC::LessThanOrEqual,
            Gt => FloatCC::GreaterThan,
            _ => FloatCC::GreaterThanOrEqual,
        };
        let c = self.b.ins().fcmp(cc, x, y);
        let w = self.b.ins().uextend(types::I64, c);
        let tb = self.iconst(types::I8, TAG_BOOL);
        self.b.def_var(rt, tb);
        self.b.def_var(rp, w);
        self.b.ins().jump(done, &[]);

        self.b.switch_to_block(other);
        let lu = self.tag_is(l.t, TAG_UNDEFINED);
        let ru = self.tag_is(r.t, TAG_UNDEFINED);
        let ls = self.tag_is(l.t, TAG_STRING);
        let rs = self.tag_is(r.t, TAG_STRING);
        let l_ok = self.b.ins().bor(lu, ln);
        let l_ok = self.b.ins().bor(l_ok, ls);
        let r_ok = self.b.ins().bor(ru, rn);
        let r_ok = self.b.ins().bor(r_ok, rs);
        let any_u = self.b.ins().bor(lu, ru);
        let both_ok = self.b.ins().band(l_ok, r_ok);
        let ok = self.b.ins().band(any_u, both_ok);
        let und = self.new_block();
        self.br(ok, und, self.deopt);
        self.b.switch_to_block(und);
        let tu = self.iconst(types::I8, TAG_UNDEFINED);
        let z = self.iconst(types::I64, 0);
        self.b.def_var(rt, tu);
        self.b.def_var(rp, z);
        self.b.ins().jump(done, &[]);

        self.b.switch_to_block(done);
        V { t: self.b.use_var(rt), p: self.b.use_var(rp), s: None }
    }
}

// ---------------------------------------------------------------------------------------------
// kernel scaffolding shared by the loop kernels
// ---------------------------------------------------------------------------------------------

/// Everything a loop kernel needs besides its own loop: the function builder wired with the helper
/// signatures, the deopt block and the shared stack slot.
pub(crate) fn with_emitter<R>(
    jit: &Jit,
    name: &str,
    nparams: usize,
    build: impl FnOnce(&mut Em<'_, '_>, &[C], Block) -> R,
) -> Option<Entry> {
    jit.define(|module, ctx, fctx, id| {
        let mut sig = module.make_signature();
        for _ in 0..nparams {
            sig.params.push(AbiParam::new(types::I64));
        }
        sig.returns.push(AbiParam::new(types::I32));
        let fid = match module.declare_function(&format!("{name}{id}"), Linkage::Local, &sig) {
            Ok(f) => f,
            Err(e) => {
                super::debug(format_args!("declare_function failed: {e:?}"));
                return None;
            }
        };
        ctx.func.signature = sig;
        ctx.func.name = UserFuncName::user(0, fid.as_u32());
        let fcfg = module.isa().frontend_config();
        {
            let mut field_sig = module.make_signature();
            for _ in 0..3 {
                field_sig.params.push(AbiParam::new(types::I64));
            }
            let mut streq_sig = module.make_signature();
            streq_sig.params.push(AbiParam::new(types::I64));
            streq_sig.params.push(AbiParam::new(types::I64));
            streq_sig.returns.push(AbiParam::new(types::I64));
            let mut b = FunctionBuilder::new(&mut ctx.func, fctx);
            let field_sig = b.import_signature(field_sig);
            let streq_sig = b.import_signature(streq_sig);
            let entry = b.create_block();
            b.append_block_params_for_function_params(entry);
            b.switch_to_block(entry);
            let params: Vec<C> = b.block_params(entry).to_vec();
            let deopt = b.create_block();
            let tmp = b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 16, 3));
            let field_fn = b.ins().iconst(types::I64, field_slow as *const () as usize as i64);
            let streq_fn = b.ins().iconst(types::I64, str_eq as *const () as usize as i64);
            let vars = params.get(1).copied().unwrap_or(field_fn);
            {
                let mut em = Em {
                    b: &mut b,
                    mf: MemFlagsData::trusted(),
                    deopt,
                    vars,
                    tmp,
                    field_sig,
                    field_fn,
                    streq_sig,
                    streq_fn,
                };
                build(&mut em, &params, deopt);
            }
            b.switch_to_block(deopt);
            let one = b.ins().iconst(types::I32, 1);
            b.ins().return_(&[one]);
            b.seal_all_blocks();
            b.finalize(fcfg);
        }
        if let Err(e) = module.define_function(fid, ctx) {
            super::debug(format_args!("define_function failed: {e:?}"));
            module.clear_context(ctx);
            return None;
        }
        super::debug(format_args!(
            "{name}{id}: {} bytes of code",
            ctx.compiled_code().map_or(0, |c| c.code_info().total_size)
        ));
        module.clear_context(ctx);
        // finalized with the expression's other kernels by `Jit::finish`
        Some(fid)
    })
}

// ---------------------------------------------------------------------------------------------
// counting filter: `$count(x[pred])`, `$exists(x[pred])`
// ---------------------------------------------------------------------------------------------

pub type FilterFn = unsafe extern "C" fn(*const Value<'static>, *const Value<'static>, *mut u64) -> u32;

pub struct FilterKernel {
    /// Late-bound: set when the expression's code is finalized ([`Jit::finish`]).
    f: Entry,
    pub vars: VarList,
    _pred: E,
}

impl FilterKernel {
    /// Count the elements of the root value for which `pred` is true.
    pub fn build(jit: &Jit, pred: E, vars: VarList, what: &str) -> Option<FilterKernel> {
        // a predicate that does not read the element is constant per element: nothing to gain
        if pred.size() < 2 || !pred.uses_ctx() {
            return None;
        }
        let needs_obj = pred.has_field();
        let desc = pred.describe();
        let p = with_emitter(jit, "filter", 3, |em, params, _deopt| {
            let (root, outp) = (params[0], params[2]);
            let mf = em.mf;
            let count = em.b.declare_var(types::I64);
            let (cur, end) = (em.b.declare_var(types::I64), em.b.declare_var(types::I64));
            let z = em.b.ins().iconst(types::I64, 0);
            em.b.def_var(count, z);
            let (root_arr, root_one, lp, body, ok) = (
                em.b.create_block(),
                em.b.create_block(),
                em.b.create_block(),
                em.b.create_block(),
                em.b.create_block(),
            );
            let t = em.b.ins().load(types::I8, mf, root, 0);
            let is_arr = em.b.ins().icmp_imm_s(IntCC::Equal, t, TAG_ARRAY);
            let not_arr = em.b.create_block();
            em.b.ins().brif(is_arr, root_arr, &[], not_arr, &[]);

            em.b.switch_to_block(root_arr);
            let a = em.b.ins().load(types::I64, mf, root, PAYLOAD);
            let fl = em.b.ins().load(types::I8, mf, a, ARRAY_FLAGS);
            let bad = em.b.ins().band_imm_u(fl, flags::TUPLE as i64);
            let ra2 = em.b.create_block();
            em.b.ins().brif(bad, em.deopt, &[], ra2, &[]);
            em.b.switch_to_block(ra2);
            let ip = em.b.ins().load(types::I64, mf, a, ARRAY_ITEMS_PTR);
            let len = em.b.ins().load(types::I64, mf, a, ARRAY_ITEMS_LEN);
            let bytes = em.b.ins().ishl_imm_u(len, 4);
            let e = em.b.ins().iadd(ip, bytes);
            em.b.def_var(cur, ip);
            em.b.def_var(end, e);
            em.b.ins().jump(lp, &[]);

            // a single native scalar or object; an undefined root, functions, regexes and foreign
            // `serde_json` nodes (a foreign array is many items) are the generic code's business
            em.b.switch_to_block(not_arr);
            let isu = em.b.ins().icmp_imm_s(IntCC::Equal, t, TAG_UNDEFINED);
            let other = em.b.ins().icmp_imm_s(IntCC::UnsignedGreaterThan, t, TAG_OBJECT);
            let bad = em.b.ins().bor(isu, other);
            em.b.ins().brif(bad, em.deopt, &[], root_one, &[]);
            em.b.switch_to_block(root_one);
            let e = em.b.ins().iadd_imm_s(root, VALUE_SIZE as i64);
            em.b.def_var(cur, root);
            em.b.def_var(end, e);
            em.b.ins().jump(lp, &[]);

            em.b.switch_to_block(lp);
            let c = em.b.use_var(cur);
            let en = em.b.use_var(end);
            let done = em.b.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, c, en);
            em.b.ins().brif(done, ok, &[], body, &[]);

            em.b.switch_to_block(body);
            let addr = em.b.use_var(cur);
            let next = em.b.ins().iadd_imm_s(addr, VALUE_SIZE as i64);
            em.b.def_var(cur, next);
            let (et, ep) = em.load_val(addr);
            let obj = if needs_obj {
                let is_obj = em.b.ins().icmp_imm_s(IntCC::Equal, et, TAG_OBJECT);
                let go = em.b.create_block();
                em.b.ins().brif(is_obj, go, &[], em.deopt, &[]);
                em.b.switch_to_block(go);
                ep
            } else {
                ep
            };
            let v = em.eval(&pred, Elem { t: et, p: ep, obj });
            // Bool(true) counts, Bool(false) / Undefined do not, anything else deopts
            let is_b = em.b.ins().icmp_imm_s(IntCC::Equal, v.t, TAG_BOOL);
            let is_u = em.b.ins().icmp_imm_s(IntCC::Equal, v.t, TAG_UNDEFINED);
            let okv = em.b.ins().bor(is_b, is_u);
            let good = em.b.create_block();
            em.b.ins().brif(okv, good, &[], em.deopt, &[]);
            em.b.switch_to_block(good);
            let zero64 = em.b.ins().iconst(types::I64, 0);
            let hit = em.b.ins().select(is_b, v.p, zero64);
            let n = em.b.use_var(count);
            let n2 = em.b.ins().iadd(n, hit);
            em.b.def_var(count, n2);
            em.b.ins().jump(lp, &[]);

            em.b.switch_to_block(ok);
            let n = em.b.use_var(count);
            em.b.ins().store(mf, n, outp, 0);
            let zero = em.b.ins().iconst(types::I32, 0);
            em.b.ins().return_(&[zero]);
        })?;
        jit.note(format!("{what}[{desc}]"));
        Some(FilterKernel { f: p, vars, _pred: pred })
    }

    /// `None` = deopt. `vars` holds the captured variables in `self.vars` order.
    #[inline]
    pub fn run(&self, root: Value<'_>, vars: &[Value<'_>]) -> Option<u64> {
        // the kernel reads `vars[i]` for every captured variable
        assert!(vars.len() >= self.vars.len());
        // not finalized (finalization failed): deopt
        let p = self.f.get()?;
        // SAFETY: generated with exactly this signature and finalized.
        let f = unsafe { std::mem::transmute::<*const u8, FilterFn>(p) };
        let mut out = 0u64;
        // SAFETY: the kernel only reads `root`, its object graph and `vars`.
        let st = unsafe {
            f(&root as *const Value<'_> as *const Value<'static>, vars.as_ptr() as *const Value<'static>, &mut out)
        };
        if st == 0 {
            Some(out)
        } else {
            None
        }
    }
}
