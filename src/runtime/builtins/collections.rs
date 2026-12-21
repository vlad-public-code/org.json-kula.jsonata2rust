//! Collection / object / higher-order / misc builtins (ports of jsonata `functions.js`):
//! `$count $exists $append $reverse $shuffle $sort $distinct $zip $keys $lookup $spread $merge
//! $each $sift $map $filter $reduce $single $type $error $assert $clone`.
//!
//! Argument validation/coercion (signatures, context binding, wrapping singletons into arrays)
//! belongs to the compiler; these functions are nevertheless tolerant: a non-array where an array
//! is expected is treated as a one-item array (what the signature coercion would produce).
//! `min_args` is the number of required parameters of the signature, context-bindable ones
//! (`-`) included (the string module counts only the explicit ones; `min_args` is informative:
//! arity checks use `max_args` and the signature); `max_args` the total.

use std::collections::HashSet;

use crate::error::{JsonataError, Result};
use crate::runtime::ctx::Ctx;
use crate::runtime::number::normalise_15;
use crate::runtime::value::{flags, FuncData, NativeFn, Value, View};

/// Define a builtin entry. The last argument is the exact JSONata signature (kept for when
/// `NativeFn` grows a `signature` field: change this macro only).
macro_rules! nf {
    ($id:ident, $name:expr, $min:expr, $max:expr, $f:expr, $sig:expr) => {
        static $id: NativeFn = NativeFn { name: $name, min_args: $min, max_args: $max, call: $f };
    };
}

nf!(COUNT, "count", 1, 1, count, "<a:n>");
nf!(EXISTS, "exists", 1, 1, exists, "<x:b>");
nf!(APPEND, "append", 2, 2, append, "<xx:a>");
nf!(REVERSE, "reverse", 1, 1, reverse, "<a:a>");
nf!(SHUFFLE, "shuffle", 1, 1, shuffle, "<a:a>");
nf!(SORT, "sort", 1, 2, sort, "<af?:a>");
nf!(DISTINCT, "distinct", 1, 1, distinct, "<x:x>");
nf!(ZIP, "zip", 1, u8::MAX, zip, "<a+>");
nf!(KEYS, "keys", 1, 1, keys, "<x-:a<s>>");
nf!(LOOKUP, "lookup", 2, 2, lookup, "<x-s:x>");
nf!(SPREAD, "spread", 1, 1, spread, "<x-:a<o>>");
nf!(MERGE, "merge", 1, 1, merge, "<a<o>:o>");
nf!(EACH, "each", 2, 2, each, "<o-f:a>");
nf!(SIFT, "sift", 1, 2, sift, "<o-f?:o>");
nf!(MAP, "map", 2, 2, map, "<af>");
nf!(FILTER, "filter", 2, 2, filter, "<af>");
nf!(REDUCE, "reduce", 2, 3, reduce, "<afj?:j>");
nf!(SINGLE, "single", 1, 2, single, "<af?>");
nf!(TYPE, "type", 1, 1, type_fn, "<x:s>");
nf!(ERROR, "error", 0, 1, error, "<s?:x>");
nf!(ASSERT, "assert", 1, 2, assert, "<bs?:x>");
nf!(CLONE, "clone", 1, 1, clone, "<(oa)-:o>");

pub fn register(t: &mut Vec<&'static NativeFn>) {
    t.extend_from_slice(&[
        &COUNT, &EXISTS, &APPEND, &REVERSE, &SHUFFLE, &SORT, &DISTINCT, &ZIP, &KEYS, &LOOKUP, &SPREAD, &MERGE, &EACH,
        &SIFT, &MAP, &FILTER, &REDUCE, &SINGLE, &TYPE, &ERROR, &ASSERT, &CLONE,
    ]);
}

// ---------------------------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------------------------

fn arg<'a>(args: &[Value<'a>], i: usize) -> Value<'a> {
    args.get(i).copied().unwrap_or(Value::Undefined)
}

/// Items of an array; a non-array counts as a one-item array. A native array's own slice (no
/// copy); anything else is placed in the arena, never on the system heap.
fn items<'a>(ctx: &Ctx<'a>, v: Value<'a>) -> &'a [Value<'a>] {
    match v {
        Value::Array(a) => a.items,
        _ if v.is_array() => {
            bumpalo::collections::Vec::from_iter_in(v.array_iter(ctx.arena), ctx.arena.bump()).into_bump_slice()
        }
        _ => ctx.arena.alloc_slice(&[v]),
    }
}

/// Arity of a function value (jsonata `getFunctionArity`).
fn arity(f: Value<'_>) -> usize {
    match f {
        Value::Function(fd) => match fd {
            FuncData::Native(n) => {
                if n.max_args == u8::MAX {
                    n.min_args as usize
                } else {
                    n.max_args as usize
                }
            }
            FuncData::Lambda(l) => l.arity as usize,
            FuncData::Partial { args, .. } => args.iter().filter(|a| crate::runtime::lambda::is_hole(**a)).count(),
        },
        _ => 0,
    }
}

/// How many of `(value, position, whole)` the callback `f` takes (`hofFuncArgs`).
#[inline]
fn hof_arg_count(f: Value<'_>) -> usize {
    match arity(f) {
        n if n >= 3 => 3,
        2 => 2,
        _ => 1,
    }
}

/// Call `f` with `(value[, position[, whole]])` depending on its arity (`hofFuncArgs`).
fn call_hof<'a>(ctx: &mut Ctx<'a>, f: Value<'a>, a1: Value<'a>, a2: Value<'a>, a3: Value<'a>) -> Result<Value<'a>> {
    let all = [a1, a2, a3];
    ctx.call(f, &all[..hof_arg_count(f)])
}

/// JS truthiness (used where the reference does `if (await comp(..))`).
pub(crate) fn js_truthy(v: Value<'_>) -> bool {
    match v {
        Value::Undefined | Value::Null => false,
        Value::Bool(b) => b,
        Value::Number(n) => n != 0.0 && !n.is_nan(),
        Value::String(s) => !s.as_str().is_empty(),
        _ => true,
    }
}

fn plain_array<'a>(ctx: &Ctx<'a>, items: &[Value<'a>]) -> Value<'a> {
    ctx.arena.array(items, 0)
}

// ---------------------------------------------------------------------------------------------
// simple functions
// ---------------------------------------------------------------------------------------------

fn count<'a>(_ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let a = arg(args, 0);
    Ok(Value::Number(if a.is_undefined() {
        0.0
    } else if a.is_array() {
        a.array_len() as f64
    } else {
        1.0
    }))
}

fn exists<'a>(_ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    Ok(Value::Bool(!arg(args, 0).is_undefined()))
}

fn append<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let (a, b) = (arg(args, 0), arg(args, 1));
    if a.is_undefined() {
        return Ok(b);
    }
    if b.is_undefined() {
        return Ok(a);
    }
    let size = (if a.is_array() { a.array_len() } else { 1 }) + (if b.is_array() { b.array_len() } else { 1 });
    // the reference applies the `sequence` option here as well as to ranges
    let max = ctx.limits.max_sequence;
    if max > 0 && size > max {
        return Err(JsonataError::with_args("D2015", 0, &[("value", (size as f64).into())]).boxed());
    }
    // `Array.prototype.concat` yields a plain array; appending to the previous result extends it
    // in place
    Ok(ctx.arena.append_values(a, &[b], 0))
}

fn reverse<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let a = arg(args, 0);
    if a.is_undefined() {
        return Ok(a);
    }
    if !a.is_array() {
        return Ok(plain_array(ctx, &[a]));
    }
    if a.array_len() <= 1 {
        return Ok(a);
    }
    let v = items(ctx, a);
    Ok(ctx.arena.array_from_iter(v.iter().rev().copied(), 0))
}

fn type_fn<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let a = arg(args, 0);
    if a.is_undefined() {
        return Ok(a);
    }
    // the reference tests `isNumeric` (false for NaN) and falls through to "object"
    // (and `isNumeric` raises D1001 for an infinite number)
    if let Value::Number(n) = a {
        if n.is_nan() {
            return Ok(ctx.arena.str("object"));
        }
        if n.is_infinite() {
            return Err(JsonataError::with_args("D1001", 0, &[("value", n.into())]).boxed());
        }
    }
    Ok(ctx.arena.str(a.type_name()))
}

fn error<'a>(_ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let msg = match arg(args, 0).as_str() {
        Some(s) if !s.is_empty() => s,
        _ => "$error() function evaluated",
    };
    Err(JsonataError::custom("D3137", 0, msg).boxed())
}

fn assert<'a>(_ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    if !js_truthy(arg(args, 0)) {
        let msg = match arg(args, 1).as_str() {
            Some(s) if !s.is_empty() => s,
            _ => "$assert() statement failed",
        };
        return Err(JsonataError::custom("D3141", 0, msg).boxed());
    }
    Ok(Value::Undefined)
}

// ---------------------------------------------------------------------------------------------
// objects
// ---------------------------------------------------------------------------------------------

fn collect_keys<'a>(
    ctx: &Ctx<'a>,
    v: Value<'a>,
    seen: &mut HashSet<&'a str>,
    out: &mut bumpalo::collections::Vec<'a, Value<'a>>,
) {
    // recursion follows the nesting of the data: stop (the evaluation reports D1011)
    if v.is_array() && crate::runtime::budget::stop() {
        return;
    }
    if v.is_array() {
        for item in v.array_iter(ctx.arena) {
            collect_keys(ctx, item, seen, out);
        }
    } else if v.is_object() {
        for (k, _) in v.object_iter(ctx.arena) {
            if seen.insert(k) {
                out.push(ctx.arena.str_ref(k));
            }
        }
    }
}

fn keys<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let mut seen = HashSet::new();
    let mut out = ctx.arena.vec();
    collect_keys(ctx, arg(args, 0), &mut seen, &mut out);
    Ok(ctx.arena.array_from_vec(out, flags::SEQUENCE))
}

fn lookup_rec<'a>(ctx: &Ctx<'a>, input: Value<'a>, key: &str) -> Value<'a> {
    if input.is_array() && crate::runtime::budget::stop() {
        return Value::Undefined;
    }
    if input.is_array() {
        let mut out = ctx.arena.vec();
        for item in input.array_iter(ctx.arena) {
            let r = lookup_rec(ctx, item, key);
            if r.is_undefined() {
                continue;
            }
            if r.is_array() {
                out.extend(r.array_iter(ctx.arena));
            } else {
                out.push(r);
            }
        }
        ctx.arena.array_from_vec(out, flags::SEQUENCE)
    } else if input.is_object() {
        input.object_get(key, ctx.arena)
    } else {
        Value::Undefined
    }
}

fn lookup<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    match arg(args, 1).as_str() {
        Some(k) => Ok(lookup_rec(ctx, arg(args, 0), k)),
        None => Ok(Value::Undefined),
    }
}

fn spread<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    Ok(spread_rec(ctx, arg(args, 0)))
}

fn spread_rec<'a>(ctx: &Ctx<'a>, a: Value<'a>) -> Value<'a> {
    if a.is_array() && crate::runtime::budget::stop() {
        return Value::Undefined;
    }
    if a.is_array() {
        let n = a.array_len();
        let mut out = ctx.arena.vec();
        for item in a.array_iter(ctx.arena) {
            let r = spread_rec(ctx, item);
            if r.is_undefined() {
                continue;
            }
            if r.is_array() {
                out.extend(r.array_iter(ctx.arena));
            } else {
                out.push(r);
            }
        }
        // the reference `append`s onto the initial sequence: any append yields a plain array
        ctx.arena.array_from_vec(out, if n == 0 { flags::SEQUENCE } else { 0 })
    } else if a.is_object() {
        let mut out = ctx.arena.vec_with_capacity(a.object_len());
        for (k, v) in a.object_iter(ctx.arena) {
            out.push(ctx.arena.object_from_pairs(ctx.engine, &[(k, v)]));
        }
        ctx.arena.array_from_vec(out, flags::SEQUENCE)
    } else {
        a
    }
}

fn merge<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let a = arg(args, 0);
    if a.is_undefined() {
        return Ok(a);
    }
    let mut pairs = bumpalo::collections::Vec::<(&'a str, Value<'a>)>::new_in(ctx.arena.bump());
    for &obj in items(ctx, a) {
        if obj.is_object() {
            pairs.extend(obj.object_iter(ctx.arena));
        }
    }
    Ok(ctx.arena.object_from_pairs(ctx.engine, &pairs))
}

fn each<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let (obj, f) = (arg(args, 0), arg(args, 1));
    let arena = ctx.arena;
    let mut out = arena.vec();
    for (k, v) in obj.object_iter(arena) {
        let r = call_hof(ctx, f, v, arena.str_ref(k), obj)?;
        if !r.is_undefined() {
            out.push(r);
        }
    }
    Ok(arena.array_from_vec(out, flags::SEQUENCE))
}

fn sift<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let (obj, f) = (arg(args, 0), arg(args, 1));
    let arena = ctx.arena;
    let mut pairs = bumpalo::collections::Vec::<(&'a str, Value<'a>)>::new_in(arena.bump());
    for (k, v) in obj.object_iter(arena) {
        let r = call_hof(ctx, f, v, arena.str_ref(k), obj)?;
        if r.truthy() {
            pairs.push((k, v));
        }
    }
    if pairs.is_empty() {
        return Ok(Value::Undefined);
    }
    Ok(arena.object_from_pairs(ctx.engine, &pairs))
}

// ---------------------------------------------------------------------------------------------
// higher-order functions over arrays
// ---------------------------------------------------------------------------------------------

fn map<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let (arr, f) = (arg(args, 0), arg(args, 1));
    if arr.is_undefined() {
        return Ok(arr);
    }
    let arr = if arr.is_array() { arr } else { plain_array(ctx, &[arr]) };
    let arena = ctx.arena;
    let k = hof_arg_count(f);
    let mut out = arena.vec_with_capacity(arr.array_len());
    for (i, item) in arr.array_iter(arena).enumerate() {
        let all = [item, Value::Number(i as f64), arr];
        let r = ctx.call(f, &all[..k])?;
        if !r.is_undefined() {
            out.push(r);
        }
    }
    Ok(arena.array_from_vec(out, flags::SEQUENCE))
}

fn filter<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let (arr, f) = (arg(args, 0), arg(args, 1));
    if arr.is_undefined() {
        return Ok(arr);
    }
    let arr = if arr.is_array() { arr } else { plain_array(ctx, &[arr]) };
    let arena = ctx.arena;
    let k = hof_arg_count(f);
    let mut out = arena.vec();
    for (i, item) in arr.array_iter(arena).enumerate() {
        let all = [item, Value::Number(i as f64), arr];
        let r = ctx.call(f, &all[..k])?;
        if r.truthy() {
            out.push(item);
        }
    }
    Ok(arena.array_from_vec(out, flags::SEQUENCE))
}

fn single<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let (arr, f) = (arg(args, 0), arg(args, 1));
    if arr.is_undefined() {
        return Ok(arr);
    }
    let arr = if arr.is_array() { arr } else { plain_array(ctx, &[arr]) };
    let mut found: Option<Value<'a>> = None;
    for (i, &item) in items(ctx, arr).iter().enumerate() {
        let ok = if f.is_undefined() { true } else { call_hof(ctx, f, item, Value::Number(i as f64), arr)?.truthy() };
        if ok {
            if found.is_none() {
                found = Some(item);
            } else {
                return Err(JsonataError::with_args("D3138", 0, &[("index", i.into())]).boxed());
            }
        }
    }
    match found {
        Some(v) => Ok(v),
        None => Err(JsonataError::new("D3139", 0, None, None).boxed()),
    }
}

fn reduce<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let (seq, f, init) = (arg(args, 0), arg(args, 1), arg(args, 2));
    if seq.is_undefined() {
        return Ok(seq);
    }
    let n = arity(f);
    if n < 2 {
        return Err(JsonataError::with_args("D3050", 0, &[("index", 1usize.into())]).boxed());
    }
    let seq = if seq.is_array() { seq } else { plain_array(ctx, &[seq]) };
    let arena = ctx.arena;
    let len = seq.array_len();
    let (mut result, mut index) = if init.is_undefined() && len > 0 { (seq.array_get(0, arena), 1) } else { (init, 0) };
    while index < len {
        let mut a = [result, seq.array_get(index, arena), Value::Undefined, Value::Undefined];
        let k = if n >= 4 {
            a[2] = Value::Number(index as f64);
            a[3] = seq;
            4
        } else if n == 3 {
            a[2] = Value::Number(index as f64);
            3
        } else {
            2
        };
        result = ctx.call(f, &a[..k])?;
        index += 1;
    }
    Ok(result)
}

// ---------------------------------------------------------------------------------------------
// zip / distinct / shuffle / sort / clone
// ---------------------------------------------------------------------------------------------

fn zip<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    // all tuples in one arena buffer, each tuple a window of it: two allocations instead of one
    // per tuple
    let arena = ctx.arena;
    let lists = bumpalo::collections::Vec::from_iter_in(
        args.iter().map(|a| if a.is_undefined() { &[][..] } else { items(ctx, *a) }),
        arena.bump(),
    );
    let n = lists.iter().map(|l| l.len()).min().unwrap_or(0);
    let k = lists.len();
    ctx.check_alloc(n.saturating_mul(k + 2).saturating_mul(16))?;
    let cells = arena.bump().alloc_slice_fill_copy(n * k, Value::Undefined);
    for (j, l) in lists.iter().enumerate() {
        for i in 0..n {
            cells[i * k + j] = l[i];
        }
    }
    let cells: &'a [Value<'a>] = cells;
    let mut out = arena.vec_with_capacity(n);
    for i in 0..n {
        out.push(arena.array_from_slice(&cells[i * k..(i + 1) * k], 0));
    }
    Ok(arena.array_from_vec(out, 0))
}

fn distinct<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let a = arg(args, 0);
    if a.is_undefined() || !a.is_array() || a.array_len() <= 1 {
        return Ok(a);
    }
    let mut out = ctx.arena.vec();
    if a.array_len() <= DISTINCT_LINEAR_MAX {
        for v in a.array_iter(ctx.arena) {
            if !out.iter().any(|r| v.deep_equal(*r)) {
                out.push(v);
            }
        }
    } else {
        // Same result as the reference's pairwise `deepEquals` scan, in first-occurrence order:
        // scalars are looked up in a hash set (numbers by value with -0 = 0, NaN never equal to
        // anything), and only containers and functions are compared pairwise, with each other.
        // the set lives on the system heap for the call only; it counts against the arena limit
        // like the arena would
        ctx.check_alloc(a.array_len().saturating_mul(DISTINCT_SET_BYTES))?;
        let mut seen: HashSet<DistinctKey<'a>> = HashSet::with_capacity(a.array_len());
        let mut others = ctx.arena.vec();
        for (n, v) in a.array_iter(ctx.arena).enumerate() {
            let key = match v.view() {
                View::Undefined => Some(DistinctKey::Undefined),
                View::Null => Some(DistinctKey::Null),
                View::Bool(b) => Some(DistinctKey::Bool(b)),
                View::Num(x) if x.is_nan() => {
                    out.push(v);
                    continue;
                }
                View::Num(x) => Some(DistinctKey::Num(if x == 0.0 { 0 } else { x.to_bits() })),
                View::Str(s) => Some(DistinctKey::Str(s)),
                _ => None,
            };
            match key {
                Some(k) => {
                    if seen.insert(k) {
                        out.push(v);
                    }
                }
                None => {
                    if n % 1024 == 0 {
                        ctx.check_time()?;
                    }
                    if !others.iter().any(|r: &Value<'a>| v.deep_equal(*r)) {
                        others.push(v);
                        out.push(v);
                    }
                }
            }
        }
    }
    Ok(ctx.arena.array_from_vec(out, if a.is_sequence() { flags::SEQUENCE } else { 0 }))
}

/// Bytes per item of the `$distinct` hash set (24-byte key plus table overhead, rounded up).
const DISTINCT_SET_BYTES: usize = 48;

/// Arrays up to this length use the plain pairwise scan in `$distinct`.
const DISTINCT_LINEAR_MAX: usize = 32;

#[derive(PartialEq, Eq, Hash)]
enum DistinctKey<'a> {
    Undefined,
    Null,
    Bool(bool),
    Num(u64),
    Str(&'a str),
}

fn shuffle<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let a = arg(args, 0);
    if a.is_undefined() {
        return Ok(a);
    }
    if !a.is_array() {
        return Ok(plain_array(ctx, &[a]));
    }
    if a.array_len() <= 1 {
        return Ok(a);
    }
    let src = items(ctx, a);
    let res = ctx.arena.bump().alloc_slice_fill_copy(src.len(), Value::Undefined);
    for (i, v) in src.iter().enumerate() {
        let j = ((crate::runtime::builtins::numeric::random_f64(ctx) * (i + 1) as f64).floor() as usize).min(i);
        if i != j {
            res[i] = res[j];
        }
        res[j] = *v;
    }
    let res: &'a [Value<'a>] = res;
    Ok(ctx.arena.array_from_slice(res, 0))
}

/// JS string `>` : UTF-16 code unit order.
fn str_gt(a: Value<'_>, b: Value<'_>) -> bool {
    let (x, y) = (a.as_str_box().unwrap(), b.as_str_box().unwrap());
    if x.is_ascii() && y.is_ascii() {
        x.as_str() > y.as_str()
    } else {
        x.as_str().encode_utf16().cmp(y.as_str().encode_utf16()) == std::cmp::Ordering::Greater
    }
}

fn sort_gt<'a>(ctx: &mut Ctx<'a>, comp: Value<'a>, a: Value<'a>, b: Value<'a>) -> Result<bool> {
    if comp.is_undefined() {
        Ok(match (a, b) {
            (Value::Number(x), Value::Number(y)) => x > y,
            _ => str_gt(a, b),
        })
    } else {
        if let Some(fc) = ctx.fast_cmp {
            if let Some(r) = (fc.eval)(fc.data, ctx.arena, a, b) {
                return Ok(r);
            }
        }
        Ok(js_truthy(ctx.call(comp, &[a, b])?))
    }
}

/// Top-down merge sort over one scratch buffer. Splits at `len / 2` and merges taking the right
/// element only when `left > right`, exactly like the reference, so the comparator sees the same
/// sequence of calls (matters for impure or inconsistent comparators).
fn merge_sort_in<'a>(ctx: &mut Ctx<'a>, comp: Value<'a>, a: &mut [Value<'a>], tmp: &mut [Value<'a>]) -> Result<()> {
    let n = a.len();
    if n <= 1 {
        return Ok(());
    }
    let mid = n / 2;
    {
        let (l, r) = a.split_at_mut(mid);
        let (tl, tr) = tmp.split_at_mut(mid);
        merge_sort_in(ctx, comp, l, tl)?;
        merge_sort_in(ctx, comp, r, tr)?;
    }
    let (mut i, mut j, mut k) = (0, mid, 0);
    while i < mid && j < n {
        if sort_gt(ctx, comp, a[i], a[j])? {
            tmp[k] = a[j];
            j += 1;
        } else {
            tmp[k] = a[i];
            i += 1;
        }
        k += 1;
    }
    while i < mid {
        tmp[k] = a[i];
        i += 1;
        k += 1;
    }
    while j < n {
        tmp[k] = a[j];
        j += 1;
        k += 1;
    }
    a.copy_from_slice(&tmp[..n]);
    Ok(())
}

/// Sorted copy of `v` in the arena (the result array's own items; the merge buffer is an arena
/// temporary too).
fn merge_sort<'a>(ctx: &mut Ctx<'a>, comp: Value<'a>, v: &[Value<'a>]) -> Result<&'a [Value<'a>]> {
    let bump = ctx.arena.bump();
    let out = bump.alloc_slice_copy(v);
    let tmp = bump.alloc_slice_fill_copy(v.len(), Value::Undefined);
    merge_sort_in(ctx, comp, out, tmp)?;
    Ok(out)
}

fn sort<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let (arr, comp) = (arg(args, 0), arg(args, 1));
    if arr.is_undefined() {
        return Ok(arr);
    }
    if !arr.is_array() {
        return Ok(plain_array(ctx, &[arr]));
    }
    if arr.array_len() <= 1 {
        return Ok(arr);
    }
    let list = items(ctx, arr);
    if comp.is_undefined() {
        let all_num = list.iter().all(|v| matches!(v, Value::Number(n) if !n.is_nan()));
        let all_str = list.iter().all(|v| v.is_string());
        if !all_num && !all_str {
            return Err(JsonataError::with_args("D3070", 0, &[("index", 1usize.into())]).boxed());
        }
    }
    // a comparator such as `function($l, $r){ $l.price > $r.price }` is checked directly
    let saved = ctx.fast_cmp;
    ctx.fast_cmp = if comp.is_undefined() { None } else { (ctx.cmp_hook)(comp) };
    let sorted = merge_sort(ctx, comp, list);
    ctx.fast_cmp = saved;
    Ok(ctx.arena.array_from_slice(sorted?, 0))
}

fn clone_rec<'a>(ctx: &Ctx<'a>, v: Value<'a>, top: bool) -> Result<Value<'a>> {
    if crate::runtime::stack::exhausted() {
        return Err(JsonataError::with_args("D1011", 0, &[("value", 0.0.into())]).boxed());
    }
    // a value sharing sub-values clones into a tree far larger than itself: stop in time
    // (the evaluation reports D1012; memory is bounded by the arena's cap)
    if (v.is_array() || v.is_object()) && crate::runtime::budget::tick() {
        return Err(crate::compile::guard_err(&ctx.limits, false));
    }
    Ok(match v {
        Value::Undefined | Value::Null | Value::Bool(_) | Value::String(_) => v,
        Value::Number(n) => {
            if !n.is_finite() {
                return Err(if top {
                    JsonataError::new("D3001", 0, None, None).boxed()
                } else {
                    JsonataError::with_args("D1001", 0, &[("value", n.into())]).boxed()
                });
            }
            if n == 0.0 {
                Value::Number(0.0)
            } else if n.fract() == 0.0 {
                v
            } else {
                Value::Number(normalise_15(n))
            }
        }
        Value::Function(_) | Value::Regex(_) => ctx.arena.str(""),
        _ if v.is_array() => {
            let mut out = Vec::with_capacity(v.array_len());
            for item in v.array_iter(ctx.arena) {
                out.push(clone_rec(ctx, item, false)?);
            }
            ctx.arena.array(&out, 0)
        }
        Value::Object(o) if o.dict.is_none() => {
            // same keys, cloned values: no key hashing
            let mut vals = ctx.arena.vec_with_capacity(o.values.len());
            for x in o.values {
                vals.push(clone_rec(ctx, *x, false)?);
            }
            match ctx.arena.object_like(v, &vals) {
                Some(r) => r,
                None => unreachable!("native shared-shape object"),
            }
        }
        _ => {
            let mut pairs: Vec<(&'a str, Value<'a>)> = Vec::with_capacity(v.object_len());
            for (k, x) in v.object_iter(ctx.arena) {
                pairs.push((k, clone_rec(ctx, x, false)?));
            }
            ctx.arena.object_from_pairs(ctx.engine, &pairs)
        }
    })
}

/// `JSON.parse($string(arg))`: a deep copy with `$string`'s number normalisation; functions
/// become `""` (deviation: the reference throws a JS SyntaxError for a top-level function).
fn clone<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    clone_rec(ctx, arg(args, 0), true)
}

// ---------------------------------------------------------------------------------------------
// tests
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::shape::EngineInner;
    use crate::runtime::value::LambdaData;
    use crate::runtime::Arena;

    fn n(x: f64) -> Value<'static> {
        Value::Number(x)
    }
    fn j<'a>(a: &'a Arena, s: &str) -> Value<'a> {
        fn conv<'a>(a: &'a Arena, e: &EngineInner, v: &serde_json::Value) -> Value<'a> {
            use serde_json::Value as J;
            match v {
                J::Null => Value::Null,
                J::Bool(b) => Value::Bool(*b),
                J::Number(x) => Value::Number(x.as_f64().unwrap()),
                J::String(s) => a.str(s),
                J::Array(xs) => {
                    let v: Vec<_> = xs.iter().map(|x| conv(a, e, x)).collect();
                    a.array(&v, 0)
                }
                J::Object(m) => {
                    let ks: Vec<(String, Value)> = m.iter().map(|(k, x)| (k.clone(), conv(a, e, x))).collect();
                    let p: Vec<(&str, Value)> = ks.iter().map(|(k, x)| (k.as_str(), *x)).collect();
                    // leak the engine for the 'a bound in tests
                    let e: &'static EngineInner = Box::leak(Box::new(EngineInner::new()));
                    a.object_from_pairs(e, &p)
                }
            }
        }
        let e = EngineInner::new();
        conv(a, &e, &serde_json::from_str(s).unwrap())
    }
    fn show(v: Value<'_>) -> String {
        if v.is_undefined() {
            "undefined".into()
        } else {
            v.to_json_string().unwrap()
        }
    }
    fn mk<'a>(a: &'a Arena, arity: u16, call: crate::runtime::value::LambdaFnPtr) -> Value<'a> {
        Value::Function(a.bump().alloc(FuncData::Lambda(LambdaData { code: &(), call, captured: &[], arity })))
    }
    // (v, i) -> v * 2 ; (v) -> v > 1 ; etc.
    fn dbl<'a>(_: &LambdaData<'a>, _: &mut Ctx<'a>, a: &[Value<'a>]) -> Result<Value<'a>> {
        Ok(Value::Number(a[0].as_f64().unwrap() * 2.0))
    }
    fn gt1<'a>(_: &LambdaData<'a>, _: &mut Ctx<'a>, a: &[Value<'a>]) -> Result<Value<'a>> {
        Ok(Value::Bool(a[0].as_f64().unwrap() > 1.0))
    }
    fn sum2<'a>(_: &LambdaData<'a>, _: &mut Ctx<'a>, a: &[Value<'a>]) -> Result<Value<'a>> {
        Ok(Value::Number(a[0].as_f64().unwrap() + a[1].as_f64().unwrap()))
    }
    fn idx<'a>(_: &LambdaData<'a>, _: &mut Ctx<'a>, a: &[Value<'a>]) -> Result<Value<'a>> {
        Ok(Value::Number(a[1].as_f64().unwrap()))
    }
    fn desc<'a>(_: &LambdaData<'a>, _: &mut Ctx<'a>, a: &[Value<'a>]) -> Result<Value<'a>> {
        Ok(Value::Bool(a[0].as_f64().unwrap() < a[1].as_f64().unwrap()))
    }
    fn by_len_then_stable<'a>(_: &LambdaData<'a>, c: &mut Ctx<'a>, a: &[Value<'a>]) -> Result<Value<'a>> {
        let l = |v: Value<'a>| v.object_get("k", c.arena).as_f64().unwrap();
        Ok(Value::Bool(l(a[0]) > l(a[1])))
    }
    fn kv<'a>(_: &LambdaData<'a>, c: &mut Ctx<'a>, a: &[Value<'a>]) -> Result<Value<'a>> {
        Ok(c.arena.str_concat(&[a[1].as_str().unwrap(), "=", &show(a[0])]))
    }
    fn gt1k<'a>(_: &LambdaData<'a>, _: &mut Ctx<'a>, a: &[Value<'a>]) -> Result<Value<'a>> {
        Ok(Value::Bool(a[0].as_f64().unwrap() > 1.0))
    }

    macro_rules! setup {
        ($a:ident, $e:ident, $c:ident) => {
            let $a = Arena::new();
            let $e = EngineInner::new();
            #[allow(unused_mut)]
            let mut $c = Ctx::new(&$a, &$e);
        };
    }

    #[test]
    fn registered() {
        let mut t = Vec::new();
        register(&mut t);
        assert_eq!(t.len(), 22);
        assert!(t.iter().any(|f| f.name == "single"));
    }

    #[test]
    fn simple_fns() {
        setup!(a, e, c);
        assert_eq!(show(count(&mut c, &[j(&a, "[1,2,3]")]).unwrap()), "3");
        assert_eq!(show(count(&mut c, &[Value::Undefined]).unwrap()), "0");
        assert_eq!(show(count(&mut c, &[n(5.0)]).unwrap()), "1");
        assert_eq!(show(exists(&mut c, &[Value::Null]).unwrap()), "true");
        assert_eq!(show(exists(&mut c, &[Value::Undefined]).unwrap()), "false");
        // append
        assert_eq!(show(append(&mut c, &[j(&a, "[1,2]"), j(&a, "[3,[4]]")]).unwrap()), "[1,2,3,[4]]");
        assert_eq!(show(append(&mut c, &[n(1.0), n(2.0)]).unwrap()), "[1,2]");
        assert_eq!(show(append(&mut c, &[Value::Undefined, n(2.0)]).unwrap()), "2");
        assert_eq!(show(append(&mut c, &[n(2.0), Value::Undefined]).unwrap()), "2");
        // reverse
        assert_eq!(show(reverse(&mut c, &[j(&a, "[1,2,3]")]).unwrap()), "[3,2,1]");
        assert_eq!(show(reverse(&mut c, &[j(&a, "[]")]).unwrap()), "[]");
        // type
        for (s, t) in [
            ("null", "null"),
            ("1", "number"),
            ("\"x\"", "string"),
            ("true", "boolean"),
            ("[1]", "array"),
            ("{}", "object"),
        ] {
            assert_eq!(type_fn(&mut c, &[j(&a, s)]).unwrap().as_str(), Some(t));
        }
        assert!(type_fn(&mut c, &[Value::Undefined]).unwrap().is_undefined());
        let f = mk(&a, 1, dbl);
        assert_eq!(type_fn(&mut c, &[f]).unwrap().as_str(), Some("function"));
        // error / assert
        let er = error(&mut c, &[a.str("boom")]).unwrap_err();
        assert_eq!((er.code.as_str(), er.message.as_str()), ("D3137", "boom"));
        assert_eq!(error(&mut c, &[]).unwrap_err().message, "$error() function evaluated");
        assert!(assert(&mut c, &[Value::Bool(true)]).unwrap().is_undefined());
        let er = assert(&mut c, &[Value::Bool(false)]).unwrap_err();
        assert_eq!((er.code.as_str(), er.message.as_str()), ("D3141", "$assert() statement failed"));
        assert_eq!(assert(&mut c, &[Value::Bool(false), a.str("m")]).unwrap_err().message, "m");
        let _ = &e;
    }

    #[test]
    fn objects() {
        setup!(a, e, c);
        let o = j(&a, r#"{"a":1,"b":{"x":1},"c":[1]}"#);
        assert_eq!(show(keys(&mut c, &[o]).unwrap()), r#"["a","b","c"]"#);
        assert!(keys(&mut c, &[n(1.0)]).unwrap().collapse_sequence().is_undefined());
        assert_eq!(show(keys(&mut c, &[j(&a, r#"[{"a":1},{"b":2,"a":3}]"#)]).unwrap()), r#"["a","b"]"#);
        // single key collapses to string only after collapse_sequence
        assert_eq!(show(keys(&mut c, &[j(&a, r#"{"a":1}"#)]).unwrap().collapse_sequence()), r#""a""#);
        // lookup
        assert_eq!(show(lookup(&mut c, &[o, a.str("a")]).unwrap()), "1");
        assert!(lookup(&mut c, &[o, a.str("z")]).unwrap().is_undefined());
        let arr = j(&a, r#"[{"a":1},{"a":[2,3]},{"b":1}]"#);
        assert_eq!(show(lookup(&mut c, &[arr, a.str("a")]).unwrap()), "[1,2,3]");
        // spread
        assert_eq!(show(spread(&mut c, &[j(&a, r#"{"a":1,"b":2}"#)]).unwrap()), r#"[{"a":1},{"b":2}]"#);
        assert_eq!(show(spread(&mut c, &[j(&a, r#"[{"a":1},{"b":2},3]"#)]).unwrap()), r#"[{"a":1},{"b":2},3]"#);
        assert_eq!(show(spread(&mut c, &[n(4.0)]).unwrap()), "4");
        // merge
        let m = merge(&mut c, &[j(&a, r#"[{"a":1,"b":2},{"b":3,"c":4}]"#)]).unwrap();
        assert_eq!(show(m), r#"{"a":1,"b":3,"c":4}"#);
        assert!(merge(&mut c, &[Value::Undefined]).unwrap().is_undefined());
        assert_eq!(show(merge(&mut c, &[j(&a, "[]")]).unwrap()), "{}");
        // each / sift
        let f = mk(&a, 2, kv);
        let r = each(&mut c, &[j(&a, r#"{"a":1,"b":2}"#), f]).unwrap();
        assert_eq!(show(r), r#"["a=1","b=2"]"#);
        let g = mk(&a, 1, gt1k);
        let r = sift(&mut c, &[j(&a, r#"{"a":1,"b":2,"c":3}"#), g]).unwrap();
        assert_eq!(show(r), r#"{"b":2,"c":3}"#);
        assert!(sift(&mut c, &[j(&a, r#"{"a":1}"#), g]).unwrap().is_undefined());
        let _ = &e;
    }

    #[test]
    fn hofs() {
        setup!(a, e, c);
        let arr = j(&a, "[1,2,3]");
        assert_eq!(show(map(&mut c, &[arr, mk(&a, 1, dbl)]).unwrap()), "[2,4,6]");
        assert_eq!(show(map(&mut c, &[arr, mk(&a, 2, idx)]).unwrap()), "[0,1,2]");
        assert!(map(&mut c, &[Value::Undefined, mk(&a, 1, dbl)]).unwrap().is_undefined());
        assert_eq!(show(filter(&mut c, &[arr, mk(&a, 1, gt1)]).unwrap()), "[2,3]");
        assert_eq!(show(reduce(&mut c, &[arr, mk(&a, 2, sum2)]).unwrap()), "6");
        assert_eq!(show(reduce(&mut c, &[arr, mk(&a, 2, sum2), n(10.0)]).unwrap()), "16");
        assert!(reduce(&mut c, &[j(&a, "[]"), mk(&a, 2, sum2)]).unwrap().is_undefined());
        assert_eq!(reduce(&mut c, &[arr, mk(&a, 1, dbl)]).unwrap_err().code, "D3050");
        // single
        assert_eq!(show(single(&mut c, &[arr, mk(&a, 1, gt1)]).map(|_| n(0.0)).unwrap_or(n(-1.0))), "-1");
        assert_eq!(single(&mut c, &[arr, mk(&a, 1, gt1)]).unwrap_err().code, "D3138");
        assert_eq!(single(&mut c, &[j(&a, "[1]")]).unwrap().as_f64(), Some(1.0));
        assert_eq!(single(&mut c, &[j(&a, "[1,2]")]).unwrap_err().code, "D3138");
        assert_eq!(single(&mut c, &[j(&a, "[]")]).unwrap_err().code, "D3139");
        let one = j(&a, "[1,5]");
        assert_eq!(single(&mut c, &[one, mk(&a, 1, gt1)]).unwrap().as_f64(), Some(5.0));
        // results are sequences
        assert!(map(&mut c, &[arr, mk(&a, 1, dbl)]).unwrap().is_sequence());
        // partial and native callbacks via default_call
        let cnt = Value::Function(a.bump().alloc(FuncData::Native(&COUNT)));
        let nested = j(&a, "[[1,2],[3]]");
        assert_eq!(show(map(&mut c, &[nested, cnt]).unwrap()), "[2,1]");
        let _ = &e;
    }

    #[test]
    fn sorting_and_misc() {
        setup!(a, e, c);
        assert_eq!(show(sort(&mut c, &[j(&a, "[3,1,2,10]")]).unwrap()), "[1,2,3,10]");
        assert_eq!(show(sort(&mut c, &[j(&a, r#"["b","a","B"]"#)]).unwrap()), r#"["B","a","b"]"#);
        assert_eq!(sort(&mut c, &[j(&a, r#"[1,"a"]"#)]).unwrap_err().code, "D3070");
        assert_eq!(sort(&mut c, &[j(&a, r#"[{"a":1},{"a":2}]"#)]).unwrap_err().code, "D3070");
        assert_eq!(show(sort(&mut c, &[j(&a, "[3,1,2]"), mk(&a, 2, desc)]).unwrap()), "[3,2,1]");
        // stability
        let arr = j(&a, r#"[{"k":2,"i":1},{"k":1,"i":2},{"k":2,"i":3},{"k":1,"i":4}]"#);
        let r = sort(&mut c, &[arr, mk(&a, 2, by_len_then_stable)]).unwrap();
        assert_eq!(show(r), r#"[{"k":1,"i":2},{"k":1,"i":4},{"k":2,"i":1},{"k":2,"i":3}]"#);
        assert!(sort(&mut c, &[Value::Undefined]).unwrap().is_undefined());
        assert_eq!(show(sort(&mut c, &[j(&a, "[5]")]).unwrap()), "[5]");
        // distinct
        assert_eq!(
            show(distinct(&mut c, &[j(&a, r#"[1,2,1,"1",{"a":1},{"a":1},[1],[1]]"#)]).unwrap()),
            r#"[1,2,"1",{"a":1},[1]]"#
        );
        assert_eq!(show(distinct(&mut c, &[n(3.0)]).unwrap()), "3");
        // zip
        assert_eq!(show(zip(&mut c, &[j(&a, "[1,2,3]"), j(&a, r#"["a","b"]"#)]).unwrap()), r#"[[1,"a"],[2,"b"]]"#);
        assert_eq!(show(zip(&mut c, &[j(&a, "[1,2]")]).unwrap()), "[[1],[2]]");
        assert_eq!(show(zip(&mut c, &[j(&a, "[1,2]"), j(&a, "[]")]).unwrap()), "[]");
        assert_eq!(show(zip(&mut c, &[n(1.0), n(2.0)]).unwrap()), "[[1,2]]");
        // shuffle: permutation
        let big: Vec<Value> = (0..50).map(|i| n(i as f64)).collect();
        let arr = a.array(&big, 0);
        let s = shuffle(&mut c, &[arr]).unwrap();
        let mut got: Vec<i64> = s.array_iter(&a).map(|v| v.as_f64().unwrap() as i64).collect();
        assert_ne!(got, (0..50).collect::<Vec<_>>());
        got.sort();
        assert_eq!(got, (0..50).collect::<Vec<_>>());
        // clone
        let cl = clone(&mut c, &[j(&a, r#"{"a":[1,0.1,{"b":null}],"s":"x"}"#)]).unwrap();
        assert_eq!(show(cl), r#"{"a":[1,0.1,{"b":null}],"s":"x"}"#);
        assert!(clone(&mut c, &[Value::Undefined]).unwrap().is_undefined());
        let _ = &e;
    }
}
