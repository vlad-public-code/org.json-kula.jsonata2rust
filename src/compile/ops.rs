//! Operators: arithmetic, comparison, equality, `&`, `..`, `in`, `and`/`or`, unary minus and the
//! array constructor. Generic (fully checked) versions; the numeric fast path is inline.

use std::cmp::Ordering;

use crate::ast::BinaryOp;
use crate::error::{Arg, JsonataError, Result};
use crate::runtime::ctx::Ctx;
use crate::runtime::path::{cmp_str, is_numeric, json_arg, string_of};
use crate::runtime::value::{flags, Value};

use crate::runtime::shape::{FieldCache, Symbol};

use super::{code, Code, Fr};

/// A fused operand: constants, variable slots and context-field reads are evaluated inline
/// (no indirect call); anything else is a compiled closure.
pub enum Operand {
    Const(Value<'static>),
    Slot {
        hops: u32,
        slot: u32,
    },
    /// `$`: the context item (an outer-wrapped array unwraps to its first item)
    Context,
    /// `name` of the context item; falls back to `generic` (the full path code) when the input is
    /// not an object or the field holds an array (flag/flattening rules live in the generic code)
    Field {
        name: Box<str>,
        sym: Symbol,
        cache: FieldCache,
        generic: Code,
    },
    /// `$var.name`: the variable's value when it is an object, else the generic path code
    VarField {
        hops: u32,
        slot: u32,
        name: Box<str>,
        sym: Symbol,
        cache: FieldCache,
        generic: Code,
    },
    Code(Code),
}

/// `name` of `obj` for a field operand (`obj` is the context item or a variable's value): the value
/// itself unless it is missing from a non-object or holds an array, then the operand's generic code.
/// Out of line: the cache hit inlined here would make every operand site (most read a slot or a
/// constant) larger (perf-log, ninth entry).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn field_operand<'a>(
    ctx: &mut Ctx<'a>,
    input: Value<'a>,
    fr: Fr<'a>,
    obj: Value<'a>,
    name: &str,
    sym: Symbol,
    cache: &FieldCache,
    generic: &Code,
) -> Result<Value<'a>> {
    if obj.is_object() {
        let v = obj.object_get_cached(cache, sym, name, ctx.arena);
        if !v.is_array() {
            return Ok(v);
        }
    }
    generic(ctx, input, fr)
}

impl Operand {
    #[inline(always)]
    pub fn get<'a>(&self, ctx: &mut Ctx<'a>, input: Value<'a>, fr: Fr<'a>) -> Result<Value<'a>> {
        match self {
            Operand::Const(v) => Ok(*v),
            Operand::Slot { hops, slot } => Ok(fr.up(*hops).get(*slot as usize)),
            Operand::Context => {
                if input.is_array() && input.array_flags() & flags::OUTER != 0 {
                    return Ok(input.array_get(0, ctx.arena));
                }
                Ok(input)
            }
            Operand::Field { name, sym, cache, generic } => {
                if input.is_object() {
                    let v = input.object_get_cached(cache, *sym, name, ctx.arena);
                    if !v.is_array() {
                        return Ok(v);
                    }
                }
                generic(ctx, input, fr)
            }
            Operand::VarField { hops, slot, name, sym, cache, generic } => {
                let v = fr.up(*hops).get(*slot as usize);
                if v.is_object() {
                    let r = v.object_get_cached(cache, *sym, name, ctx.arena);
                    if !r.is_array() {
                        return Ok(r);
                    }
                }
                generic(ctx, input, fr)
            }
            Operand::Code(c) => c(ctx, input, fr),
        }
    }

    /// [`get`](Self::get) with the field reads out of line, for operator closures whose operands
    /// are no field reads (a slot, a constant, the context, code): their closure stays small
    /// (perf-log, ninth entry: inlining the field arms cost 5% on `$x * 2` lambda bodies).
    #[inline(always)]
    pub fn get_lean<'a>(&self, ctx: &mut Ctx<'a>, input: Value<'a>, fr: Fr<'a>) -> Result<Value<'a>> {
        match self {
            Operand::Const(v) => Ok(*v),
            Operand::Slot { hops, slot } => Ok(fr.up(*hops).get(*slot as usize)),
            Operand::Field { name, sym, cache, generic } => {
                field_operand(ctx, input, fr, input, name, *sym, cache, generic)
            }
            Operand::VarField { hops, slot, name, sym, cache, generic } => {
                let v = fr.up(*hops).get(*slot as usize);
                field_operand(ctx, input, fr, v, name, *sym, cache, generic)
            }
            Operand::Context => {
                if input.is_array() && input.array_flags() & flags::OUTER != 0 {
                    return Ok(input.array_get(0, ctx.arena));
                }
                Ok(input)
            }
            Operand::Code(c) => c(ctx, input, fr),
        }
    }

    /// Reads a field (`name`, `$var.name`).
    pub fn reads_field(&self) -> bool {
        matches!(self, Operand::Field { .. } | Operand::VarField { .. })
    }
    pub fn into_code(self) -> Code {
        match self {
            Operand::Code(c) => c,
            other => code(move |ctx, input, fr| other.get(ctx, input, fr)),
        }
    }
}

/// JS `%` (the sign follows the dividend; `-0` for a negative dividend with no remainder). Integer
/// operands within 2^53 skip the slow `fmod` call.
#[inline]
fn js_rem(a: f64, b: f64) -> f64 {
    const LIM: f64 = 9007199254740992.0;
    if a.abs() < LIM && b.abs() < LIM && b != 0.0 && a.fract() == 0.0 && b.fract() == 0.0 {
        let r = (a as i64 % b as i64) as f64;
        if r == 0.0 && a.is_sign_negative() {
            -0.0
        } else {
            r
        }
    } else {
        a % b
    }
}

fn op_err(code: &str, pos: usize, op: &str, extra: &[(&str, Arg)]) -> Box<JsonataError> {
    let mut args: Vec<(&str, Arg)> = vec![("token", Arg::Str(op.to_string()))];
    args.extend(extra.iter().cloned());
    JsonataError::with_args(code, pos, &args).boxed()
}

fn with_pos(mut e: Box<JsonataError>, pos: usize, op: &str) -> Box<JsonataError> {
    e.position = pos;
    e.token = Some(op.to_string());
    e
}

fn arith<'a>(op: BinaryOp, l: Value<'a>, r: Value<'a>, pos: usize) -> Result<Value<'a>> {
    if let (Value::Number(a), Value::Number(b)) = (l, r) {
        if a.is_finite() && b.is_finite() {
            return Ok(Value::Number(match op {
                BinaryOp::Add => a + b,
                BinaryOp::Sub => a - b,
                BinaryOp::Mul => a * b,
                BinaryOp::Div => a / b,
                _ => a % b,
            }));
        }
    }
    let name = op.as_str();
    if !l.is_undefined() && !is_numeric(l).map_err(|e| with_pos(e, pos, name))? {
        return Err(op_err("T2001", pos, name, &[("value", json_arg(l))]));
    }
    if !r.is_undefined() && !is_numeric(r).map_err(|e| with_pos(e, pos, name))? {
        return Err(op_err("T2002", pos, name, &[("value", json_arg(r))]));
    }
    match (l, r) {
        (Value::Number(a), Value::Number(b)) => Ok(Value::Number(match op {
            BinaryOp::Add => a + b,
            BinaryOp::Sub => a - b,
            BinaryOp::Mul => a * b,
            BinaryOp::Div => a / b,
            _ => a % b,
        })),
        _ => Ok(Value::Undefined),
    }
}

fn comparable(v: Value<'_>) -> bool {
    matches!(v, Value::Undefined | Value::String(_) | Value::Number(_))
}

fn compare<'a>(op: BinaryOp, l: Value<'a>, r: Value<'a>, pos: usize) -> Result<Value<'a>> {
    let name = op.as_str();
    if !comparable(l) || !comparable(r) {
        let bad = if !matches!(l, Value::String(_) | Value::Number(_)) { l } else { r };
        return Err(op_err("T2010", pos, name, &[("value", json_arg(bad))]));
    }
    let ord = match (l, r) {
        (Value::Undefined, _) | (_, Value::Undefined) => return Ok(Value::Undefined),
        // NaN: `None`, every comparison is false
        (Value::Number(a), Value::Number(b)) => a.partial_cmp(&b),
        (Value::String(a), Value::String(b)) => Some(cmp_str(a.as_str(), b.as_str())),
        _ => {
            return Err(op_err("T2009", pos, name, &[("value", json_arg(l)), ("value2", json_arg(r))]));
        }
    };
    Ok(Value::Bool(match ord {
        None => false,
        Some(o) => match op {
            BinaryOp::Lt => o == Ordering::Less,
            BinaryOp::Le => o != Ordering::Greater,
            BinaryOp::Gt => o == Ordering::Greater,
            _ => o != Ordering::Less,
        },
    }))
}

fn strict_eq(a: Value<'_>, b: Value<'_>) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x == y,
        (Value::String(x), Value::String(y)) => x.as_str() == y.as_str(),
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Null, Value::Null) => true,
        (Value::Array(x), Value::Array(y)) => std::ptr::eq(x, y),
        (Value::Object(x), Value::Object(y)) => std::ptr::eq(x, y),
        (Value::Function(x), Value::Function(y)) => std::ptr::eq(x, y),
        (Value::Regex(x), Value::Regex(y)) => std::ptr::eq(x, y),
        #[cfg(feature = "serde_json")]
        (Value::ForeignArray(x), Value::ForeignArray(y)) => std::ptr::eq(x, y),
        #[cfg(feature = "serde_json")]
        (Value::ForeignObject(x), Value::ForeignObject(y)) => std::ptr::eq(x, y),
        _ => false,
    }
}

fn includes<'a>(ctx: &Ctx<'a>, l: Value<'a>, r: Value<'a>) -> Value<'a> {
    if l.is_undefined() || r.is_undefined() {
        return Value::Bool(false);
    }
    if r.is_array() {
        for v in r.array_iter(ctx.arena) {
            if strict_eq(v, l) {
                return Value::Bool(true);
            }
        }
        Value::Bool(false)
    } else {
        Value::Bool(strict_eq(r, l))
    }
}

fn is_integer(v: Value<'_>) -> bool {
    matches!(v, Value::Number(n) if n.is_finite() && n.fract() == 0.0)
}

fn range<'a>(ctx: &Ctx<'a>, l: Value<'a>, r: Value<'a>, pos: usize) -> Result<Value<'a>> {
    if !l.is_undefined() && !is_integer(l) {
        return Err(op_err("T2003", pos, "..", &[("value", json_arg(l))]));
    }
    if !r.is_undefined() && !is_integer(r) {
        return Err(op_err("T2004", pos, "..", &[("value", json_arg(r))]));
    }
    let (a, b) = match (l, r) {
        (Value::Number(a), Value::Number(b)) => (a, b),
        _ => return Ok(Value::Undefined),
    };
    if a > b {
        return Ok(Value::Undefined);
    }
    let size = b - a + 1.0;
    if size > 1e7 {
        return Err(op_err("D2014", pos, "..", &[("value", Arg::Num(size))]));
    }
    if ctx.limits.max_sequence > 0 && size > ctx.limits.max_sequence as f64 {
        return Err(op_err("D2015", pos, "..", &[("value", Arg::Num(ctx.limits.max_sequence as f64))]));
    }
    let n = size as usize;
    ctx.check_alloc(n.saturating_mul(std::mem::size_of::<Value<'_>>()))?;
    let mut out = ctx.arena.vec_with_capacity(n);
    let mut x = a;
    for _ in 0..n {
        out.push(Value::Number(x));
        x += 1.0;
    }
    Ok(ctx.arena.array_from_vec(out, flags::SEQUENCE))
}

pub fn binary(op: BinaryOp, l: Operand, r: Operand, pos: usize) -> Code {
    match op {
        BinaryOp::And | BinaryOp::Or => {
            let is_and = op == BinaryOp::And;
            let name = op.as_str();
            let (l, r) = (l.into_code(), r.into_code());
            code(move |ctx, input, fr| {
                let lv = l(ctx, input, fr)?;
                let lb = lv.truthy();
                if is_and && !lb {
                    return Ok(Value::Bool(false));
                }
                if !is_and && lb {
                    return Ok(Value::Bool(true));
                }
                let rv = r(ctx, input, fr).map_err(|e| with_pos(e, pos, name))?;
                Ok(Value::Bool(rv.truthy()))
            })
        }
        BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod => {
            let lean = !l.reads_field() && !r.reads_field();
            macro_rules! num_op {
                ($g:ident, $e:expr) => {
                    code(move |ctx, input, fr| {
                        let lv = l.$g(ctx, input, fr)?;
                        let rv = r.$g(ctx, input, fr)?;
                        if let (Value::Number(a), Value::Number(b)) = (lv, rv) {
                            if a.is_finite() && b.is_finite() {
                                let f: fn(f64, f64) -> f64 = $e;
                                return Ok(Value::Number(f(a, b)));
                            }
                        }
                        arith(op, lv, rv, pos)
                    })
                };
            }
            macro_rules! pick {
                ($e:expr) => {
                    if lean {
                        num_op!(get_lean, $e)
                    } else {
                        num_op!(get, $e)
                    }
                };
            }
            match op {
                BinaryOp::Add => pick!(|a, b| a + b),
                BinaryOp::Sub => pick!(|a, b| a - b),
                BinaryOp::Mul => pick!(|a, b| a * b),
                BinaryOp::Div => pick!(|a, b| a / b),
                _ => pick!(js_rem),
            }
        }
        BinaryOp::Eq | BinaryOp::Ne => {
            let eq = op == BinaryOp::Eq;
            macro_rules! eq_op {
                ($g:ident) => {
                    code(move |ctx, input, fr| {
                        let lv = l.$g(ctx, input, fr)?;
                        let rv = r.$g(ctx, input, fr)?;
                        match (lv, rv) {
                            (Value::String(x), Value::String(y)) => {
                                return Ok(Value::Bool((x.as_str() == y.as_str()) == eq))
                            }
                            (Value::Number(x), Value::Number(y)) => return Ok(Value::Bool((x == y) == eq)),
                            (Value::Bool(x), Value::Bool(y)) => return Ok(Value::Bool((x == y) == eq)),
                            _ => {}
                        }
                        if lv.is_undefined() || rv.is_undefined() {
                            return Ok(Value::Bool(false));
                        }
                        Ok(Value::Bool(lv.deep_equal(rv) == eq))
                    })
                };
            }
            if !l.reads_field() && !r.reads_field() {
                eq_op!(get_lean)
            } else {
                eq_op!(get)
            }
        }
        BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
            macro_rules! cmp_op {
                ($g:ident) => {
                    code(move |ctx, input, fr| {
                        let lv = l.$g(ctx, input, fr)?;
                        let rv = r.$g(ctx, input, fr)?;
                        if let (Value::Number(a), Value::Number(b)) = (lv, rv) {
                            return Ok(Value::Bool(match op {
                                BinaryOp::Lt => a < b,
                                BinaryOp::Le => a <= b,
                                BinaryOp::Gt => a > b,
                                _ => a >= b,
                            }));
                        }
                        compare(op, lv, rv, pos)
                    })
                };
            }
            if !l.reads_field() && !r.reads_field() {
                cmp_op!(get_lean)
            } else {
                cmp_op!(get)
            }
        }
        BinaryOp::Concat => code(move |ctx, input, fr| {
            let lv = l.get(ctx, input, fr)?;
            let rv = r.get(ctx, input, fr)?;
            let ls = if lv.is_undefined() { "" } else { string_of(ctx, lv).map_err(|e| with_pos(e, pos, "&"))? };
            let rs = if rv.is_undefined() { "" } else { string_of(ctx, rv).map_err(|e| with_pos(e, pos, "&"))? };
            // doubling a string in a loop must stop at the size cap / arena limit, not abort
            ctx.check_output(ls.len() + rs.len(), "&").map_err(|e| with_pos(e, pos, "&"))?;
            // appending to the string built last extends it in place
            Ok(ctx.arena.str_ref(ctx.arena.str_append(ls, rs)))
        }),
        BinaryOp::Range => code(move |ctx, input, fr| {
            let lv = l.get(ctx, input, fr)?;
            let rv = r.get(ctx, input, fr)?;
            range(ctx, lv, rv, pos)
        }),
        BinaryOp::In => code(move |ctx, input, fr| {
            let lv = l.get(ctx, input, fr)?;
            let rv = r.get(ctx, input, fr)?;
            Ok(includes(ctx, lv, rv))
        }),
    }
}

pub fn negate(c: Code, pos: usize) -> Code {
    code(move |ctx, input, fr| {
        let v = c(ctx, input, fr)?;
        match v {
            Value::Undefined => Ok(Value::Undefined),
            Value::Number(n) => {
                if is_numeric(v).map_err(|e| with_pos(e, pos, "-"))? {
                    Ok(Value::Number(-n))
                } else {
                    Err(op_err("D1002", pos, "-", &[("value", json_arg(v))]))
                }
            }
            _ => Err(op_err("D1002", pos, "-", &[("value", json_arg(v))])),
        }
    })
}

/// Array constructor: `items` are `(code, is_nested_array_constructor)`.
pub fn array_code(items: Vec<(Code, bool)>, fl: u8) -> Code {
    code(move |ctx, input, fr| {
        if ctx.stack_low_now() {
            return Err(super::stack_err());
        }
        let arena = ctx.arena;
        if items.len() == 1 && !items[0].1 {
            let v = (items[0].0)(ctx, input, fr)?;
            if let Value::Array(a) = v {
                return Ok(arena.array_from_slice(a.items, fl));
            }
            if v.is_undefined() {
                return Ok(arena.array(&[], fl));
            }
            if !v.is_array() {
                return Ok(arena.array(&[v], fl));
            }
        }
        let mut first = None;
        if (2..=8).contains(&items.len()) && !items[0].1 {
            let v0 = (items[0].0)(ctx, input, fr)?;
            if v0.is_array() {
                // `[$acc, x]` accumulating in a loop: when `$acc` is the array built last,
                // `append_values` extends it in place instead of copying it. The
                // other items are evaluated first (one of them may build another array).
                let mut rest = [(Value::Undefined, false); 7];
                let mut m = 0;
                let mut spliceable = true;
                for (c, nested) in &items[1..] {
                    let v = c(ctx, input, fr)?;
                    if !v.is_undefined() {
                        spliceable &= !*nested || !v.is_array();
                        rest[m] = (v, *nested);
                        m += 1;
                    }
                }
                if spliceable {
                    let mut vals = [Value::Undefined; 7];
                    for (d, (v, _)) in vals.iter_mut().zip(&rest[..m]) {
                        *d = *v;
                    }
                    return Ok(arena.append_values(v0, &vals[..m], fl));
                }
                let mut out = arena.vec_with_capacity(items.len());
                out.extend(v0.array_iter(arena));
                for (v, nested) in &rest[..m] {
                    if !*nested && v.is_array() {
                        out.extend(v.array_iter(arena));
                    } else {
                        out.push(*v);
                    }
                }
                return Ok(arena.array_from_vec(out, fl));
            }
            first = Some(v0);
        }
        let mut out = arena.vec_with_capacity(items.len());
        for (i, (c, nested)) in items.iter().enumerate() {
            let v = match first {
                Some(v0) if i == 0 => v0,
                _ => c(ctx, input, fr)?,
            };
            if v.is_undefined() {
                continue;
            }
            if !*nested && v.is_array() {
                for x in v.array_iter(arena) {
                    out.push(x);
                }
            } else {
                out.push(v);
            }
        }
        Ok(arena.array_from_vec(out, fl))
    })
}

/// n-ary `&`: `parts[i]` is an operand and the position of the `&` that consumes it (the first two
/// share the innermost `&`). Evaluation and conversion follow the nested binary operators:
/// operands 0 and 1 are both evaluated before either is converted, every later operand is
/// evaluated then converted; the text is concatenated once. The size cap (`D1015`) is checked on
/// the running length after each `&`, so a result that is too large fails at the `&` that crosses
/// the cap, before the later operands are evaluated, as with the nested operators.
pub fn concat_n(parts: Vec<(Operand, usize)>) -> Code {
    code(move |ctx, input, fr| {
        let mut stack: [&str; 8] = [""; 8];
        let mut heap: bumpalo::collections::Vec<'_, &str> = bumpalo::collections::Vec::new_in(ctx.arena.bump());
        let n = parts.len();
        let parts_pos = parts[n - 1].1;
        let mut total = 0usize;
        // straight-line form (perf-log 7th entry): operands 0 and 1 first, then one at a time
        let v0 = parts[0].0.get(ctx, input, fr)?;
        let v1 = parts[1].0.get(ctx, input, fr)?;
        macro_rules! put {
            ($j:expr, $v:expr, $pos:expr) => {{
                let v = $v;
                let s = if v.is_undefined() { "" } else { string_of(ctx, v).map_err(|e| with_pos(e, $pos, "&"))? };
                total = total.saturating_add(s.len());
                if $j >= 1 && total > crate::runtime::ctx::MAX_STRING_BYTES {
                    ctx.check_output(total, "&").map_err(|e| with_pos(e, $pos, "&"))?;
                }
                if n <= 8 {
                    stack[$j] = s;
                } else {
                    heap.push(s);
                }
            }};
        }
        put!(0, v0, parts[0].1);
        put!(1, v1, parts[1].1);
        for (i, (p, pos)) in parts.iter().enumerate().skip(2) {
            let v = p.get(ctx, input, fr)?;
            put!(i, v, *pos);
        }
        let parts: &[&str] = if n <= 8 { &stack[..n] } else { &heap };
        ctx.check_output(total, "&").map_err(|e| with_pos(e, parts_pos, "&"))?;
        if ctx.arena.is_str_tail(parts[0]) {
            // `$acc & x & y` accumulating: extend the string built last in place,
            // with one reservation for all the parts
            return Ok(ctx.arena.str_ref(ctx.arena.str_append_parts(parts[0], &parts[1..])));
        }
        Ok(ctx.arena.str_concat(parts))
    })
}
