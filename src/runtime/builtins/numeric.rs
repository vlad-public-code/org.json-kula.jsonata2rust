//! builtins: numeric, aggregate, boolean-cast and date/time functions (ported from jsonata 2.x
//! `functions.js` / `datetime.js`).
//!
//! Registered: `$number $abs $floor $ceil $round $power $sqrt $random $sum $max $min $average
//! $boolean $not $formatNumber $formatInteger $parseInteger $fromMillis $toMillis $now $millis`.
//! (`$exists`, `$count` belong to the collections module, `$formatBase` to the string module.)
//!
//! Every function assumes the compiler's signature validation already ran (the signature of each
//! function is listed next to its definition); unexpected argument types are still reported with
//! `T0410`/`T0412` instead of panicking.

use crate::error::{Arg, JsonataError, Result};
use crate::runtime::number::js_number_to_string;
use crate::runtime::value::*;
use crate::runtime::Ctx;

mod datetime;
mod format_integer;
mod format_number;
mod jsstr;

#[cfg(test)]
mod tests;

pub(crate) use jsstr::math_round;

// ---- error helpers -------------------------------------------------------------------------------

pub(crate) fn err_code(code: &str) -> Box<JsonataError> {
    JsonataError::with_args(code, 0, &[]).boxed()
}

pub(crate) fn err1(code: &str, key: &str, value: String) -> Box<JsonataError> {
    JsonataError::with_args(code, 0, &[(key, Arg::Str(value))]).boxed()
}

fn type_err(name: &str, index: usize) -> Box<JsonataError> {
    JsonataError::with_args("T0410", 0, &[("index", Arg::Num(index as f64)), ("token", Arg::Str(name.to_string()))])
        .boxed()
}

fn array_type_err(name: &str, ty: &str) -> Box<JsonataError> {
    JsonataError::with_args(
        "T0412",
        0,
        &[("index", Arg::Num(1.0)), ("token", Arg::Str(name.to_string())), ("type", Arg::Str(ty.to_string()))],
    )
    .boxed()
}

// ---- argument helpers ----------------------------------------------------------------------------

#[inline]
fn arg<'a>(a: &[Value<'a>], i: usize) -> Value<'a> {
    a.get(i).copied().unwrap_or(Value::Undefined)
}

/// Optional number argument (`None` = undefined).
fn num_arg(name: &str, a: &[Value], i: usize) -> Result<Option<f64>> {
    match arg(a, i) {
        Value::Undefined => Ok(None),
        Value::Number(n) => Ok(Some(n)),
        _ => Err(type_err(name, i + 1)),
    }
}

fn str_arg<'a>(name: &str, a: &[Value<'a>], i: usize) -> Result<Option<&'a str>> {
    match arg(a, i) {
        Value::Undefined => Ok(None),
        v @ Value::String(_) => Ok(v.as_str()),
        _ => Err(type_err(name, i + 1)),
    }
}

fn num<'a>(n: f64) -> Result<Value<'a>> {
    Ok(Value::Number(n))
}

fn string<'a>(ctx: &Ctx<'a>, s: &str) -> Result<Value<'a>> {
    Ok(ctx.arena.str(s))
}

/// The numbers of an `a<n>` argument (a lone number counts as a one element array).
fn number_items<'a>(ctx: &Ctx<'a>, name: &str, v: Value<'a>) -> Result<bumpalo::collections::Vec<'a, f64>> {
    // scratch space comes from the evaluation arena so steady-state evaluation allocates nothing
    // from the system (SPEC D2)
    if v.is_array() {
        let mut out = bumpalo::collections::Vec::with_capacity_in(v.array_len(), ctx.arena.bump());
        for item in v.array_iter(ctx.arena) {
            match item {
                Value::Number(n) => out.push(n),
                _ => return Err(array_type_err(name, "number")),
            }
        }
        Ok(out)
    } else if let Value::Number(n) = v {
        let mut out = bumpalo::collections::Vec::with_capacity_in(1, ctx.arena.bump());
        out.push(n);
        Ok(out)
    } else {
        Err(array_type_err(name, "number"))
    }
}

// ---- registration --------------------------------------------------------------------------------

/// Declares a `static NativeFn`. When `NativeFn` gains a `signature` field, add it here (the
/// signature strings are already passed in).
macro_rules! native {
    ($id:ident, $name:expr, $min:expr, $max:expr, $f:path, $sig:expr) => {
        static $id: NativeFn = NativeFn { name: $name, min_args: $min, max_args: $max, call: $f };
    };
}

native!(NUMBER, "number", 0, 1, number, "<(nsb)-:n>");
native!(ABS, "abs", 0, 1, abs, "<n-:n>");
native!(FLOOR, "floor", 0, 1, floor, "<n-:n>");
native!(CEIL, "ceil", 0, 1, ceil, "<n-:n>");
native!(ROUND, "round", 0, 2, round, "<n-n?:n>");
native!(POWER, "power", 1, 2, power, "<n-n:n>");
native!(SQRT, "sqrt", 0, 1, sqrt, "<n-:n>");
native!(RANDOM, "random", 0, 0, random, "<:n>");
native!(SUM, "sum", 1, 1, sum, "<a<n>:n>");
native!(MAX, "max", 1, 1, max, "<a<n>:n>");
native!(MIN, "min", 1, 1, min, "<a<n>:n>");
native!(AVERAGE, "average", 1, 1, average, "<a<n>:n>");
native!(BOOLEAN, "boolean", 0, 1, boolean, "<x-:b>");
native!(NOT, "not", 0, 1, not, "<x-:b>");
native!(FORMAT_NUMBER, "formatNumber", 1, 3, format_number_fn, "<n-so?:s>");
native!(FORMAT_INTEGER, "formatInteger", 1, 2, format_integer_fn, "<n-s:s>");
native!(PARSE_INTEGER, "parseInteger", 1, 2, parse_integer_fn, "<s-s:n>");
native!(FROM_MILLIS, "fromMillis", 0, 3, from_millis, "<n-s?s?:s>");
native!(TO_MILLIS, "toMillis", 0, 2, to_millis, "<s-s?:n>");
native!(NOW, "now", 0, 2, now, "<s?s?:s>");
native!(MILLIS, "millis", 0, 0, millis, "<:n>");

pub fn register(t: &mut Vec<&'static NativeFn>) {
    t.extend_from_slice(&[
        &NUMBER,
        &ABS,
        &FLOOR,
        &CEIL,
        &ROUND,
        &POWER,
        &SQRT,
        &RANDOM,
        &SUM,
        &MAX,
        &MIN,
        &AVERAGE,
        &BOOLEAN,
        &NOT,
        &FORMAT_NUMBER,
        &FORMAT_INTEGER,
        &PARSE_INTEGER,
        &FROM_MILLIS,
        &TO_MILLIS,
        &NOW,
        &MILLIS,
    ]);
}

// ---- $number -------------------------------------------------------------------------------------

/// JavaScript `Number(string)` for the forms `$number` can reach.
fn js_string_to_number(s: &str) -> f64 {
    let t = s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if t.is_empty() {
        return 0.0;
    }
    let radix = |digits: &str, r: u32| -> f64 {
        if digits.is_empty() {
            return f64::NAN;
        }
        let mut v = 0f64;
        for c in digits.chars() {
            match c.to_digit(r) {
                Some(d) => v = v * r as f64 + d as f64,
                None => return f64::NAN,
            }
        }
        v
    };
    let b = t.as_bytes();
    if b.len() > 2 && b[0] == b'0' {
        match b[1] {
            b'x' | b'X' => return radix(&t[2..], 16),
            b'o' | b'O' => return radix(&t[2..], 8),
            b'b' | b'B' => return radix(&t[2..], 2),
            _ => {}
        }
    }
    match t {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    // StrDecimalLiteral: sign, digits, optional fraction and exponent (no inf/nan words, no `_`)
    let ok = t.bytes().all(|c| c.is_ascii_digit() || matches!(c, b'+' | b'-' | b'.' | b'e' | b'E'));
    if !ok || !t.bytes().any(|c| c.is_ascii_digit()) {
        return f64::NAN;
    }
    t.parse::<f64>().unwrap_or(f64::NAN)
}

fn is_decimal_number_string(s: &str) -> bool {
    // /^-?[0-9]+(\.[0-9]+)?([Ee][-+]?[0-9]+)?$/
    let b = s.as_bytes();
    let mut i = 0;
    if i < b.len() && b[i] == b'-' {
        i += 1;
    }
    let ds = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i == ds {
        return false;
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        let fs = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == fs {
            return false;
        }
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        if i < b.len() && (b[i] == b'-' || b[i] == b'+') {
            i += 1;
        }
        let es = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == es {
            return false;
        }
    }
    i == b.len()
}

/// `/^(0[xX][0-9A-Fa-f]+)|(0[oO][0-7]+)|(0[bB][0-1]+)$/` (the alternation precedence quirk of the
/// reference is kept: only the first alternative is anchored at the start, only the last at the end).
fn is_prefixed_number_string(s: &str) -> bool {
    let c: Vec<char> = s.chars().collect();
    let digits_from = |i: usize, pred: &dyn Fn(char) -> bool| -> usize {
        let mut j = i;
        while j < c.len() && pred(c[j]) {
            j += 1;
        }
        j - i
    };
    if c.len() >= 3 && c[0] == '0' && (c[1] == 'x' || c[1] == 'X') && digits_from(2, &|x| x.is_ascii_hexdigit()) > 0 {
        return true;
    }
    for i in 0..c.len().saturating_sub(2) {
        if c[i] == '0' && (c[i + 1] == 'o' || c[i + 1] == 'O') && digits_from(i + 2, &|x| ('0'..='7').contains(&x)) > 0
        {
            return true;
        }
    }
    for i in 0..c.len().saturating_sub(2) {
        if c[i] == '0'
            && (c[i + 1] == 'b' || c[i + 1] == 'B')
            && digits_from(i + 2, &|x| x == '0' || x == '1') == c.len() - i - 2
            && c.len() - i - 2 > 0
        {
            return true;
        }
    }
    false
}

fn arg_to_json_text(v: Value) -> Arg {
    match v {
        Value::String(_) => Arg::Str(v.as_str().unwrap_or("").to_string()),
        Value::Null => Arg::Null,
        Value::Bool(b) => Arg::Bool(b),
        Value::Number(n) => Arg::Num(n),
        other => Arg::Json(other.to_json_string().unwrap_or_default()),
    }
}

fn number<'a>(_ctx: &mut Ctx<'a>, a: &[Value<'a>]) -> Result<Value<'a>> {
    let v = arg(a, 0);
    let r = match v {
        Value::Undefined => return Ok(Value::Undefined),
        Value::Number(n) => n,
        Value::Bool(b) => {
            if b {
                1.0
            } else {
                0.0
            }
        }
        Value::String(_) => {
            let s = v.as_str().unwrap_or("");
            let parsed =
                if is_decimal_number_string(s) { s.parse::<f64>().ok().filter(|x| x.is_finite()) } else { None };
            match parsed {
                Some(x) => x,
                None if is_prefixed_number_string(s) => js_string_to_number(s),
                None => return Err(d3030(v)),
            }
        }
        _ => return Err(d3030(v)),
    };
    num(r)
}

fn d3030(v: Value) -> Box<JsonataError> {
    JsonataError::with_args("D3030", 0, &[("value", arg_to_json_text(v))]).boxed()
}

// ---- simple math ---------------------------------------------------------------------------------

macro_rules! unary {
    ($fname:ident, $name:expr, $f:expr) => {
        fn $fname<'a>(_ctx: &mut Ctx<'a>, a: &[Value<'a>]) -> Result<Value<'a>> {
            match num_arg($name, a, 0)? {
                None => Ok(Value::Undefined),
                Some(x) => num($f(x)),
            }
        }
    };
}

unary!(abs, "abs", f64::abs);
unary!(floor, "floor", f64::floor);
unary!(ceil, "ceil", f64::ceil);

fn sqrt<'a>(_ctx: &mut Ctx<'a>, a: &[Value<'a>]) -> Result<Value<'a>> {
    match num_arg("sqrt", a, 0)? {
        None => Ok(Value::Undefined),
        Some(x) => {
            if x < 0.0 {
                return Err(JsonataError::with_args("D3060", 0, &[("value", Arg::Num(x))]).boxed());
            }
            num(x.sqrt())
        }
    }
}

/// `Math.pow` (differs from `powf` for `|base| == 1` with an infinite exponent).
fn js_pow(base: f64, exp: f64) -> f64 {
    if exp.is_nan() {
        return f64::NAN;
    }
    if exp.is_infinite() && base.abs() == 1.0 {
        return f64::NAN;
    }
    base.powf(exp)
}

fn power<'a>(_ctx: &mut Ctx<'a>, a: &[Value<'a>]) -> Result<Value<'a>> {
    let base = match num_arg("power", a, 0)? {
        None => return Ok(Value::Undefined),
        Some(b) => b,
    };
    let exp = num_arg("power", a, 1)?.unwrap_or(f64::NAN);
    let r = js_pow(base, exp);
    if !r.is_finite() {
        return Err(JsonataError::with_args("D3061", 0, &[("value", Arg::Num(base)), ("exp", Arg::Num(exp))]).boxed());
    }
    num(r)
}

/// Fixed-size text buffer (no heap) for formatting the shifted decimal.
struct StackText {
    buf: [u8; 96],
    len: usize,
}

impl std::fmt::Write for StackText {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let b = s.as_bytes();
        if self.len + b.len() > self.buf.len() {
            return Err(std::fmt::Error);
        }
        self.buf[self.len..self.len + b.len()].copy_from_slice(b);
        self.len += b.len();
        Ok(())
    }
}

/// `x * 10^p` computed on the decimal digits of `x`'s shortest form (what the reference does by
/// rewriting the exponent in the number's string): exact, unlike a binary multiplication.
fn shift_decimal_slow(x: f64, p: f64) -> f64 {
    let s = js_number_to_string(x);
    let (m, e) = match s.split_once('e') {
        Some((m, e)) => (m.to_string(), Some(e.parse::<f64>().unwrap_or(f64::NAN))),
        None => (s, None),
    };
    let exp = match e {
        Some(e) => e + p,
        None => p,
    };
    format!("{}e{}", m, js_number_to_string(exp)).parse::<f64>().unwrap_or(f64::NAN)
}

/// Same result as [`shift_decimal_slow`] without heap allocation for the usual finite inputs.
fn shift_decimal(x: f64, p: f64) -> f64 {
    use std::fmt::Write;
    if !x.is_finite() || !p.is_finite() || p.fract() != 0.0 || p.abs() > 1e6 {
        return shift_decimal_slow(x, p);
    }
    if x == 0.0 {
        return 0.0; // the reference prints -0 as "0"
    }
    let mut rb = ryu::Buffer::new();
    let s = rb.format_finite(x);
    let (m, e) = match s.split_once('e') {
        Some((m, e)) => match e.parse::<i64>() {
            Ok(e) => (m, e),
            Err(_) => return shift_decimal_slow(x, p),
        },
        None => (s, 0),
    };
    let mut out = StackText { buf: [0; 96], len: 0 };
    if write!(out, "{}e{}", m, e + p as i64).is_err() {
        return shift_decimal_slow(x, p);
    }
    match std::str::from_utf8(&out.buf[..out.len]).ok().and_then(|s| s.parse::<f64>().ok()) {
        Some(v) => v,
        None => f64::NAN,
    }
}

/// `round` with half-even tie breaking and optional decimal precision (the reference shifts the
/// decimal point through the number's string form to avoid binary multiplication error).
pub(crate) fn round_half_even(arg: f64, precision: Option<f64>) -> f64 {
    let precision = precision.filter(|p| *p != 0.0 && !p.is_nan());
    let mut a = arg;
    if let Some(p) = precision {
        a = shift_decimal(a, p);
    }
    let mut result = math_round(a);
    let diff = result - a;
    if diff.abs() == 0.5 && (result % 2.0).abs() == 1.0 {
        result -= 1.0;
    }
    if let Some(p) = precision {
        result = shift_decimal(result, -p);
    }
    if result == 0.0 {
        result = 0.0; // no -0
    }
    result
}

fn round<'a>(_ctx: &mut Ctx<'a>, a: &[Value<'a>]) -> Result<Value<'a>> {
    match num_arg("round", a, 0)? {
        None => Ok(Value::Undefined),
        Some(x) => {
            let p = num_arg("round", a, 1)?;
            num(round_half_even(x, p))
        }
    }
}

fn random<'a>(ctx: &mut Ctx<'a>, _a: &[Value<'a>]) -> Result<Value<'a>> {
    num(random_f64(ctx))
}

/// Uniform double in `[0, 1)` shared by `$random` and `$shuffle`. **Not cryptographic.**
///
/// Every evaluation has its own splitmix64 stream, seeded on first use from the standard
/// library's randomly keyed SipHash (`RandomState`, keys from the OS, a fresh key per call
/// on the thread). An expression can therefore learn its own stream, but nothing about the
/// streams of other evaluations (other tenants) or about addresses in the process.
/// Within an evaluation the splitmix finaliser is a bijection, so no value repeats until
/// the 2^64 period.
pub(crate) fn random_f64(ctx: &Ctx<'_>) -> f64 {
    const GAMMA: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut s = ctx.rng.get();
    if s == 0 {
        s = crate::runtime::shape::random_seed() | 1;
    }
    s = s.wrapping_add(GAMMA);
    ctx.rng.set(s);
    let mut z = s;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 11) as f64 / (1u64 << 53) as f64
}

// ---- aggregates ----------------------------------------------------------------------------------

fn sum<'a>(ctx: &mut Ctx<'a>, a: &[Value<'a>]) -> Result<Value<'a>> {
    let v = arg(a, 0);
    if v.is_undefined() {
        return Ok(Value::Undefined);
    }
    let mut total = 0.0;
    for n in number_items(ctx, "sum", v)? {
        total += n;
    }
    num(total)
}

fn max<'a>(ctx: &mut Ctx<'a>, a: &[Value<'a>]) -> Result<Value<'a>> {
    let v = arg(a, 0);
    if v.is_undefined() {
        return Ok(Value::Undefined);
    }
    let items = number_items(ctx, "max", v)?;
    if items.is_empty() {
        return Ok(Value::Undefined);
    }
    let mut m = f64::NEG_INFINITY;
    for n in items {
        if n.is_nan() || m.is_nan() {
            m = f64::NAN;
        } else if n > m || (n == 0.0 && m == 0.0 && !n.is_sign_negative()) {
            m = n;
        }
    }
    num(m)
}

fn min<'a>(ctx: &mut Ctx<'a>, a: &[Value<'a>]) -> Result<Value<'a>> {
    let v = arg(a, 0);
    if v.is_undefined() {
        return Ok(Value::Undefined);
    }
    let items = number_items(ctx, "min", v)?;
    if items.is_empty() {
        return Ok(Value::Undefined);
    }
    let mut m = f64::INFINITY;
    for n in items {
        if n.is_nan() || m.is_nan() {
            m = f64::NAN;
        } else if n < m || (n == 0.0 && m == 0.0 && n.is_sign_negative()) {
            m = n;
        }
    }
    num(m)
}

fn average<'a>(ctx: &mut Ctx<'a>, a: &[Value<'a>]) -> Result<Value<'a>> {
    let v = arg(a, 0);
    if v.is_undefined() {
        return Ok(Value::Undefined);
    }
    let items = number_items(ctx, "average", v)?;
    if items.is_empty() {
        return Ok(Value::Undefined);
    }
    let mut total = 0.0;
    for n in &items {
        total += n;
    }
    num(total / items.len() as f64)
}

// ---- boolean -------------------------------------------------------------------------------------

/// The reference's `boolean` calls `isNumeric` on every number it reaches, recursing into
/// arrays (not objects), and `isNumeric` raises D1001 for an infinite number.
fn check_numeric(ctx: &Ctx, v: Value) -> Result<()> {
    match v {
        Value::Number(n) if n.is_infinite() => {
            Err(JsonataError::with_args("D1001", 0, &[("value", Arg::Num(n))]).boxed())
        }
        _ if v.is_array() => {
            let mut stack = vec![v];
            while let Some(a) = stack.pop() {
                for x in a.array_iter(ctx.arena) {
                    if let Value::Number(n) = x {
                        if n.is_infinite() {
                            return Err(JsonataError::with_args("D1001", 0, &[("value", Arg::Num(n))]).boxed());
                        }
                    } else if x.is_array() {
                        stack.push(x);
                    }
                }
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn boolean<'a>(ctx: &mut Ctx<'a>, a: &[Value<'a>]) -> Result<Value<'a>> {
    let v = arg(a, 0);
    if v.is_undefined() {
        return Ok(Value::Undefined);
    }
    check_numeric(ctx, v)?;
    Ok(Value::Bool(v.boolean_cast().unwrap_or(false)))
}

fn not<'a>(ctx: &mut Ctx<'a>, a: &[Value<'a>]) -> Result<Value<'a>> {
    let v = arg(a, 0);
    if v.is_undefined() {
        return Ok(Value::Undefined);
    }
    check_numeric(ctx, v)?;
    Ok(Value::Bool(!v.boolean_cast().unwrap_or(false)))
}

// ---- formatNumber / formatInteger / parseInteger ----------------------------------------------------

/// Longest picture string the formatting and parsing functions accept: picture
/// analysis allocates outside the arena (about 40 bytes per picture byte, plus a compiled
/// regex for `$toMillis`); real pictures are a few dozen characters.
pub(crate) const MAX_PICTURE_BYTES: usize = 4 << 10;

/// `D1017` when `picture` is longer than [`MAX_PICTURE_BYTES`].
fn picture_ok(fname: &str, picture: Option<&str>) -> Result<()> {
    match picture {
        Some(p) if p.len() > MAX_PICTURE_BYTES => {
            Err(JsonataError::with_args("D1017", 0, &[("token", fname.into()), ("value", MAX_PICTURE_BYTES.into())])
                .boxed())
        }
        _ => Ok(()),
    }
}

fn format_number_fn<'a>(ctx: &mut Ctx<'a>, a: &[Value<'a>]) -> Result<Value<'a>> {
    let value = match num_arg("formatNumber", a, 0)? {
        None => return Ok(Value::Undefined),
        Some(v) => v,
    };
    let picture = str_arg("formatNumber", a, 1)?.ok_or_else(|| type_err("formatNumber", 2))?;
    picture_ok("formatNumber", Some(picture))?;
    let mut props = format_number::Props::default();
    let opts = arg(a, 2);
    match opts {
        Value::Undefined => {}
        o if o.is_object() => {
            for (k, v) in o.object_iter(ctx.arena) {
                if let Some(s) = v.as_str() {
                    props.set(k, s);
                }
            }
        }
        _ => return Err(type_err("formatNumber", 3)),
    }
    let s = format_number::format_number(value, picture, &props)?;
    string(ctx, &s)
}

fn format_integer_fn<'a>(ctx: &mut Ctx<'a>, a: &[Value<'a>]) -> Result<Value<'a>> {
    let value = match num_arg("formatInteger", a, 0)? {
        None => return Ok(Value::Undefined),
        Some(v) => v,
    };
    let picture = str_arg("formatInteger", a, 1)?.ok_or_else(|| type_err("formatInteger", 2))?;
    picture_ok("formatInteger", Some(picture))?;
    let s = format_integer::format_integer(value, picture)?;
    string(ctx, &s)
}

fn parse_integer_fn<'a>(_ctx: &mut Ctx<'a>, a: &[Value<'a>]) -> Result<Value<'a>> {
    let value = match str_arg("parseInteger", a, 0)? {
        None => return Ok(Value::Undefined),
        Some(v) => v,
    };
    let picture = str_arg("parseInteger", a, 1)?.ok_or_else(|| type_err("parseInteger", 2))?;
    picture_ok("parseInteger", Some(picture))?;
    num(format_integer::parse_integer(value, picture)?)
}

// ---- date / time ---------------------------------------------------------------------------------

fn from_millis<'a>(ctx: &mut Ctx<'a>, a: &[Value<'a>]) -> Result<Value<'a>> {
    let millis = match num_arg("fromMillis", a, 0)? {
        None => return Ok(Value::Undefined),
        Some(m) => m,
    };
    let picture = str_arg("fromMillis", a, 1)?;
    picture_ok("fromMillis", picture)?;
    let tz = str_arg("fromMillis", a, 2)?;
    match datetime::format_date_time(millis, picture, tz)? {
        Some(s) => string(ctx, &s),
        None => Ok(Value::Undefined),
    }
}

fn to_millis<'a>(ctx: &mut Ctx<'a>, a: &[Value<'a>]) -> Result<Value<'a>> {
    let ts = match str_arg("toMillis", a, 0)? {
        None => return Ok(Value::Undefined),
        Some(s) => s,
    };
    let picture = str_arg("toMillis", a, 1)?;
    picture_ok("toMillis", picture)?;
    match datetime::to_millis(ts, picture, ctx.now())? {
        Some(v) => num(v),
        None => Ok(Value::Undefined),
    }
}

fn now<'a>(ctx: &mut Ctx<'a>, a: &[Value<'a>]) -> Result<Value<'a>> {
    let picture = str_arg("now", a, 0)?;
    picture_ok("now", picture)?;
    let tz = str_arg("now", a, 1)?;
    match datetime::format_date_time(ctx.now() as f64, picture, tz)? {
        Some(s) => string(ctx, &s),
        None => Ok(Value::Undefined),
    }
}

fn millis<'a>(ctx: &mut Ctx<'a>, _a: &[Value<'a>]) -> Result<Value<'a>> {
    num(ctx.now() as f64)
}
