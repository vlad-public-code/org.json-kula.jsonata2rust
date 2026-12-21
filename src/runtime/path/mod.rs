//! Value-level helpers of the evaluator: sequences, field lookup, wildcards, descendants,
//! `append`, step flattening, ordering and string conversion. Everything here works on both
//! native and foreign (`serde_json`) values through the `Value` accessors.

use std::cmp::Ordering;

use bumpalo::collections::Vec as BumpVec;

use crate::error::{Arg, JsonataError, Result};
use crate::runtime::arena::Arena;
use crate::runtime::ctx::Ctx;
use crate::runtime::json::JsonOptions;
use crate::runtime::shape::{FieldCache, Symbol};
use crate::runtime::value::{flags, Value};

/// jsonata `createSequence(v)`: a one-item sequence.
#[inline]
pub fn seq1<'a>(arena: &'a Arena, v: Value<'a>) -> Value<'a> {
    arena.array(&[v], flags::SEQUENCE)
}

/// Empty sequence.
#[inline]
#[allow(dead_code)] // kept for tests and tooling (crate-private)
pub fn seq0<'a>(arena: &'a Arena) -> Value<'a> {
    arena.array(&[], flags::SEQUENCE)
}

/// A sequence (flagged array) from a built vector.
#[inline]
pub fn seq_from<'a>(arena: &'a Arena, v: BumpVec<'a, Value<'a>>) -> Value<'a> {
    arena.array_from_vec(v, flags::SEQUENCE)
}

/// Tail of jsonata's `evaluate`: collapse a result sequence (empty -> undefined, singleton ->
/// item unless keep-singleton); `keep` is the node's `[]` annotation.
#[inline]
pub fn finish<'a>(arena: &'a Arena, v: Value<'a>, keep: bool) -> Value<'a> {
    if let Value::Array(a) = v {
        if a.flags & flags::SEQUENCE != 0 && a.flags & flags::TUPLE == 0 {
            let fl = if keep { a.flags | flags::KEEP_SINGLETON } else { a.flags };
            match a.items.len() {
                0 => return Value::Undefined,
                1 if fl & flags::KEEP_SINGLETON == 0 => return a.items[0],
                _ => {}
            }
            if fl != a.flags {
                return arena.array_from_slice(a.items, fl);
            }
        }
    }
    v
}

/// `fn.lookup`: field of an object, mapped over arrays (producing a sequence).
pub fn lookup<'a>(arena: &'a Arena, input: Value<'a>, name: &str, sym: Symbol, cache: &FieldCache) -> Value<'a> {
    match input {
        Value::Object(_) => input.object_get_cached(cache, sym, name, arena),
        _ if input.is_array() => {
            let mut out = arena.vec();
            lookup_into(arena, input, name, sym, cache, &mut out);
            seq_from(arena, out)
        }
        _ if input.is_object() => input.object_get(name, arena),
        _ => Value::Undefined,
    }
}

fn lookup_into<'a>(
    arena: &'a Arena,
    arr: Value<'a>,
    name: &str,
    sym: Symbol,
    cache: &FieldCache,
    out: &mut BumpVec<'a, Value<'a>>,
) {
    for item in arr.array_iter(arena) {
        if item.is_array() {
            // a nested array maps recursively and its results are spliced in; the recursion
            // follows the nesting of the data, so it is guarded
            if crate::runtime::budget::stop() {
                return;
            }
            lookup_into(arena, item, name, sym, cache, out);
        } else {
            let r = match item {
                Value::Object(_) => item.object_get_cached(cache, sym, name, arena),
                _ if item.is_object() => item.object_get(name, arena),
                _ => Value::Undefined,
            };
            if r.is_undefined() {
                continue;
            }
            if r.is_array() {
                for v in r.array_iter(arena) {
                    out.push(v);
                }
            } else {
                out.push(r);
            }
        }
    }
}

/// `*`: values of an object (arrays flattened); for arrays, their members.
pub fn wildcard<'a>(arena: &'a Arena, input: Value<'a>) -> Value<'a> {
    let mut input = input;
    if input.is_array() && input.array_flags() & flags::OUTER != 0 && input.array_len() > 0 {
        input = input.array_get(0, arena);
    }
    let mut out = arena.vec();
    let mut plain = false;
    let visit = |value: Value<'a>, out: &mut BumpVec<'a, Value<'a>>, plain: &mut bool| {
        if value.is_array() {
            // `append` in the reference turns the sequence into a plain array
            *plain = true;
            arena.flatten_into(value, out);
        } else {
            out.push(value);
        }
    };
    if input.is_object() {
        for (_, v) in input.object_iter(arena) {
            visit(v, &mut out, &mut plain);
        }
    } else if input.is_array() {
        for v in input.array_iter(arena) {
            visit(v, &mut out, &mut plain);
        }
    }
    arena.array_from_vec(out, if plain { 0 } else { flags::SEQUENCE })
}

fn recurse_desc<'a>(arena: &'a Arena, v: Value<'a>, out: &mut BumpVec<'a, Value<'a>>) {
    if !v.is_array() {
        out.push(v);
    }
    if (v.is_array() || v.is_object()) && crate::runtime::budget::stop() {
        return;
    }
    if v.is_array() {
        for m in v.array_iter(arena) {
            recurse_desc(arena, m, out);
        }
    } else if v.is_object() {
        for (_, c) in v.object_iter(arena) {
            recurse_desc(arena, c, out);
        }
    }
}

/// `**`
pub fn descendants<'a>(arena: &'a Arena, input: Value<'a>) -> Value<'a> {
    if input.is_undefined() {
        return Value::Undefined;
    }
    let mut out = arena.vec();
    recurse_desc(arena, input, &mut out);
    if out.len() == 1 {
        out[0]
    } else {
        seq_from(arena, out)
    }
}

/// Flatten the per-item results of a path step into one sequence (jsonata `evaluateStep`).
pub fn flatten_step<'a>(arena: &'a Arena, results: BumpVec<'a, Value<'a>>, last: bool) -> Value<'a> {
    if last && results.len() == 1 && results[0].is_array() && !results[0].is_sequence() {
        return results[0];
    }
    // one result that already is a plain sequence: splicing it would build an identical copy
    if results.len() == 1 {
        if let Value::Array(a) = results[0] {
            if a.flags == flags::SEQUENCE {
                return results[0];
            }
        }
    }
    let mut out = arena.vec_with_capacity(results.len());
    for r in results.iter() {
        if !r.is_array() || r.is_cons() {
            out.push(*r);
        } else {
            for v in r.array_iter(arena) {
                out.push(v);
            }
        }
    }
    seq_from(arena, out)
}

/// jsonata `isNumeric`: finite number -> true, NaN/non-number -> false, +-Infinity -> D1001.
#[inline]
pub fn is_numeric(v: Value<'_>) -> Result<bool> {
    match v {
        Value::Number(n) => {
            if n.is_nan() {
                Ok(false)
            } else if n.is_infinite() {
                Err(JsonataError::with_args("D1001", 0, &[("value", Arg::Num(n))]).boxed())
            } else {
                Ok(true)
            }
        }
        _ => Ok(false),
    }
}

/// UTF-16 code unit order, as JavaScript compares strings.
pub fn cmp_str(a: &str, b: &str) -> Ordering {
    if a.is_ascii() && b.is_ascii() {
        a.cmp(b)
    } else {
        a.encode_utf16().cmp(b.encode_utf16())
    }
}

/// Longest JSON text of a value an error message quotes.
pub const ARG_JSON_BYTES: usize = 256;

/// JSON text of a value for error messages (`{{value}}`), cut after [`ARG_JSON_BYTES`] bytes
/// (then ending in `…`): a value can be large (or, sharing sub-values, exponentially large) and
/// usually is input data.
pub fn json_arg(v: Value<'_>) -> Arg {
    if v.is_undefined() {
        return Arg::Undefined;
    }
    match crate::runtime::json::json_snippet(v, ARG_JSON_BYTES) {
        Some(s) => Arg::Json(s),
        None => Arg::Undefined,
    }
}

/// JSON text of a value built during the evaluation, capped at the evaluation's output budget
/// (a value can share sub-values, so its text can be far larger than the arena): `D1014` when
/// the arena limit is what stops it, else `D1015` naming `fname`.
pub(crate) fn json_text_capped(ctx: &Ctx<'_>, v: Value<'_>, opts: JsonOptions, fname: &str) -> Result<String> {
    let budget = ctx.output_budget().max(1);
    match v.to_json_string_opts(opts.with_max_bytes(budget)) {
        Err(e) if e.code == "D1015" && e.token.is_none() => {
            ctx.check_output(budget.saturating_add(1), fname)?;
            Err(crate::runtime::ctx::output_too_large(fname))
        }
        r => r,
    }
}

/// jsonata `fn.string` of a value, as text (`""` for functions). `Undefined` must be handled by
/// the caller.
pub fn string_of<'a>(ctx: &Ctx<'a>, v: Value<'a>) -> Result<&'a str> {
    match v {
        Value::String(s) => Ok(s.as_str()),
        Value::Function(_) | Value::Regex(_) => Ok(""),
        Value::Number(n) if n.is_finite() => {
            let mut nb = crate::runtime::number::NumBuf::new();
            crate::runtime::number::js_number_to_buf(crate::runtime::number::normalise_15(n), &mut nb);
            Ok(ctx.arena.alloc_str(nb.as_str()))
        }
        _ => {
            let mut v = v;
            if v.is_array() && v.array_flags() & flags::OUTER != 0 && v.array_len() > 0 {
                v = v.array_get(0, ctx.arena);
            }
            let s = json_text_capped(ctx, v, JsonOptions::for_string(false), "string")?;
            Ok(ctx.arena.alloc_str(&s))
        }
    }
}
