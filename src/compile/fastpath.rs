//! Fast value-mode paths (D5/D7): plain paths (no stages, tuples, sorts, group-by, `[]`) evaluated
//! with the semantics of `pathc::run_path`, without the per-step temporary sequences: a single
//! item stays a single item (no one-element array), and a step builds its output in one pass.
//! Paths of 2 to 8 plain names with at most one stage per step (`a.b.c`, `a.b[pred].c`, `a[0].b`)
//! go through the single-pass kernel (`run_kernel`): depth first, straight into one output vector,
//! no per-step sequence at all. A lone name (`name`) on one item is read directly.
//! The generic path remains the reference (`Engine::compile_reference` compiles without fast paths).

use crate::error::Result;
use crate::ir::{self, PathPlan, StepNode};
use crate::runtime::arena::Arena;
use crate::runtime::ctx::Ctx;
use crate::runtime::path::{finish, flatten_step, lookup};
use crate::runtime::shape::{FieldCache, Symbol};
use crate::runtime::value::{flags, Value};

use super::{code, pathc, Code, Compiler, Fr};

enum FastStep {
    /// plain field name: `lookup` + `finish`, inline
    Name {
        name: Box<str>,
        sym: Symbol,
        cache: FieldCache,
    },
    Code(Code),
}

struct FastPath {
    steps: Vec<FastStep>,
    /// predicates applied to each item's result of the step (`a[0].b`, `a.b[x > 1]`), before flattening
    stages: Vec<Vec<pathc::PredCode>>,
    first_is_var: bool,
    /// a step runs compiled code (which can nest further): check the native stack first
    nested: bool,
    /// evaluated by the single-pass kernel (`run_kernel`, see `kernel_eligible`)
    kernel: bool,
}

/// Most steps a path may have for the single-pass kernel: its recursion uses one native frame per
/// step, so the depth is bounded by this constant, not by the expression.
const KERNEL_MAX_STEPS: usize = 8;

/// The single-pass kernel applies to `a.b.c`, `a.b[pred].c`, `a[0].b.c[pred]`: 2 to
/// [`KERNEL_MAX_STEPS`] steps, every one a plain field name (so no limits are configured: under
/// limits the names are guarded `Code`), each with at most one stage, and at most one stage that can
/// fail or call code (a predicate other than a literal index). The kernel visits the items depth
/// first, the generic code step by step; with at most one step that can raise an error, the first
/// error met is the same in both orders (that step sees its items in the same order), and nothing
/// else is observable.
fn kernel_eligible(steps: &[FastStep], stages: &[Vec<pathc::PredCode>]) -> bool {
    (2..=KERNEL_MAX_STEPS).contains(&steps.len())
        && steps.iter().all(|s| matches!(s, FastStep::Name { .. }))
        && stages.iter().all(|s| s.len() <= 1)
        && stages.iter().filter(|s| s.iter().any(|p| !matches!(p, pathc::PredCode::Index(_)))).count() <= 1
}

/// A path of one plain field name with nothing attached (`name`).
fn fp_single_name(steps: &[FastStep], stages: &[Vec<pathc::PredCode>], first_is_var: bool) -> bool {
    matches!(steps, [FastStep::Name { .. }]) && stages[0].is_empty() && !first_is_var
}

impl Compiler {
    pub(super) fn fast_path(&self, p: &PathPlan) -> Result<Option<Code>> {
        if p.keep_singleton || p.tuple_result || p.first_tuple.is_some() || p.group.is_some() {
            return Ok(None);
        }
        let mut steps = Vec::with_capacity(p.steps.len());
        let mut stages = Vec::with_capacity(p.steps.len());
        for s in &p.steps {
            let StepNode::Expr(n) = &s.node else { return Ok(None) };
            if s.tuple
                || s.focus.is_some()
                || s.index.is_some()
                || s.ancestor.is_some()
                || s.consarray
                || s.in_tuple_scope
                || s.stages.iter().any(|st| !matches!(st, ir::Stage::Filter(_)))
            {
                return Ok(None);
            }
            let mut preds = Vec::new();
            for st in &s.stages {
                if let ir::Stage::Filter(f) = st {
                    preds.push(self.pred(f)?);
                }
            }
            stages.push(preds);
            let plain_name = match &n.kind {
                ir::Kind::Name(name)
                    if n.preds.is_empty() && n.group.is_none() && !n.keep_array && !self.limits.any() =>
                {
                    Some(name)
                }
                _ => None,
            };
            steps.push(match plain_name {
                Some(name) => FastStep::Name {
                    name: name.as_str().into(),
                    sym: self.engine.intern(name),
                    cache: FieldCache::new(),
                },
                None => FastStep::Code(self.node(n)?),
            });
        }
        let nested = steps.iter().any(|s| matches!(s, FastStep::Code(_))) || stages.iter().any(|s| !s.is_empty());
        // under limits every step is guarded `Code`, never a `Name`, so `kernel_eligible` is false
        let kernel = kernel_eligible(&steps, &stages);
        let single_name = fp_single_name(&steps, &stages, p.first_is_var);
        let fp = FastPath { steps, stages, first_is_var: p.first_is_var, nested, kernel };
        if single_name {
            // `name` on one item: the step value itself (`finish(lookup(..))`), which `run_fast`
            // would return as its one-item sequence's item; arrays and a result that is a flagged
            // sequence (spliced by `flatten_step`) take `run_fast`
            return Ok(Some(code(move |ctx, input, fr| {
                if !input.is_array() {
                    let r = name_value(ctx.arena, &fp.steps[0], input);
                    if !matches!(r, Value::Array(a) if a.flags & flags::SEQUENCE != 0 && a.flags != flags::SEQUENCE) {
                        return Ok(r);
                    }
                }
                run_fast(ctx, &fp, input, fr)
            })));
        }
        Ok(Some(code(move |ctx, input, fr| run_fast(ctx, &fp, input, fr))))
    }
}

/// Current sequence: one item (no array allocated) or an array.
#[derive(Clone, Copy)]
enum Cur<'a> {
    One(Value<'a>),
    Many(Value<'a>),
}

#[inline]
fn fast_item<'a>(
    ctx: &mut Ctx<'a>,
    step: &FastStep,
    stages: &[pathc::PredCode],
    item: Value<'a>,
    fr: Fr<'a>,
) -> Result<Value<'a>> {
    let mut r = match step {
        FastStep::Name { name, sym, cache } => {
            let r = lookup(ctx.arena, item, name, *sym, cache);
            finish(ctx.arena, r, false)
        }
        FastStep::Code(c) => c(ctx, item, fr)?,
    };
    for p in stages {
        r = pathc::run_filter(ctx, p, r, fr, false)?;
    }
    Ok(r)
}

#[inline]
fn seq_from_vec<'a>(arena: &'a Arena, v: bumpalo::collections::Vec<'a, Value<'a>>) -> Value<'a> {
    arena.array_from_vec(v, flags::SEQUENCE)
}

fn run_fast<'a>(ctx: &mut Ctx<'a>, fp: &FastPath, input: Value<'a>, fr: Fr<'a>) -> Result<Value<'a>> {
    if fp.nested && ctx.stack_low_now() {
        return Err(super::stack_err());
    }
    if fp.kernel {
        return run_kernel(ctx, fp, input, fr);
    }
    let arena = ctx.arena;
    let mut cur = if input.is_array() && !fp.first_is_var { Cur::Many(input) } else { Cur::One(input) };
    let n = fp.steps.len();
    for (i, step) in fp.steps.iter().enumerate() {
        let last = i == n - 1;
        match cur {
            Cur::One(item) => {
                let r = fast_item(ctx, step, &fp.stages[i], item, fr)?;
                if r.is_undefined() {
                    return Ok(Value::Undefined);
                }
                if !r.is_array() || r.is_cons() {
                    // a one-item sequence
                    cur = Cur::One(r);
                } else if matches!(r, Value::Array(a) if a.flags == flags::SEQUENCE) {
                    // already a plain sequence: splicing it would copy it unchanged
                    if r.array_len() == 0 {
                        return Ok(r);
                    }
                    cur = Cur::Many(r);
                } else {
                    let mut v = arena.vec_with_capacity(1);
                    v.push(r);
                    let f = flatten_step(arena, v, last);
                    if f.is_array() && f.array_len() == 0 {
                        return Ok(f);
                    }
                    cur = Cur::Many(f);
                }
            }
            Cur::Many(Value::Array(a)) if fp.stages[i].is_empty() && matches!(step, FastStep::Name { .. }) => {
                // plain field step over a native array: the cached lookup inline in the loop
                // (perf-log 7th entry), the general code below for anything else
                let FastStep::Name { name, sym, cache } = step else { unreachable!() };
                let mut out = arena.vec_with_capacity(a.items.len());
                let mut nres = 0usize;
                let mut only: Value<'a> = Value::Undefined;
                for &item in a.items.iter() {
                    // same value as `fast_item`: `finish(lookup(..))`
                    let r = match item {
                        Value::Object(o) if o.dict.is_none() => {
                            let v = match cache.get(o.shape.id()).and_then(|s| o.values.get(s)) {
                                Some(v) => *v,
                                None => item.object_get_cached(cache, *sym, name, arena),
                            };
                            finish(arena, v, false)
                        }
                        _ => finish(arena, lookup(arena, item, name, *sym, cache), false),
                    };
                    if r.is_undefined() {
                        continue;
                    }
                    nres += 1;
                    only = r;
                    match r {
                        Value::Array(ra) if ra.flags & flags::CONS == 0 => out.extend_from_slice(ra.items),
                        _ if !r.is_array() || r.is_cons() => out.push(r),
                        _ => {
                            for v in r.array_iter(arena) {
                                out.push(v);
                            }
                        }
                    }
                }
                if last && nres == 1 && only.is_array() && !only.is_sequence() {
                    return Ok(only);
                }
                let f = seq_from_vec(arena, out);
                if f.array_len() == 0 {
                    return Ok(f);
                }
                cur = Cur::Many(f);
            }
            Cur::Many(arr) => {
                let mut out = arena.vec_with_capacity(arr.array_len());
                let mut nres = 0usize;
                let mut only: Value<'a> = Value::Undefined;
                crate::runtime::value::for_each_item!(arr, arena, item => {
                    let r = fast_item(ctx, step, &fp.stages[i], item, fr)?;
                    if r.is_undefined() {
                        continue;
                    }
                    nres += 1;
                    only = r;
                    if !r.is_array() || r.is_cons() {
                        out.push(r);
                    } else {
                        for v in r.array_iter(arena) {
                            out.push(v);
                        }
                    }
                });
                if last && nres == 1 && only.is_array() && !only.is_sequence() {
                    return Ok(only);
                }
                let f = seq_from_vec(arena, out);
                if f.array_len() == 0 {
                    return Ok(f);
                }
                cur = Cur::Many(f);
            }
        }
    }
    Ok(match cur {
        Cur::One(v) | Cur::Many(v) => v,
    })
}

// ---------------------------------------------------------------------------------------------
// single-pass path kernel
// ---------------------------------------------------------------------------------------------
//
// `run_path` evaluates a path step by step: each step maps every item of the previous step's
// sequence and flattens the per-item results one level into the next sequence (`flatten_step`).
// For a path of plain names that is a composition of order-preserving flat-maps, so the items can
// be followed depth first instead, each final value appended straight to one output vector with no
// intermediate sequence. Per item the kernel computes exactly the value `fast_item` computes
// (`finish(lookup(..))`, then the step's stage as `run_filter` does); a step's results are spliced
// as `flatten_step` splices them; the last step's "one result that is a non-sequence array is
// returned as it is" rule is kept by counting that step's defined per-item results across the
// whole walk (`nres`) and holding the first one back unspliced (`pending`) until a second comes.

/// Output of the kernel.
struct Kern<'a> {
    /// the last step's results, spliced
    out: bumpalo::collections::Vec<'a, Value<'a>>,
    /// number of defined per-item results of the last step (a sequence a stage built counts)
    nres: usize,
    /// the last step's first result while it is the only one, not spliced yet (a single result
    /// needs no vector, and a non-sequence array is returned as it is)
    pending: Option<Value<'a>>,
}

impl<'a> Kern<'a> {
    /// Append the items of a per-item result one level deep (`flatten_step`).
    #[inline(always)]
    fn splice(&mut self, arena: &'a Arena, r: Value<'a>) {
        match r {
            Value::Array(a) if a.flags & flags::CONS == 0 => self.out.extend_from_slice(a.items),
            _ if !r.is_array() || r.is_cons() => self.out.push(r),
            _ => {
                for v in r.array_iter(arena) {
                    self.out.push(v);
                }
            }
        }
    }

    /// A defined per-item result of the last step.
    #[inline(always)]
    fn value(&mut self, arena: &'a Arena, r: Value<'a>) {
        self.nres += 1;
        if self.nres == 1 {
            self.pending = Some(r);
            return;
        }
        if let Some(p) = self.pending.take() {
            self.splice(arena, p);
        }
        self.splice(arena, r);
    }

    /// A per-item result of the last step that a stage built as a sequence: it counts as a result;
    /// its items are pushed by the caller after this.
    #[inline(always)]
    fn seq(&mut self, arena: &'a Arena) {
        self.nres += 1;
        if let Some(p) = self.pending.take() {
            self.splice(arena, p);
        }
    }
}

/// Step value of a plain name for one item: `finish(lookup(..))`, with the shape slot read inline.
#[inline(always)]
fn name_value<'a>(arena: &'a Arena, step: &FastStep, item: Value<'a>) -> Value<'a> {
    let FastStep::Name { name, sym, cache } = step else { unreachable!("kernel steps are names") };
    match item {
        Value::Object(o) if o.dict.is_none() => {
            let v = match cache.get(o.shape.id()).and_then(|s| o.values.get(s)) {
                Some(v) => *v,
                None => item.object_get_cached(cache, *sym, name, arena),
            };
            finish(arena, v, false)
        }
        _ => finish(arena, lookup(arena, item, name, *sym, cache), false),
    }
}

fn run_kernel<'a>(ctx: &mut Ctx<'a>, fp: &FastPath, input: Value<'a>, fr: Fr<'a>) -> Result<Value<'a>> {
    let arena = ctx.arena;
    let mut k = Kern { out: arena.vec(), nres: 0, pending: None };
    if input.is_array() && !fp.first_is_var {
        crate::runtime::value::for_each_item!(input, arena, item => {
            k_item(ctx, fp, &mut k, 0, item, fr)?;
        });
    } else {
        k_item(ctx, fp, &mut k, 0, input, fr)?;
    }
    if let Some(p) = k.pending {
        // the last step's only result (nothing else was emitted): a non-sequence array is returned
        // as it is (`flatten_step`), a single item stands for its one-item sequence (the node's
        // `finish` would unwrap it), a sequence is spliced
        if !p.is_array() || !p.is_sequence() {
            return Ok(p);
        }
        k.splice(arena, p);
    }
    // a one-item sequence is returned as its item (the node's `finish` would unwrap it), as the
    // step-wise fast path does
    if k.out.len() == 1 && (!k.out[0].is_array() || k.out[0].is_cons()) {
        return Ok(k.out[0]);
    }
    Ok(seq_from_vec(arena, k.out))
}

/// Step `i` applied to one item of its input sequence.
#[inline]
fn k_item<'a>(ctx: &mut Ctx<'a>, fp: &FastPath, k: &mut Kern<'a>, i: usize, item: Value<'a>, fr: Fr<'a>) -> Result<()> {
    let arena = ctx.arena;
    let r = name_value(arena, &fp.steps[i], item);
    match fp.stages[i].first() {
        None => {
            if !r.is_undefined() {
                k_result(ctx, fp, k, i, r, fr)?;
            }
            Ok(())
        }
        // `run_filter` with a literal index, without its one-item sequence
        Some(p @ pathc::PredCode::Index(f)) => {
            if r.is_array() && r.array_flags() & flags::TUPLE != 0 {
                let r = pathc::run_filter(ctx, p, r, fr, false)?;
                return k_result(ctx, fp, k, i, r, fr);
            }
            let len = if r.is_array() { r.array_len() } else { 1 };
            // already floored by `Compiler::pred`
            let mut idx = *f;
            if idx < 0.0 {
                idx += len as f64;
            }
            let e = if idx >= 0.0 && (idx as usize) < len {
                if r.is_array() {
                    r.array_get(idx as usize, arena)
                } else {
                    r
                }
            } else {
                Value::Undefined
            };
            if e.is_undefined() {
                k_empty(ctx.arena, fp, k, i);
                Ok(())
            } else if e.is_array() {
                k_result(ctx, fp, k, i, e, fr)
            } else {
                k_one(ctx, fp, k, i, e, fr)
            }
        }
        // `run_filter`'s branch for a statically boolean predicate, streamed: the accepted items go
        // on at once. Any other predicate value means index semantics: everything this item added
        // is taken back (the later steps are pure lookups) and the general filter runs.
        Some(p @ pathc::PredCode::Bool(c)) => {
            if !r.is_array() {
                match c(ctx, r, fr)? {
                    Value::Bool(true) => return k_one(ctx, fp, k, i, r, fr),
                    Value::Bool(false) | Value::Undefined => {
                        k_empty(arena, fp, k, i);
                        return Ok(());
                    }
                    _ => {}
                }
            } else if r.array_flags() & flags::TUPLE == 0 {
                let (mark, nres, pending) = (k.out.len(), k.nres, k.pending);
                let last = i + 1 == fp.steps.len();
                if last {
                    k.seq(arena);
                }
                let mut plain = true;
                crate::runtime::value::for_each_item!(r, arena, x => {
                    match c(ctx, x, fr)? {
                        Value::Bool(true) => {
                            if last {
                                k.out.push(x);
                            } else {
                                k_item(ctx, fp, k, i + 1, x, fr)?;
                            }
                        }
                        Value::Bool(false) | Value::Undefined => {}
                        _ => {
                            plain = false;
                            break;
                        }
                    }
                });
                if plain {
                    return Ok(());
                }
                k.out.truncate(mark);
                k.nres = nres;
                k.pending = pending;
            }
            let r = pathc::run_filter(ctx, p, r, fr, false)?;
            k_result(ctx, fp, k, i, r, fr)
        }
        Some(p) => {
            let r = pathc::run_filter(ctx, p, r, fr, false)?;
            k_result(ctx, fp, k, i, r, fr)
        }
    }
}

/// A defined per-item result `r` of step `i`, spliced one level (`flatten_step`).
#[inline]
fn k_result<'a>(ctx: &mut Ctx<'a>, fp: &FastPath, k: &mut Kern<'a>, i: usize, r: Value<'a>, fr: Fr<'a>) -> Result<()> {
    let arena = ctx.arena;
    if i + 1 == fp.steps.len() {
        k.value(arena, r);
        return Ok(());
    }
    match r {
        // the last step, a plain name without stage, over a native array: one tight loop (the
        // same values as `k_item` + `k_result` per item; keeps the memory reads of the items
        // independent of each other, as the step-wise loop had them)
        Value::Array(a) if a.flags & flags::CONS == 0 && i + 2 == fp.steps.len() && fp.stages[i + 1].is_empty() => {
            let step = &fp.steps[i + 1];
            k.out.reserve(a.items.len());
            for &x in a.items {
                let v = name_value(arena, step, x);
                if !v.is_undefined() {
                    k.value(arena, v);
                }
            }
        }
        Value::Array(a) if a.flags & flags::CONS == 0 => {
            for &x in a.items {
                k_item(ctx, fp, k, i + 1, x, fr)?;
            }
        }
        _ if !r.is_array() || r.is_cons() => k_item(ctx, fp, k, i + 1, r, fr)?,
        _ => {
            for x in r.array_iter(arena) {
                k_item(ctx, fp, k, i + 1, x, fr)?;
            }
        }
    }
    Ok(())
}

/// Step `i` produced the one-item sequence `[e]` (a stage kept one item).
#[inline]
fn k_one<'a>(ctx: &mut Ctx<'a>, fp: &FastPath, k: &mut Kern<'a>, i: usize, e: Value<'a>, fr: Fr<'a>) -> Result<()> {
    if i + 1 == fp.steps.len() {
        k.seq(ctx.arena);
        k.out.push(e);
        Ok(())
    } else {
        k_item(ctx, fp, k, i + 1, e, fr)
    }
}

/// Step `i` produced an empty sequence (a stage kept nothing): it still counts as a result.
#[inline]
fn k_empty<'a>(arena: &'a Arena, fp: &FastPath, k: &mut Kern<'a>, i: usize) {
    if i + 1 == fp.steps.len() {
        k.seq(arena);
    }
}

// ---------------------------------------------------------------------------------------------
// object constructors with constant keys, applied to a single (non-array) context item
// ---------------------------------------------------------------------------------------------

use crate::runtime::shape::{EngineInner, Shape};
use std::sync::Arc;

struct ObjFast {
    keys: Vec<Box<str>>,
    shape: *const Shape,
    /// The shape table (and so `shape`) lives as long as the engine, which outlives every call of
    /// this code (an evaluation holds the engine through its `Expression`). Weak, not Arc: code
    /// compiled by `$eval` sits in the engine's own cache and an Arc would be a reference cycle.
    _engine: std::sync::Weak<EngineInner>,
    generic: super::pathc::GroupCode,
}

// SAFETY: `shape` points into the shape table owned by `_engine` (never freed before it) and is
// only read.
unsafe impl Send for ObjFast {}
// SAFETY: see the `Send` impl above.
unsafe impl Sync for ObjFast {}

const OBJ_MAX: usize = 16;

impl Compiler {
    /// `{ "k1": e1, "k2": e2 }` with distinct constant keys: for a single context item the
    /// grouping machinery (hash map, entry list) is unnecessary; the object is built straight
    /// from a precomputed shape. Arrays / missing input go through the generic grouping code.
    pub(super) fn fast_object(&self, g: &ir::Group) -> Result<Option<Code>> {
        if g.pairs.is_empty() || g.pairs.len() > OBJ_MAX {
            return Ok(None);
        }
        let mut keys: Vec<Box<str>> = Vec::with_capacity(g.pairs.len());
        for (k, _) in &g.pairs {
            match &k.kind {
                ir::Kind::Const(ir::Cst::Str(s))
                    if k.preds.is_empty()
                        && k.group.is_none()
                        && !k.keep_array
                        && s != "_jsonata_lambda"
                        && s != "_jsonata_function"
                        && !keys.iter().any(|x| &**x == s.as_str()) =>
                {
                    keys.push(s.as_str().into())
                }
                _ => return Ok(None),
            }
        }
        let refs: Vec<&str> = keys.iter().map(|k| &**k).collect();
        let Some(shape) = self.engine.shape_for_keys(&refs) else { return Ok(None) };
        let shape: *const Shape = shape;
        // the value codes are those of the generic group (compiled once: compiling them twice
        // would make nested object constructors cost time exponential in their depth)
        let of = ObjFast { keys, shape, _engine: Arc::downgrade(&self.engine), generic: self.group(g, false)? };
        Ok(Some(code(move |ctx, input, fr| {
            let of = &of; // capture the whole struct (it carries the Send/Sync impls)
            if ctx.stack_low_now() {
                return Err(super::stack_err());
            }
            if input.is_array() || input.is_undefined() {
                return super::pathc::run_group(ctx, &of.generic, input, fr);
            }
            let n = of.generic.pairs.len();
            let mut vals = [Value::Undefined; OBJ_MAX];
            let mut all = true;
            for (i, (_, c)) in of.generic.pairs.iter().enumerate() {
                let v = c(ctx, input, fr)?;
                all &= !v.is_undefined();
                vals[i] = v;
            }
            if all {
                // SAFETY: see `ObjFast`; the shape outlives the evaluation (the expression owns the engine).
                let shape: &Shape = unsafe { &*of.shape };
                return Ok(ctx.arena.object_with_shape(shape, &vals[..n]));
            }
            let mut pairs: [(&str, Value<'_>); OBJ_MAX] = [("", Value::Undefined); OBJ_MAX];
            for i in 0..n {
                pairs[i] = (&of.keys[i], vals[i]);
            }
            Ok(ctx.arena.object_from_pairs(ctx.engine, &pairs[..n]))
        })))
    }
}
