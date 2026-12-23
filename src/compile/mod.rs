//! Closure compiler: turns a lowered plan into a tree of boxed closures.
//!
//! Every plan node becomes a `Code`: `Fn(&mut Ctx<'a>, input, frame) -> Result<Value<'a>>`,
//! higher-ranked over the evaluation lifetime `'a`. Constants live in a [`Pool`] owned by the
//! `Expression`. See `docs/design.md`.
//!
//! # Unsafe
//! * [`Pool`] hands out `Value<'static>` that really borrow the pool's arena; sound because
//!   the pool is owned by the `Expression` and evaluation borrows the `Expression`.
//! * [`extend`] widens the lifetime of references into data owned by the closure tree (lambda
//!   code, scope snapshots) to the evaluation lifetime; same argument.
//! * `Closure` stores raw pointers to compiled lambda code and to the defining frame; they are
//!   only dereferenced during the evaluation that created them.

pub mod call;
pub mod eval;
pub mod fastpath;
mod fuse;
pub mod ops;
pub mod pathc;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

use crate::ast::BinaryOp;
use crate::error::{JsonataError, Result};
use crate::ir::{self, Cst, Kind, Loc, Node};
use crate::runtime::arena::Arena;
use crate::runtime::ctx::{Ctx, Limits};
use crate::runtime::lambda::{is_unbound, Frame};
use crate::runtime::path::finish;
use crate::runtime::shape::EngineInner;
use crate::runtime::value::{flags, FuncData, NativeFn, RegexData, Value};

/// Frame reference passed to every closure.
pub type Fr<'a> = &'a Frame<'a>;

/// A compiled node.
pub type Code = Box<dyn for<'a> Fn(&mut Ctx<'a>, Value<'a>, Fr<'a>) -> Result<Value<'a>> + Send + Sync>;

/// Box a closure as `Code` (the bound drives higher-ranked inference of the closure's types).
pub fn code<F>(f: F) -> Code
where
    F: for<'a> Fn(&mut Ctx<'a>, Value<'a>, Fr<'a>) -> Result<Value<'a>> + Send + Sync + 'static,
{
    Box::new(f)
}

/// Widen a borrow to the evaluation lifetime. See the module docs for the soundness argument.
///
/// # Safety
/// `r` must point into data owned by the `Expression` (or kept alive by the `Scratch`) that the
/// current evaluation is running.
#[inline]
pub(crate) unsafe fn extend<'a, T: ?Sized>(r: &T) -> &'a T {
    // SAFETY: the caller guarantees that the pointee outlives the evaluation (`'a`).
    unsafe { &*(r as *const T) }
}

/// Constant storage of one compiled expression.
pub struct Pool {
    arena: Arena,
    // boxed: values point at a `RegexData`, which must not move when the vector grows
    #[allow(clippy::vec_box)]
    regexes: Mutex<Vec<Box<RegexData>>>,
    /// Native code of the expression (kept alive as long as the closures that call it).
    #[cfg(feature = "cranelift")]
    pub(crate) jit: Option<crate::jit::Jit>,
}

// SAFETY: the arena is only allocated from while compiling (single thread, `&self` methods called
// before the `Expression` is shared); afterwards it is read-only.
unsafe impl Sync for Pool {}

impl Pool {
    pub(crate) fn new() -> Pool {
        Pool {
            arena: Arena::new(),
            regexes: Mutex::new(Vec::new()),
            #[cfg(feature = "cranelift")]
            jit: None,
        }
    }
    pub(crate) fn str(&self, s: &str) -> Value<'static> {
        let v = self.arena.str(s);
        // SAFETY: see module docs.
        unsafe { std::mem::transmute::<Value<'_>, Value<'static>>(v) }
    }
    pub(crate) fn func(&self, n: &'static NativeFn) -> Value<'static> {
        let v = Value::Function(self.arena.bump().alloc(FuncData::Native(n)));
        // SAFETY: as in `str`: the header lives in the pool's arena, which the `Expression` owns
        // and never resets; evaluations borrow the `Expression`, and `Value` is covariant, so
        // the value is only ever seen with a lifetime shorter than the pool's.
        unsafe { std::mem::transmute::<Value<'_>, Value<'static>>(v) }
    }
    pub(crate) fn regex(&self, r: RegexData) -> Value<'static> {
        let b = Box::new(r);
        let p: *const RegexData = &*b;
        self.regexes.lock().unwrap_or_else(|e| e.into_inner()).push(b);
        // SAFETY: the box is never moved or dropped before the pool.
        Value::Regex(unsafe { &*p })
    }
}

/// Compiler-owned state inside the `EngineInner`: registered natives and the `$eval` cache.
#[derive(Default)]
pub struct EngineExt {
    pub(crate) natives: RwLock<HashMap<String, &'static NativeFn>>,
    /// compiled `$eval` texts (bounded by count and bytes, least recently used evicted first)
    pub(crate) eval_cache: Mutex<eval::EvalCache>,
    /// bumped by every `register_function`, so cached `$eval` code never keeps an old resolution
    pub(crate) natives_gen: std::sync::atomic::AtomicU64,
}

/// Compile-time options. `#[non_exhaustive]`: start from `default()` and use the `with_*`
/// methods.
#[derive(Clone, Copy, Debug, Default)]
#[non_exhaustive]
pub struct CompileOptions {
    pub limits: Limits,
    /// Generate native code through Cranelift for the parts of the plan that run faster that way
    /// (needs the `cranelift` cargo feature; without it the flag is accepted and ignored).
    /// Skipped automatically when `limits` are configured.
    pub use_cranelift: bool,
    /// Longest expression text `compile_with` accepts, in bytes (longer text gives `S0219`);
    /// 0 = unlimited. Compile time and memory grow with the text, so cap it for expressions
    /// from untrusted sources.
    pub max_source_bytes: usize,
}

impl CompileOptions {
    /// Options for expressions from untrusted sources: [`Limits::untrusted`], text of at most
    /// 64 KiB, no Cranelift. See `SECURITY.md`.
    pub fn untrusted() -> Self {
        CompileOptions { limits: Limits::untrusted(), use_cranelift: false, max_source_bytes: 64 << 10 }
    }
    /// Same options with [`max_source_bytes`](Self::max_source_bytes) set.
    pub fn with_max_source_bytes(mut self, n: usize) -> Self {
        self.max_source_bytes = n;
        self
    }
    /// Same options with the Cranelift back end switched on or off.
    pub fn with_cranelift(mut self, on: bool) -> Self {
        self.use_cranelift = on;
        self
    }
    /// Same options with the given limits.
    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }
}

/// Mutable-free compiler context.
pub struct Compiler {
    pub pool: Arc<Pool>,
    pub limits: Limits,
    pub engine: Arc<EngineInner>,
    /// specialised paths enabled; `Engine::compile_reference` turns them off (the generic closures
    /// the differential tests compare against)
    pub fast: bool,
    /// how many fused-aggregate predicates are being compiled around the current node (each is
    /// compiled a second time for the fused loop; the nesting is capped so that compile time
    /// stays linear in the expression size)
    pub(crate) fuse_nesting: std::cell::Cell<u32>,
}

/// `D1011` raised when the evaluating thread's native stack runs low (checked at paths, calls,
/// blocks, conditions and constructors, so deep nesting cannot overflow whatever thread evaluates).
#[cold]
pub(crate) fn stack_err() -> Box<JsonataError> {
    JsonataError::with_args("D1011", 0, &[("value", crate::error::Arg::Num(call::MAX_CALL_DEPTH as f64))]).boxed()
}

/// Run-time value of a `Kind::Builtin` reference: the binding that shadows it, if any, else the
/// built-in itself. `slot == u32::MAX`: nothing can shadow it; [`ir::SHADOW_BY_NAME`]: look the
/// name up through the named frames (`$eval` code, whose caller's bindings are only known by name).
/// Inlined into every call site (perf-log 7th entry: out of line it cost a call per built-in call);
/// the by-name lookup of `$eval` code stays out of line.
#[inline(always)]
pub(crate) fn builtin_value<'a>(v: Value<'static>, f: &NativeFn, hops: u32, slot: u32, fr: Fr<'a>) -> Value<'a> {
    match slot {
        u32::MAX => v,
        ir::SHADOW_BY_NAME => builtin_by_name(v, f, fr),
        _ => {
            let b = fr.up(hops).get(slot as usize);
            if b.is_undefined() {
                v
            } else {
                b
            }
        }
    }
}

#[cold]
#[inline(never)]
fn builtin_by_name<'a>(v: Value<'static>, f: &NativeFn, fr: Fr<'a>) -> Value<'a> {
    fr.lookup(f.name).unwrap_or(v)
}

pub(crate) fn guard_err(limits: &Limits, depth: bool) -> Box<JsonataError> {
    if limits.u1001 {
        let msg = if depth { crate::error::U1001_STACK } else { crate::error::U1001_TIMEOUT };
        JsonataError::custom("U1001", 0, msg).boxed()
    } else if depth {
        JsonataError::with_args("D1011", 0, &[("value", (limits.max_depth as f64).into())]).boxed()
    } else {
        JsonataError::with_args("D1012", 0, &[("value", (limits.timeout_ms as f64).into())]).boxed()
    }
}

impl Compiler {
    pub fn new(engine: Arc<EngineInner>, limits: Limits) -> Compiler {
        Compiler { pool: Arc::new(Pool::new()), limits, engine, fast: true, fuse_nesting: std::cell::Cell::new(0) }
    }

    /// Compile a plan node, applying its predicates, group, sequence collapse and (when limits are
    /// configured) the depth/time guard of jsonata's `evaluate`.
    pub fn node(&self, n: &Node) -> Result<Code> {
        if crate::runtime::stack::exhausted() {
            return Err(crate::runtime::stack::too_deep(n.pos));
        }
        let mut c = self.kind(n)?;
        if !n.preds.is_empty() {
            let tuple_preds = n.preds_tuple;
            let mut preds = Vec::new();
            for p in &n.preds {
                preds.push(self.pred(p)?);
            }
            // `x[3]`, `x[-1]` on an array: pick the item directly. The general code builds a one-item
            // sequence that the `finish` below collapses to the item (or to nothing), so the result
            // is the same; arrays that are tuple streams keep the general code.
            let single_index = match (preds.as_slice(), n.keep_array, tuple_preds, self.fast) {
                ([pathc::PredCode::Index(i)], false, false, true) => Some(*i),
                _ => None,
            };
            c = code(move |ctx, input, fr| {
                let mut r = c(ctx, input, fr)?;
                if let Some(i) = single_index {
                    if r.is_array() && r.array_flags() & flags::TUPLE == 0 {
                        let len = r.array_len();
                        let mut idx = i.floor();
                        if idx < 0.0 {
                            idx += len as f64;
                        }
                        return Ok(if idx >= 0.0 && (idx as usize) < len {
                            r.array_get(idx as usize, ctx.arena)
                        } else {
                            Value::Undefined
                        });
                    }
                }
                for p in &preds {
                    r = pathc::run_filter(ctx, p, r, fr, tuple_preds)?;
                }
                Ok(r)
            });
        }
        if let Some(g) = &n.group {
            let gc = self.group(g, false)?;
            let inner = c;
            c = code(move |ctx, input, fr| {
                let r = inner(ctx, input, fr)?;
                pathc::run_group(ctx, &gc, r, fr)
            });
        }
        let keep = n.keep_array;
        let may_seq = matches!(
            n.kind,
            Kind::Name(_) | Kind::Wildcard | Kind::Descendant | Kind::Path(_) | Kind::Call(_) | Kind::Apply { .. }
        ) || !n.preds.is_empty()
            || n.group.is_some();
        if may_seq || keep {
            let inner = c;
            c = code(move |ctx, input, fr| {
                let r = inner(ctx, input, fr)?;
                Ok(finish(ctx.arena, r, keep))
            });
        }
        if self.limits.any() {
            let inner = c;
            let lim = self.limits;
            c = code(move |ctx, input, fr| {
                ctx.depth += 1;
                if let Err(e) = guard(ctx, &lim) {
                    // keep the counter balanced: callers such as `sort_by_keys` may swallow the error
                    ctx.depth = ctx.depth.saturating_sub(1);
                    return Err(e);
                }
                let r = inner(ctx, input, fr);
                ctx.depth = ctx.depth.saturating_sub(1);
                let r = r?;
                guard_after(ctx, &lim)?;
                Ok(r)
            });
        }
        Ok(c)
    }

    /// A predicate whose value is statically `Bool` or `Undefined` (comparison, `and`, `or`, `in`):
    /// never a number (positional index) or an array.
    pub fn is_bool_pred(&self, n: &Node) -> bool {
        self.fast
            && n.preds.is_empty()
            && n.group.is_none()
            && !n.keep_array
            && (matches!(
                &n.kind,
                Kind::Call(plan) if plan.eval_scope.is_none()
                    && matches!(&plan.proc.kind, Kind::Builtin { f, .. } if matches!(f.name, "contains" | "exists" | "not" | "boolean") && eval::is_builtin(f))
            ) || matches!(
                &n.kind,
                Kind::Binary {
                    op: BinaryOp::Eq
                        | BinaryOp::Ne
                        | BinaryOp::Lt
                        | BinaryOp::Le
                        | BinaryOp::Gt
                        | BinaryOp::Ge
                        | BinaryOp::And
                        | BinaryOp::Or
                        | BinaryOp::In,
                    ..
                }
            ))
    }

    pub fn pred(&self, p: &ir::Pred) -> Result<pathc::PredCode> {
        Ok(match p {
            // floored once here (every use floors it; the path kernel relies on this)
            ir::Pred::Index(i) => pathc::PredCode::Index(i.floor()),
            ir::Pred::Expr(n) => {
                let c = self.node(n)?;
                if self.is_bool_pred(n) {
                    pathc::PredCode::Bool(c)
                } else {
                    pathc::PredCode::Expr(c)
                }
            }
        })
    }

    pub fn group(&self, g: &ir::Group, tuple_scope: bool) -> Result<pathc::GroupCode> {
        let mut pairs = Vec::new();
        for (k, v) in &g.pairs {
            pairs.push((self.node(k)?, self.node(v)?));
        }
        let fast = if tuple_scope { None } else { self.group_fast(g) };
        Ok(pathc::GroupCode { fast, pairs, pos: g.pos, tuple_scope })
    }

    /// Compile a binary operand, fusing constants, variable slots and context fields (D8).
    pub fn operand(&self, n: &Node) -> Result<ops::Operand> {
        use ops::Operand;
        if crate::runtime::stack::exhausted() {
            return Err(crate::runtime::stack::too_deep(n.pos));
        }
        let plain = self.fast && n.preds.is_empty() && n.group.is_none() && !n.keep_array && !self.limits.any();
        if plain {
            match &n.kind {
                Kind::Const(Cst::Num(x)) => return Ok(Operand::Const(Value::Number(*x))),
                Kind::Const(Cst::Bool(b)) => return Ok(Operand::Const(Value::Bool(*b))),
                Kind::Const(Cst::Null) => return Ok(Operand::Const(Value::Null)),
                Kind::Const(Cst::Str(s)) => return Ok(Operand::Const(self.pool.str(s))),
                Kind::Var(Loc::Slot { hops, slot }) => return Ok(Operand::Slot { hops: *hops, slot: *slot }),
                Kind::Context => return Ok(Operand::Context),
                Kind::Path(p) if p.steps.len() == 1 && !p.keep_singleton && !p.tuple_result && p.group.is_none() => {
                    let s = &p.steps[0];
                    if let ir::StepNode::Expr(en) = &s.node {
                        if let Kind::Name(name) = &en.kind {
                            if !en.keep_array
                                && en.preds.is_empty()
                                && en.group.is_none()
                                && s.stages.is_empty()
                                && !s.tuple
                                && !s.consarray
                                && s.focus.is_none()
                                && s.index.is_none()
                            {
                                return Ok(Operand::Field {
                                    name: name.as_str().into(),
                                    sym: self.engine.intern(name),
                                    cache: crate::runtime::shape::FieldCache::new(),
                                    generic: self.node(n)?,
                                });
                            }
                        }
                    }
                }
                _ => {}
            }
            // `$var.name`: variable slot, then a plain field read (the lambda parameter case)
            if let Some((hops, slot, name)) = fuse::var_field_parts(n) {
                return Ok(Operand::VarField {
                    hops,
                    slot,
                    name: name.into(),
                    sym: self.engine.intern(name),
                    cache: crate::runtime::shape::FieldCache::new(),
                    generic: self.node(n)?,
                });
            }
        }
        Ok(Operand::Code(self.node(n)?))
    }

    /// `a & b & c ...`: flatten left-nested `&` chains into one n-ary concatenation that sizes
    /// its buffer once (D7).
    fn concat_chain(&self, n: &Node) -> Result<Code> {
        // each operand with the position of the `&` that consumes it
        let mut parts: Vec<(&Node, usize)> = Vec::new();
        fn collect<'n>(n: &'n Node, pos: usize, out: &mut Vec<(&'n Node, usize)>) {
            if let Kind::Binary { op: crate::ast::BinaryOp::Concat, lhs, rhs } = &n.kind {
                if n.preds.is_empty() && n.group.is_none() && !n.keep_array {
                    collect(lhs, n.pos, out);
                    out.push((rhs, n.pos));
                    return;
                }
            }
            out.push((n, pos));
        }
        collect(n, n.pos, &mut parts);
        let pos = n.pos;
        if self.limits.any() || parts.len() == 2 {
            let (l, r) = match &n.kind {
                Kind::Binary { lhs, rhs, .. } => (self.operand(lhs)?, self.operand(rhs)?),
                _ => unreachable!(),
            };
            return Ok(ops::binary(crate::ast::BinaryOp::Concat, l, r, pos));
        }
        let mut ops_v = Vec::with_capacity(parts.len());
        for (p, ppos) in parts {
            ops_v.push((self.operand(p)?, ppos));
        }
        Ok(ops::concat_n(ops_v))
    }

    fn kind(&self, n: &Node) -> Result<Code> {
        let pos = n.pos;
        Ok(match &n.kind {
            Kind::Const(c) => {
                let v = match c {
                    Cst::Str(s) => self.pool.str(s),
                    Cst::Num(x) => Value::Number(*x),
                    Cst::Bool(b) => Value::Bool(*b),
                    Cst::Null => Value::Null,
                };
                code(move |_, _, _| Ok(v))
            }
            Kind::Regex { pattern, flags } => {
                let rd = crate::runtime::builtins::string::compile_regex(pattern, flags)
                    .map_err(|m| crate::runtime::builtins::string::regex::regex_compile_error(pos, &m).boxed())?;
                let v = self.pool.regex(rd);
                code(move |_, _, _| Ok(v))
            }
            Kind::Context => code(|ctx, input, _| {
                if input.is_array() && input.array_flags() & flags::OUTER != 0 {
                    return Ok(input.array_get(0, ctx.arena));
                }
                Ok(input)
            }),
            Kind::Var(loc) => match loc.clone() {
                Loc::Slot { hops, slot } => {
                    if hops == 0 {
                        code(move |_, _, fr| Ok(fr.get(slot as usize)))
                    } else {
                        code(move |_, _, fr| Ok(fr.up(hops).get(slot as usize)))
                    }
                }
                Loc::Dyn(name) => code(move |_, _, fr| Ok(fr.lookup(&name).unwrap_or(Value::Undefined))),
                Loc::Unbound => code(|_, _, _| Ok(Value::Undefined)),
            },
            Kind::VarUnbound { hops, slot, fallback } => {
                let (hops, slot) = (*hops, *slot as usize);
                let fb = match fallback {
                    Some(f) => Some(self.node(f)?),
                    None => None,
                };
                code(move |ctx, input, fr| {
                    let v = fr.up(hops).get(slot);
                    if is_unbound(v) {
                        match &fb {
                            Some(c) => c(ctx, input, fr),
                            None => Ok(Value::Undefined),
                        }
                    } else {
                        Ok(v)
                    }
                })
            }
            Kind::Builtin { f, hops, slot } => {
                let v = self.pool.func(f);
                let (f, hops, slot): (&'static NativeFn, u32, u32) = (f, *hops, *slot);
                if slot == u32::MAX {
                    code(move |_, _, _| Ok(v))
                } else {
                    code(move |_, _, fr| Ok(builtin_value(v, f, hops, slot, fr)))
                }
            }
            Kind::Name(name) => pathc::name_code(&self.engine, name),
            Kind::Wildcard => code(|ctx, input, _| Ok(crate::runtime::path::wildcard(ctx.arena, input))),
            Kind::Descendant => code(|ctx, input, _| Ok(crate::runtime::path::descendants(ctx.arena, input))),
            Kind::Placeholder => code(|_, _, _| Ok(Value::Undefined)),
            Kind::Path(p) => self.path(p)?,
            Kind::Binary { op, lhs, rhs } => {
                if *op == crate::ast::BinaryOp::Concat {
                    return self.concat_chain(n);
                }
                let l = self.operand(lhs)?;
                let r = self.operand(rhs)?;
                ops::binary(*op, l, r, pos)
            }
            Kind::Negate(e) => {
                let c = self.node(e)?;
                ops::negate(c, pos)
            }
            Kind::Bind { hops, slot, rhs } => {
                let c = self.node(rhs)?;
                let (hops, slot) = (*hops, *slot as usize);
                code(move |ctx, input, fr| {
                    let v = c(ctx, input, fr)?;
                    fr.up(hops).set(slot, v);
                    Ok(v)
                })
            }
            Kind::Apply { lhs, rhs } => call::apply_code(self, lhs, rhs, pos)?,
            Kind::Array { items, cons } => {
                let mut cs = Vec::with_capacity(items.len());
                for i in items {
                    let is_arr = matches!(i.kind, Kind::Array { .. });
                    cs.push((self.node(i)?, is_arr));
                }
                let fl = if *cons { flags::CONS } else { 0 };
                ops::array_code(cs, fl)
            }
            Kind::Object(g) => {
                if self.fast {
                    if let Some(c) = self.fast_object(g)? {
                        return Ok(c);
                    }
                }
                let gc = self.group(g, false)?;
                code(move |ctx, input, fr| pathc::run_group(ctx, &gc, input, fr))
            }
            Kind::Cond { cond, then, else_ } => {
                let c = self.node(cond)?;
                let t = self.node(then)?;
                let e = match else_ {
                    Some(e) => Some(self.node(e)?),
                    None => None,
                };
                code(move |ctx, input, fr| {
                    if ctx.stack_low_now() {
                        return Err(stack_err());
                    }
                    let cv = c(ctx, input, fr)?;
                    if cv.truthy() {
                        t(ctx, input, fr)
                    } else if let Some(e) = &e {
                        e(ctx, input, fr)
                    } else {
                        Ok(Value::Undefined)
                    }
                })
            }
            Kind::Call(c) => call::call_code(self, c)?,
            Kind::Partial(c) => call::partial_code(self, c)?,
            Kind::Lambda(l) => call::lambda_code(self, l)?,
            Kind::Thunk(t) => call::thunk_code(self, t)?,
            Kind::Block { frame_slots, exprs } => {
                let mut cs = Vec::with_capacity(exprs.len());
                for e in exprs {
                    cs.push(self.node(e)?);
                }
                match frame_slots {
                    Some(n) => {
                        let n = *n;
                        code(move |ctx, input, fr| {
                            if ctx.stack_low_now() {
                                return Err(stack_err());
                            }
                            let f = Frame::new_with_binds(ctx.arena, Some(fr), n, 0);
                            let mut r = Value::Undefined;
                            for c in &cs {
                                r = c(ctx, input, f)?;
                            }
                            Ok(r)
                        })
                    }
                    None => code(move |ctx, input, fr| {
                        if ctx.stack_low_now() {
                            return Err(stack_err());
                        }
                        let mut r = Value::Undefined;
                        for c in &cs {
                            r = c(ctx, input, fr)?;
                        }
                        Ok(r)
                    }),
                }
            }
            Kind::Transform(t) => call::transform_code(self, t)?,
        })
    }
}

/// The guard after a node's value is computed. On error the value is discarded; it may be the
/// value of a tail call whose record is pending, and a caller that swallows the error
/// (`sort_by_keys`) must not leave that record behind for the next tail call.
#[inline]
fn guard_after(ctx: &mut Ctx<'_>, lim: &Limits) -> Result<()> {
    let r = guard(ctx, lim);
    if r.is_err() {
        ctx.pending_tail = None;
    }
    r
}

#[inline]
fn guard(ctx: &mut Ctx<'_>, lim: &Limits) -> Result<()> {
    if lim.max_depth > 0 && ctx.depth > lim.max_depth {
        return Err(guard_err(lim, true));
    }
    if lim.max_arena_bytes > 0 && ctx.used_bytes() > lim.max_arena_bytes {
        return Err(JsonataError::with_args(
            "D1014",
            0,
            &[("value", crate::error::Arg::Num(lim.max_arena_bytes as f64))],
        )
        .boxed());
    }
    if lim.timeout_ms > 0 {
        let started = *ctx.started.get_or_insert_with(std::time::Instant::now);
        if started.elapsed().as_millis() as u64 > lim.timeout_ms {
            return Err(guard_err(lim, false));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A post-node guard error drops the pending tail call it discards.
    #[test]
    fn failed_guard_after_a_node_clears_the_pending_tail_call() {
        let engine = crate::api::Engine::new();
        let arena = Arena::new();
        let mut ctx = Ctx::new(&arena, engine.inner());
        let pending = crate::runtime::ctx::PendingTail {
            code: std::ptr::null(),
            f: Value::Undefined,
            n: 0,
            args: [Value::Undefined; 8],
        };
        let lim = Limits::new().with_max_depth(1);
        // within the limit: the record stays for the trampoline
        ctx.pending_tail = Some(pending);
        assert!(guard_after(&mut ctx, &lim).is_ok());
        assert!(ctx.pending_tail.is_some());
        // over the limit (as a deadline that passes while the tail-call node runs): cleared
        ctx.depth = 2;
        assert!(guard_after(&mut ctx, &lim).is_err());
        assert!(ctx.pending_tail.is_none());
    }
}
