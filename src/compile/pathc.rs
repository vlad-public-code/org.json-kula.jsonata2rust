//! Path evaluation: steps, predicates (`evaluateFilter`), tuple streams, sort, group-by.
//! Port of the corresponding parts of jsonata.js (`evaluatePath`, `evaluateStep`,
//! `evaluateTupleStep`, `evaluateFilter`, `evaluateSortExpression`, `evaluateGroupExpression`).

use std::collections::HashMap;

use crate::error::{Arg, JsonataError, Result};
use crate::ir::{self, PathPlan, StepNode};
use crate::runtime::ctx::Ctx;
use crate::runtime::lambda::Frame;
use crate::runtime::path::{cmp_str, flatten_step, is_numeric, json_arg, lookup, seq1};
use crate::runtime::shape::{EngineInner, FieldCache};
use crate::runtime::value::{flags, Value};

use super::{code, Code, Compiler, Fr};

pub enum PredCode {
    Index(f64),
    Expr(Code),
    /// statically boolean (comparison / `and` / `or`): the result is `Bool` or `Undefined`, never a
    /// number or array, so no positional-index handling is needed
    Bool(Code),
}

pub struct GroupCode {
    pub fast: Option<super::fuse::GroupFast>,
    pub pairs: Vec<(Code, Code)>,
    pub pos: usize,
    pub tuple_scope: bool,
}

/// A plain field name used as a sort key: read straight through its inline cache.
pub(super) struct NameKey {
    pub name: Box<str>,
    pub sym: crate::runtime::shape::Symbol,
    pub cache: crate::runtime::shape::FieldCache,
}

/// An order-by term: descending?, key expression, and the field when the key is a plain name.
pub(super) type Term = (bool, Code, Option<NameKey>);

enum StageCode {
    Filter(PredCode),
    Index(Box<str>),
}

enum StepNodeCode {
    Expr(Code),
    Sort(Vec<Term>, bool),
}

struct StepCode {
    node: StepNodeCode,
    tuple: bool,
    focus: Option<Box<str>>,
    index: Option<Box<str>>,
    ancestor: Option<Box<str>>,
    consarray: bool,
    stages: Vec<StageCode>,
    in_tuple_scope: bool,
}

struct PathCode {
    steps: Vec<StepCode>,
    keep_singleton: bool,
    tuple_result: bool,
    first_is_var: bool,
    group: Option<GroupCode>,
}

pub fn name_code(engine: &EngineInner, name: &str) -> Code {
    let sym = engine.intern(name);
    let cache = FieldCache::new();
    let name: Box<str> = name.into();
    code(move |ctx, input, _| Ok(lookup(ctx.arena, input, &name, sym, &cache)))
}

impl Compiler {
    pub(super) fn path(&self, p: &PathPlan) -> Result<Code> {
        // before compiling the generic steps: compiling them twice would make nested paths
        // (`a.(b.(c...))`) cost time exponential in their depth
        if self.fast {
            if let Some(c) = self.fast_path(p)? {
                return Ok(c);
            }
        }
        let mut steps = Vec::with_capacity(p.steps.len());
        for s in &p.steps {
            let node = match &s.node {
                StepNode::Expr(n) => StepNodeCode::Expr(self.node(n)?),
                StepNode::Sort(terms) => {
                    let mut v = Vec::new();
                    for t in terms {
                        let nk = if self.fast && !self.limits.any() {
                            super::fuse::plain_name_key(&t.expr).map(|name| NameKey {
                                name: name.into(),
                                sym: self.engine.intern(name),
                                cache: crate::runtime::shape::FieldCache::new(),
                            })
                        } else {
                            None
                        };
                        v.push((t.desc, self.node(&t.expr)?, nk));
                    }
                    StepNodeCode::Sort(v, self.fast)
                }
            };
            let mut stages = Vec::new();
            for st in &s.stages {
                stages.push(match st {
                    ir::Stage::Filter(f) => StageCode::Filter(self.pred(f)?),
                    ir::Stage::Index(n) => StageCode::Index(n.as_str().into()),
                });
            }
            steps.push(StepCode {
                node,
                tuple: s.tuple,
                focus: s.focus.as_deref().map(Into::into),
                index: s.index.as_deref().map(Into::into),
                ancestor: s.ancestor.as_deref().map(Into::into),
                consarray: s.consarray,
                stages,
                in_tuple_scope: s.in_tuple_scope,
            });
        }
        let tuple_path = p.first_tuple.is_some();
        let group = match &p.group {
            Some(g) => Some(self.group(g, tuple_path)?),
            None => None,
        };
        let pc = PathCode {
            steps,
            keep_singleton: p.keep_singleton,
            tuple_result: p.tuple_result,
            first_is_var: p.first_is_var,
            group,
        };
        // fast path: all steps are plain names/expressions in value mode
        Ok(code(move |ctx, input, fr| run_path(ctx, &pc, input, fr)))
    }
}

// ---------------------------------------------------------------------------------------------
// tuples
// ---------------------------------------------------------------------------------------------

#[inline]
fn tuple_at<'a>(ctx: &Ctx<'a>, t: Value<'a>) -> Value<'a> {
    t.object_get("@", ctx.arena)
}

/// Frame binding every property of `tuple` (except `@`) by name (`createFrameFromTuple`).
fn tuple_frame<'a>(ctx: &Ctx<'a>, parent: Fr<'a>, tuple: Value<'a>) -> Fr<'a> {
    let arena = ctx.arena;
    let mut names: bumpalo::collections::Vec<'a, &'a str> = bumpalo::collections::Vec::new_in(arena.bump());
    let mut vals = arena.vec();
    for (k, v) in tuple.object_iter(arena) {
        if k != "@" {
            names.push(k);
            vals.push(v);
        }
    }
    let names = names.into_bump_slice();
    let f = Frame::with_names(arena, Some(parent), names);
    for (i, v) in vals.iter().enumerate() {
        f.set(i, *v);
    }
    f
}

fn tuple_with<'a>(ctx: &Ctx<'a>, base: Value<'a>, set: &[(&str, Value<'a>)]) -> Value<'a> {
    let mut pairs: Vec<(&str, Value<'a>)> = base.object_iter(ctx.arena).collect();
    pairs.extend_from_slice(set);
    ctx.arena.object_from_pairs(ctx.engine, &pairs)
}

fn tuple_merge<'a>(ctx: &Ctx<'a>, base: Value<'a>, over: Value<'a>) -> Value<'a> {
    let mut pairs: Vec<(&str, Value<'a>)> = base.object_iter(ctx.arena).collect();
    pairs.extend(over.object_iter(ctx.arena));
    ctx.arena.object_from_pairs(ctx.engine, &pairs)
}

// ---------------------------------------------------------------------------------------------
// filters
// ---------------------------------------------------------------------------------------------

/// `evaluateFilter`: apply a predicate to a value/sequence/tuple stream.
pub fn run_filter<'a>(
    ctx: &mut Ctx<'a>,
    pred: &PredCode,
    input: Value<'a>,
    fr: Fr<'a>,
    tuple_scope: bool,
) -> Result<Value<'a>> {
    let arena = ctx.arena;
    let is_tuple = input.is_array() && input.array_flags() & flags::TUPLE != 0;
    if let PredCode::Bool(c) = pred {
        if !is_tuple && !tuple_scope {
            // A predicate that is statically boolean (or a built-in such as `$contains` that normally is)
            // yields `Bool` / `Undefined`; any other result (a shadowed built-in returning a number,
            // say) means "index" semantics, so the whole filter is redone by the general code below.
            if !input.is_array() {
                match c(ctx, input, fr)? {
                    Value::Bool(true) => return Ok(arena.array(&[input], flags::SEQUENCE)),
                    Value::Bool(false) | Value::Undefined => return Ok(arena.array(&[], flags::SEQUENCE)),
                    _ => {}
                }
            } else {
                let mut out = arena.vec();
                let mut plain = true;
                crate::runtime::value::for_each_item!(input, arena, item => {
                    match c(ctx, item, fr)? {
                        Value::Bool(true) => out.push(item),
                        Value::Bool(false) | Value::Undefined => {}
                        _ => {
                            plain = false;
                            break;
                        }
                    }
                });
                if plain {
                    return Ok(arena.array_from_vec(out, flags::SEQUENCE));
                }
            }
        }
    }
    let rflags = flags::SEQUENCE | if is_tuple { flags::TUPLE } else { 0 };
    let input = if input.is_array() { input } else { seq1(arena, input) };
    let len = input.array_len();
    match pred {
        PredCode::Index(f) => {
            let mut idx = f.floor();
            if idx < 0.0 {
                idx += len as f64;
            }
            let item = if idx >= 0.0 && (idx as usize) < len {
                input.array_get(idx as usize, arena)
            } else {
                Value::Undefined
            };
            if item.is_undefined() {
                Ok(arena.array(&[], rflags))
            } else if item.is_array() {
                Ok(item)
            } else {
                Ok(arena.array(&[item], rflags))
            }
        }
        PredCode::Expr(c) | PredCode::Bool(c) => {
            let mut out = arena.vec();
            for (index, item) in input.array_iter(arena).enumerate() {
                let (context, env) = if is_tuple {
                    (tuple_at(ctx, item), if tuple_scope { tuple_frame(ctx, fr, item) } else { fr })
                } else if tuple_scope {
                    (item, Frame::with_names(arena, Some(fr), &[]))
                } else {
                    (item, fr)
                };
                let res = c(ctx, context, env)?;
                let mut matched = false;
                let mut handled = false;
                if let Value::Number(_) = res {
                    if is_numeric(res)? {
                        handled = true;
                        let mut ii = res.as_f64().unwrap().floor();
                        if ii < 0.0 {
                            ii += len as f64;
                        }
                        matched = ii == index as f64;
                    }
                } else if res.is_array() {
                    let mut all = true;
                    for x in res.array_iter(arena) {
                        if !is_numeric(x)? {
                            all = false;
                            break;
                        }
                    }
                    if all {
                        handled = true;
                        for x in res.array_iter(arena) {
                            let mut ii = x.as_f64().unwrap().floor();
                            if ii < 0.0 {
                                ii += len as f64;
                            }
                            if ii == index as f64 {
                                out.push(item);
                            }
                        }
                    }
                }
                if !handled {
                    matched = res.boolean_cast().unwrap_or(false);
                }
                if matched {
                    out.push(item);
                }
            }
            Ok(arena.array_from_vec(out, rflags))
        }
    }
}

fn apply_stages<'a>(
    ctx: &mut Ctx<'a>,
    stages: &[StageCode],
    input: Value<'a>,
    fr: Fr<'a>,
    tuple_scope: bool,
) -> Result<Value<'a>> {
    let mut result = input;
    for st in stages {
        match st {
            StageCode::Filter(p) => result = run_filter(ctx, p, result, fr, tuple_scope)?,
            StageCode::Index(name) => {
                let fl = result.array_flags();
                let mut out = ctx.arena.vec_with_capacity(result.array_len());
                for (i, t) in result.array_iter(ctx.arena).enumerate() {
                    out.push(tuple_with(ctx, t, &[(name, Value::Number(i as f64))]));
                }
                result = ctx.arena.array_from_vec(out, fl);
            }
        }
    }
    Ok(result)
}

// ---------------------------------------------------------------------------------------------
// paths
// ---------------------------------------------------------------------------------------------

fn expr_code(step: &StepCode) -> Option<&Code> {
    match &step.node {
        StepNodeCode::Expr(c) => Some(c),
        _ => None,
    }
}

fn run_path<'a>(ctx: &mut Ctx<'a>, pc: &PathCode, input: Value<'a>, fr: Fr<'a>) -> Result<Value<'a>> {
    if ctx.stack_low_now() {
        return Err(super::stack_err());
    }
    let arena = ctx.arena;
    let mut input_seq = if input.is_array() && !pc.first_is_var { input } else { seq1(arena, input) };
    let mut result = Value::Undefined;
    let mut is_tuple = false;
    let mut tuples: Option<Value<'a>> = None;
    let n = pc.steps.len();
    for (i, step) in pc.steps.iter().enumerate() {
        if step.tuple {
            is_tuple = true;
        }
        if i == 0 && step.consarray {
            result = (expr_code(step).expect("consarray step"))(ctx, input_seq, fr)?;
        } else if is_tuple {
            tuples = Some(tuple_step(ctx, step, input_seq, tuples, fr)?);
        } else {
            result = eval_step(ctx, step, input_seq, fr, i == n - 1)?;
        }
        if !is_tuple && (result.is_undefined() || (result.is_array() && result.array_len() == 0)) {
            break;
        }
        if step.focus.is_none() {
            input_seq = result;
        }
    }
    if is_tuple {
        let t = tuples.unwrap_or_else(|| arena.array(&[], flags::SEQUENCE | flags::TUPLE));
        if pc.tuple_result {
            result = t;
        } else {
            let mut out = arena.vec_with_capacity(t.array_len());
            for x in t.array_iter(arena) {
                out.push(tuple_at(ctx, x));
            }
            result = arena.array_from_vec(out, flags::SEQUENCE);
        }
    }
    if pc.keep_singleton {
        if result.is_array() && result.is_cons() && !result.is_sequence() {
            result = seq1(arena, result);
        }
        if let Value::Array(a) = result {
            result = arena.array_from_slice(a.items, a.flags | flags::KEEP_SINGLETON);
        } else if result.is_array() {
            result = arena.with_flags(result, flags::KEEP_SINGLETON);
        }
    }
    if let Some(g) = &pc.group {
        let gin = if is_tuple { tuples.unwrap_or(result) } else { result };
        result = run_group(ctx, g, gin, fr)?;
    }
    Ok(result)
}

fn eval_step<'a>(ctx: &mut Ctx<'a>, step: &StepCode, input: Value<'a>, fr: Fr<'a>, last: bool) -> Result<Value<'a>> {
    let arena = ctx.arena;
    match &step.node {
        StepNodeCode::Sort(terms, fast) => {
            let r = sort_values(ctx, terms, input, fr, false, *fast)?;
            apply_stages(ctx, &step.stages, r, fr, false)
        }
        StepNodeCode::Expr(c) => {
            let input = if input.is_array() { input } else { seq1(arena, input) };
            let mut results = arena.vec_with_capacity(input.array_len());
            for item in input.array_iter(arena) {
                let mut res = c(ctx, item, fr)?;
                for st in &step.stages {
                    if let StageCode::Filter(p) = st {
                        res = run_filter(ctx, p, res, fr, false)?;
                    }
                }
                if !res.is_undefined() {
                    results.push(res);
                }
            }
            Ok(flatten_step(arena, results, last))
        }
    }
}

fn tuple_step<'a>(
    ctx: &mut Ctx<'a>,
    step: &StepCode,
    input: Value<'a>,
    tuples: Option<Value<'a>>,
    fr: Fr<'a>,
) -> Result<Value<'a>> {
    let arena = ctx.arena;
    match &step.node {
        StepNodeCode::Sort(terms, fast) => {
            let result = match tuples {
                Some(t) => {
                    let r = sort_values(ctx, terms, t, fr, true, *fast)?;
                    // keep the tuple-stream flag so later stages bind tuple frames
                    match r {
                        Value::Array(a) => arena.array_from_slice(a.items, flags::SEQUENCE | flags::TUPLE),
                        o => o,
                    }
                }
                None => {
                    // the terms were compiled inside the tuple scope (`lower::path`): give them its
                    // frame, empty since no tuple binds anything yet (as `run_filter` does)
                    let env = Frame::with_names(arena, Some(fr), &[]);
                    let sorted = sort_values(ctx, terms, input, env, false, *fast)?;
                    let mut out = arena.vec();
                    for (ss, item) in sorted.array_iter(arena).enumerate() {
                        let mut pairs: Vec<(&str, Value<'a>)> = vec![("@", item)];
                        if let Some(ix) = &step.index {
                            pairs.push((ix, Value::Number(ss as f64)));
                        }
                        out.push(arena.object_from_pairs(ctx.engine, &pairs));
                    }
                    arena.array_from_vec(out, flags::SEQUENCE | flags::TUPLE)
                }
            };
            apply_stages(ctx, &step.stages, result, fr, true)
        }
        StepNodeCode::Expr(c) => {
            let tuples_in: Vec<Value<'a>> = match tuples {
                Some(t) => t.array_iter(arena).collect(),
                None => {
                    let input = if input.is_array() { input } else { seq1(arena, input) };
                    input.array_iter(arena).map(|item| arena.object_from_pairs(ctx.engine, &[("@", item)])).collect()
                }
            };
            let mut out = arena.vec();
            for t in tuples_in {
                let at = tuple_at(ctx, t);
                let env = if step.in_tuple_scope { tuple_frame(ctx, fr, t) } else { fr };
                let res = c(ctx, at, env)?;
                if res.is_undefined() {
                    continue;
                }
                let res = if res.is_array() { res } else { arena.array(&[res], 0) };
                let res_tuple = res.array_flags() & flags::TUPLE != 0;
                for (bb, r) in res.array_iter(arena).enumerate() {
                    let tuple = if res_tuple {
                        tuple_merge(ctx, t, r)
                    } else {
                        let mut set: Vec<(&str, Value<'a>)> = Vec::with_capacity(4);
                        if let Some(f) = &step.focus {
                            set.push((f, r));
                            set.push(("@", at));
                        } else {
                            set.push(("@", r));
                        }
                        if let Some(ix) = &step.index {
                            set.push((ix, Value::Number(bb as f64)));
                        }
                        if let Some(a) = &step.ancestor {
                            set.push((a, at));
                        }
                        tuple_with(ctx, t, &set)
                    };
                    out.push(tuple);
                }
            }
            let result = arena.array_from_vec(out, flags::SEQUENCE | flags::TUPLE);
            apply_stages(ctx, &step.stages, result, fr, true)
        }
    }
}

// ---------------------------------------------------------------------------------------------
// sort
// ---------------------------------------------------------------------------------------------

fn sort_err<'a>(code: &str, vals: &[Value<'a>]) -> Box<JsonataError> {
    let mut args: Vec<(&str, Arg)> = vec![("value", json_arg(vals[0]))];
    if vals.len() > 1 {
        args.push(("value2", json_arg(vals[1])));
    }
    JsonataError::with_args(code, 0, &args).boxed()
}

struct SortCtx<'s, 'a> {
    terms: &'s [Term],
    items: &'a [Value<'a>],
    /// `items.len() * terms.len()` memoised sort keys, row-major
    keys: Vec<Option<Value<'a>>>,
    envs: Vec<Option<Fr<'a>>>,
    tuple: bool,
    fr: Fr<'a>,
}

impl<'s, 'a> SortCtx<'s, 'a> {
    fn key(&mut self, ctx: &mut Ctx<'a>, i: usize, t: usize) -> Result<Value<'a>> {
        if let Some(v) = self.keys[i * self.terms.len() + t] {
            return Ok(v);
        }
        let (context, env) = if self.tuple {
            let env = match self.envs[i] {
                Some(e) => e,
                None => {
                    let e = tuple_frame(ctx, self.fr, self.items[i]);
                    self.envs[i] = Some(e);
                    e
                }
            };
            (tuple_at(ctx, self.items[i]), env)
        } else {
            (self.items[i], self.fr)
        };
        let v = (self.terms[t].1)(ctx, context, env)?;
        self.keys[i * self.terms.len() + t] = Some(v);
        Ok(v)
    }

    /// true = swap (a sorts after b)
    fn swap(&mut self, ctx: &mut Ctx<'a>, a: usize, b: usize) -> Result<bool> {
        let mut comp = 0i32;
        let mut t = 0;
        while comp == 0 && t < self.terms.len() {
            let aa = self.key(ctx, a, t)?;
            let bb = self.key(ctx, b, t)?;
            let desc = self.terms[t].0;
            t += 1;
            if aa.is_undefined() {
                comp = if bb.is_undefined() { 0 } else { 1 };
                continue;
            }
            if bb.is_undefined() {
                comp = -1;
                continue;
            }
            let a_ok = matches!(aa, Value::String(_) | Value::Number(_));
            let b_ok = matches!(bb, Value::String(_) | Value::Number(_));
            if !a_ok || !b_ok {
                return Err(sort_err("T2008", &[if !a_ok { aa } else { bb }]));
            }
            let ord = match (aa, bb) {
                (Value::Number(x), Value::Number(y)) => {
                    if x == y {
                        continue;
                    }
                    x < y
                }
                (Value::String(x), Value::String(y)) => {
                    if x.as_str() == y.as_str() {
                        continue;
                    }
                    cmp_str(x.as_str(), y.as_str()) == std::cmp::Ordering::Less
                }
                _ => return Err(sort_err("T2007", &[aa, bb])),
            };
            comp = if ord { -1 } else { 1 };
            if desc {
                comp = -comp;
            }
        }
        Ok(comp == 1)
    }

    /// Stable merge sort of `idx` (same comparison sequence as the reference `msort`), using one
    /// scratch buffer for all merge levels.
    fn msort(&mut self, ctx: &mut Ctx<'a>, idx: &mut [usize], buf: &mut Vec<usize>) -> Result<()> {
        if idx.len() <= 1 {
            return Ok(());
        }
        let mid = idx.len() / 2;
        {
            let (l, r) = idx.split_at_mut(mid);
            self.msort(ctx, l, buf)?;
            self.msort(ctx, r, buf)?;
        }
        buf.clear();
        let (mut i, mut j) = (0, mid);
        while i < mid && j < idx.len() {
            if self.swap(ctx, idx[i], idx[j])? {
                buf.push(idx[j]);
                j += 1;
            } else {
                buf.push(idx[i]);
                i += 1;
            }
        }
        buf.extend_from_slice(&idx[i..mid]);
        buf.extend_from_slice(&idx[j..]);
        idx.copy_from_slice(buf);
        Ok(())
    }
}

/// Order-preserving integer for a finite or infinite `f64` (`-0` equals `+0`, as the comparison
/// has it); inverted for a descending term.
#[inline]
fn ord_key(x: f64, desc: bool) -> u64 {
    let x = if x == 0.0 { 0.0 } else { x };
    let b = x.to_bits();
    let k = if b >> 63 == 1 { !b } else { b | (1 << 63) };
    if desc {
        !k
    } else {
        k
    }
}

/// The sort order for numeric (or undefined) keys only: every term becomes `(undefined flag, key)`
/// integers (undefined sorts last, also for a descending term) and the original position breaks
/// ties, which is exactly the order of a stable sort with the reference comparison.
fn sort_numeric_keys(terms: &[Term], keys: &[Value<'_>], n: usize, nt: usize) -> Vec<usize> {
    let word = |i: usize, t: usize| -> (u64, u64) {
        match keys[i * nt + t] {
            Value::Number(x) => (0, ord_key(x, terms[t].0)),
            _ => (1, 0),
        }
    };
    if nt == 1 {
        let mut v: Vec<(u64, u64, u32)> = (0..n)
            .map(|i| {
                let (f, k) = word(i, 0);
                (f, k, i as u32)
            })
            .collect();
        v.sort_unstable();
        return v.into_iter().map(|(_, _, i)| i as usize).collect();
    }
    let w = 2 * nt;
    let mut flat: Vec<u64> = Vec::with_capacity(n * w);
    for i in 0..n {
        for t in 0..nt {
            let (f, k) = word(i, t);
            flat.push(f);
            flat.push(k);
        }
    }
    let mut idx: Vec<u32> = (0..n as u32).collect();
    idx.sort_unstable_by(|&a, &b| {
        let (a, b) = (a as usize, b as usize);
        flat[a * w..a * w + w].cmp(&flat[b * w..b * w + w]).then(a.cmp(&b))
    });
    idx.into_iter().map(|i| i as usize).collect()
}

/// jsonata `evaluateSortExpression` (via `fn.sort`).
/// The order-by sort when every sort key is a finite number or a string (or undefined) and no key
/// evaluation fails: the comparison is then a consistent total preorder, whose stable result is the
/// same whatever the algorithm, so the standard stable sort over precomputed keys gives exactly the
/// reference's order. `None` = use the reference algorithm (it reports errors in its own order).
fn sort_by_keys<'a>(ctx: &mut Ctx<'a>, terms: &[Term], items: &[Value<'a>], fr: Fr<'a>) -> Option<Vec<usize>> {
    use std::cmp::Ordering;
    let (n, nt) = (items.len(), terms.len());
    let mut keys: Vec<Value<'a>> = Vec::with_capacity(n * nt);
    for item in items {
        for (_, kc, nk) in terms {
            if let (Some(nk), true) = (nk, item.is_object()) {
                keys.push(item.object_get_cached(&nk.cache, nk.sym, &nk.name, ctx.arena));
            } else {
                keys.push(kc(ctx, *item, fr).ok()?);
            }
        }
    }
    let mut any_text = false;
    for t in 0..nt {
        let (mut num, mut text) = (false, false);
        for i in 0..n {
            match keys[i * nt + t] {
                Value::Undefined => {}
                Value::Number(x) if !x.is_nan() => num = true,
                Value::String(_) => text = true,
                _ => return None,
            }
        }
        if num && text {
            return None;
        }
        any_text |= text;
    }
    if !any_text {
        return Some(sort_numeric_keys(terms, &keys, n, nt));
    }
    let mut idx: Vec<usize> = (0..n).collect();
    idx.sort_by(|&a, &b| {
        for (t, (desc, _, _)) in terms.iter().enumerate() {
            let ord = match (keys[a * nt + t], keys[b * nt + t]) {
                (Value::Undefined, Value::Undefined) => Ordering::Equal,
                // undefined sorts last, also for a descending term
                (Value::Undefined, _) => return Ordering::Greater,
                (_, Value::Undefined) => return Ordering::Less,
                (Value::Number(x), Value::Number(y)) => x.partial_cmp(&y).unwrap_or(Ordering::Equal),
                (Value::String(x), Value::String(y)) => cmp_str(x.as_str(), y.as_str()),
                _ => Ordering::Equal,
            };
            let ord = if *desc { ord.reverse() } else { ord };
            if ord != Ordering::Equal {
                return ord;
            }
        }
        Ordering::Equal
    });
    Some(idx)
}

fn sort_values<'a>(
    ctx: &mut Ctx<'a>,
    terms: &[Term],
    input: Value<'a>,
    fr: Fr<'a>,
    tuple: bool,
    fast: bool,
) -> Result<Value<'a>> {
    if input.is_undefined() {
        return Ok(Value::Undefined);
    }
    // the input's own items when native (no copy), else an arena copy
    let items: &'a [Value<'a>] = match input {
        Value::Array(a) => a.items,
        _ => bumpalo::collections::Vec::from_iter_in(input.array_iter(ctx.arena), ctx.arena.bump()).into_bump_slice(),
    };
    if items.len() <= 1 {
        return Ok(input);
    }
    let n = items.len();
    // the sort keys and index vectors below live on the system heap for this call only: count
    // them against the arena limit
    ctx.check_alloc(n.saturating_mul(16 * terms.len() + 48))?;
    if !tuple && fast {
        if let Some(sorted) = sort_by_keys(ctx, terms, items, fr) {
            let mut out = ctx.arena.vec_with_capacity(n);
            for i in sorted {
                out.push(items[i]);
            }
            return Ok(ctx.arena.array_from_vec(out, 0));
        }
    }
    let mut sc = SortCtx { terms, items, keys: vec![None; n * terms.len()], envs: vec![None; n], tuple, fr };
    let mut sorted: Vec<usize> = (0..n).collect();
    let mut buf: Vec<usize> = Vec::with_capacity(n);
    sc.msort(ctx, &mut sorted, &mut buf)?;
    let mut out = ctx.arena.vec_with_capacity(n);
    for i in sorted {
        out.push(sc.items[i]);
    }
    Ok(ctx.arena.array_from_vec(out, 0))
}

// ---------------------------------------------------------------------------------------------
// group-by
// ---------------------------------------------------------------------------------------------

struct Entry<'a> {
    key: &'a str,
    data: Value<'a>,
    /// accumulated items from the second one on (jsonata `append`ed them one by one, which is
    /// quadratic; the array is built once at the end)
    more: Option<bumpalo::collections::Vec<'a, Value<'a>>>,
    expr_index: usize,
}

/// `fn.append(a, b)` applied repeatedly: the first item stays as is, later ones are spliced in.
fn finish_entry<'a>(arena: &'a crate::runtime::arena::Arena, e: &mut Entry<'a>) {
    if let Some(more) = e.more.take() {
        let mut out = arena.vec_with_capacity(more.len() + 1);
        if e.data.is_array() {
            out.extend(e.data.array_iter(arena));
        } else {
            out.push(e.data);
        }
        for m in more {
            if m.is_array() {
                out.extend(m.array_iter(arena));
            } else {
                out.push(m);
            }
        }
        e.data = arena.array_from_vec(out, 0);
    }
}

fn reduce_tuple_stream<'a>(ctx: &Ctx<'a>, data: Value<'a>) -> Value<'a> {
    if !data.is_array() {
        return data;
    }
    let arena = ctx.arena;
    let mut it = data.array_iter(arena);
    let first = match it.next() {
        Some(f) => f,
        None => return Value::Undefined,
    };
    // Repeated `fn.append` per bound name, without the quadratic copying: keep the
    // first defined value and collect later defined ones; `append(undefined, b) = b` and
    // `append(a, undefined) = a`, so one defined value stays as it is (flags included) and two or
    // more are spliced into one plain array, exactly as the fold produced.
    type More<'a> = Option<bumpalo::collections::Vec<'a, Value<'a>>>;
    let mut acc: Vec<(&'a str, Value<'a>, More<'a>)> = first.object_iter(arena).map(|(k, v)| (k, v, None)).collect();
    for t in it {
        for (k, v) in t.object_iter(arena) {
            match acc.iter_mut().find(|p| p.0 == k) {
                Some(p) => {
                    if v.is_undefined() {
                        continue;
                    }
                    if p.1.is_undefined() && p.2.is_none() {
                        p.1 = v;
                    } else {
                        p.2.get_or_insert_with(|| arena.vec()).push(v);
                    }
                }
                None => acc.push((k, v, None)),
            }
        }
    }
    let pairs: Vec<(&'a str, Value<'a>)> = acc
        .into_iter()
        .map(|(k, v, more)| match more {
            None => (k, v),
            Some(more) => {
                let mut e = Entry { key: k, data: v, more: Some(more), expr_index: 0 };
                finish_entry(arena, &mut e);
                (k, e.data)
            }
        })
        .collect();
    arena.object_from_pairs(ctx.engine, &pairs)
}

/// Heap bytes per group of the group-by hash index (counted against the arena limit).
const GROUP_INDEX_BYTES: usize = 32;

/// `evaluateGroupExpression`
pub fn run_group<'a>(ctx: &mut Ctx<'a>, g: &GroupCode, input: Value<'a>, fr: Fr<'a>) -> Result<Value<'a>> {
    if ctx.stack_low_now() {
        return Err(super::stack_err());
    }
    let arena = ctx.arena;
    if let Some(f) = &g.fast {
        if let Some(v) = f.try_run(ctx, input, fr) {
            return Ok(v);
        }
    }
    let reduce = input.is_array() && input.array_flags() & flags::TUPLE != 0;
    let mut items = arena.vec_with_capacity(if input.is_array() { input.array_len() } else { 1 });
    if input.is_array() {
        items.extend(input.array_iter(arena));
    } else {
        items.push(input);
    }
    if items.is_empty() && !reduce {
        items.push(Value::Undefined);
    }
    // in the arena; the hash index stays on the heap but is counted below
    let mut entries: bumpalo::collections::Vec<'a, Entry<'a>> = bumpalo::collections::Vec::new_in(arena.bump());
    // Group counts are usually tiny: scan the entries; build a hash index only past this many groups
    // (keys come from the input, so the index keeps the randomised hasher).
    const SCAN_MAX: usize = 8;
    let mut index: Option<HashMap<&'a str, usize>> = None;
    // A group compiled inside a tuple scope whose path produced no tuple stream (an earlier
    // value-mode step yielded nothing) still needs a frame standing for that scope.
    let base = if g.tuple_scope && !reduce { Frame::with_names(arena, Some(fr), &[]) } else { fr };
    for item in items.iter().copied() {
        let env = if reduce && g.tuple_scope { tuple_frame(ctx, fr, item) } else { base };
        for (pi, (kc, _)) in g.pairs.iter().enumerate() {
            let context = if reduce { tuple_at(ctx, item) } else { item };
            let key = kc(ctx, context, env)?;
            let ks = match key {
                Value::Undefined => continue,
                Value::String(s) => s.as_str(),
                other => return Err(JsonataError::with_args("T1003", g.pos, &[("value", json_arg(other))]).boxed()),
            };
            if ks == "_jsonata_lambda" || ks == "_jsonata_function" {
                return Err(JsonataError::with_args("D1013", g.pos, &[("value", Arg::Str(ks.to_string()))]).boxed());
            }
            let found = match &index {
                Some(m) => m.get(ks).copied(),
                None => entries.iter().position(|e| e.key == ks),
            };
            match found {
                Some(ei) => {
                    if entries[ei].expr_index != pi {
                        return Err(
                            JsonataError::with_args("D1009", g.pos, &[("value", Arg::Str(ks.to_string()))]).boxed()
                        );
                    }
                    if entries[ei].data.is_undefined() && entries[ei].more.is_none() {
                        entries[ei].data = item;
                    } else if item.is_undefined() {
                        // append(a, undefined) = a
                    } else {
                        entries[ei].more.get_or_insert_with(|| arena.vec()).push(item);
                    }
                }
                None => {
                    entries.push(Entry { key: ks, data: item, more: None, expr_index: pi });
                    if entries.len() % 4096 == 0 {
                        ctx.check_alloc(entries.len().saturating_mul(GROUP_INDEX_BYTES))?;
                    }
                    match &mut index {
                        Some(m) => {
                            m.insert(ks, entries.len() - 1);
                        }
                        None if entries.len() > SCAN_MAX => {
                            index = Some(entries.iter().enumerate().map(|(i, e)| (e.key, i)).collect());
                        }
                        None => {}
                    }
                }
            }
        }
    }
    let mut pairs = bumpalo::collections::Vec::<(&str, Value<'a>)>::with_capacity_in(entries.len(), arena.bump());
    for e in entries.iter_mut() {
        finish_entry(arena, e);
        let e = &*e;
        let mut context = e.data;
        let mut env = base;
        if reduce {
            let tuple = reduce_tuple_stream(ctx, e.data);
            context = tuple_at(ctx, tuple);
            if g.tuple_scope {
                env = tuple_frame(ctx, fr, tuple);
            }
        }
        let v = (g.pairs[e.expr_index].1)(ctx, context, env)?;
        if !v.is_undefined() {
            pairs.push((e.key, v));
        }
    }
    Ok(arena.object_from_pairs(ctx.engine, &pairs))
}
