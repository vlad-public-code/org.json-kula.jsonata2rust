//! Fused aggregates (SPEC D9): `$count`/`$exists` over a filtered array and
//! `$sum`/`$max`/`$min`/`$average`/`$count` over a chain of plain field names
//! (`$var.field`, `items.price`, `Account.Order.Product.Price`), computed in one loop without
//! building the intermediate sequence.
//!
//! Only the plain cases are fused: arrays of objects, finite numbers at the end of the chain (any
//! defined non-array value for `$count`), a predicate that yields `Bool` or `Undefined`, and for
//! `$count` a filter that does not keep exactly one item that is an array (that result is the
//! array itself, whose items `$count` counts). Anything else returns `None` and the call runs the
//! generic code, so results and error codes are unchanged.

use crate::error::Result;
use crate::ir::{self, Kind, Loc, Node};
use crate::runtime::arena::Arena;
use crate::runtime::ctx::Ctx;
use crate::runtime::lambda::is_unbound;
use crate::runtime::shape::{FieldCache, Symbol};
use crate::runtime::value::{flags, NativeFn, Value};

use super::{Code, Compiler, Fr};

#[derive(Clone, Copy, PartialEq)]
enum Agg {
    Count,
    Exists,
    Sum,
    Max,
    Min,
    Avg,
}

/// Where a chain starts.
enum Root {
    /// the context item
    Input,
    /// a variable slot (may hold the unbound marker, then the generic code decides)
    Var { hops: u32, slot: u32 },
}

struct Field {
    name: Box<str>,
    sym: Symbol,
    cache: FieldCache,
}

enum Src {
    /// `$var[pred]`, `field[pred]`: the elements of the array that the predicate accepts
    Filter { root: Root, field: Option<Field>, pred: Code },
    /// `a.b.c`: the values at the end of a chain of plain names
    Chain { root: Root, names: Vec<Field> },
    /// `a.b.(expr)`: only evaluated natively (`chain_jit`); a deopt leaves it to the generic code
    #[cfg(feature = "cranelift")]
    ChainExpr { root: Root },
}

pub struct Fused {
    agg: Agg,
    src: Src,
    /// Native version of a chain aggregate (`CompileOptions::with_cranelift(true)`); a deopt falls back to `src`.
    #[cfg(feature = "cranelift")]
    chain_jit: Option<crate::jit::ChainKernel>,
    /// Native version of a counting filter.
    #[cfg(feature = "cranelift")]
    filter_jit: Option<crate::jit::FilterKernel>,
}

fn plain_step(s: &ir::Step) -> bool {
    !s.tuple
        && !s.consarray
        && s.focus.is_none()
        && s.index.is_none()
        && s.ancestor.is_none()
        && s.stages.is_empty()
        && !s.in_tuple_scope
}

fn node_plain(x: &Node) -> bool {
    !x.keep_array && x.preds.is_empty() && x.group.is_none()
}

/// A path that is only plain field names, optionally after a variable: its root and names.
fn name_chain(n: &Node) -> Option<(Root, Vec<&str>)> {
    if !node_plain(n) {
        return None;
    }
    if let Kind::Name(name) = &n.kind {
        return Some((Root::Input, vec![name.as_str()]));
    }
    let Kind::Path(p) = &n.kind else { return None };
    if p.keep_singleton || p.tuple_result || p.group.is_some() || p.first_tuple.is_some() || p.steps.is_empty() {
        return None;
    }
    let mut root = Root::Input;
    let mut names = Vec::new();
    for (i, s) in p.steps.iter().enumerate() {
        let ir::StepNode::Expr(e) = &s.node else { return None };
        if !plain_step(s) || !node_plain(e) {
            return None;
        }
        match &e.kind {
            Kind::Var(Loc::Slot { hops, slot }) | Kind::VarUnbound { hops, slot, .. } if i == 0 => {
                root = Root::Var { hops: *hops, slot: *slot };
            }
            Kind::Name(name) => names.push(name.as_str()),
            _ => return None,
        }
    }
    if names.is_empty() {
        return None;
    }
    Some((root, names))
}

/// `a.b.(expr)`: plain names followed by one parenthesised expression (root, names, the expression).
#[cfg(feature = "cranelift")]
fn expr_chain(n: &Node) -> Option<(Root, Vec<&str>, &Node)> {
    if !node_plain(n) {
        return None;
    }
    let Kind::Path(p) = &n.kind else { return None };
    if p.keep_singleton || p.tuple_result || p.group.is_some() || p.first_tuple.is_some() || p.steps.len() < 2 {
        return None;
    }
    let mut root = Root::Input;
    let mut names = Vec::new();
    let mut leaf = None;
    let last = p.steps.len() - 1;
    for (i, s) in p.steps.iter().enumerate() {
        let ir::StepNode::Expr(e) = &s.node else { return None };
        if !plain_step(s) || !node_plain(e) {
            return None;
        }
        match &e.kind {
            Kind::Var(Loc::Slot { hops, slot }) | Kind::VarUnbound { hops, slot, .. } if i == 0 => {
                root = Root::Var { hops: *hops, slot: *slot };
            }
            Kind::Name(name) if i < last => names.push(name.as_str()),
            Kind::Block { frame_slots: None, exprs } if i == last && exprs.len() == 1 => leaf = Some(&exprs[0]),
            _ => return None,
        }
    }
    if names.is_empty() {
        return None;
    }
    Some((root, names, leaf?))
}

/// The field name when `n` is just a plain name (`price`), for inline reads.
pub(super) fn plain_name_key(n: &Node) -> Option<&str> {
    match name_chain(n)? {
        (Root::Input, names) if names.len() == 1 => Some(names[0]),
        _ => None,
    }
}

/// `$var.name` with nothing else attached: the slot and the field name.
pub(super) fn var_field_parts(n: &Node) -> Option<(u32, u32, &str)> {
    match name_chain(n)? {
        (Root::Var { hops, slot }, names) if names.len() == 1 => Some((hops, slot, names[0])),
        _ => None,
    }
}

pub(super) const MAX_FUSE_NESTING: u32 = 4;

impl Compiler {
    fn field(&self, name: &str) -> Field {
        Field { name: name.into(), sym: self.engine.intern(name), cache: FieldCache::new() }
    }

    /// A fused plan for a call of built-in `f` with exactly these arguments, if one applies.
    /// The predicate of a fused `$count/$exists(x[pred])` is compiled a second time (the call's
    /// argument code has its own copy); `$count`/`$exists` calls nested deeper than
    /// [`MAX_FUSE_NESTING`] in each other are not fused, which keeps compile time linear for
    /// `$count(a[$count(b[...])])` chains (`CallCode::build` maintains `fuse_nesting`).
    pub(super) fn fused_call(&self, f: &NativeFn, args: &[Node]) -> Result<Option<Fused>> {
        if !self.fast || self.limits.any() || args.len() != 1 || !super::eval::is_builtin(f) {
            return Ok(None);
        }
        let agg = match f.name {
            "count" => Agg::Count,
            "exists" => Agg::Exists,
            "sum" => Agg::Sum,
            "max" => Agg::Max,
            "min" => Agg::Min,
            "average" => Agg::Avg,
            _ => return Ok(None),
        };
        let a = &args[0];
        if matches!(agg, Agg::Count | Agg::Exists) && self.fuse_nesting.get() <= MAX_FUSE_NESTING {
            if let Some((root, field, pred)) = self.filter_source(a) {
                #[cfg(feature = "cranelift")]
                let filter_jit = self.pool.jit.as_ref().and_then(|j| {
                    let mut vars = Vec::new();
                    let e =
                        crate::jit::expr::E::from_node(pred, &mut crate::jit::expr::collect_vars(&mut vars), &|n| {
                            self.engine.intern(n)
                        });
                    if e.is_none() {
                        crate::jit::debug(format_args!("filter predicate not supported: {pred:?}"));
                    }
                    let e = e?;
                    crate::jit::FilterKernel::build(j, e, vars, if agg == Agg::Exists { "Exists" } else { "Count" })
                });
                let pred = self.node(pred)?;
                return Ok(Some(Fused {
                    agg,
                    src: Src::Filter { root, field, pred },
                    #[cfg(feature = "cranelift")]
                    chain_jit: None,
                    #[cfg(feature = "cranelift")]
                    filter_jit,
                }));
            }
        }
        if agg != Agg::Exists {
            if let Some((root, names)) = name_chain(a) {
                #[cfg(feature = "cranelift")]
                let chain_jit = self.pool.jit.as_ref().and_then(|j| {
                    let kind = match agg {
                        Agg::Count => crate::jit::AggKind::Count,
                        Agg::Sum => crate::jit::AggKind::Sum,
                        Agg::Max => crate::jit::AggKind::Max,
                        Agg::Min => crate::jit::AggKind::Min,
                        Agg::Avg => crate::jit::AggKind::Avg,
                        Agg::Exists => return None,
                    };
                    let syms: Vec<(Symbol, &str)> = names.iter().map(|n| (self.engine.intern(n), *n)).collect();
                    crate::jit::ChainKernel::build(j, kind, &syms)
                });
                let names = names.into_iter().map(|n| self.field(n)).collect();
                return Ok(Some(Fused {
                    agg,
                    src: Src::Chain { root, names },
                    #[cfg(feature = "cranelift")]
                    chain_jit,
                    #[cfg(feature = "cranelift")]
                    filter_jit: None,
                }));
            }
        }
        #[cfg(feature = "cranelift")]
        if agg != Agg::Exists {
            if let Some((root, names, leaf)) = expr_chain(a) {
                let kernel = self.pool.jit.as_ref().and_then(|j| {
                    let kind = match agg {
                        Agg::Count => crate::jit::AggKind::Count,
                        Agg::Sum => crate::jit::AggKind::Sum,
                        Agg::Max => crate::jit::AggKind::Max,
                        Agg::Min => crate::jit::AggKind::Min,
                        Agg::Avg => crate::jit::AggKind::Avg,
                        Agg::Exists => return None,
                    };
                    let e = crate::jit::expr::E::from_node(leaf, &mut |_, _| None, &|n| self.engine.intern(n));
                    if e.is_none() {
                        crate::jit::debug(format_args!("chain expression not supported: {leaf:?}"));
                    }
                    let syms: Vec<(Symbol, &str)> = names.iter().map(|n| (self.engine.intern(n), *n)).collect();
                    crate::jit::ChainKernel::build_with(j, kind, &syms, Some(e?))
                });
                if let Some(k) = kernel {
                    return Ok(Some(Fused { agg, src: Src::ChainExpr { root }, chain_jit: Some(k), filter_jit: None }));
                }
            }
        }
        Ok(None)
    }

    /// `$var[pred]` or `name[pred]` with a boolean predicate: root, the field to read (if any), predicate.
    fn filter_source<'n>(&self, a: &'n Node) -> Option<(Root, Option<Field>, &'n Node)> {
        let one_pred = |n: &'n Node| -> Option<&'n Node> {
            match (n.preds.as_slice(), n.preds_tuple, n.group.is_none(), n.keep_array) {
                ([ir::Pred::Expr(p)], false, true, false) if self.is_bool_pred(p) => Some(p),
                _ => None,
            }
        };
        match &a.kind {
            Kind::Var(Loc::Slot { hops, slot }) | Kind::VarUnbound { hops, slot, .. } => {
                Some((Root::Var { hops: *hops, slot: *slot }, None, one_pred(a)?))
            }
            Kind::Path(p) if a.preds.is_empty() && a.group.is_none() && !a.keep_array => {
                if p.keep_singleton || p.tuple_result || p.group.is_some() || p.first_tuple.is_some() {
                    return None;
                }
                // `name[pred]` (context) or `$var.name[pred]`
                let (root, last) = match p.steps.as_slice() {
                    [s] => (Root::Input, s),
                    [v, s] => {
                        let ir::StepNode::Expr(vn) = &v.node else { return None };
                        match &vn.kind {
                            Kind::Var(Loc::Slot { hops, slot }) | Kind::VarUnbound { hops, slot, .. }
                                if plain_step(v) && node_plain(vn) =>
                            {
                                (Root::Var { hops: *hops, slot: *slot }, s)
                            }
                            _ => return None,
                        }
                    }
                    _ => return None,
                };
                let ir::StepNode::Expr(e) = &last.node else { return None };
                // the filter is either attached to the name node or (as lowered for `name[pred]`) a
                // single `Filter` stage of the step
                let staged = match last.stages.as_slice() {
                    [ir::Stage::Filter(ir::Pred::Expr(p))] if self.is_bool_pred(p) => Some(p),
                    _ => None,
                };
                let plain = !last.tuple
                    && !last.consarray
                    && last.focus.is_none()
                    && last.index.is_none()
                    && last.ancestor.is_none()
                    && !last.in_tuple_scope
                    && (last.stages.is_empty() || staged.is_some());
                if !plain {
                    return None;
                }
                match &e.kind {
                    Kind::Name(name) => match staged {
                        Some(p) if node_plain(e) => Some((root, Some(self.field(name)), p)),
                        Some(_) => None,
                        None => Some((root, Some(self.field(name)), one_pred(e)?)),
                    },
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

/// Running state of one numeric aggregate.
struct Acc {
    agg: Agg,
    n: usize,
    total: f64,
    best: f64,
}

impl Acc {
    /// Take the value at the end of a chain; `false` = give up (the generic code decides).
    #[inline]
    fn add(&mut self, r: Value<'_>) -> bool {
        if self.agg == Agg::Count {
            if r.is_undefined() {
                return true;
            }
            if r.is_array() {
                return false;
            }
            self.n += 1;
            return true;
        }
        match r {
            Value::Undefined => true,
            Value::Number(x) if x.is_finite() => {
                self.n += 1;
                match self.agg {
                    Agg::Sum | Agg::Avg => self.total += x,
                    Agg::Max => {
                        if self.n == 1 || x > self.best || (x == 0.0 && self.best == 0.0 && !x.is_sign_negative()) {
                            self.best = x;
                        }
                    }
                    Agg::Min => {
                        if self.n == 1 || x < self.best || (x == 0.0 && self.best == 0.0 && x.is_sign_negative()) {
                            self.best = x;
                        }
                    }
                    _ => {}
                }
                true
            }
            _ => false,
        }
    }

    fn finish<'a>(&self) -> Value<'a> {
        match self.agg {
            Agg::Count => Value::Number(self.n as f64),
            _ if self.n == 0 => Value::Undefined,
            Agg::Sum => Value::Number(self.total),
            Agg::Avg => Value::Number(self.total / self.n as f64),
            _ => Value::Number(self.best),
        }
    }
}

/// Apply the remaining `names` to the object `v`, handing the values at the end to `acc`.
/// Arrays met on the way are spliced one level (as a path step does); anything unusual stops the walk.
fn walk<'a>(arena: &'a Arena, v: Value<'a>, names: &[Field], acc: &mut Acc) -> bool {
    if !v.is_object() {
        return false;
    }
    let f = &names[0];
    let r = v.object_get_cached(&f.cache, f.sym, &f.name, arena);
    if names.len() == 1 {
        return acc.add(r);
    }
    if r.is_undefined() {
        return true;
    }
    if r.is_object() {
        return walk(arena, r, &names[1..], acc);
    }
    if r.is_array() && r.array_flags() & (flags::CONS | flags::TUPLE) == 0 {
        for e in r.array_iter(arena) {
            if !walk(arena, e, &names[1..], acc) {
                return false;
            }
        }
        return true;
    }
    false
}

/// The value a chain starts from (`None` = the generic code must run).
fn root_value<'a>(root: &Root, input: Value<'a>, fr: Fr<'a>) -> Option<Value<'a>> {
    match root {
        Root::Input => Some(input),
        Root::Var { hops, slot } => {
            let v = fr.up(*hops).get(*slot as usize);
            if is_unbound(v) {
                None
            } else {
                Some(v)
            }
        }
    }
}

/// `v` is an array with an item that is itself an array. The filter's result is a sequence and a
/// one-item sequence is its item: when one item is accepted and it may be an array, `$count`
/// counts that array's items, so the generic code decides (the loops only count accepted items).
fn has_array_item(v: Value<'_>, arena: &Arena) -> bool {
    v.is_array() && v.array_iter(arena).any(|x| x.is_array())
}

impl Fused {
    pub fn try_run<'a>(&self, ctx: &mut Ctx<'a>, input: Value<'a>, fr: Fr<'a>) -> Result<Option<Value<'a>>> {
        let arena = ctx.arena;
        match &self.src {
            Src::Filter { root, field, pred } => {
                let Some(mut v) = root_value(root, input, fr) else { return Ok(None) };
                if let Some(f) = field {
                    if !v.is_object() {
                        return Ok(None);
                    }
                    v = v.object_get_cached(&f.cache, f.sym, &f.name, arena);
                }
                #[cfg(feature = "cranelift")]
                if let Some(k) = &self.filter_jit {
                    let mut buf = [Value::Undefined; crate::jit::MAX_VARS];
                    let mut ready = true;
                    for (i, (hops, slot)) in k.vars.iter().enumerate() {
                        let x = fr.up(*hops).get(*slot as usize);
                        if is_unbound(x) {
                            ready = false;
                            break;
                        }
                        buf[i] = x;
                    }
                    if ready {
                        if let Some(n) = k.run(v, &buf[..k.vars.len()]) {
                            if self.agg == Agg::Exists {
                                return Ok(Some(Value::Bool(n > 0)));
                            }
                            if n == 1 && has_array_item(v, arena) {
                                return Ok(None);
                            }
                            return Ok(Some(Value::Number(n as f64)));
                        }
                    }
                }
                let mut n = 0usize;
                if v.is_array() {
                    if v.array_flags() & flags::TUPLE != 0 {
                        return Ok(None);
                    }
                    crate::runtime::value::for_each_item!(v, arena, item => {
                        match pred(ctx, item, fr)? {
                            Value::Bool(true) => n += 1,
                            Value::Bool(false) | Value::Undefined => {}
                            _ => return Ok(None),
                        }
                    });
                    if n == 1 && self.agg == Agg::Count && has_array_item(v, arena) {
                        return Ok(None);
                    }
                } else if v.is_undefined() {
                    return Ok(None);
                } else {
                    match pred(ctx, v, fr)? {
                        Value::Bool(true) => n = 1,
                        Value::Bool(false) | Value::Undefined => {}
                        _ => return Ok(None),
                    }
                }
                Ok(Some(if self.agg == Agg::Exists { Value::Bool(n > 0) } else { Value::Number(n as f64) }))
            }
            #[cfg(feature = "cranelift")]
            Src::ChainExpr { root } => {
                let Some(v) = root_value(root, input, fr) else { return Ok(None) };
                let Some(k) = &self.chain_jit else { return Ok(None) };
                match k.run(v) {
                    Some(o) => Ok(Some(Acc { agg: self.agg, n: o.n as usize, total: o.total, best: o.best }.finish())),
                    None => Ok(None),
                }
            }
            Src::Chain { root, names } => {
                let Some(v) = root_value(root, input, fr) else { return Ok(None) };
                #[cfg(feature = "cranelift")]
                if let Some(k) = &self.chain_jit {
                    if let Some(o) = k.run(v) {
                        let acc = Acc { agg: self.agg, n: o.n as usize, total: o.total, best: o.best };
                        return Ok(Some(acc.finish()));
                    }
                }
                let mut acc = Acc { agg: self.agg, n: 0, total: 0.0, best: f64::NAN };
                if v.is_array() {
                    if v.array_flags() & (flags::TUPLE | flags::CONS) != 0 {
                        return Ok(None);
                    }
                    for item in v.array_iter(arena) {
                        if !walk(arena, item, names, &mut acc) {
                            return Ok(None);
                        }
                    }
                } else if !walk(arena, v, names, &mut acc) {
                    return Ok(None);
                }
                Ok(Some(acc.finish()))
            }
        }
    }
}

/// `$map` / `$filter` / `$reduce` over a lambda literal compiled to native code. Runs after the
/// call's arguments are evaluated; `None` means "use the built-in with these same arguments".
#[cfg(feature = "cranelift")]
pub struct FusedHof {
    kernel: crate::jit::HofKernel,
}

#[cfg(feature = "cranelift")]
impl FusedHof {
    pub fn try_run<'a>(&self, ctx: &mut Ctx<'a>, fr: Fr<'a>, args: &[Value<'a>]) -> Option<Value<'a>> {
        let k = &self.kernel;
        let arr = *args.first()?;
        // native arrays only: a foreign (`serde_json`) array would only deopt after the buffer is made
        let Value::Array(a) = arr else { return None };
        if a.flags & flags::TUPLE != 0 {
            return None;
        }
        let arena = ctx.arena;
        let mut vbuf = [Value::Undefined; crate::jit::MAX_VARS + 2];
        for (i, (hops, slot)) in k.outer.iter().enumerate() {
            let v = fr.up(*hops).get(*slot as usize);
            if is_unbound(v) {
                return None;
            }
            vbuf[k.nparams + i] = v;
        }
        match k.kind {
            crate::jit::HofKind::Reduce => {
                let mut res = args.get(2).copied().unwrap_or(Value::Undefined);
                // SAFETY: `res` is one writable `Value` (reduce writes only the result there).
                unsafe { k.run(arr, &mut vbuf, &mut res as *mut Value<'a>) }?;
                Some(res)
            }
            _ => {
                let mut out = arena.vec_with_capacity(a.items.len());
                // SAFETY: `out` has room for one value per item of `arr`.
                let n = unsafe { k.run(arr, &mut vbuf, out.as_mut_ptr()) }?;
                // SAFETY: the kernel initialised the first `n` items, and `n <= capacity` (one result per item at most).
                unsafe { out.set_len(n as usize) };
                Some(arena.array_from_vec(out, flags::SEQUENCE))
            }
        }
    }
}

#[cfg(feature = "cranelift")]
impl Compiler {
    /// A native plan for `f(array, function(...){...} [, init])` when `f` is `$map`, `$filter` or
    /// `$reduce` and the lambda body is in the kernel subset.
    pub(super) fn fused_hof(&self, f: &NativeFn, args: &[Node]) -> Option<FusedHof> {
        use crate::jit::{HofKernel, HofKind};
        if !self.fast || self.limits.any() || !super::eval::is_builtin(f) {
            return None;
        }
        let jit = self.pool.jit.as_ref()?;
        let (kind, nargs) = match f.name {
            "map" => (HofKind::Map, 2..=2),
            "filter" => (HofKind::Filter, 2..=2),
            "reduce" => (HofKind::Reduce, 2..=3),
            _ => return None,
        };
        if !nargs.contains(&args.len()) {
            return None;
        }
        let Kind::Lambda(plan) = &args[1].kind else { return None };
        if plan.signature.is_some() || !args[1].preds.is_empty() {
            return None;
        }
        let np = plan.params;
        let ok = match kind {
            HofKind::Reduce => np == 2,
            _ => np == 1 || np == 2,
        };
        if !ok {
            return None;
        }
        let mut outer: Vec<(u32, u32)> = Vec::new();
        let body = {
            let mut map = |hops: u32, slot: u32| -> Option<usize> {
                if hops == 0 {
                    return if (slot as usize) < np { Some(slot as usize) } else { None };
                }
                let key = (hops - 1, slot);
                match outer.iter().position(|v| *v == key) {
                    Some(i) => Some(np + i),
                    None if np + outer.len() < crate::jit::MAX_VARS + 2 && outer.len() < crate::jit::MAX_VARS => {
                        outer.push(key);
                        Some(np + outer.len() - 1)
                    }
                    None => None,
                }
            };
            crate::jit::expr::E::from_node(&plan.body, &mut map, &|n| self.engine.intern(n))?
        };
        if body.uses_ctx() || body.size() < 2 {
            return None;
        }
        let kernel = HofKernel::build(jit, kind, np, body, outer)?;
        Some(FusedHof { kernel })
    }
}

// ---------------------------------------------------------------------------------------------
// group-by with aggregates: `items{category: $sum(price)}`, `items{k: {"n": $count($), "t": $sum(p)}}`
// ---------------------------------------------------------------------------------------------

struct GOut {
    agg: Agg,
    /// the field aggregated (`None`: `$count($)`, the number of items of the group)
    field: Option<Field>,
}

/// One pass over the items: group by a string field and keep one accumulator per output.
/// Everything unusual (non-object item, non-string or missing key, non-number value) returns
/// `None` and the generic grouping code runs; the reads are pure, so the rerun is exact.
pub struct GroupFast {
    key: Field,
    outs: Vec<GOut>,
    /// `Some`: the value of every group is an object with these constant keys (one per output)
    obj_keys: Option<Vec<Box<str>>>,
    /// where a rebinding of each built-in used would live (global frame hops, slot), `u32::MAX` = none
    shadow: Vec<(u32, u32)>,
}

impl Compiler {
    fn group_out(&self, n: &Node) -> Option<(GOut, (u32, u32))> {
        if !node_plain(n) {
            return None;
        }
        let Kind::Call(plan) = &n.kind else { return None };
        let Kind::Builtin { f, hops, slot } = &plan.proc.kind else { return None };
        if plan.eval_scope.is_some()
            || plan.args.len() != 1
            || !super::eval::is_builtin(f)
            || *slot == ir::SHADOW_BY_NAME
        {
            return None;
        }
        let agg = match f.name {
            "count" => Agg::Count,
            "sum" => Agg::Sum,
            "max" => Agg::Max,
            "min" => Agg::Min,
            "average" => Agg::Avg,
            _ => return None,
        };
        let a = &plan.args[0];
        let field = if matches!(a.kind, Kind::Context) && agg == Agg::Count && node_plain(a) {
            None
        } else {
            match name_chain(a)? {
                (Root::Input, names) if names.len() == 1 => Some(self.field(names[0])),
                _ => return None,
            }
        };
        Some((GOut { agg, field }, (*hops, *slot)))
    }

    pub(super) fn group_fast(&self, g: &ir::Group) -> Option<GroupFast> {
        if !self.fast || self.limits.any() || g.pairs.len() != 1 {
            return None;
        }
        let (k, v) = &g.pairs[0];
        let key = match name_chain(k)? {
            (Root::Input, names) if names.len() == 1 => self.field(names[0]),
            _ => return None,
        };
        if !node_plain(v) {
            return None;
        }
        if let Kind::Object(og) = &v.kind {
            if og.pairs.is_empty() || og.pairs.len() > 8 {
                return None;
            }
            let (mut outs, mut shadow, mut keys) = (Vec::new(), Vec::new(), Vec::<Box<str>>::new());
            for (ok, ov) in &og.pairs {
                let Kind::Const(ir::Cst::Str(s)) = &ok.kind else { return None };
                if !node_plain(ok)
                    || s == "_jsonata_lambda"
                    || s == "_jsonata_function"
                    || keys.iter().any(|x| &**x == s.as_str())
                {
                    return None;
                }
                let (o, sh) = self.group_out(ov)?;
                keys.push(s.as_str().into());
                outs.push(o);
                shadow.push(sh);
            }
            return Some(GroupFast { key, outs, obj_keys: Some(keys), shadow });
        }
        let (o, sh) = self.group_out(v)?;
        Some(GroupFast { key, outs: vec![o], obj_keys: None, shadow: vec![sh] })
    }
}

impl GroupFast {
    pub fn try_run<'a>(&self, ctx: &Ctx<'a>, input: Value<'a>, fr: Fr<'a>) -> Option<Value<'a>> {
        for (hops, slot) in &self.shadow {
            if *slot != u32::MAX && !fr.up(*hops).get(*slot as usize).is_undefined() {
                return None;
            }
        }
        if !input.is_array() || input.array_flags() & (flags::TUPLE | flags::CONS) != 0 {
            return None;
        }
        let arena = ctx.arena;
        let nout = self.outs.len();
        const SCAN_MAX: usize = 8;
        // scratch lives in the arena: no system allocation in steady state
        let mut keys: bumpalo::collections::Vec<'a, &'a str> = bumpalo::collections::Vec::new_in(arena.bump());
        let mut accs: bumpalo::collections::Vec<'a, Acc> = bumpalo::collections::Vec::new_in(arena.bump());
        let mut index: Option<std::collections::HashMap<&'a str, usize>> = None;
        for item in input.array_iter(arena) {
            if !item.is_object() {
                return None;
            }
            let Value::String(s) = item.object_get_cached(&self.key.cache, self.key.sym, &self.key.name, arena) else {
                return None;
            };
            let ks = s.as_str();
            if ks == "_jsonata_lambda" || ks == "_jsonata_function" {
                return None;
            }
            let found = match &index {
                Some(m) => m.get(ks).copied(),
                None => keys.iter().position(|e| *e == ks),
            };
            let gi = match found {
                Some(g) => g,
                None => {
                    keys.push(ks);
                    for o in &self.outs {
                        accs.push(Acc { agg: o.agg, n: 0, total: 0.0, best: f64::NAN });
                    }
                    match &mut index {
                        Some(m) => {
                            m.insert(ks, keys.len() - 1);
                        }
                        None if keys.len() > SCAN_MAX => {
                            index = Some(keys.iter().enumerate().map(|(i, k)| (*k, i)).collect());
                        }
                        None => {}
                    }
                    keys.len() - 1
                }
            };
            for (j, o) in self.outs.iter().enumerate() {
                let acc = &mut accs[gi * nout + j];
                match &o.field {
                    None => acc.n += 1,
                    Some(f) => {
                        let v = item.object_get_cached(&f.cache, f.sym, &f.name, arena);
                        if !acc.add(v) {
                            return None;
                        }
                    }
                }
            }
        }
        let mut pairs: bumpalo::collections::Vec<'a, (&str, Value<'a>)> =
            bumpalo::collections::Vec::with_capacity_in(keys.len(), arena.bump());
        for (gi, k) in keys.iter().enumerate() {
            let group = &accs[gi * nout..(gi + 1) * nout];
            match &self.obj_keys {
                None => {
                    let v = group[0].finish();
                    if !v.is_undefined() {
                        pairs.push((k, v));
                    }
                }
                Some(names) => {
                    let mut inner: [(&str, Value<'a>); 8] = [("", Value::Undefined); 8];
                    let mut m = 0;
                    for (j, a) in group.iter().enumerate() {
                        let v = a.finish();
                        if !v.is_undefined() {
                            inner[m] = (&names[j], v);
                            m += 1;
                        }
                    }
                    pairs.push((k, arena.object_from_pairs(ctx.engine, &inner[..m])));
                }
            }
        }
        Some(arena.object_from_pairs(ctx.engine, &pairs))
    }
}
